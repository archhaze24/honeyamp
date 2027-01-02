//! Remote queue entries persist provider IDs and metadata. Resolve fresh URLs
//! on decoder workers, outside the UI, player loop and audio callback.
mod offline;
#[cfg(test)]
mod offline_tests;
mod peaks;
use super::{
    Gate, plugin_http,
    stream::{StreamReader, buffered::Buffer},
};
use crate::queue::Track;
use honeyamp_audio::{MediaSource, StreamBuffer, StreamSource};
use honeyamp_library::{AlbumKey, TrackKey};
use honeyamp_plugins::{
    Host, Registry,
    source::{Playback, Stream, StreamMetadata},
};
pub(super) use offline::download;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Shared display data for one source insertion. The queue persists its name separately.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct QueueContext {
    /// Name of the artist, playlist or collection.
    pub name: String,
    /// Section or provider name, if different from the default playlist label.
    pub subtitle: Option<String>,
    /// Artist image, independent of each track's artwork.
    pub portrait: Option<honeyamp_plugins::source::ArtworkUrl>,
}

/// Built-in queue covers. No source artwork URL is needed to restore them.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum CollectionArt {
    /// The user's liked tracks.
    Likes,
    /// Recently played tracks.
    History,
}

/// The source of a growing queue, even when some or all of its tracks resolve
/// to library files. Each playback gets a fresh handle, never saved to disk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueCollection {
    /// Plugin ID and the approved package that supplied the list.
    pub source: (String, [u8; 32]),
    /// Original list and account session.
    pub list: Arc<QueueList>,
    /// Display metadata shared by this insertion.
    pub context: Arc<QueueContext>,
}

/// A provider list within one account session. Pagination does not change its identity.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct QueueList {
    /// Account epoch when the list was opened.
    pub session: u64,
    /// Tab or item ID.
    pub id: String,
    /// Tabs and detail pages have separate ID namespaces.
    pub tab: bool,
    /// A page can contain several independent track lists.
    pub section: Option<String>,
    /// Cover for a built-in collection, if applicable.
    pub collection: Option<CollectionArt>,
    /// Original playable IDs for checking duplicate occurrences after a playlist edit.
    pub tracks: Option<Arc<[String]>>,
}

/// A provider item pinned to the package whose grants the user approved.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remote {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    /// Stable plugin ID.
    pub provider: String,
    /// Digest of the approved package.
    pub digest: [u8; 32],
    /// Local sign-in generation. Older saved tracks have no generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<u64>,
    /// Opaque provider track ID.
    pub id: String,
    /// Account-specific state for this run only.
    #[serde(skip)]
    pub liked: Option<bool>,
    /// Item actions explicitly offered by this source.
    #[serde(skip)]
    pub actions: Option<Vec<String>>,
    /// Approved source thumbnail. Never persist its URL.
    #[serde(skip)]
    pub artwork: Option<honeyamp_plugins::source::ArtworkUrl>,
    /// The source that started this queue occurrence. Never persist image URLs.
    #[serde(skip)]
    pub queue_context: Option<Arc<QueueContext>>,
    /// Original occurrence of this ID, independent of edits to the live queue.
    #[serde(skip)]
    pub queue_origin: Option<(Arc<QueueList>, usize)>,
    /// Collection cover retained when the queue is restored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<CollectionArt>,
    /// Source detail page for the artist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    /// Source detail page for the album.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    /// Artist credited for the entire release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    /// Genre reported by the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    /// Year of the selected release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    /// Bitrate reported by the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// Disc and track numbers in the source album.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc: Option<u16>,
    /// Track number within the disc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u16>,
    /// Display title.
    pub title: String,
    /// Display artist.
    pub artist: String,
    /// Display album.
    pub album: String,
    /// Duration in milliseconds.
    pub duration_ms: u64,
    /// Opaque continuation for the last track in a radio queue, never a URL or token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio_cursor: Option<String>,
    /// The station that supplied this queue occurrence in the current session.
    #[serde(skip)]
    pub station_id: Option<String>,
    /// Provider-owned in-memory reference for this queue occurrence.
    #[serde(skip)]
    pub event_context: Option<String>,
    /// One response, without random access or mid-track resume.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sequential: bool,
    /// Seek within one response. Older sessions omit this opt-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub buffered: bool,
    /// Require locally available bytes on restore too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) offline_only: bool,
    pub(crate) extension: String,
}

impl Remote {
    /// Capture display fields only. URLs may expire or contain credentials.
    pub fn new(provider: String, digest: [u8; 32], id: String, stream: &Stream) -> Self {
        Self::from_metadata(provider, digest, id, stream.into())
    }

    /// The decoder resolves the URL and checks its host when opening this entry.
    pub fn from_metadata(provider: String, digest: [u8; 32], id: String, stream: StreamMetadata) -> Self {
        Self {
            provider,
            digest,
            session: None,
            id,
            liked: stream.liked,
            actions: stream.actions,
            artwork: stream.artwork,
            queue_context: None,
            queue_origin: None,
            collection: None,
            artist_id: stream.artist_id,
            album_id: stream.album_id,
            album_artist: stream.album_artist,
            genre: stream.genre,
            bitrate_kbps: stream.bitrate_kbps,
            year: stream.year,
            disc: stream.disc,
            number: stream.number,
            title: stream.title,
            artist: stream.artist,
            album: stream.album,
            duration_ms: stream.duration_ms,
            radio_cursor: None,
            explicit: false,
            station_id: None,
            event_context: None,
            sequential: stream.sequential,
            buffered: stream.buffered,
            offline_only: false,
            extension: stream.extension,
        }
    }

    /// Bind newly fetched metadata to the sign-in that supplied it.
    pub fn in_session(mut self, session: u64) -> Self {
        self.session = Some(session);
        self
    }

    pub(crate) fn refresh(&mut self, details: StreamMetadata) {
        if details.liked.is_some() || self.liked.is_none() {
            self.liked = details.liked;
            self.actions = details.actions.or(self.actions.take());
        }
        self.bitrate_kbps = details.bitrate_kbps;
        // A provider can resolve the recording against another edition.
        if self.album_id.is_some() && details.album_id.is_some() && self.album_id != details.album_id {
            return;
        }
        self.artwork = details.artwork.or(self.artwork.take());
        self.artist_id = self.artist_id.take().or(details.artist_id);
        self.album_id = self.album_id.take().or(details.album_id);
        self.album_artist = self.album_artist.take().or(details.album_artist);
        self.genre = self.genre.take().or(details.genre);
        self.year = self.year.or(details.year);
        self.disc = self.disc.or(details.disc);
        self.number = self.number.or(details.number);
    }

    /// A source must explicitly offer the matching action for this track.
    pub fn like_action(&self) -> Option<&'static str> {
        let action = if self.liked == Some(true) { "unlike" } else { "like" };
        self.actions.as_ref()?.iter().any(|id| id == action).then_some(action)
    }

    pub(crate) fn key(&self) -> TrackKey {
        TrackKey::from_source(&self.provider, &self.id)
    }

    pub(crate) fn album_key(&self) -> AlbumKey {
        match &self.album_id {
            Some(id) => AlbumKey::from_source(&self.provider, "", id),
            None => AlbumKey::from_source(&self.provider, &self.artist, &self.album),
        }
    }

    /// Build a session-safe queue entry without an audio file path.
    pub fn queued(self: Arc<Self>) -> Track {
        Track {
            key: self.key().to_string(),
            album_key: self.album_key().to_string(),
            path: Default::default(),
            remote: Some(self),
        }
    }

    pub(crate) fn source(self: &Arc<Self>, gate: Option<Gate>) -> Arc<Source> {
        Arc::new(Source { item: self.clone(), gate, live: Arc::default(), revoked: Arc::default() })
    }
}

#[derive(Clone)]
pub(crate) struct Source {
    live: Arc<std::sync::Mutex<Live>>,
    // The decoder can lose its session before the UI sends new grants.
    // The access callback must not hold Live, which can own the reader.
    revoked: Arc<AtomicBool>,
    item: Arc<Remote>,
    gate: Option<Gate>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stream").field("provider", &self.item.provider).finish_non_exhaustive()
    }
}

struct Resolver<'a> {
    throttled: Option<io::Error>,
    failure: Option<io::Error>,
    allowed: &'a dyn Fn() -> bool,
    end: Instant,
    server: Option<&'a plugin_http::PrivateServer>,
}
impl Host for Resolver<'_> {
    fn web_request(
        &mut self,
        access: &honeyamp_plugins::broker::WebAccess<'_>,
        operation: honeyamp_plugins::broker::WebOperation,
    ) -> Result<Value, String> {
        let reply = super::account::web::call(access, operation, self.end, self.allowed, self.server)
            .inspect_err(|error| self.failure = Some(lookup_error(error)))?;
        if let Some(status) = reply["status"].as_u64() {
            if status == 429 {
                self.throttled = Some(rate_limited(reply["retry_after_seconds"].as_u64().map(Duration::from_secs)));
            }
            self.failure = (status >= 400).then(|| http_error("plugins-stream-account", status));
        }
        Ok(reply)
    }

    fn account_request(
        &mut self,
        account: &honeyamp_plugins::manifest::Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        let allowed = || current() && (self.allowed)();
        let mut request = |params| {
            super::account::request(account, key, params, true, self.end, allowed).inspect_err(|error| {
                self.failure = Some(lookup_error(error));
            })
        };
        let mut reply = request(params.clone())?;
        // Only retry a read-only stream lookup, within the original playback deadline.
        if matches!(reply["status"].as_u64(), Some(502..=504))
            && reply.get("retry_after_seconds").is_none()
            && self.end.saturating_duration_since(Instant::now()) > Duration::from_secs(1)
            && allowed()
        {
            std::thread::sleep(Duration::from_millis(250));
            if allowed() {
                reply = request(params)?;
            }
        }
        if reply["status"] == 429 {
            self.throttled = Some(rate_limited(reply["retry_after_seconds"].as_u64().map(Duration::from_secs)));
        }
        self.failure =
            reply["status"].as_u64().filter(|n| *n >= 400).map(|status| http_error("plugins-stream-account", status));
        Ok(reply)
    }

    fn deadline(&self) -> Option<Instant> {
        Some(self.end)
    }
    fn call(&mut self, method: &str, input: Value) -> Result<Value, String> {
        if method != "http.get" {
            return Err("only HTTPS lookups are available during stream resolution".into());
        }
        self.get(input, None)
    }

    fn http_get(&mut self, plugin: &str, input: Value) -> Result<Value, String> {
        self.get(input, self.server.filter(|s| s.plugin() == plugin))
    }
}

impl Resolver<'_> {
    fn get(&mut self, input: Value, server: Option<&plugin_http::PrivateServer>) -> Result<Value, String> {
        let host = input["host"].as_str().ok_or("missing host")?;
        let path = input["path"].as_str().ok_or("missing path")?;
        if !path.starts_with('/') || path.starts_with("//") || path.len() > 8192 {
            return Err("invalid path".into());
        }
        let include_status = match input.get("include_status") {
            None => false,
            Some(value) => value.as_bool().ok_or("invalid include_status")?,
        };
        let (response, retry_after) = plugin_http::fetch_status_for_server(
            &format!("https://{host}{path}"),
            host,
            512 * 1024,
            self.end.saturating_duration_since(Instant::now()),
            || (self.allowed)() && Instant::now() < self.end,
            server,
        )
        .inspect_err(|error| self.failure = Some(lookup_error(error)))?;
        self.failure = (response.status >= 400).then(|| http_error("plugins-stream-link", response.status.into()));
        if response.status == 429 {
            self.throttled = Some(rate_limited(retry_after));
        }
        lookup_reply(response, retry_after, include_status)
    }
}

fn lookup_error(error: &str) -> io::Error {
    let key = match error {
        super::account::SIGN_IN => "plugins-login",
        "Account request failed." | "HTTPS request failed" | "failed to read HTTPS response" => {
            "plugins-stream-network"
        }
        _ => "plugins-stream-unavailable",
    };
    io::Error::other(honeyamp_i18n::tr(key).to_string())
}

pub(super) fn http_error(key: &'static str, status: u64) -> io::Error {
    io::Error::other(honeyamp_i18n::format(key, &[("status", status.to_string().into())]))
}

fn lookup_reply(
    super::HttpResponse { status, body }: super::HttpResponse,
    retry_after: Option<Duration>,
    include_status: bool,
) -> Result<Value, String> {
    let mut reply = json!({});
    if include_status {
        reply["status"] = json!(status);
    }
    if (200..300).contains(&status) {
        reply["text"] = Value::String(String::from_utf8(body).map_err(|_| "invalid UTF-8")?);
    } else if !include_status {
        return Err(format!("HTTP status {status}"));
    } else if let Some(delay) = retry_after {
        reply["retry_after_seconds"] = json!(delay.as_secs());
    }
    Ok(reply)
}

enum Analysis {
    Ranges(Box<StreamReader>),
    Saved(offline::Pending),
    // The engine owns the response. A pending waveform must not keep an old
    // connection open when the listener leaves the track.
    Buffered(std::sync::Weak<Buffer>),
}

#[derive(Default)]
struct Live {
    saved: Option<offline::Saved>,
    metadata: Option<StreamMetadata>,
    peaks: peaks::Peaks,
    pending: Option<Analysis>,
    // Restart also needs the buffer status when waveform analysis is off or already done.
    buffer: std::sync::Weak<Buffer>,
    cancel: Arc<AtomicBool>,
    complete: bool,
}

impl Live {
    fn reset_response(&mut self) {
        self.reset_analysis();
        self.buffer = Default::default();
        self.saved = None;
        self.metadata = None;
    }

    fn reset_analysis(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.cancel = Arc::default();
        self.pending = None;
        self.complete = false;
        self.peaks = Default::default();
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

// A provider can throttle either URL resolution or the audio host. Delay only
// speculative work, including a replacement batch after a quick queue change.
static PRELOAD_AFTER: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

pub(super) fn rate_limited(delay: Option<Duration>) -> io::Error {
    defer_preload(&PRELOAD_AFTER, delay)
}

pub(super) fn defer_preload(after: &std::sync::Mutex<Option<Instant>>, delay: Option<Duration>) -> io::Error {
    let now = Instant::now();
    let delay = delay.unwrap_or(Duration::from_secs(30)).max(Duration::from_secs(1));
    // Let the selected track enter the foreground before a waiting preload wakes up.
    let until =
        now.checked_add(delay.saturating_add(Duration::from_millis(500))).unwrap_or(now + Duration::from_secs(86400));
    if let Ok(mut next) = after.lock() {
        *next = (*next).max(Some(until));
    }
    io::Error::other(honeyamp_audio::DecodeError::RateLimited {
        delay,
        message: honeyamp_i18n::format(
            "plugins-stream-throttled",
            &[("seconds", delay.as_secs().max(1).to_string().into())],
        ),
    })
}

pub(crate) fn preload_delay() -> Duration {
    if super::stream::Foreground::busy() {
        return Duration::from_millis(500);
    }
    PRELOAD_AFTER
        .lock()
        .ok()
        .and_then(|next| *next)
        .map_or(Duration::ZERO, |until| until.saturating_duration_since(Instant::now()))
}

impl Source {
    pub(crate) fn session_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    pub(crate) fn buffer_limit_reached(&self) -> bool {
        self.live
            .lock()
            .ok()
            .and_then(|live| live.buffer.upgrade())
            .is_some_and(|buffer| matches!(buffer.check_seek(0), Err(honeyamp_audio::DecodeError::BufferLimit)))
    }

    /// Only call on a dedicated source. The engine owns its own analysis cursor.
    pub(crate) fn preload(
        &self,
        cancelled: Arc<AtomicBool>,
        wave: Option<crate::queue::EntryId>,
    ) -> Option<crate::player::Waveform> {
        if self.item.offline_only()
            || self.item.buffered
            || self.gate.as_ref()?.server.as_ref().is_some_and(|pin| pin.plugin() == self.item.provider)
        {
            return None;
        }
        if let Some(cached) = self.with_saved_peaks(|peaks| wave.and_then(|entry| peaks.read(entry))) {
            return cached;
        }
        self.open_stream(cancelled).ok()?;
        let Analysis::Ranges(reader) = self.live.lock().ok()?.pending.take()? else { return None };
        if let Some(entry) = wave {
            return reader.analyse(&self.item.extension, entry, true);
        }
        reader.fill_cache();
        None
    }

    fn prepare(&self, reader: StreamReader) -> Box<dyn MediaSource> {
        if let Ok(mut live) = self.live.lock() {
            live.pending = reader.analysis_reader(live.cancel.clone()).map(|r| Analysis::Ranges(Box::new(r)));
        }
        Box::new(reader)
    }

    pub(crate) fn metadata(&self) -> Option<StreamMetadata> {
        self.live.lock().ok()?.metadata.clone()
    }

    pub(crate) fn waveform(
        &self,
        entry: crate::queue::EntryId,
        analyse_streams: bool,
        input: &std::sync::mpsc::Sender<crate::player::Input>,
    ) -> Option<crate::player::Waveform> {
        let mut live = self.live.try_lock().ok()?;
        if live.complete {
            return None;
        }
        // The network setting controls downloads. Saved copies are already complete.
        if (analyse_streams || live.saved.is_some())
            && let Some(reader) = live.pending.take()
        {
            // Start only once the player is listening, never for a queued successor.
            let state = Arc::downgrade(&self.live);
            let input = input.clone();
            let cancel = live.cancel.clone();
            let extension = self.item.extension.clone();
            let _ = std::thread::Builder::new().name("ha-stream-wave".into()).spawn(move || {
                let result = match reader {
                    Analysis::Ranges(reader) => reader.analyse(&extension, entry, false),
                    Analysis::Saved(reader) => reader.analyse(&extension, entry, &cancel),
                    Analysis::Buffered(weak) => {
                        weak.upgrade().and_then(|b| b.analyse(&extension, entry, cancel.clone()))
                    }
                };
                if let Some(wave) = result
                    && let Some(state) = state.upgrade()
                    && let Ok(mut live) = state.lock()
                    && !cancel.load(Ordering::Acquire)
                {
                    live.complete = true;
                    drop(live);
                    // A paused player has no position ticks. Wake it once when
                    // the waveform is ready instead of polling in the background.
                    let _ = input.send(crate::player::Input::WaveformReady(cancel, Arc::new(wave)));
                }
            });
        }
        live.peaks.snapshot(entry)
    }

    /// Stop downloads after the user disables stream analysis or the audio cache.
    pub(crate) fn cancel_analysis(&self) {
        if let Ok(live) = self.live.lock()
            && live.saved.is_none()
            && live.pending.is_none()
        {
            live.cancel.store(true, Ordering::Release);
        }
    }

    pub(crate) fn clear_peaks(&self) {
        if let Ok(mut live) = self.live.lock() {
            live.reset_analysis();
        }
    }
}

impl StreamSource for Source {
    fn decoded(&self, frame: u64, info: &honeyamp_audio::decode::TrackInfo, samples: &[f32]) {
        let total = info.frames.unwrap_or_else(|| self.item.duration_ms * u64::from(info.sample_rate) / 1000);
        if let Ok(mut live) = self.live.lock()
            && !live.complete
        {
            live.peaks.record(frame, total, info.channels, samples);
        }
    }

    fn check_access(&self) -> io::Result<()> {
        let check =
            self.live.lock().map_err(|_| io::ErrorKind::PermissionDenied)?.saved.as_ref().map(|s| s.check.clone());
        let allowed = if let Some(active) = check {
            active()
        } else {
            !self.item.offline_only()
                && self.gate.as_ref().is_some_and(|gate| gate.is_on() && !gate.server_revoked.load(Ordering::Acquire))
        };
        if allowed { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    fn extension(&self) -> &str {
        &self.item.extension
    }
    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        self.open_cancellable(Arc::default())
    }
    fn open_buffer(&self, cancelled: Arc<AtomicBool>) -> io::Result<Option<Arc<dyn StreamBuffer>>> {
        if self.item.offline_only() || !self.item.buffered {
            return Ok(None);
        }
        self.open_response(cancelled)
    }

    fn open_cancellable(&self, cancelled: Arc<AtomicBool>) -> io::Result<Box<dyn MediaSource>> {
        if let Some(buffer) = self.open_response(cancelled.clone())? {
            return buffer.reader();
        }
        self.open_stream(cancelled)
    }
}

impl Source {
    fn open_response(&self, cancelled: Arc<AtomicBool>) -> io::Result<Option<Arc<dyn StreamBuffer>>> {
        if let Some(saved) = self.saved_response(&cancelled)? {
            return Ok(Some(saved));
        }
        if !self.item.buffered {
            return Ok(None);
        }
        let _opening = super::stream::Foreground::enter();
        let (url, allowed, targets) = self.resolve(&cancelled)?;
        let open = Buffer::open;
        #[cfg(test)]
        let open = match url.as_str() {
            tests::TONE => Buffer::tone,
            tests::LONG_TONE => Buffer::long_tone,
            _ => open,
        };
        let buffer = open(&url, allowed, cancelled, &targets)?;
        if let Ok(mut live) = self.live.lock() {
            live.buffer = Arc::downgrade(&buffer);
            if buffer.can_analyse() {
                live.pending = Some(Analysis::Buffered(live.buffer.clone()));
            }
        }
        Ok(Some(buffer))
    }

    fn open_stream(&self, cancelled: Arc<AtomicBool>) -> io::Result<Box<dyn MediaSource>> {
        let _opening = super::stream::Foreground::enter();
        let (url, allowed, mut targets) = self.resolve(&cancelled)?;
        #[cfg(test)]
        if url == tests::TONE {
            return Ok(self.prepare(StreamReader::tone(allowed, cancelled, targets.cache)?));
        }
        if self.item.sequential {
            return super::stream::sequential::open(&url, allowed, cancelled, &targets);
        }
        // The pending reader lives in Live. Its renewal callback must not own Live.
        let item = self.item.clone();
        let gate = self.gate.clone();
        let state = Arc::downgrade(&self.live);
        let revoked = self.revoked.clone();
        let stop = cancelled.clone();
        targets.renew = Some(Box::new(move |end| {
            let source = Source {
                live: state.upgrade().ok_or(io::ErrorKind::Interrupted)?,
                revoked: revoked.clone(),
                item: item.clone(),
                gate: gate.clone(),
            };
            let (url, allowed, _) = source.resolve_until(&stop, end)?;
            if !allowed() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(url)
        }));
        Ok(self.prepare(StreamReader::open_granted(url, allowed, cancelled, targets)?))
    }

    fn resolve(&self, cancelled: &AtomicBool) -> io::Result<(String, Access, super::stream::Targets)> {
        self.live.lock().map_err(|_| io::ErrorKind::PermissionDenied)?.reset_response();
        self.resolve_until(cancelled, Instant::now() + Duration::from_secs(6))
    }

    fn resolve_until(
        &self,
        cancelled: &AtomicBool,
        end: Instant,
    ) -> io::Result<(String, Access, super::stream::Targets)> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let gate = self.gate.clone().ok_or_else(denied)?;
        let path = gate.registry.clone().ok_or_else(denied)?;
        let epoch = gate.switch.0.load(Ordering::Acquire);
        let server = gate.server.clone().filter(|s| s.plugin() == self.item.provider);
        let media_cache = gate.media_cache.clone();
        let online = move || {
            gate.is_on()
                && gate.switch.0.load(Ordering::Acquire) == epoch
                && !gate.server_revoked.load(Ordering::Acquire)
        };
        if !online() || cancelled.load(Ordering::Acquire) {
            return Err(denied());
        }
        let request = StreamRequest {
            provider: self.item.provider.clone(),
            digest: self.item.digest,
            session: self.item.session.ok_or_else(denied)?,
            revoked: self.revoked.clone(),
            id: self.item.id.clone(),
            artwork: self.item.artwork.clone(),
            media_cache,
            server,
        };
        let (mut stream, allowed, targets) = request.resolve(&path, online, cancelled, end)?;
        // An older host could only queue the single GET as sequential. Keep
        // that promise on restore even when the plugin now offers buffering.
        if self.item.sequential && stream.buffered {
            stream.sequential = true;
            stream.buffered = false;
        }
        if stream.extension != self.item.extension
            || stream.sequential != self.item.sequential
            || stream.buffered != self.item.buffered
        {
            return Err(io::Error::other("stream format changed"));
        }
        if let Ok(mut live) = self.live.lock() {
            live.metadata = Some(stream.as_ref().into());
        }
        Ok((stream.url, allowed, targets))
    }
}

type Access = Arc<dyn Fn() -> bool + Send + Sync>;

/// A user-requested MP3 transfer with the same account and redirect checks as playback.
/// No signed URL leaves this module.
pub struct Mp3Transfer {
    reader: Box<dyn io::Read + Send + Sync>,
    active: Access,
    cover: Option<Vec<u8>>,
    track: Remote,
}

impl Mp3Transfer {
    fn accepts(stream: &Stream) -> bool {
        // A service may require sequential playback even for a complete file.
        stream.extension == "mp3" && !stream.sequential
    }

    /// Resolve once on a worker, without touching the playing queue.
    pub fn open(
        source: (String, [u8; 32]),
        session: u64,
        id: String,
        cache: Option<crate::media_cache::MediaCache>,
        online: impl Fn() -> bool + Send + Sync + 'static,
        cancelled: Arc<AtomicBool>,
        select: impl FnOnce(&mut Remote),
    ) -> io::Result<Self> {
        let (provider, digest) = source;
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        if !online() || cancelled.load(Ordering::Acquire) {
            return Err(denied());
        }
        let path = crate::paths::data_dir().ok_or_else(denied)?.join("plugins.sqlite");
        let request = StreamRequest {
            provider: provider.clone(),
            digest,
            session,
            id: id.clone(),
            artwork: None,
            media_cache: cache,
            server: None,
            revoked: Arc::default(),
        };
        let (stream, allowed, targets) =
            request.resolve(&path, online, &cancelled, Instant::now() + Duration::from_secs(10))?;
        if !Self::accepts(&stream) || !allowed() {
            return Err(denied());
        }
        let mut track = Remote::new(provider, digest, id, &stream).in_session(session);
        select(&mut track);
        let stop = cancelled.clone();
        let active: Access = Arc::new(move || !stop.load(Ordering::Acquire) && allowed());
        let reader: Box<dyn io::Read + Send + Sync> = if stream.buffered {
            // Tag the response as it arrives. Export never seeks or needs
            // an in-memory copy of the complete recording.
            Box::new(super::stream::open_export(&stream.url, active.clone(), cancelled, &targets)?)
        } else {
            Box::new(StreamReader::open_granted(stream.url, active.clone(), cancelled, targets)?)
        };
        let cover = track.artwork.as_ref().and_then(|art| {
            let registry = Registry::open(&path).ok()?;
            let host = plugin_http::domain(art.as_str()).ok()?;
            if !active() || !registry.stream_allowed(&track.provider, digest, &host) {
                return None;
            }
            let cache = crate::media_cache::SourceCache::for_profile(&registry, &track.provider, digest)?;
            const MAX: usize = 8 * 1024 * 1024;
            cache.cover(art, MAX).or_else(|| plugin_http::fetch(art.as_str(), &host, MAX, || active()).ok())
        });
        Ok(Self { reader, active, cover, track })
    }

    /// The display metadata of this particular release.
    pub fn track(&self) -> &Remote {
        &self.track
    }

    /// Write only into a disposable file. A failed transfer must be discarded.
    pub fn write(&mut self, output: &mut impl io::Write) -> io::Result<()> {
        let fields = mp3_fields(&self.track);
        let mut input = io::BufReader::with_capacity(256 * 1024, &mut self.reader);
        if !honeyamp_library::export::write_mp3(&mut input, output, self.cover.as_deref(), &fields)? || !(self.active)()
        {
            return Err(io::Error::other("incomplete MP3 transfer"));
        }
        Ok(())
    }
}

fn mp3_fields(track: &Remote) -> Vec<(&'static [u8; 4], String)> {
    let mut fields = Vec::new();
    for (frame, value) in [
        (b"TIT2", Some(&track.title)),
        (b"TPE1", Some(&track.artist)),
        (b"TALB", Some(&track.album)),
        (b"TPE2", track.album_artist.as_ref()),
        (b"TCON", track.genre.as_ref()),
    ] {
        if let Some(text) = value.filter(|text| !text.is_empty()) {
            fields.push((frame, text.clone()));
        }
    }
    for (frame, value) in [(b"TRCK", track.number), (b"TPOS", track.disc), (b"TDRC", track.year)] {
        if let Some(n) = value {
            fields.push((frame, n.to_string()));
        }
    }
    fields
}

struct StreamRequest {
    provider: String,
    digest: [u8; 32],
    session: u64,
    revoked: Arc<AtomicBool>,
    id: String,
    artwork: Option<honeyamp_plugins::source::ArtworkUrl>,
    media_cache: Option<crate::media_cache::MediaCache>,
    server: Option<plugin_http::PrivateServer>,
}

impl StreamRequest {
    // A database error also denies access, but is a real playback failure.
    fn session_current(&self, db: &Registry) -> bool {
        match db.session_epoch(&self.provider, self.digest) {
            Ok(session) if session == self.session => true,
            Ok(_) | Err(honeyamp_plugins::registry::Error::Disabled) => {
                self.revoked.store(true, Ordering::Release);
                false
            }
            Err(_) => false,
        }
    }

    fn resolve(
        self,
        path: &std::path::Path,
        online: impl Fn() -> bool + Send + Sync + 'static,
        cancelled: &AtomicBool,
        end: Instant,
    ) -> io::Result<(Box<Stream>, Access, super::stream::Targets)> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let db = Registry::open(path).map_err(|_| denied())?;
        let mut item = self;
        let server = item.server.take();
        let media_cache = item.media_cache.take();
        let session = item.session;
        let denied_after_lookup = |_| {
            item.session_current(&db);
            denied()
        };
        let installed = db.get(&item.provider).map_err(denied_after_lookup)?;
        if installed.digest != item.digest || installed.session != Some(session) {
            item.revoked.store(true, Ordering::Release);
            return Err(denied());
        }
        let account = installed
            .manifest
            .has_account()
            .then(|| db.account_key(&item.provider, item.digest))
            .transpose()
            .map_err(denied_after_lookup)?;
        let mut host = Resolver {
            throttled: None,
            failure: None,
            server: server.as_ref(),
            allowed: &|| online() && !cancelled.load(Ordering::Acquire),
            end,
        };
        let result = db.resolve_queued_at(&item.provider, item.digest, session, &item.id, &mut host);
        if result.is_err() {
            item.session_current(&db);
        }
        let stream = match result {
            Ok(Playback::Remote { stream }) => stream,
            Ok(Playback::Local { .. }) => return Err(denied()),
            Ok(Playback::Unavailable { .. }) => {
                return Err(host.throttled.or(host.failure).unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, honeyamp_i18n::tr("playlist-unavailable").to_string())
                }));
            }
            Err(message) => return Err(host.throttled.or(host.failure).unwrap_or_else(|| lookup_error(&message))),
        };
        let domain = plugin_http::domain(&stream.url).map_err(|_| denied())?;
        // The live check below pins the entire manifest, including all redirect hosts.
        let mut targets = super::stream::Targets::from_manifest(&domain, &installed.manifest, server);
        // Likes, actions and refreshed URLs do not change the audio representation.
        if targets.cacheable()
            && let Some(cache) = &media_cache
            && let Ok(metadata) = serde_json::to_vec(&(&stream.extension, stream.bitrate_kbps, stream.duration_ms))
        {
            let scope = crate::media_cache::key(&[
                item.provider.as_bytes(),
                &item.digest,
                &session.to_le_bytes(),
                account.as_deref().unwrap_or_default().as_bytes(),
                item.id.as_bytes(),
                domain.as_bytes(),
                &metadata,
            ]);
            targets.cache = if installed.manifest.provides.contains_key(honeyamp_plugins::source::OFFLINE) {
                // Explicit denials or expired grants cannot fall back to the legacy cache.
                let track =
                    Remote::new(item.provider.clone(), item.digest, item.id.clone(), &stream).in_session(session);
                cache.resume_offline(&db, &item.provider, item.digest).ok().and_then(|grant| {
                    let scope = grant.cache_key(&scope);
                    let record = super::offline::CacheRecord::new(grant, &track, &cache.metadata).ok()?;
                    let cover = track.artwork.as_ref().or(item.artwork.as_ref()).and_then(|url| {
                        crate::media_cache::SourceCache::new(
                            &db,
                            &item.provider,
                            item.digest,
                            cache,
                            honeyamp_i18n::locale(),
                        )?
                        .cover_reference(url)
                    });
                    Some((cache.audio.for_offline(record.with_cover(cover)), scope))
                })
            } else {
                Some((cache.audio.clone(), scope))
            };
        }
        let access = std::sync::Mutex::new(db.into_stream_check(item.provider, item.digest, session, account, domain));
        let allowed = Arc::new(move || {
            online()
                && access.lock().is_ok_and(|mut check| match check() {
                    Ok(()) => true,
                    Err(honeyamp_plugins::registry::Error::Disabled) => {
                        item.revoked.store(true, Ordering::Release);
                        false
                    }
                    Err(_) => false,
                })
        });
        Ok((stream, allowed, targets))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::net::{NetworkSwitch, fixture::Fixtures};
    use honeyamp_plugins::{Manifest, Package};

    pub(in crate::net) const TONE: &str = "https://audio.example.org/new.wav";
    pub(super) const LONG_TONE: &str = "https://audio.example.org/long.wav";

    #[test]
    fn lookup_errors_keep_the_stage_but_never_plugin_text() {
        let account = http_error("plugins-stream-account", 403).to_string();
        let link = http_error("plugins-stream-link", 403).to_string();
        let audio = http_error("plugins-stream-audio", 403).to_string();
        assert!(account.contains("403") && audio.contains("403") && link.contains("403"));
        assert_ne!(account, link);
        assert_ne!(link, audio);
        let unknown = lookup_error("private provider details").to_string();
        assert!(!unknown.contains("private"));
        assert_ne!(unknown, lookup_error("Account request failed.").to_string());
    }

    #[test]
    fn stream_lookups_report_requested_status_without_error_bodies() {
        let response = |status| crate::net::HttpResponse { status, body: b"data".to_vec() };
        assert_eq!(lookup_reply(response(200), None, false).unwrap(), json!({"text":"data"}));
        assert_eq!(lookup_reply(response(200), None, true).unwrap(), json!({"status":200,"text":"data"}));
        for status in [403, 410] {
            assert_eq!(lookup_reply(response(status), None, true).unwrap(), json!({"status":status}));
            assert_eq!(lookup_reply(response(status), None, false).unwrap_err(), format!("HTTP status {status}"));
        }
        let delay = Some(Duration::from_secs(30));
        assert_eq!(lookup_reply(response(429), delay, true).unwrap(), json!({"status":429,"retry_after_seconds":30}));
    }

    fn install(path: &std::path::Path, with_account: bool) -> (Registry, [u8; 32]) {
        install_stream(path, with_account, false, TONE)
    }

    fn install_stream(path: &std::path::Path, with_account: bool, buffered: bool, url: &str) -> (Registry, [u8; 32]) {
        install_fixture(path, with_account, buffered, url, false)
    }

    pub(super) fn install_fixture(
        path: &std::path::Path,
        with_account: bool,
        buffered: bool,
        url: &str,
        offline: bool,
    ) -> (Registry, [u8; 32]) {
        let mut registry = Registry::open(path).unwrap();
        let duration_ms = if url == LONG_TONE { 700_000 } else { 10_000 };
        let reply = json!({"result":{"stream":{
            "url":url,"buffered":buffered,"bitrate_kbps":192,"artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":duration_ms
        }}})
        .to_string();
        let module = wat::parse_str(format!(
            r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) {reply:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "honeyamp_call") (param i32 i32) (result i64) i64.const {}))"#,
            reply.len()
        ))
        .unwrap();
        let mut description = json!({
            "api":1,"id":"music","name":"Music","version":"1.0.0","runtime":"wasm",
            "provides":{"honeyamp.music-source":"1.0.0","honeyamp.playback":if buffered {"1.2.0"} else {"1.0.0"}},
            "permissions":[{"network":"audio.example.org"}]
        });
        if offline {
            description["provides"]["honeyamp.music-source"] = json!("1.3.0");
            description["provides"]["honeyamp.offline"] = json!("1.0.0");
        }
        if with_account {
            description["account"] = json!({"client_id":"test","authorization":"https://audio.example.org/auth",
                "token_url":"https://audio.example.org/token","api_host":"audio.example.org","scope":"read"});
            description["actions"] = json!({
                "login":{"mode":"login","label":"Connect","description":"Sign in"},
                "logout":{"mode":"logout","label":"Disconnect","description":"Sign out"}
            });
        }
        let manifest = Manifest::parse(&serde_json::to_vec(&description).unwrap()).unwrap();
        let package = Package::build(&manifest, &module).unwrap();
        registry.install(&package, "local").unwrap();
        registry.approve("music", package.digest()).unwrap();
        (registry, package.digest())
    }

    #[test]
    fn page_and_cover_cache_follow_selection_account_and_locale() {
        use crate::media_cache::{MediaCache, SourceCache};
        use honeyamp_plugins::source::{Reply, Request, SOURCE};
        let root = tempfile::tempdir().unwrap();
        let (mut registry, digest) = install(&root.path().join("plugins.sqlite"), true);
        registry.select(SOURCE, Some("music")).unwrap();
        let media = MediaCache::new(root.path(), 5);
        let req = Request::Search { query: "private-search".into(), cursor: None };
        let Reply::Page(page) = req
            .reply(json!({"items":[{"kind":"album","title":"Result","id":"a",
            "artwork":"https://audio.example.org/a?signature=private-url"}]}))
            .unwrap()
        else {
            panic!()
        };
        let url = page.items[0].artwork.as_ref().unwrap();
        let cache = SourceCache::new(&registry, "music", digest, &media, "en").unwrap();
        let likes = Request::Browse { tab: "liked".into(), cursor: None };
        let Reply::Page(liked) = likes
            .reply(json!({
                "liked_collection":true, "queue_ids":["b"], "items":[
                    {"kind":"track","id":"b","title":"Rain","liked":true,"play":true,
                     "artwork":"https://audio.example.org/a?signature=private-url"}
                ]
            }))
            .unwrap()
        else {
            panic!()
        };
        cache.save_liked("liked", &liked);
        let reopened = MediaCache::new(root.path(), 5);
        let reopened = SourceCache::new(&registry, "music", digest, &reopened, "en").unwrap();
        let restored = reopened.liked_suffix("liked", &liked.queue_ids).unwrap();
        assert_eq!(restored.items[0].title, "Rain");
        assert!(restored.items[0].artwork.is_none());
        assert!(reopened.liked_suffix("other", &liked.queue_ids).is_none());
        let other_locale = SourceCache::new(&registry, "music", digest, &media, "ru").unwrap();
        assert!(other_locale.liked_suffix("liked", &liked.queue_ids).is_none());
        media.clear(crate::media_cache::CacheKind::Metadata).unwrap();
        assert!(reopened.liked_suffix("liked", &liked.queue_ids).is_none());
        cache.save_liked("liked", &liked);
        cache.save_preview(&req, &page);
        cache.save_cover(url, b"art", Duration::from_secs(60));
        assert_eq!(cache.preview(&req).unwrap().items[0].title, "Result");
        assert_eq!(cache.cover(url, 3).unwrap(), b"art");
        assert!(cache.cover(url, 2).is_none());
        assert!(SourceCache::new(&registry, "music", digest, &media, "ru").unwrap().preview(&req).is_none());
        let account = registry.account_key("music", digest).unwrap();
        registry
            .replace_session("music", digest, &account, || {
                assert!(cache.preview(&req).is_none());
                assert!(cache.cover(url, 3).is_none());
            })
            .unwrap();
        let new = SourceCache::new(&registry, "music", digest, &media, "en").unwrap();
        assert!(new.preview(&req).is_none());
        assert!(new.liked_suffix("liked", &liked.queue_ids).is_none());
        new.save_liked("liked", &liked);
        assert!(new.cover(url, 3).is_none());
        new.save_preview(&req, &page);
        let mut other = Registry::open(&root.path().join("plugins.sqlite")).unwrap();
        other.revoke("music").unwrap();
        assert!(new.liked_suffix("liked", &liked.queue_ids).is_none());
        assert!(new.preview(&req).is_none());
        let file = std::fs::read(root.path().join("media/metadata-v1.sqlite")).unwrap();
        assert!(!file.windows(8).any(|s| s == b"private-"));
    }

    #[test]
    fn clearing_audio_retires_the_preload_batch_including_unopened_tracks() {
        use crate::media_cache::{CacheKind, MediaCache};
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("plugins.sqlite");
        let (registry, digest) = install(&db, false);
        let cache = MediaCache::new(root.path(), 1);
        let mut gate = Gate::unspaced(Arc::new(Fixtures::default()), NetworkSwitch::new(true)).with_registry(Some(db));
        gate.media_cache = Some(cache.clone());
        let meta = serde_json::from_value(json!({
            "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000
        }))
        .unwrap();
        let item = Arc::new(
            Remote::from_metadata("music".into(), digest, "a".into(), meta)
                .in_session(registry.session_epoch("music", digest).unwrap()),
        );
        let stopped = AtomicBool::new(false);
        let active = item.source(Some(gate.clone()));
        let (_, playing, _) = active.resolve(&stopped).unwrap();
        for kind in [CacheKind::Audio, CacheKind::All] {
            let batch = gate.clone().for_preload().unwrap();
            let started = item.source(Some(batch.clone()));
            let (_, downloading, _) = started.resolve(&stopped).unwrap();
            assert!(downloading());
            cache.clear(kind).unwrap();
            assert!(!downloading());
            let next = item.source(Some(batch));
            assert!(next.resolve(&stopped).is_err());
            assert!(playing());
        }
        let batch = gate.clone().for_preload().unwrap();
        cache.set_limit(0);
        assert!(gate.clone().for_preload().is_none());
        cache.set_limit(1);
        assert!(!batch.is_on());
        assert!(playing());
        assert!(gate.for_preload().is_some());
    }

    #[test]
    fn restored_streams_wait_for_intent_and_next_preloads_silently() {
        use crate::command::Command;
        use crate::player::{OutputChoice, Playback as State, Player, PlayerOptions, Request, Update};
        use crate::queue::Queue;
        use crate::store::{Session, UserStore};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plugins.sqlite");
        let (mut registry, digest) = install(&path, false);
        registry.select(honeyamp_plugins::source::SOURCE, Some("music")).unwrap();
        let tracks = (0..6)
            .map(|id| {
                let metadata = serde_json::from_value(json!({
                    "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000
                }))
                .unwrap();
                Arc::new(Remote::from_metadata("music".into(), [42; 32], id.to_string(), metadata)).queued()
            })
            .collect();
        let mut queue = Queue::new();
        queue.play_album(tracks, Some(0)).unwrap();
        for (data_saver, analysis) in [(true, false), (true, true), (false, false), (false, true)] {
            // Start cold for each policy. Clearing a shared cache after startup
            // races trimming and can hide a premature download.
            let profile = tmp.path().join(format!("saver-{data_saver}-analysis-{analysis}"));
            std::fs::create_dir(&profile).unwrap();
            let store = profile.join("user.sqlite");
            UserStore::open(&store)
                .unwrap()
                .save_session(&Session { queue: queue.snapshot(), position: Duration::ZERO })
                .unwrap();
            let mut config = crate::config::Config::default();
            config.library.roots.clear();
            config.network.data_saver = data_saver;
            config.network.stream_analysis = analysis;
            let mut options = PlayerOptions::with_paths(config, profile.join("cache"), store);
            options.http = Some(Arc::new(Fixtures::default()));
            options.test_registry = Some(path.clone());
            options.output = OutputChoice::Null;
            options.watch = false;
            options.search_threads = Some(1);
            let (player, updates) = Player::with_channel(options).unwrap();
            let session = registry.session_epoch("music", digest).unwrap();
            let grant = crate::player::StreamGrant { digest, session, queue_predecessors: vec![[42; 32]] };
            player.send(Request::StreamGrants(vec![("music".into(), grant)]));
            let cache = player.media_cache();
            let until = Instant::now() + Duration::from_secs(10);
            let next = loop {
                if let Update::State(state) = updates
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                    .unwrap_or_else(|e| panic!("restore: {e}, data_saver={data_saver}, analysis={analysis}"))
                    && state.playback == State::Paused
                    && state.queue.albums[0].tracks[1].remote.as_ref().unwrap().digest == digest
                {
                    break state.queue.albums[0].tracks[1].entry;
                }
            };
            std::thread::sleep(Duration::from_millis(750));
            assert_eq!(cache.usage().unwrap().audio_bytes, 0);
            player.command(Command::Next).unwrap();
            if analysis {
                // Measure the command separately from restoring the session.
                let until = Instant::now() + Duration::from_secs(10);
                let mut last_wave = None;
                loop {
                    match updates.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap_or_else(|e| {
                        let bytes = cache.usage().map(|usage| usage.audio_bytes);
                        panic!("waveform: {e}, data_saver={data_saver}, expected={next:?}, last={last_wave:?}, audio_bytes={bytes:?}")
                    }) {
                        Update::State(state) => assert_eq!(state.playback, State::Paused),
                        Update::Waveform(wave) if wave.entry == next => {
                            assert_eq!(wave.rms.len(), 1024);
                            assert!(wave.rms.iter().all(|v| *v > 0.01));
                            break;
                        }
                        Update::Waveform(wave) => last_wave = Some(wave.entry),
                        _ => (),
                    }
                }
            }
            // Preloading paused audio is independent of analysis. Data Saver
            // suppresses preloads, but still allows an explicit waveform request.
            let tracks = if data_saver { u64::from(analysis) } else { 4 };
            let expected = tracks * 960_044 + if analysis { 1024 * 12 } else { 0 };
            if data_saver {
                std::thread::sleep(Duration::from_millis(750));
            } else {
                // Each successor has a debounce and several durable commits.
                let deadline = Instant::now() + Duration::from_secs(30);
                loop {
                    std::thread::sleep(Duration::from_millis(250));
                    let bytes = cache.usage().unwrap().audio_bytes;
                    if bytes >= expected {
                        break;
                    }
                    assert!(Instant::now() < deadline, "preloaded {bytes} of {expected} bytes");
                }
            }
            assert_eq!(cache.usage().unwrap().audio_bytes, expected);
            player.shutdown();
        }
    }

    #[test]
    fn installed_source_plays_seeks_and_restores_without_music_folders() {
        exercise_stream(false, TONE);
    }

    #[test]
    fn buffered_source_plays_analyses_seeks_and_restores_from_cache() {
        exercise_stream(true, TONE);
    }

    #[test]
    fn previous_restarts_a_buffered_stream_over_the_limit() {
        exercise_stream(true, LONG_TONE);
    }

    fn exercise_stream(buffered: bool, url: &str) {
        use crate::command::{Change, Command};
        use crate::config::Config;
        use crate::net::{Http, HttpError, HttpResponse};
        use crate::player::{OutputChoice, Playback as State, Player, PlayerEvent, PlayerOptions, Request, Update};
        use crate::queue::{Cursor, Placement};
        use crate::store::UserStore;
        use honeyamp_audio::OutputError;
        use honeyamp_audio::output::{Output, OutputEvents, OutputInfo, Renderer};
        use honeyamp_plugins::source::{self, Reply};
        use std::sync::{Mutex, mpsc};

        const TIMEOUT: Duration = Duration::from_secs(8);
        const STEP: Duration = Duration::from_millis(100);
        const SEEK: u32 = 3800;

        // The picture and lyrics workers can outlive player.shutdown(). Each Gate
        // drops its cache before the shared HTTP client, so the channel closes
        // only after both workers release their copies of the cache.
        struct FixtureClient {
            http: Fixtures,
            _alive: mpsc::Sender<()>,
        }

        impl Http for FixtureClient {
            fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
                self.http.get(url)
            }
        }

        // Keep playback in the first range. Only the analysis worker should
        // read ahead far enough to measure the whole track before the seek.
        #[derive(Clone, Default)]
        struct ManualOutput(Arc<Mutex<Option<Renderer>>>);

        impl Output for ManualOutput {
            fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
                Ok(OutputInfo { name: "manual".into(), device_id: None, sample_rate: 48_000, channels: 2 })
            }

            fn start(&mut self, renderer: Renderer, _: OutputEvents) -> Result<(), OutputError> {
                *self.0.lock().unwrap() = Some(renderer);
                Ok(())
            }

            fn close(&mut self) {
                *self.0.lock().unwrap() = None;
            }
        }

        impl ManualOutput {
            #[track_caller]
            fn advance(&self, player: &Player) {
                assert!(player.sync_playback(TIMEOUT), "the player did not process the playback command");
                let tap = player.spectrum_tap();
                let mut samples = vec![0.0; STEP.as_millis() as usize * 48 * 2];
                let mut remaining = samples.as_mut_slice();
                let until = Instant::now() + TIMEOUT;
                let mut last = None;
                loop {
                    if let Some(renderer) = self.0.lock().unwrap().as_mut() {
                        // The tap records only after a read requests samples.
                        tap.read(&mut []);
                        let pulled = renderer.pull(remaining);
                        remaining = &mut remaining[pulled.frames * 2..];
                        if remaining.is_empty() {
                            assert!(samples.iter().any(|s| s.abs() > 0.01), "the stream produced only silence");
                            return;
                        }
                        last = Some(pulled.state);
                    }
                    assert!(
                        Instant::now() < until,
                        "output {last:?}, {} frames missing, position {:?}",
                        remaining.len() / 2,
                        player.position()
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }

        #[track_caller]
        fn wait(updates: &mpsc::Receiver<Update>, mut ready: impl FnMut(&Update) -> bool) {
            let until = Instant::now() + TIMEOUT;
            let mut last_state = None;
            let mut last_position = None;
            let mut waveform = None;
            loop {
                let update = match updates.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(update) => update,
                    Err(error) => panic!(
                        "{error}: last state (playback, position, tracks, format) {last_state:?}, \
                         last position {last_position:?}, waveform (peak, finite RMS, total) {waveform:?}"
                    ),
                };
                match &update {
                    Update::State(state) => {
                        let format = state.now_playing.as_ref().map(|now| now.format.clone());
                        last_state = Some((state.playback, state.position, state.queue.track_count, format))
                    }
                    Update::Position { position, .. } => last_position = Some(*position),
                    Update::Waveform(wave) => {
                        let finite = wave.rms.iter().filter(|v| v.is_finite()).count();
                        waveform = Some((wave.peak(), finite, wave.rms.len()));
                    }
                    _ => {}
                }
                if ready(&update) {
                    return;
                }
                if matches!(&update, Update::Event(PlayerEvent::Stream(event)) if event.kind == crate::player::StreamPhase::Failed)
                    || matches!(update, Update::Event(PlayerEvent::Error(_) | PlayerEvent::TrackFailed { .. }))
                {
                    panic!("{update:?}");
                }
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plugins.sqlite");
        let store = tmp.path().join("user.sqlite");
        let (mut registry, digest) = install_stream(&path, true, buffered, url);
        registry.select(source::SOURCE, Some("music")).unwrap();
        let request = source::Request::Resolve { id: "track".into() };
        let mut host = Resolver {
            throttled: None,
            failure: None,
            allowed: &|| false,
            end: Instant::now() + Duration::from_secs(5),
            server: None,
        };
        let reply = registry.invoke_source("music", digest, &request, &mut host).unwrap();
        let Reply::Playback(Playback::Remote { stream }) = reply else { panic!("expected a stream") };
        let session = registry.session_epoch("music", digest).unwrap();
        let item = Arc::new(Remote::new("music".into(), digest, "track".into(), &stream).in_session(session));
        // Keep first-run database migrations outside the playback deadline.
        // The stream's audio cache still starts empty.
        UserStore::open(&store).unwrap();
        honeyamp_library::LibraryStore::open(tmp.path().join("cache").join("library")).unwrap();
        let start = || {
            let mut config = Config::default();
            config.library.roots.clear();
            config.network.enabled = true;
            let mut options = PlayerOptions::with_paths(config, tmp.path().join("cache"), store.clone());
            let (alive, stopped) = mpsc::channel();
            options.http = Some(Arc::new(FixtureClient { http: Fixtures::default(), _alive: alive }));
            options.test_registry = Some(path.clone());
            let output = ManualOutput::default();
            options.output = OutputChoice::Custom(Box::new(output.clone()));
            options.engine.buffer = Duration::from_secs(1);
            options.engine.ramp = Duration::ZERO;
            options.watch = false;
            options.search_threads = Some(1);
            let (player, updates) = Player::with_channel(options).unwrap();
            player
                .send(Request::StreamGrants(vec![("music".into(), crate::player::StreamGrant::new(digest, session))]));
            (player, updates, output, stopped)
        };
        let (player, updates, output, stopped) = start();
        wait(&updates, |u| matches!(u, Update::View(view) if view.catalog.albums().is_empty()));
        player.send(Request::Stream(item.clone(), None));
        player.send(Request::Stream(item.clone(), Some(Placement::End)));
        output.advance(&player);
        if url == LONG_TONE {
            // Previous must restart this response even though ordinary seeks are disabled.
            for _ in 1..32 {
                output.advance(&player);
            }
            wait(&updates, |u| matches!(u, Update::Position { position, .. } if *position == STEP * 32));
            let first_listen = player.progress().unwrap().listen.unwrap().0;
            player.command(Command::Previous).unwrap();
            output.advance(&player);
            wait(&updates, |u| {
                assert!(!matches!(u, Update::Event(PlayerEvent::SeekLimited(_))), "{u:?}");
                matches!(u, Update::Position { position, .. } if *position == STEP)
            });
            let (new_listen, heard) = player.progress().unwrap().listen.expect("the first position needs a listen");
            assert_ne!(new_listen, first_listen);
            assert_eq!(heard, STEP);
            player.shutdown();
            return;
        }
        let mut samples = [0.0; 512];
        player.spectrum_tap().read(&mut samples);
        assert!(samples.iter().any(|s| s.abs() > 0.01), "the spectrum tap received no tone");
        let mut heard = false;
        let mut started = false;
        let mut measured = false;
        let mut bitrate = false;
        wait(&updates, |update| {
            heard |= matches!(update, Update::Position { position, .. } if *position == STEP);
            measured |= matches!(update, Update::Waveform(wave)
                if wave.peak() > 0.01 && wave.path.as_os_str().is_empty()
                    && wave.rms.len() == 1024 && wave.rms.iter().all(|v| v.is_finite()));
            bitrate |= matches!(update, Update::State(state) if state.now_playing.as_ref().is_some_and(|now| now.format.ends_with("192 kbps")));
            if let Update::Event(PlayerEvent::Stream(event)) = update
                && event.kind == crate::player::StreamPhase::Started
            {
                assert!(!started);
                assert_eq!(event.item.id, item.id);
                assert_eq!(event.item.session, Some(session));
                assert_eq!(event.item.digest, digest);
                assert!(event.played_ms > 0);
                started = true;
            }
            heard && measured && bitrate && started
        });
        if buffered {
            // The waveform only proves the body reached memory. Shutting down
            // before the cache writer commits can cancel the optional write.
            let cache = player.media_cache();
            let until = Instant::now() + TIMEOUT;
            while cache.usage().unwrap().audio_bytes == 0 {
                assert!(Instant::now() < until, "buffered track never reached the disk cache");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        player.command(Command::Pause).unwrap();
        wait(&updates, |u| matches!(u, Update::State(state) if state.playback == State::Paused));
        player.command(Command::Seek(Change::To(SEEK.into()))).unwrap();
        wait(&updates, |u| {
            let Update::State(state) = u else { return false };
            state.playback == State::Paused && state.position == Duration::from_millis(SEEK.into())
        });
        player.command(Command::Play).unwrap();
        output.advance(&player);
        let expected = Duration::from_millis(SEEK.into()) + STEP;
        wait(&updates, |u| matches!(u, Update::Position { position, .. } if *position == expected));
        player.shutdown();
        if buffered {
            // The last SQLite connection checkpoints the WAL under an exclusive lock.
            // A new decoder can otherwise time out and treat the saved response as missing.
            assert_eq!(
                stopped.recv_timeout(TIMEOUT),
                Err(mpsc::RecvTimeoutError::Disconnected),
                "the first player's network workers did not release the cache"
            );
        }
        let saved = UserStore::open(&store).unwrap().load_session().unwrap().unwrap();
        assert_eq!(saved.queue.entries.len(), 2);
        assert_eq!(saved.queue.cursor, Cursor::At(0));
        assert_eq!(saved.queue.order, [0, 1]);
        for entry in &saved.queue.entries {
            assert_eq!(entry.track.remote.as_ref(), Some(&item));
        }
        assert_eq!(saved.position, expected);

        let (player, updates, output, _) = start();
        wait(&updates, |u| {
            let Update::State(state) = u else { return false };
            if state.playback != State::Paused || state.playing_library.as_deref() != Some("music") {
                return false;
            }
            assert_eq!(state.position, saved.position);
            assert_eq!(state.queue.track_count, 2);
            let tracks: Vec<_> = state.queue.albums.iter().flat_map(|a| &a.tracks).collect();
            assert_eq!(tracks.len(), 2);
            assert_eq!(state.queue.current, Some(tracks[0].entry));
            assert_eq!(*state.up_next, [tracks[1].entry]);
            for track in tracks {
                assert_eq!(track.remote.as_ref(), Some(&item));
            }
            true
        });
        player.send(Request::ResumeLibrary(Some("music".into())));
        output.advance(&player);
        let resumed = saved.position + STEP;
        let resume_unavailable = |u: &Update| {
            matches!(u, Update::Event(PlayerEvent::Notice(message))
                if message == honeyamp_i18n::tr("plugins-stream-resume-unavailable"))
        };
        wait(&updates, |u| {
            assert!(!resume_unavailable(u), "the saved position {:?} was not buffered after restart", saved.position);
            matches!(u, Update::Position { position, .. } if *position == resumed)
        });

        // A second sign-in can keep the same keychain address. Do not start
        // another decoder until the listener explicitly resumes this queue.
        let key = registry.account_key("music", digest).unwrap();
        // At 4 s the one-second output buffer stops short of the next range.
        // Consume 800 ms while the keychain write is in progress. The decoder
        // must read past 5.46 s before the new grant reaches the player.
        assert!(player.sync_playback(TIMEOUT));
        let resumed = resumed + Duration::from_millis(800);
        let mut barrier = rusqlite::Connection::open(&path).unwrap();
        registry
            .replace_session("music", digest, &key, || {
                // A pull frees ring slots before it publishes the new cursor.
                // Let the reader see the revoked session only after both steps.
                let hold = barrier.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive).unwrap();
                let mut samples = vec![0.; 38_400 * 2];
                let pulled = output.0.lock().unwrap().as_mut().unwrap().pull(&mut samples);
                assert_eq!(pulled.frames, 38_400);
                hold.commit().unwrap();
                wait(&updates, |u| {
                    matches!(u, Update::State(state) if state.playback == State::Paused && state.position == resumed)
                });
            })
            .unwrap();
        let next = registry.session_epoch("music", digest).unwrap();
        assert_ne!(session, next);
        player.send(Request::StreamGrants(vec![("music".into(), crate::player::StreamGrant::new(digest, next))]));
        wait(&updates, |u| {
            let Update::State(state) = u else { return false };
            state.playback == State::Paused
                && state.position == resumed
                && state.queue.track_count == 2
                && state
                    .queue
                    .albums
                    .iter()
                    .flat_map(|b| &b.tracks)
                    .all(|t| t.remote.as_ref().is_some_and(|r| r.session == Some(next)))
        });
        player.send(Request::ResumeLibrary(Some("music".into())));
        output.advance(&player);
        // The new session cannot read the previous session's complete GET.
        // Its first play starts at zero while that position is still loading.
        let after_login = |time| if buffered { STEP } else { time + STEP };
        let resumed = after_login(resumed);
        let mut explained = false;
        wait(&updates, |u| {
            explained |= resume_unavailable(u);
            matches!(u, Update::Position { position, .. } if *position == resumed)
        });
        assert_eq!(explained, buffered);
        // A failed initial seek starts the listen at zero too.
        assert_eq!(player.progress().unwrap().listen.unwrap().1, STEP);
        // This time publish the changed grants without consuming another
        // buffer. Both orders must leave the same queue paused.
        registry.replace_session("music", digest, &key, || ()).unwrap();
        let latest = registry.session_epoch("music", digest).unwrap();
        player.send(Request::StreamGrants(vec![("music".into(), crate::player::StreamGrant::new(digest, latest))]));
        wait(&updates, |u| {
            matches!(u, Update::State(state)
            if state.playback == State::Paused && state.position == resumed && state.queue.track_count == 2)
        });
        player.send(Request::ResumeLibrary(Some("music".into())));
        output.advance(&player);
        let resumed = after_login(resumed);
        wait(&updates, |u| matches!(u, Update::Position { position, .. } if *position == resumed));
        registry.revoke("music").unwrap();
        player.send(Request::StreamGrants(Vec::new()));
        wait(&updates, |u| {
            let Update::State(state) = u else { return false };
            state.playback == State::Paused && state.queue.track_count == 2 && state.position == resumed
        });
        player.send(Request::ResumeLibrary(Some("music".into())));
        wait(&updates, |update| {
            if let Update::State(state) = update {
                assert_eq!(state.playback, State::Paused);
                assert_eq!(state.queue.track_count, 2);
            }
            matches!(update, Update::Event(PlayerEvent::Error(message))
                if message == honeyamp_i18n::tr("plugins-stream-unavailable"))
        });
        // Restoring access leaves the queue paused until the user presses Play.
        registry.approve("music", digest).unwrap();
        let restored = registry.session_epoch("music", digest).unwrap();
        player.send(Request::StreamGrants(vec![("music".into(), crate::player::StreamGrant::new(digest, restored))]));
        assert!(player.sync_playback(TIMEOUT));
        assert_eq!(player.position().map(|(_, time)| time), Some(resumed));
        for update in updates.try_iter() {
            if let Update::State(state) = update {
                assert_eq!(state.playback, State::Paused);
                assert_eq!(state.queue.track_count, 2);
                assert_eq!(state.position, resumed);
            }
        }
        player.command(Command::Play).unwrap();
        output.advance(&player);
        wait(&updates, |u| matches!(u, Update::Position { position, .. } if *position == after_login(resumed)));

        // Starting the same track from its service page plays it from the beginning.
        player.send(Request::Stream(Arc::new((*item).clone().in_session(restored)), None));
        output.advance(&player);
        wait(&updates, |u| matches!(u, Update::Position { position, .. } if *position == STEP));
        player.shutdown();
    }

    #[test]
    fn export_accepts_ranges_and_buffered_mp3s_but_not_sequential_playback() {
        let mut stream: Stream = serde_json::from_value(json!({
            "url":"https://audio.example.org/song.mp3", "duration_ms":1000, "extension":"mp3",
            "artist":"Cloud", "title":"Rain", "album":"Sky"
        }))
        .unwrap();
        assert!(Mp3Transfer::accepts(&stream));
        stream.buffered = true;
        assert!(Mp3Transfer::accepts(&stream));
        stream.extension = "flac".into();
        assert!(!Mp3Transfer::accepts(&stream));
        stream.extension = "mp3".into();
        stream.buffered = false;
        stream.sequential = true;
        assert!(!Mp3Transfer::accepts(&stream));
    }

    #[test]
    fn mp3_fields_keep_the_track_artist_and_optional_release_credits_separate() {
        let stream: Stream = serde_json::from_value(serde_json::json!({
            "url":"https://audio.example.org/song.mp3", "duration_ms":1000, "extension":"mp3",
            "artist":"Cloud", "title":"Rain", "album":"Sky", "album_artist":"Cloud & Friends", "genre":"Ambient"
        }))
        .unwrap();
        let mut track = Remote::new("music".into(), [0; 32], "song".into(), &stream);
        let fields = mp3_fields(&track);
        assert!(fields.contains(&(b"TPE1", "Cloud".into())));
        assert!(fields.contains(&(b"TPE2", "Cloud & Friends".into())));
        assert!(fields.contains(&(b"TCON", "Ambient".into())));

        track.album_artist = None;
        track.genre = None;
        assert!(mp3_fields(&track).iter().all(|(id, _)| *id != b"TPE2" && *id != b"TCON"));
    }

    #[test]
    fn upgrading_the_player_keeps_sequential_queues_playable_without_enabling_read_ahead() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plugins.sqlite");
        let (registry, digest) = install_stream(&path, true, true, TONE);
        let gate = Gate::unspaced(Arc::new(Fixtures::default()), NetworkSwitch::new(true)).with_registry(Some(path));
        let metadata = serde_json::from_value(json!({
            "artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":10000,"sequential":true
        }))
        .unwrap();
        let session = registry.session_epoch("music", digest).unwrap();
        let mut item = Remote::from_metadata("music".into(), digest, "track".into(), metadata).in_session(session);
        let source = Arc::new(item.clone()).source(Some(gate.clone()));
        assert!(source.open_buffer(Arc::default()).unwrap().is_none());
        source.resolve(&AtomicBool::new(false)).unwrap();
        let mode = source.metadata().unwrap();
        assert!(mode.sequential && !mode.buffered);
        // A previous range entry may not silently opt into a single GET.
        item.sequential = false;
        assert!(Arc::new(item).source(Some(gate)).resolve(&AtomicBool::new(false)).is_err());
    }

    #[test]
    fn live_streams_pin_the_account_and_stop_before_replacing_the_session() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plugins.sqlite");
        let (registry, digest) = install(&path, true);
        let key = registry.account_key("music", digest).unwrap();
        let session = registry.session_epoch("music", digest).unwrap();
        let check = |account| {
            Registry::open(&path).unwrap().into_stream_check(
                "music".into(),
                digest,
                session,
                account,
                "audio.example.org".into(),
            )
        };
        assert!(check(None)().is_err());
        assert!(check(Some("different".into()))().is_err());
        let mut read = check(Some(key.clone()));
        read().unwrap();
        registry.replace_session("music", digest, &key, || assert!(read().is_err())).unwrap();
        assert!(read().is_err());
    }

    #[test]
    fn queued_item_resolves_a_new_url_and_loses_access_on_revocation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plugins.sqlite");
        let (mut registry, digest) = install(&path, true);
        let switch = NetworkSwitch::new(true);
        let gate = Gate::unspaced(Arc::new(Fixtures::default()), switch.clone()).with_registry(Some(path));
        let item = Remote::new(
            "music".into(),
            digest,
            "track".into(),
            &Stream {
                sequential: false,
                buffered: false,
                url: "https://audio.example.org/old.wav".into(),
                artist: "Sky".into(),
                title: "Day".into(),
                album: "Blue".into(),
                duration_ms: 1000,
                liked: None,
                actions: None,
                artwork: None,
                artist_id: None,
                album_id: None,
                album_artist: None,
                genre: None,
                year: None,
                disc: None,
                number: None,
                bitrate_kbps: None,
                extension: "wav".into(),
            },
        );
        let mut source =
            Source { item: Arc::new(item), gate: Some(gate), live: Arc::default(), revoked: Arc::default() };
        assert!(source.resolve(&AtomicBool::new(false)).is_err());
        Arc::make_mut(&mut source.item).session = Some(registry.session_epoch("music", digest).unwrap());
        let (url, allowed, hosts) = source.resolve(&AtomicBool::new(false)).unwrap();
        assert_eq!(url, "https://audio.example.org/new.wav");
        assert!(hosts.redirects.iter().any(|h| h == "audio.example.org"));
        assert!(allowed());
        switch.set(false);
        switch.set(true);
        assert!(!allowed());
        let pin = |plugin: &str| {
            serde_json::from_value(json!({
                "plugin": plugin, "host": "audio.example.org", "address": "192.168.10.2"
            }))
            .unwrap()
        };
        source.gate.as_mut().unwrap().set_server(Some(pin("other")));
        let (_, _, other) = source.resolve(&AtomicBool::new(false)).unwrap();
        assert_eq!(other.redirects, hosts.redirects);
        source.gate.as_mut().unwrap().set_server(Some(pin("music")));
        let previous = source.clone();
        let (_, private, targets) = source.resolve(&AtomicBool::new(false)).unwrap();
        assert!(targets.redirects.is_empty());
        assert!(private());
        source.gate.as_mut().unwrap().set_server(None);
        assert!(!private());
        assert!(previous.check_access().is_err());
        assert!(!source.session_revoked());
        let (_, allowed, _) = source.resolve(&AtomicBool::new(false)).unwrap();
        assert!(allowed());
        registry.sign_out("music", digest).unwrap();
        assert!(!allowed());
        assert!(source.session_revoked());
        assert!(source.resolve(&AtomicBool::new(false)).is_err());
        Arc::make_mut(&mut source.item).session = Some(registry.session_epoch("music", digest).unwrap());
        let (_, allowed, _) = source.resolve(&AtomicBool::new(false)).unwrap();
        assert!(allowed());
        registry.revoke("music").unwrap();
        assert!(!allowed());
        assert!(source.session_revoked());
        assert!(source.resolve(&AtomicBool::new(false)).is_err());
    }
}
