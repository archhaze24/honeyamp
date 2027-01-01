//! Lyrics from LRCLIB: the cache that keeps the
//! answers and the thread that asks.
//!
//! The playing track is asked for in automatic mode, the track that
//! plays next right after, and the tracks of an album when `lyrics-fetch album` asks;
//! a newer wish for the playing track goes before older ones. Every answer is kept in
//! `lyrics-lrclib/` in the cache folder, one small JSON file per track, named by its
//! stable key:
//!
//! - A synced Lyricsfile takes precedence over local lyrics. A legacy online LRC only
//!   replaces plain local lyrics. `lyrics-fetch` asks again;
//! - an answer without them is asked again after [`RETRY_AFTER`]: "not found" and plain
//!   lyrics alone after a week, a track marked
//!   instrumental (no lyrics to show) after three months;
//! - playback retries failed requests after [`RETRY_FAILED`] within a session.
//!   Automatic cache builds keep a separate retry list across restarts.
//!
//! Lyrics fetched are never written next to the music. A library manager that writes
//! `.lrc` files can take them from this cache: [`LyricsCache::read`] gives the LRC text of
//! a track, and [`OnlineLyrics::keep_seam`] is where honeyamp would hand them over.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use honeyamp_library::TrackKey;
use serde::{Deserialize, Serialize};

use super::lrclib::{self, Found, LineEdition, Lyricsfile, Query};
use super::{Gate, HttpError, LookupKey, file_stem, unix_now, write_atomically};

/// The folder of the cache, below the cache folder.
pub(crate) const CACHE_FOLDER: &str = "lyrics-lrclib";

/// The form of the files; another version reads as nothing cached.
const VERSION: u32 = 1;

/// How long an answer without synced lyrics stands before the track is asked for again:
/// "not found" and plain lyrics alone.
pub(crate) const RETRY_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long a track marked instrumental stands.
const RETRY_INSTRUMENTAL: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// How long after a request that got no answer the track is asked for again.
pub(crate) const RETRY_FAILED: Duration = Duration::from_secs(15 * 60);

/// The most answers kept in memory.
const REMEMBERED: usize = 512;
static KEEP: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Lyricsfile,
    Synced,
    Plain,
    Instrumental,
    Nothing,
}

/// One cache file.
#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    version: u32,
    source: String,
    /// When it was fetched, in seconds since the Unix epoch.
    fetched_at: u64,
    outcome: Outcome,
    #[serde(default)]
    checked_lyricsfile: bool,
    /// A bulk fallback can still be upgraded on first playback.
    #[serde(default)]
    bulk_fallback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lyricsfile: Option<Box<Lyricsfile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line_edition: Option<LineEdition>,
    /// The LRC text, with synced lyrics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    synced: Option<String>,
    /// The text without times, when that is all there was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plain: Option<String>,
}

/// An answer from the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cached {
    pub(crate) found: Found,
    checked_lyricsfile: bool,
    bulk_fallback: bool,
    /// When it was fetched, in seconds since the Unix epoch.
    pub(crate) fetched_at: u64,
}

impl Cached {
    /// An LRC cached by an older player gets one chance to upgrade to Lyricsfile.
    pub(crate) fn stands(&self, now: u64) -> bool {
        if self.bulk_fallback {
            return false;
        }
        let keep = match self.found {
            Found::Synced(_) => return self.checked_lyricsfile,
            Found::Lyricsfile(ref file) if file.metadata.instrumental => RETRY_INSTRUMENTAL,
            Found::Lyricsfile(ref file) if file.lines.is_empty() => RETRY_AFTER,
            Found::Lyricsfile(_) => return true,
            Found::Instrumental => RETRY_INSTRUMENTAL,
            Found::Plain(_) | Found::Nothing => RETRY_AFTER,
        };
        now.saturating_sub(self.fetched_at) < keep.as_secs()
    }

    /// A recent LRC answer means we already tried Lyricsfile, so wait as for a miss.
    fn needs_lyricsfile(&self, now: u64) -> bool {
        if self.bulk_fallback {
            return now.saturating_sub(self.fetched_at) >= RETRY_AFTER.as_secs();
        }
        match self.found {
            Found::Synced(_) => {
                !self.checked_lyricsfile || now.saturating_sub(self.fetched_at) >= RETRY_AFTER.as_secs()
            }
            _ => !self.stands(now),
        }
    }
}

/// Keep both timing editions when a later answer has less precise timings.
fn quality(found: &Found) -> (u8, u8) {
    match found {
        Found::Lyricsfile(file) if file.metadata.instrumental => (1, 0),
        Found::Lyricsfile(file) if file.lines.is_empty() => (3, 0),
        Found::Lyricsfile(file) => {
            let words = file.lines.iter().any(|line| !line.words.is_empty());
            let lines = match file.line_edition {
                Some(LineEdition::File(_)) => 2,
                Some(LineEdition::Lrc(_)) => 1,
                None => 0,
            };
            (if words { 6 } else { 5 }, lines)
        }
        Found::Synced(_) => (4, 0),
        Found::Plain(_) => (2, 0),
        Found::Instrumental => (1, 0),
        Found::Nothing => (0, 0),
    }
}

/// The answers of LRCLIB kept on disk.
#[derive(Clone, Debug)]
pub(crate) struct LyricsCache {
    dir: PathBuf,
}

impl LyricsCache {
    pub(crate) fn new(cache_dir: &std::path::Path) -> LyricsCache {
        LyricsCache { dir: cache_dir.join(CACHE_FOLDER) }
    }

    fn path(&self, track: &TrackKey) -> PathBuf {
        self.dir.join(format!("{}.json", file_stem(&track.0)))
    }

    /// The answer kept for a track, standing or not.
    pub(crate) fn read(&self, track: &TrackKey) -> Option<Cached> {
        let bytes = std::fs::read(self.path(track)).ok()?;
        let stored: Stored = serde_json::from_slice(&bytes).ok()?;
        if stored.version != VERSION {
            return None;
        }
        let found = match (stored.outcome, stored.synced, stored.plain) {
            (Outcome::Lyricsfile, _, _) => {
                let mut file = stored.lyricsfile?.validated()?;
                file.line_edition = match stored.line_edition {
                    Some(LineEdition::File(other)) => other
                        .validated()
                        .filter(|f| !f.lines.is_empty() && f.lines.iter().all(|l| l.words.is_empty()))
                        .map(|f| LineEdition::File(Box::new(f))),
                    Some(LineEdition::Lrc(text)) if !lrclib::usable_lrc(&text) => None,
                    other => other,
                };
                Found::Lyricsfile(Box::new(file))
            }
            (Outcome::Synced, Some(text), _) if lrclib::usable_lrc(&text) => Found::Synced(text),
            (Outcome::Plain, _, Some(text)) => Found::Plain(text),
            (Outcome::Instrumental, _, _) => Found::Instrumental,
            (Outcome::Nothing, _, _) => Found::Nothing,
            _ => return None,
        };
        Some(Cached {
            found,
            checked_lyricsfile: stored.checked_lyricsfile,
            bulk_fallback: stored.bulk_fallback,
            fetched_at: stored.fetched_at,
        })
    }

    /// Keep a synced answer across misses, even on a manual refresh.
    /// An automatic upgrade probe also preserves the original LRC.
    fn update(&self, track: &TrackKey, found: &Found, fetched_at: u64, force: bool) -> std::io::Result<bool> {
        let _keep = KEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(old) = self.read(track)
            && (quality(&old.found) > quality(found)
                || (!force && matches!(found, Found::Synced(_)) && old.found.synced()))
        {
            self.store(track, &old.found, fetched_at, false)?;
            return Ok(old.found.synced());
        }
        self.store(track, found, fetched_at, false)?;
        Ok(found.synced())
    }

    #[cfg(test)]
    pub(crate) fn write(&self, track: &TrackKey, found: &Found, fetched_at: u64) -> std::io::Result<()> {
        self.update(track, found, fetched_at, true).map(|_| ())
    }

    pub(crate) fn needs_lyricsfile(&self, track: &TrackKey, now: u64) -> bool {
        self.read(track).is_none_or(|cached| cached.needs_lyricsfile(now))
    }

    /// Cache builds and offline downloads both yield to the playing track.
    /// After waiting, check again in case playback already filled the gap.
    pub(crate) fn fetch_bulk(
        &self,
        gate: &Gate,
        track: TrackKey,
        query: &Query,
        foreground: &AtomicBool,
        active: impl Fn() -> bool,
    ) -> Result<Option<bool>, HttpError> {
        let needed = || active() && !gate.instrumental(&track) && self.needs_lyricsfile(&track, unix_now());
        let Some(_lookup) = gate.claim_bulk_lyrics(track, foreground, needed)? else { return Ok(None) };
        let found = lrclib::fetch(gate, query)?;
        if !active() || !gate.lyrics_allowed() {
            return Err(HttpError::Offline);
        }
        if gate.instrumental(&track) {
            return Ok(None);
        }
        let written =
            self.write_bulk(&track, &found, unix_now()).map_err(|error| HttpError::Transport(error.to_string()))?;
        Ok(written.then(|| found.synced()))
    }

    /// Make a fallback available offline without suppressing a playback upgrade.
    pub(crate) fn write_bulk(&self, track: &TrackKey, found: &Found, fetched_at: u64) -> std::io::Result<bool> {
        let _keep = KEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(old) = self.read(track) {
            if !old.needs_lyricsfile(fetched_at) {
                return Ok(false);
            }
            if quality(&old.found) > quality(found) || (old.found.synced() && matches!(found, Found::Synced(_))) {
                // Remember the check so another build won't repeat it immediately.
                self.store(track, &old.found, fetched_at, old.bulk_fallback)?;
                return Ok(false);
            }
        }
        let fallback = matches!(found, Found::Synced(_) | Found::Plain(_));
        self.store(track, found, fetched_at, fallback).map(|()| true)
    }

    fn store(&self, track: &TrackKey, found: &Found, fetched_at: u64, bulk_fallback: bool) -> std::io::Result<()> {
        let (outcome, synced, plain) = match found {
            Found::Lyricsfile(_) => (Outcome::Lyricsfile, None, None),
            Found::Synced(text) => (Outcome::Synced, Some(text.clone()), None),
            Found::Plain(text) => (Outcome::Plain, None, Some(text.clone())),
            Found::Instrumental => (Outcome::Instrumental, None, None),
            Found::Nothing => (Outcome::Nothing, None, None),
        };
        let mut lyricsfile = match found {
            Found::Lyricsfile(file) => Some(file.clone()),
            _ => None,
        };
        let stored = Stored {
            version: VERSION,
            source: "lrclib".into(),
            fetched_at,
            outcome,
            synced,
            plain,
            checked_lyricsfile: !bulk_fallback,
            bulk_fallback,
            line_edition: lyricsfile.as_mut().and_then(|f| f.line_edition.take()),
            lyricsfile,
        };
        let bytes = serde_json::to_vec_pretty(&stored).map_err(std::io::Error::other)?;
        write_atomically(&self.path(track), &bytes)
    }
}

/// How soon a track's lyrics are wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Urgency {
    /// An album asked for with `lyrics-fetch album`.
    Later,
    /// The track that plays next.
    Soon,
    /// The playing track.
    Now,
}

/// Switching the network or grant off and back on cancels even jobs still in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Access {
    network: u64,
    grant: u64,
}

impl Access {
    fn current(gate: &Gate) -> Self {
        Self {
            network: gate.switch.0.load(Ordering::Acquire),
            grant: gate.permissions.lyrics.0.load(Ordering::Acquire),
        }
    }
}

/// A track to ask LRCLIB for.
struct LyricsJob {
    track: TrackKey,
    query: Query,
    urgency: Urgency,
    /// Ask even when an answer that stands is in the cache.
    force: bool,
    /// Only upgrade a bulk fallback that was already present when playback asked.
    fallback_at: Option<u64>,
    access: Access,
}

impl LyricsJob {
    fn fetch(&self, gate: &Gate, cache: &LyricsCache) -> Option<bool> {
        let allowed =
            || self.access == Access::current(gate) && gate.lyrics_allowed() && !gate.instrumental(&self.track);
        if !allowed() {
            return None;
        }
        let _lookup = gate.claim(LookupKey::Lyrics(self.track)).ok()?;
        if !allowed() {
            return None;
        }
        let now = unix_now();
        if !self.force
            && let Some(cached) = cache.read(&self.track)
        {
            if cached.stands(now) {
                return Some(cached.found.synced());
            }
            // A build answered while this job was queued or waiting. Mark the fallback
            // checked so publishing it won't start a second lookup.
            if cached.bulk_fallback && self.fallback_at != Some(cached.fetched_at) && !cached.needs_lyricsfile(now) {
                return cache.update(&self.track, &cached.found, cached.fetched_at, false).ok();
            }
        }
        let found = lrclib::fetch(gate, &self.query).ok()?;
        if !allowed() {
            return None;
        }
        // A failed write must not trigger an immediate lookup loop.
        cache.update(&self.track, &found, now, self.force).ok()
    }
}

/// What became of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LyricsDone {
    pub(crate) track: TrackKey,
    access: Access,
    /// Whether synced lyrics are in the cache now; `None` when no answer came.
    pub(crate) synced: Option<bool>,
}

enum Message {
    Job(LyricsJob),
    /// Raise the priority of a queued job. An in-flight job will already answer.
    Promote(LyricsJob),
}

/// The thread that asks LRCLIB, one track after the other, most urgent first.
struct Fetcher {
    sender: Sender<Message>,
}

impl Fetcher {
    fn start(gate: Gate, cache: LyricsCache, done: Box<dyn Fn(LyricsDone) + Send>) -> std::io::Result<Fetcher> {
        let (sender, receiver) = mpsc::channel();
        // Not joined: a request may take a while, and quitting does not wait for it.
        std::thread::Builder::new()
            .name("ha-lyrics-net".into())
            .spawn(move || fetch_loop(&gate, &cache, &receiver, &*done))?;
        Ok(Fetcher { sender })
    }
}

fn fetch_loop(gate: &Gate, cache: &LyricsCache, receiver: &Receiver<Message>, done: &dyn Fn(LyricsDone)) {
    let mut waiting: Vec<LyricsJob> = Vec::new();
    loop {
        let message = if waiting.is_empty() {
            match receiver.recv() {
                Ok(message) => Some(message),
                Err(_) => return,
            }
        } else {
            match receiver.recv_timeout(Duration::ZERO) {
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        if let Some(message) = message {
            match message {
                Message::Job(job) => waiting.push(job),
                Message::Promote(job) => {
                    if let Some(known) = waiting.iter_mut().find(|w| w.track == job.track && w.access == job.access) {
                        known.urgency = known.urgency.max(job.urgency);
                        known.force |= job.force;
                    }
                }
            }
            continue;
        }
        // The most urgent, the oldest of those.
        let Some(at) =
            waiting.iter().enumerate().max_by_key(|(i, job)| (job.urgency, std::cmp::Reverse(*i))).map(|(i, _)| i)
        else {
            continue;
        };
        let job = waiting.remove(at);
        done(LyricsDone { track: job.track, access: job.access, synced: job.fetch(gate, cache) });
    }
}

/// A `lyrics-fetch album` under way.
#[derive(Debug)]
struct Batch {
    album: String,
    access: Access,
    /// Identify repeats before the cache removes any newly completed tracks.
    tracks: HashSet<TrackKey>,
    pending: HashSet<TrackKey>,
    total: usize,
    found: usize,
}

/// The lyrics from LRCLIB as the player thread uses them: what the cache holds, what is
/// being asked for, and the album fetches under way.
pub(crate) struct OnlineLyrics {
    cache: LyricsCache,
    fetcher: Fetcher,
    gate: Gate,
    /// Parsed answers and misses, invalidated on fetch or cache build.
    remembered: HashMap<TrackKey, Option<Arc<Cached>>>,
    /// Tracks asked for and not answered yet.
    asked: HashMap<(TrackKey, Access), Urgency>,
    /// Tracks whose request got no answer, and when.
    failed: HashMap<TrackKey, Instant>,
    batches: Vec<Batch>,
}

impl OnlineLyrics {
    /// A separate cache build wrote a new answer.
    pub(crate) fn forget(&mut self, track: &TrackKey) {
        self.remembered.remove(track);
    }

    pub(crate) fn forget_all(&mut self) {
        self.remembered.clear();
    }

    /// Starts the thread that asks. `done` hands its answers to the player thread.
    pub(crate) fn start(
        gate: Gate,
        cache_dir: &std::path::Path,
        done: impl Fn(LyricsDone) + Send + 'static,
    ) -> std::io::Result<OnlineLyrics> {
        let cache = LyricsCache::new(cache_dir);
        let fetcher = Fetcher::start(gate.clone(), cache.clone(), Box::new(done))?;
        Ok(OnlineLyrics {
            cache,
            fetcher,
            gate,
            remembered: HashMap::new(),
            asked: HashMap::new(),
            failed: HashMap::new(),
            batches: Vec::new(),
        })
    }

    pub(crate) fn cached(&mut self, track: &TrackKey) -> Option<Arc<Cached>> {
        if let Some(known) = self.remembered.get(track) {
            return known.clone();
        }
        let lyrics = self.cache.read(track).map(Arc::new);
        if self.remembered.len() >= REMEMBERED {
            self.remembered.clear();
        }
        self.remembered.insert(*track, lyrics.clone());
        lyrics
    }

    /// Asks for a track's lyrics unless the cache holds an answer that stands, the track
    /// is being asked for, or its last request failed a moment ago. Nothing while the
    /// network is off.
    pub(crate) fn want(&mut self, track: TrackKey, query: impl FnOnce() -> Option<Query>, urgency: Urgency) {
        let access = Access::current(&self.gate);
        if !self.gate.lyrics_allowed()
            || self.gate.instrumental(&track)
            || self.asked.get(&(track, access)).is_some_and(|asked| *asked >= urgency)
            || self.failed.get(&track).is_some_and(|at| at.elapsed() < RETRY_FAILED)
        {
            return;
        }
        let cached = self.cached(&track);
        if cached.as_ref().is_some_and(|cached| cached.stands(unix_now())) {
            return;
        }
        let Some(query) = query() else { return };
        let fallback_at = cached.filter(|cached| cached.bulk_fallback).map(|cached| cached.fetched_at);
        self.send(LyricsJob { track, query, urgency, force: false, fallback_at, access });
    }

    /// Whether a track is being asked for.
    pub(crate) fn is_asking(&self, track: &TrackKey) -> bool {
        self.asked.contains_key(&(*track, Access::current(&self.gate)))
    }

    pub(crate) fn album_request(&self, done: &LyricsDone) -> bool {
        self.asked.get(&(done.track, done.access)) == Some(&Urgency::Later)
    }

    /// Asks for a track's lyrics whatever the cache holds: `lyrics-fetch`. Returns
    /// `false` while the network is off.
    pub(crate) fn refetch(&mut self, track: TrackKey, query: Query) -> bool {
        let access = Access::current(&self.gate);
        if !self.gate.lyrics_allowed() {
            return false;
        }
        self.failed.remove(&track);
        self.send(LyricsJob { track, query, urgency: Urgency::Now, force: true, fallback_at: None, access });
        true
    }

    /// Asks for the lyrics of an album's tracks without local synced lyrics, whatever
    /// the cache says of those without synced lyrics: `lyrics-fetch album`. Returns how
    /// many tracks are asked for, or `None` while the network is off.
    pub(crate) fn fetch_album(&mut self, album: String, mut tracks: Vec<(TrackKey, Query)>) -> Option<usize> {
        let access = Access::current(&self.gate);
        if !self.gate.lyrics_allowed() {
            return None;
        }
        let mut keys = HashSet::new();
        tracks.retain(|(track, _)| !self.gate.instrumental(track) && keys.insert(*track));
        if let Some(batch) = self.batches.iter().find(|b| b.access == access && b.album == album && b.tracks == keys) {
            return Some(batch.total);
        }
        tracks.retain(|(track, _)| !self.cache.read(track).is_some_and(|c| c.found.synced() && c.checked_lyricsfile));
        let total = tracks.len();
        if total == 0 {
            return Some(0);
        }
        let pending = tracks.iter().map(|(track, _)| *track).collect();
        self.batches.push(Batch { album, access, tracks: keys, pending, total, found: 0 });
        for (track, query) in tracks {
            self.failed.remove(&track);
            self.send(LyricsJob { track, query, urgency: Urgency::Later, force: true, fallback_at: None, access });
        }
        Some(total)
    }

    fn send(&mut self, job: LyricsJob) {
        let key = (job.track, job.access);
        let message = if let Some(asked) = self.asked.get_mut(&key) {
            *asked = (*asked).max(job.urgency);
            Message::Promote(job)
        } else {
            self.asked.insert(key, job.urgency);
            Message::Job(job)
        };
        // The thread ends only with the player.
        let _ = self.fetcher.sender.send(message);
    }

    /// Takes up an answer of the thread. Returns what to tell the listener when it ends an
    /// album fetch.
    pub(crate) fn done(&mut self, done: &LyricsDone) -> Option<String> {
        self.asked.remove(&(done.track, done.access));
        self.remembered.remove(&done.track);
        if done.access == Access::current(&self.gate) {
            if done.synced.is_some() {
                self.failed.remove(&done.track);
            } else {
                self.failed.insert(done.track, Instant::now());
            }
        }
        // One answer can finish several albums that share the same recording.
        let mut notices = Vec::new();
        self.batches.retain_mut(|batch| {
            if batch.access == done.access && batch.pending.remove(&done.track) {
                batch.found += usize::from(done.synced == Some(true));
                if batch.pending.is_empty() {
                    notices.push(batch.message());
                    return false;
                }
            }
            true
        });
        (!notices.is_empty()).then(|| notices.join(" · "))
    }

    /// Old replies still count toward their album totals, but no longer block a retry.
    pub(crate) fn network_changed(&mut self) {
        let access = Access::current(&self.gate);
        self.asked.retain(|(_, started), _| *started == access);
        self.failed.clear();
    }

    /// The seam for writing fetched lyrics into the library: honeyamp never does, a
    /// library manager may. Gives the LRC text kept for a track.
    #[allow(dead_code)]
    pub(crate) fn keep_seam(&self, track: &TrackKey) -> Option<String> {
        match self.cache.read(track)?.found {
            Found::Synced(text) => Some(text),
            _ => None,
        }
    }
}

impl Batch {
    fn message(&self) -> String {
        match self.found {
            0 => honeyamp_i18n::format("player-lyrics-none", &[("title", self.album.clone().into())]),
            found => honeyamp_i18n::format(
                "player-lyrics-found",
                &[
                    ("title", self.album.clone().into()),
                    ("found", crate::task::count(found as u64).into()),
                    ("count", self.total.into()),
                    ("text", crate::task::count(self.total as u64).into()),
                ],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::fixture::Fixtures;
    use crate::net::{Http, HttpError, HttpResponse, NetworkSwitch};

    fn key(n: u8) -> TrackKey {
        format!("h:{:032x}", n).parse().expect("key")
    }

    fn query(title: &str) -> Query {
        Query {
            artist: "The Tin Foxes".into(),
            title: title.into(),
            album: "Quiet Water".into(),
            duration_s: Some(200),
        }
    }

    #[test]
    fn malformed_synced_cache_entries_allow_a_fresh_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path());
        for text in ["Untimed", "[00:01]"] {
            cache.store(&key(1), &Found::Synced(text.into()), 1000, false).unwrap();
            assert!(cache.read(&key(1)).is_none());
            assert!(cache.needs_lyricsfile(&key(1), 1001));
        }
    }

    #[test]
    fn a_bad_refresh_keeps_the_old_lrc_and_manual_retry_skips_the_wait() {
        let dir = tempfile::tempdir().unwrap();
        let fixtures = Arc::new(Fixtures::default());
        let get = "https://lrclib.net/api/get?artist_name=The%20Tin%20Foxes&track_name=";
        fixtures.answer(&format!("{get}Broken"), 200, r#"{"syncedLyrics":"[00:02]"}"#);
        fixtures.answer(get, 200, r#"{"syncedLyrics":"[00:01] New"}"#);
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let (sender, answers) = mpsc::channel();
        let mut online = OnlineLyrics::start(gate, dir.path(), move |done| {
            let _ = sender.send(done);
        })
        .unwrap();
        let track = key(1);
        let old = Found::Synced("[00:01] Old".into());
        online.cache.write(&track, &old, 1000).unwrap();
        assert!(online.refetch(track, query("Broken")));
        let failed = answers.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(failed.synced, None);
        online.done(&failed);
        assert_eq!(online.cached(&track).unwrap().found, old);
        assert!(online.refetch(track, query("Fixed")));
        let ok = answers.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(ok.synced, Some(true));
        online.done(&ok);
        assert_eq!(online.cached(&track).unwrap().found, Found::Synced("[00:01] New".into()));
        assert_eq!(fixtures.asked().len(), 2);
    }

    #[test]
    fn answers_are_kept_and_stand_for_a_while() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = LyricsCache::new(dir.path());
        assert_eq!(cache.read(&key(1)), None);
        cache.write(&key(1), &Found::Synced("[00:01.00] a".into()), 1_000).expect("written");
        cache.write(&key(2), &Found::Nothing, 1_000).expect("written");
        cache.write(&key(3), &Found::Instrumental, 1_000).expect("written");
        let week = RETRY_AFTER.as_secs();
        let synced = cache.read(&key(1)).expect("cached");
        assert!(synced.stands(1_000 + 100 * week), "synced lyrics stand for good");
        let nothing = cache.read(&key(2)).expect("cached");
        assert!(nothing.stands(1_000 + week - 1));
        assert!(!nothing.stands(1_000 + week), "asked again after a week");
        let instrumental = cache.read(&key(3)).expect("cached");
        assert!(instrumental.stands(1_000 + week));
        assert!(dir.path().join(CACHE_FOLDER).join(format!("h-{:032x}.json", 1)).is_file());
    }

    #[test]
    fn denied_lyrics_keep_the_cache_and_skip_even_forced_fetches() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fixtures = Arc::new(Fixtures::default());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true))
            .with_permissions(crate::net::NetworkPermissions::new(false, true));
        let mut online = OnlineLyrics::start(gate, dir.path(), |_| {}).expect("started");
        online.cache.write(&key(1), &Found::Synced("[00:01.00] One".into()), unix_now()).expect("cached");
        assert!(online.cached(&key(1)).is_some());
        online.want(key(2), || panic!("denied query"), Urgency::Now);
        assert!(!online.refetch(key(2), query("Unknown")));
        assert_eq!(online.fetch_album("Quiet Water".into(), vec![(key(2), query("Unknown"))]), None);
        assert!(fixtures.asked().is_empty());
    }

    #[test]
    fn the_thread_fetches_and_reports_and_the_cache_answers_next_time() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer(
            "https://lrclib.net/api/get?artist_name=The%20Tin%20Foxes&track_name=Lanterns",
            200,
            r#"{"syncedLyrics":"[00:01.00] One\n[00:02.00] Two"}"#,
        );
        let switch = NetworkSwitch::new(true);
        let gate = Gate::unspaced(fixtures.clone(), switch.clone());
        let (sender, answers) = mpsc::channel();
        let mut online = OnlineLyrics::start(gate, dir.path(), move |done| {
            let _ = sender.send(done);
        })
        .expect("started");
        assert_eq!(online.cached(&key(1)), None);
        online.want(key(1), || Some(query("Lanterns")), Urgency::Now);
        online.want(key(2), || Some(query("Unknown")), Urgency::Soon);
        let mut done: Vec<LyricsDone> =
            (0..2).map(|_| answers.recv_timeout(Duration::from_secs(5)).expect("answer")).collect();
        done.sort_by_key(|d| d.track);
        assert_eq!(done[0], LyricsDone { track: key(1), access: Access::current(&online.gate), synced: Some(true) });
        assert_eq!(done[1].synced, Some(false));
        for d in &done {
            online.done(d);
        }
        let lyrics = online.cached(&key(1)).expect("from the cache");
        assert!(lyrics.found.synced());
        // Asked again: the cache answers, LRCLIB is not asked.
        let asked = fixtures.asked().len();
        online.want(key(1), || Some(query("Lanterns")), Urgency::Now);
        online.want(key(2), || Some(query("Unknown")), Urgency::Now);
        assert!(answers.recv_timeout(Duration::from_millis(200)).is_err());
        assert_eq!(fixtures.asked().len(), asked);
        // Off, nothing is asked, not even with lyrics-fetch.
        switch.set(false);
        assert!(!online.refetch(key(2), query("Unknown")));
        assert_eq!(online.fetch_album("Quiet Water".into(), vec![(key(2), query("Unknown"))]), None);
        assert_eq!(fixtures.asked().len(), asked);
    }

    #[test]
    fn an_album_fetch_says_how_it_went() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer(
            "https://lrclib.net/api/get?artist_name=The%20Tin%20Foxes&track_name=A",
            200,
            r#"{"syncedLyrics":"[00:01.00] a"}"#,
        );
        let gate = Gate::unspaced(fixtures, NetworkSwitch::new(true));
        let (sender, answers) = mpsc::channel();
        let mut online = OnlineLyrics::start(gate, dir.path(), move |done| {
            let _ = sender.send(done);
        })
        .expect("started");
        let tracks = vec![(key(1), query("A")), (key(2), query("B")), (key(3), query("C"))];
        assert_eq!(online.fetch_album("Quiet Water".into(), tracks), Some(3));
        let mut said = None;
        for _ in 0..3 {
            let done = answers.recv_timeout(Duration::from_secs(5)).expect("answer");
            said = said.or(online.done(&done));
        }
        assert_eq!(said.as_deref(), Some("Lyrics from LRCLIB for 1 of 3 tracks of Quiet Water"));
    }

    /// Hold each response until the test has submitted any overlapping commands.
    struct PausedHttp(Sender<(String, Sender<()>)>);

    impl Http for PausedHttp {
        fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
            let (release, wait) = mpsc::channel();
            self.0.send((url.into(), release)).map_err(|_| HttpError::Offline)?;
            wait.recv_timeout(Duration::from_secs(5)).map_err(|_| HttpError::Offline)?;
            Ok(HttpResponse { status: 200, body: br#"{"syncedLyrics":"[00:01] Text"}"#.to_vec() })
        }
    }

    struct AlbumFetch {
        online: OnlineLyrics,
        requests: Receiver<(String, Sender<()>)>,
        answers: Receiver<LyricsDone>,
        _dir: tempfile::TempDir,
    }

    impl AlbumFetch {
        fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (http, requests) = mpsc::channel();
            let gate = Gate::unspaced(Arc::new(PausedHttp(http)), NetworkSwitch::new(true));
            let (sender, answers) = mpsc::channel();
            let online = OnlineLyrics::start(gate, dir.path(), move |done| {
                let _ = sender.send(done);
            })
            .unwrap();
            Self { online, requests, answers, _dir: dir }
        }

        fn request(&self, title: &str) -> Sender<()> {
            let (url, release) = self.requests.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(url.contains(&format!("track_name={title}&")), "{url}");
            release
        }

        fn done(&mut self, synced: Option<bool>) -> Option<String> {
            let answer = self.answers.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(answer.synced, synced);
            self.online.done(&answer)
        }
    }

    #[test]
    fn repeating_an_active_album_keeps_its_total_and_shares_in_flight_and_queued_tracks() {
        let mut fetch = AlbumFetch::start();
        let tracks = vec![(key(1), query("A")), (key(2), query("B")), (key(3), query("C")), (key(4), query("D"))];
        assert_eq!(fetch.online.fetch_album("First".into(), tracks.clone()), Some(4));
        fetch.request("A").send(()).unwrap();
        assert_eq!(fetch.done(Some(true)), None);
        let second = fetch.request("B");
        assert_eq!(fetch.online.fetch_album("First".into(), tracks), Some(4));
        assert_eq!(fetch.online.batches.len(), 1);
        let other = vec![(key(2), query("B")), (key(3), query("C")), (key(5), query("E")), (key(5), query("E"))];
        assert_eq!(fetch.online.fetch_album("Second".into(), other), Some(3));
        fetch.online.want(key(4), || Some(query("D")), Urgency::Now);
        second.send(()).unwrap();
        assert_eq!(fetch.done(Some(true)), None);
        fetch.request("D").send(()).unwrap();
        assert_eq!(fetch.done(Some(true)), None);
        fetch.request("C").send(()).unwrap();
        assert_eq!(fetch.done(Some(true)).as_deref(), Some("Lyrics from LRCLIB for 4 of 4 tracks of First"));
        fetch.request("E").send(()).unwrap();
        assert_eq!(fetch.done(Some(true)).as_deref(), Some("Lyrics from LRCLIB for 3 of 3 tracks of Second"));
        assert!(fetch.online.batches.is_empty());
        assert!(fetch.online.asked.is_empty());
    }

    #[test]
    fn one_playback_request_can_finish_two_albums() {
        let mut fetch = AlbumFetch::start();
        fetch.online.want(key(1), || Some(query("A")), Urgency::Now);
        let first = fetch.request("A");
        for album in ["First", "Second"] {
            assert_eq!(fetch.online.fetch_album(album.into(), vec![(key(1), query("A"))]), Some(1));
        }
        first.send(()).unwrap();
        let notice = fetch.done(Some(true)).unwrap();
        assert!(notice.contains("1 of 1 track of First"));
        assert!(notice.contains("1 of 1 track of Second"));
        assert!(fetch.online.batches.is_empty());
        assert!(fetch.online.asked.is_empty());
        assert!(fetch.online.refetch(key(2), query("B")));
        fetch.request("B").send(()).unwrap();
        assert_eq!(fetch.done(Some(true)), None);
    }

    #[test]
    fn reconnecting_does_not_revive_cancelled_album_jobs_or_lose_the_retry() {
        for revoke_grant in [false, true] {
            let mut fetch = AlbumFetch::start();
            let tracks = vec![(key(1), query("A")), (key(2), query("B")), (key(3), query("C"))];
            let album = |online: &mut OnlineLyrics| online.fetch_album("First".into(), tracks.clone());
            assert_eq!(album(&mut fetch.online), Some(3));
            fetch.request("A").send(()).unwrap();
            assert_eq!(fetch.done(Some(true)), None);
            let second = fetch.request("B");
            let set_access = |online: &mut OnlineLyrics, on| {
                if revoke_grant {
                    online.gate.permissions.set(on, true);
                } else {
                    online.gate.switch.set(on);
                }
                online.network_changed();
            };
            set_access(&mut fetch.online, false);
            assert_eq!(album(&mut fetch.online), None);
            set_access(&mut fetch.online, true);
            assert_eq!(album(&mut fetch.online), Some(2));
            second.send(()).unwrap();
            assert_eq!(fetch.done(None), None);
            assert_eq!(fetch.done(None).as_deref(), Some("Lyrics from LRCLIB for 1 of 3 tracks of First"));
            for track in [key(2), key(3)] {
                assert!(fetch.online.is_asking(&track));
                assert!(fetch.online.cached(&track).is_none());
                assert!(!fetch.online.failed.contains_key(&track));
            }
            fetch.request("B").send(()).unwrap();
            assert_eq!(fetch.done(Some(true)), None);
            fetch.request("C").send(()).unwrap();
            assert_eq!(fetch.done(Some(true)).as_deref(), Some("Lyrics from LRCLIB for 2 of 2 tracks of First"));
            assert_eq!(album(&mut fetch.online), Some(0));
            assert!(fetch.online.batches.is_empty());
            assert!(fetch.online.asked.is_empty());
        }
    }

    #[test]
    fn bulk_keeps_fallbacks_available_to_playback_and_respects_recent_answers() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path());
        let track = key(1);
        let now = 1000;
        let lrc = Found::Synced("[00:05] Old".into());
        for (key, fallback) in [(key(2), &lrc), (key(3), &Found::Plain("Old".into()))] {
            assert!(cache.write_bulk(&key, fallback, now).unwrap());
            let cached = cache.read(&key).unwrap();
            assert_eq!(cached.found, *fallback);
            assert!(!cached.stands(now), "first playback may upgrade the fallback");
            assert!(!cache.needs_lyricsfile(&key, now), "a second build skips a recent check");
            assert!(cache.needs_lyricsfile(&key, now + RETRY_AFTER.as_secs()));
            assert_eq!(cache.update(&key, &Found::Nothing, now + 1, false).unwrap(), fallback.synced());
            let kept = cache.read(&key).unwrap();
            assert_eq!(kept.found, *fallback);
            assert!(kept.stands(now + 2), "playback will not keep asking");
        }
        assert!(cache.write_bulk(&track, &Found::Nothing, now).unwrap());
        let retry = now + RETRY_AFTER.as_secs();
        assert!(!cache.needs_lyricsfile(&track, retry - 1));
        assert!(cache.needs_lyricsfile(&track, retry));
        cache.write(&track, &lrc, retry).unwrap();
        assert!(!cache.needs_lyricsfile(&track, retry));
        let later = retry + RETRY_AFTER.as_secs();
        assert!(cache.needs_lyricsfile(&track, later));
        assert!(!cache.write_bulk(&track, &Found::Nothing, later).unwrap());
        assert_eq!(cache.read(&track).unwrap().found, lrc);
        assert!(!cache.needs_lyricsfile(&track, later));
    }

    #[test]
    fn playback_shares_an_inflight_bulk_fallback_but_upgrades_a_previous_one() {
        let dir = tempfile::tempdir().unwrap();
        let http = Arc::new(Fixtures::default());
        http.answer("https://lrclib.net/api/get?", 200, r#"{"syncedLyrics":"[00:02] Song"}"#);
        let mut gate = Gate::unspaced(http.clone(), NetworkSwitch::new(true));
        let build = gate.for_build(Arc::default());
        let pending = build.claim(LookupKey::Lyrics(key(1))).unwrap();
        let waiting = crate::net::fixture::pause(&mut gate, crate::net::Service::Lrclib);
        let (send, answers) = mpsc::channel();
        let mut online = OnlineLyrics::start(gate, dir.path(), move |done| send.send(done).unwrap()).unwrap();
        online.want(key(1), || Some(query("First")), Urgency::Now);
        let timeout = Duration::from_secs(5);
        let resume = waiting.recv_timeout(timeout).expect("playback waiting for the builder");
        online.want(key(2), || Some(query("Queued")), Urgency::Soon);
        for track in [key(1), key(2), key(3)] {
            online.cache.write_bulk(&track, &Found::Synced("[00:01] Old".into()), unix_now()).unwrap();
        }
        drop(pending);
        resume.send(()).unwrap();
        for track in [key(1), key(2)] {
            let done = answers.recv_timeout(timeout).unwrap();
            assert_eq!(done.track, track);
            assert_eq!(done.synced, Some(true));
            online.done(&done);
            assert!(online.cached(&track).unwrap().stands(unix_now()));
        }
        assert!(http.asked().is_empty());
        online.want(key(3), || Some(query("Previous")), Urgency::Now);
        assert_eq!(answers.recv_timeout(timeout).unwrap().synced, Some(true));
        assert_eq!(http.asked().len(), 1);
    }

    #[test]
    fn lyricsfile_round_trip_and_old_lrc_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path());
        let file = serde_json::from_value(serde_json::json!({
            "version":"1.0","metadata":{"title":"A","artist":"B","language":"en"},
            "plain":"[Verse]\n\nShift\n",
            "lines":[{"text":"Shift","start_ms":1200,"words":[{"text":"Shift","start_ms":1200}]}]
        }))
        .unwrap();
        let answer = Found::Lyricsfile(file);
        cache.write(&key(1), &answer, 1000).unwrap();
        let cached = cache.read(&key(1)).unwrap();
        assert_eq!(cached.found, answer);
        assert!(cached.stands(u64::MAX));
        let Found::Lyricsfile(mut both) = answer.clone() else { unreachable!() };
        both.line_edition = Some(LineEdition::Lrc("[00:01] Line".into()));
        let both = Found::Lyricsfile(both);
        cache.write(&key(3), &both, 1000).unwrap();
        for fallback in [&answer, &Found::Synced("[00:05] Legacy".into()), &Found::Nothing] {
            cache.write(&key(3), fallback, 2000).unwrap();
        }
        assert_eq!(cache.read(&key(3)).unwrap().found, both);
        std::fs::write(
            cache.path(&key(2)),
            r#"{"version":1,"source":"lrclib","fetched_at":1,"outcome":"synced","synced":"[00:01] Old"}"#,
        )
        .unwrap();
        let old = cache.read(&key(2)).unwrap();
        assert_eq!(old.found, Found::Synced("[00:01] Old".into()));
        assert!(!old.stands(2));
        assert!(cache.needs_lyricsfile(&key(2), 2));
        let plain = Found::Lyricsfile(
            serde_json::from_value(serde_json::json!({
                "version":"1.0","metadata":{"title":"A","artist":"B"},"plain":"Words"
            }))
            .unwrap(),
        );
        for (track, expected) in [(key(2), old.found), (key(1), answer)] {
            assert!(!cache.write_bulk(&track, &plain, 2000).unwrap());
            assert_eq!(cache.read(&track).unwrap().found, expected);
            for force in [false, true] {
                assert!(cache.update(&track, &plain, 2000, force).unwrap());
                let kept = cache.read(&track).unwrap();
                assert_eq!(kept.found, expected);
                assert!(kept.stands(u64::MAX));
            }
        }
    }
}
