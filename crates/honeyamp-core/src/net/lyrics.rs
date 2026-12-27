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
//! - no answer at all (no connection, a server error) is kept in memory only, and asked
//!   again after [`RETRY_FAILED`].
//!
//! Lyrics fetched are never written next to the music. A library manager that writes
//! `.lrc` files can take them from this cache: [`LyricsCache::read`] gives the LRC text of
//! a track, and [`OnlineLyrics::keep_seam`] is where honeyamp would hand them over.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use honeyamp_library::TrackKey;
use serde::{Deserialize, Serialize};

use super::lrclib::{self, Found, LineEdition, Lyricsfile, Query};
use super::{Gate, HttpError, file_stem, unix_now, write_atomically};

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
    /// When it was fetched, in seconds since the Unix epoch.
    pub(crate) fetched_at: u64,
}

impl Cached {
    /// An LRC cached by an older player gets one chance to upgrade to Lyricsfile.
    pub(crate) fn stands(&self, now: u64) -> bool {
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
        match self.found {
            Found::Synced(_) => {
                !self.checked_lyricsfile || now.saturating_sub(self.fetched_at) >= RETRY_AFTER.as_secs()
            }
            _ => !self.stands(now),
        }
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
        Some(Cached { found, checked_lyricsfile: stored.checked_lyricsfile, fetched_at: stored.fetched_at })
    }

    /// Keep a synced answer across misses, even on a manual refresh.
    /// An automatic upgrade probe also preserves the original LRC.
    fn update(&self, track: &TrackKey, found: &Found, fetched_at: u64, force: bool) -> std::io::Result<bool> {
        let _keep = KEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if (!found.synced() || (!force && matches!(found, Found::Synced(_))))
            && let Some(old) = self.read(track)
            && old.found.synced()
        {
            self.store(track, &old.found, fetched_at)?;
            return Ok(true);
        }
        self.store(track, found, fetched_at)?;
        Ok(found.synced())
    }

    #[cfg(test)]
    pub(crate) fn write(&self, track: &TrackKey, found: &Found, fetched_at: u64) -> std::io::Result<()> {
        self.update(track, found, fetched_at, true).map(|_| ())
    }

    pub(crate) fn needs_lyricsfile(&self, track: &TrackKey, now: u64) -> bool {
        self.read(track).is_none_or(|cached| cached.needs_lyricsfile(now))
    }

    /// Keep genuine misses, but leave legacy lyrics for on-demand lookups.
    pub(crate) fn write_bulk(&self, track: &TrackKey, found: &Found, fetched_at: u64) -> std::io::Result<bool> {
        if matches!(found, Found::Synced(_) | Found::Plain(_)) {
            return Ok(false);
        }
        let _keep = KEEP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(old) = self.read(track)
            && (!old.needs_lyricsfile(fetched_at) || (!found.synced() && old.found.synced()))
        {
            return Ok(false);
        }
        self.store(track, found, fetched_at).map(|()| true)
    }

    fn store(&self, track: &TrackKey, found: &Found, fetched_at: u64) -> std::io::Result<()> {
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
            checked_lyricsfile: true,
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

/// A track to ask LRCLIB for.
#[derive(Clone, Debug)]
pub(crate) struct LyricsJob {
    pub(crate) track: TrackKey,
    pub(crate) query: Query,
    pub(crate) urgency: Urgency,
    /// Ask even when an answer that stands is in the cache.
    pub(crate) force: bool,
    /// The `lyrics-fetch album` the job belongs to.
    pub(crate) batch: Option<u64>,
}

/// What became of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LyricsDone {
    pub(crate) track: TrackKey,
    pub(crate) batch: Option<u64>,
    /// Whether synced lyrics are in the cache now; `None` when no answer came.
    pub(crate) synced: Option<bool>,
}

enum Message {
    Job(LyricsJob),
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
    let add = |waiting: &mut Vec<LyricsJob>, job: LyricsJob| match waiting.iter_mut().find(|w| w.track == job.track) {
        Some(known) => {
            known.urgency = known.urgency.max(job.urgency);
            known.force |= job.force;
            known.batch = known.batch.or(job.batch);
        }
        None => waiting.push(job),
    };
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
        if let Some(Message::Job(job)) = message {
            add(&mut waiting, job);
            continue;
        }
        // The most urgent, the oldest of those.
        let Some(at) =
            waiting.iter().enumerate().max_by_key(|(i, job)| (job.urgency, std::cmp::Reverse(*i))).map(|(i, _)| i)
        else {
            continue;
        };
        let job = waiting.remove(at);
        if gate.instrumental(&job.track) {
            done(LyricsDone { track: job.track, batch: job.batch, synced: None });
            continue;
        }
        let now = unix_now();
        if !job.force
            && let Some(cached) = cache.read(&job.track)
            && cached.stands(now)
        {
            done(LyricsDone { track: job.track, batch: job.batch, synced: Some(cached.found.synced()) });
            continue;
        }
        let synced = match lrclib::fetch(gate, &job.query) {
            // A failed write must not trigger an immediate lookup loop.
            Ok(found) => cache.update(&job.track, &found, now, job.force).ok(),
            Err(HttpError::Offline | HttpError::Transport(_)) => None,
        };
        done(LyricsDone { track: job.track, batch: job.batch, synced });
    }
}

/// A `lyrics-fetch album` under way.
#[derive(Debug)]
struct Batch {
    album: String,
    left: usize,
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
    asked: HashMap<TrackKey, Urgency>,
    /// Tracks whose request got no answer, and when.
    failed: HashMap<TrackKey, Instant>,
    batches: HashMap<u64, Batch>,
    next_batch: u64,
}

impl OnlineLyrics {
    /// A separate cache build wrote a new answer.
    pub(crate) fn forget(&mut self, track: &TrackKey) {
        self.remembered.remove(track);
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
            batches: HashMap::new(),
            next_batch: 0,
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
        if !self.gate.lyrics_allowed()
            || self.gate.instrumental(&track)
            || self.asked.get(&track).is_some_and(|asked| *asked >= urgency)
            || self.failed.get(&track).is_some_and(|at| at.elapsed() < RETRY_FAILED)
            || self.cached(&track).is_some_and(|cached| cached.stands(unix_now()))
        {
            return;
        }
        let Some(query) = query() else { return };
        self.send(LyricsJob { track, query, urgency, force: false, batch: None });
    }

    /// Whether a track is being asked for.
    pub(crate) fn is_asking(&self, track: &TrackKey) -> bool {
        self.asked.contains_key(track)
    }

    /// Asks for a track's lyrics whatever the cache holds: `lyrics-fetch`. Returns
    /// `false` while the network is off.
    pub(crate) fn refetch(&mut self, track: TrackKey, query: Query) -> bool {
        if !self.gate.lyrics_allowed() {
            return false;
        }
        self.failed.remove(&track);
        self.send(LyricsJob { track, query, urgency: Urgency::Now, force: true, batch: None });
        true
    }

    /// Asks for the lyrics of an album's tracks without local synced lyrics, whatever
    /// the cache says of those without synced lyrics: `lyrics-fetch album`. Returns how
    /// many tracks are asked for, or `None` while the network is off.
    pub(crate) fn fetch_album(&mut self, album: String, tracks: Vec<(TrackKey, Query)>) -> Option<usize> {
        if !self.gate.lyrics_allowed() {
            return None;
        }
        let tracks: Vec<(TrackKey, Query)> = tracks
            .into_iter()
            .filter(|(track, _)| !self.gate.instrumental(track))
            .filter(|(track, _)| !self.cache.read(track).is_some_and(|c| c.found.synced() && c.checked_lyricsfile))
            .collect();
        let total = tracks.len();
        if total == 0 {
            return Some(0);
        }
        let batch = self.next_batch;
        self.next_batch += 1;
        self.batches.insert(batch, Batch { album, left: total, total, found: 0 });
        for (track, query) in tracks {
            self.failed.remove(&track);
            self.send(LyricsJob { track, query, urgency: Urgency::Later, force: true, batch: Some(batch) });
        }
        Some(total)
    }

    fn send(&mut self, job: LyricsJob) {
        let urgency = self.asked.get(&job.track).copied().map_or(job.urgency, |asked| asked.max(job.urgency));
        self.asked.insert(job.track, urgency);
        // The thread ends only with the player.
        let _ = self.fetcher.sender.send(Message::Job(job));
    }

    /// Takes up an answer of the thread. Returns what to tell the listener when it ends an
    /// album fetch.
    pub(crate) fn done(&mut self, done: &LyricsDone) -> Option<String> {
        self.asked.remove(&done.track);
        self.remembered.remove(&done.track);
        match done.synced {
            Some(_) => {
                self.failed.remove(&done.track);
            }
            None => {
                self.failed.insert(done.track, Instant::now());
            }
        }
        let batch_id = done.batch?;
        let batch = self.batches.get_mut(&batch_id)?;
        batch.left = batch.left.saturating_sub(1);
        batch.found += usize::from(done.synced == Some(true));
        if batch.left > 0 {
            return None;
        }
        let batch = self.batches.remove(&batch_id)?;
        Some(match batch.found {
            0 => honeyamp_i18n::format("player-lyrics-none", &[("title", batch.album.into())]),
            found => honeyamp_i18n::format(
                "player-lyrics-found",
                &[
                    ("title", batch.album.into()),
                    ("found", crate::task::count(found as u64).into()),
                    ("count", batch.total.into()),
                    ("text", crate::task::count(batch.total as u64).into()),
                ],
            ),
        })
    }

    /// Forgets the tracks being asked for and those that failed, after the network was
    /// switched on again: they are asked for anew.
    pub(crate) fn network_changed(&mut self) {
        self.asked.clear();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::NetworkSwitch;
    use crate::net::fixture::Fixtures;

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
            cache.store(&key(1), &Found::Synced(text.into()), 1000).unwrap();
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
        assert_eq!(done[0], LyricsDone { track: key(1), batch: None, synced: Some(true) });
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

    #[test]
    fn bulk_keeps_fallbacks_available_to_playback_and_respects_recent_answers() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LyricsCache::new(dir.path());
        let track = key(1);
        let now = 1000;
        let lrc = Found::Synced("[00:05] Old".into());
        for fallback in [&lrc, &Found::Plain("Old".into())] {
            assert!(!cache.write_bulk(&track, fallback, now).unwrap());
            assert!(cache.read(&track).is_none());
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
