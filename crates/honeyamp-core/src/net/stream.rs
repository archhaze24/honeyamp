//! HTTPS audio. Use stable ranges unless the provider explicitly selects a single response.

pub(super) mod buffered;
mod framing;
mod offline;
mod probe;
pub(super) mod sequential;

pub(super) use framing::Framing;
use framing::{range_size, strong_etag};
pub(super) use offline::{download, open_export};
pub(super) use probe::probe_seekable;

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ureq::Body;
use ureq::http::{HeaderMap, Response, Uri};

use super::{offline::Part, plugin_http};
use crate::media_cache::{Store, key};
use crate::player::Waveform;
use crate::queue::EntryId;

type RangeCache = (Store, [u8; 32]);

const CHUNK: u64 = 256 * 1024;
// Cancellation is observed between blocking reads on the decoder thread.
const RANGE_TIMEOUT: Duration = Duration::from_secs(5);

// Separate sources have separate range locks. Let speculative readers yield
// across tracks too, without making playback acquire a worker lock.
static FOREGROUND: AtomicUsize = AtomicUsize::new(0);

pub(super) struct Foreground;

impl Foreground {
    pub(super) fn enter() -> Self {
        FOREGROUND.fetch_add(1, Ordering::Relaxed);
        Self
    }

    pub(super) fn busy() -> bool {
        FOREGROUND.load(Ordering::Relaxed) != 0
    }
}

impl Drop for Foreground {
    fn drop(&mut self) {
        FOREGROUND.fetch_sub(1, Ordering::Relaxed);
    }
}

type Allowed = Arc<dyn Fn() -> bool + Send + Sync>;
type Fetch = Arc<dyn Fn(u64, u64, Option<&str>) -> io::Result<Response<Body>> + Send + Sync>;
type Renew = Box<dyn Fn(Instant) -> io::Result<String> + Send + Sync>;

#[derive(Default)]
pub(super) struct Targets {
    pub(super) cache: Option<RangeCache>,
    pub(super) renew: Option<Renew>,
    pub(super) redirects: Vec<String>,
    redirect_parents: Vec<String>,
    excluded: Option<plugin_http::PrivateServer>,
    server: Option<plugin_http::PrivateServer>,
}

impl Targets {
    pub(super) fn cacheable(&self) -> bool {
        self.server.is_none()
    }

    fn allows_redirect(&self, host: &str) -> bool {
        if self.excluded.as_ref().is_some_and(|pin| pin.matches(host)) {
            return false;
        }
        self.redirects.iter().any(|exact| exact == host)
            || host.split_once('.').is_some_and(|(_, parent)| self.redirect_parents.iter().any(|p| p == parent))
    }

    pub(super) fn from_manifest(
        origin: &str,
        manifest: &honeyamp_plugins::Manifest,
        server: Option<plugin_http::PrivateServer>,
    ) -> Self {
        use honeyamp_plugins::Permission;
        let mut hosts = Vec::new();
        let mut parents = Vec::new();
        for permission in &manifest.permissions {
            match permission {
                Permission::Network(name) => hosts.push(name.clone()),
                Permission::AudioRedirect(name) => parents.push(name.clone()),
                _ => {}
            }
        }
        Self::new(origin, hosts, parents, server)
    }

    pub(super) fn new(
        origin: &str,
        mut redirects: Vec<String>,
        redirect_parents: Vec<String>,
        server: Option<plugin_http::PrivateServer>,
    ) -> Self {
        // A private pin applies only to a direct request. Neither side can redirect to the other.
        if let Some(pin) = &server {
            if pin.matches(origin) {
                return Self { redirects: Vec::new(), server, ..Self::default() };
            }
            redirects.retain(|host| !pin.matches(host));
        }
        Self { redirects, redirect_parents, excluded: server, ..Self::default() }
    }
}

/// One immutable audio resource, scoped to a single playback grant.
pub struct StreamReader {
    cache: Option<CachedRanges>,
    access: Access,
    fetch: Fetch,
    traffic: Arc<(Mutex<Traffic>, Condvar)>,
    background: bool,
    position: u64,
    chunk: Chunk,
}

#[derive(Clone)]
struct CachedRanges {
    store: Store,
    generation: u64,
    version: [u8; 32],
}

impl CachedRanges {
    fn current(&self) -> bool {
        self.store.generation() == self.generation
    }

    fn put_chunk(&self, id: &[u8; 32], chunk: &Chunk, access: &Access) -> bool {
        let Some(expires) = chunk.expires else { return false };
        let part = Part { version: self.version, size: chunk.total, block: CHUNK, expires };
        self.store.put_audio(id, &chunk.data, part, || self.current() && access.check().is_ok())
    }
}

pub(super) struct WaveformCache {
    store: Store,
    generation: u64,
    id: [u8; 32],
}

impl WaveformCache {
    pub(super) const N: usize = 1024;

    pub(super) fn new(store: &Store, generation: u64, version: &[u8; 32], extension: &str) -> Self {
        let id = key(&[version, b"stream-waveform-v1", extension.as_bytes()]);
        Self { store: store.clone(), generation, id }
    }

    pub(super) fn read(&self, entry: EntryId) -> Option<Waveform> {
        let size = Self::N * 12;
        let bytes = self.store.get(&self.id, size)?;
        if bytes.len() != size || self.generation != self.store.generation() {
            return None;
        }
        let mut values = bytes.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes);
        Some(Waveform {
            entry,
            path: Default::default(),
            min: values.by_ref().take(Self::N).collect(),
            max: values.by_ref().take(Self::N).collect(),
            rms: values.collect(),
        })
    }

    pub(super) fn save(&self, wave: &honeyamp_audio::Peaks, active: impl Fn() -> bool) {
        let bytes: Vec<_> = wave.min.iter().chain(&wave.max).chain(&wave.rms).flat_map(|v| v.to_le_bytes()).collect();
        self.store.put_if(&self.id, &bytes, || self.store.generation() == self.generation && active());
    }
}

#[derive(Default)]
struct Traffic {
    playing: bool,
    analysing: Option<u64>,
}

#[derive(Clone)]
struct Chunk {
    expires: Option<u64>,
    start: u64,
    data: Vec<u8>,
    total: u64,
    etag: Option<String>,
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid or changed audio range")
}

#[derive(Clone)]
struct Access {
    allowed: Allowed,
    cancelled: Arc<AtomicBool>,
}

impl Access {
    fn active(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire)
    }

    fn check(&self) -> io::Result<()> {
        if (self.allowed)() && self.active() { Ok(()) } else { Err(ErrorKind::PermissionDenied.into()) }
    }
}

enum HeaderError {
    Repeated,
    Invalid,
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, HeaderError> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else { return Ok(None) };
    if values.next().is_some() {
        return Err(HeaderError::Repeated);
    }
    value.to_str().map(Some).map_err(|_| HeaderError::Invalid)
}

fn check_status(response: &Response<Body>, rate_limited: impl FnOnce(Option<Duration>) -> io::Error) -> io::Result<()> {
    if response.status() == 429 {
        return Err(rate_limited(
            response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|value| super::retry_delay(value, super::unix_now())),
        ));
    }
    if response.status().as_u16() >= 400 {
        return Err(super::playback::http_error("plugins-stream-audio", response.status().as_u16().into()));
    }
    Ok(())
}

fn load(fetch: &Fetch, access: &Access, start: u64, previous: Option<&Chunk>) -> io::Result<Chunk> {
    load_range(fetch, access, start, previous, super::playback::rate_limited)
}

fn load_range(
    fetch: &Fetch,
    access: &Access,
    start: u64,
    previous: Option<&Chunk>,
    rate_limited: impl FnOnce(Option<Duration>) -> io::Error,
) -> io::Result<Chunk> {
    let last = start.saturating_add(CHUNK - 1);
    access.check()?;
    let response = fetch(start, last, previous.and_then(|c| c.etag.as_deref()))?;
    check_status(&response, rate_limited)?;
    let (total, count) = range_size(&response, start, last)?;
    if previous.is_some_and(|c| c.total != total) {
        return Err(invalid());
    }
    let headers = response.headers();
    // Only the offline index and explicit downloads consume the range deadline.
    let expires = buffered::expiry(headers, super::unix_now(), true);
    let etag = if total > CHUNK {
        let tag = strong_etag(headers)?.ok_or_else(invalid)?;
        if previous.is_some_and(|c| c.etag.as_deref() != Some(tag)) {
            return Err(invalid());
        }
        Some(tag.to_owned())
    } else {
        None
    };
    let data = plugin_http::read_body(response.into_body().into_reader(), count, || access.active())
        .map_err(io::Error::other)?;
    access.check()?;
    if data.len() != count {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(Chunk { start, data, total, etag, expires })
}

// Keep the final address only for this reader. If a signed link expires,
// resolve it once more within the same deadline and keep the original ETag.
fn range_request(
    origin: &Uri,
    targets: &Targets,
    cached: &mut Option<Uri>,
    mut send: impl FnMut(&Uri) -> io::Result<Response<Body>>,
) -> io::Result<Response<Body>> {
    if let Some(target) = cached.take() {
        let response = send(&target)?;
        if response.status() == 206 {
            *cached = Some(target);
            return Ok(response);
        }
        if !matches!(response.status().as_u16(), 401 | 403 | 404 | 410) {
            return Ok(response);
        }
    }
    follow(origin, targets, |target| {
        let response = send(target)?;
        if target != origin && response.status() == 206 {
            *cached = Some(target.clone());
        }
        Ok(response)
    })
}

// Rebuild the GET at each hop. Never forward cookies, credentials or other
// server-supplied headers. The original resolver checks public IPs at connect.
fn follow(
    origin: &Uri,
    targets: &Targets,
    send: impl FnMut(&Uri) -> io::Result<Response<Body>>,
) -> io::Result<Response<Body>> {
    follow_checked(origin, targets, send, |error| match error {
        RedirectError::Denied => ErrorKind::PermissionDenied.into(),
        RedirectError::Invalid => invalid(),
    })
}

enum RedirectError {
    Denied,
    Invalid,
}

// A transport error may itself be PermissionDenied or InvalidData. Classify
// redirect failures at the hop that rejected them, separately from the GET.
fn follow_checked<E>(
    origin: &Uri,
    targets: &Targets,
    mut send: impl FnMut(&Uri) -> Result<Response<Body>, E>,
    reject: impl Fn(RedirectError) -> E,
) -> Result<Response<Body>, E> {
    let mut seen = vec![origin.clone()];
    let malformed = || reject(RedirectError::Invalid);
    loop {
        let response = send(seen.last().ok_or_else(malformed)?)?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let location = header(response.headers(), "location").ok().flatten().ok_or_else(malformed)?;
        if seen.len() > 3 || location.len() > 8192 {
            return Err(malformed());
        }
        let (next, host) = plugin_http::target(location).map_err(|_| malformed())?;
        if !targets.allows_redirect(&host) {
            return Err(reject(RedirectError::Denied));
        }
        if seen.contains(&next) {
            return Err(malformed());
        }
        seen.push(next);
    }
}

#[derive(Clone)]
struct RangeLocation {
    origin: Uri,
    cached: Option<Uri>,
}

impl RangeLocation {
    fn request(
        &mut self,
        targets: &Targets,
        deadline: Instant,
        mut send: impl FnMut(&Uri) -> io::Result<Response<Body>>,
    ) -> io::Result<Response<Body>> {
        let response = range_request(&self.origin, targets, &mut self.cached, &mut send)?;
        let Some(renew) = &targets.renew else { return Ok(response) };
        if !matches!(response.status().as_u16(), 403 | 410) {
            return Ok(response);
        }
        drop(response);
        if Instant::now() >= deadline {
            return Err(ErrorKind::TimedOut.into());
        }
        let (next, host) = plugin_http::target(&renew(deadline)?).map_err(|_| invalid())?;
        // Keep private server pins and the original manifest's redirect boundary.
        if next.host() != self.origin.host() && !targets.redirects.contains(&host) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        self.origin = next;
        self.cached = None;
        range_request(&self.origin, targets, &mut self.cached, send)
    }
}

impl StreamReader {
    /// The caller checks the exact domain grant for this URL and supplies its live permission check.
    ///
    /// # Errors
    /// Rejects invalid targets, denied grants and servers without stable byte ranges.
    pub fn open(url: String, allowed: Allowed) -> io::Result<Self> {
        Self::open_cancellable(url, allowed, Arc::default())
    }

    /// Like [Self::open], with cancellation checked even for buffered reads.
    ///
    /// # Errors
    /// Also fails when playback is cancelled.
    pub fn open_cancellable(url: String, allowed: Allowed, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        Self::open_granted(url, allowed, cancelled, Targets::default())
    }

    pub(super) fn open_granted(
        url: String,
        allowed: Allowed,
        cancelled: Arc<AtomicBool>,
        mut targets: Targets,
    ) -> io::Result<Self> {
        let (uri, _) = plugin_http::target(&url).map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
        let agent = plugin_http::agent_for(RANGE_TIMEOUT, targets.server.as_ref());
        let access = Access { allowed: allowed.clone(), cancelled: cancelled.clone() };
        let location = std::sync::Mutex::new(RangeLocation { origin: uri, cached: None });
        let cache = targets.cache.take();
        let fetch: Fetch = Arc::new(move |start, end, etag| {
            let deadline = Instant::now() + RANGE_TIMEOUT;
            // A seek to another range need not wait for a speculative GET.
            let mut current = location.lock().map_err(|_| invalid())?.clone();
            let response = current.request(&targets, deadline, |target| {
                access.check()?;
                let remaining = deadline.checked_duration_since(Instant::now()).ok_or(ErrorKind::TimedOut)?;
                let mut request = agent
                    .get(target.clone())
                    .config()
                    .timeout_global(Some(remaining))
                    .build()
                    .header("Accept-Encoding", "identity")
                    .header("Range", format!("bytes={start}-{end}"));
                if let Some(tag) = etag {
                    request = request.header("If-Match", tag);
                }
                request.call().map_err(|_| io::Error::other("audio request failed"))
            })?;
            *location.lock().map_err(|_| invalid())? = current;
            Ok(response)
        });
        Self::new(fetch, allowed, cancelled, cache)
    }

    fn new(fetch: Fetch, allowed: Allowed, cancelled: Arc<AtomicBool>, cache: Option<RangeCache>) -> io::Result<Self> {
        // A clear or disable during the first GET also retires this reader's cache.
        let cache = cache.filter(|(store, _)| store.fits(1)).map(|(store, scope)| (store.generation(), store, scope));
        let access = Access { allowed, cancelled };
        let chunk = load(&fetch, &access, 0, None)?;
        // Always validate the first response online. A changed validator or prefix
        // starts a new representation, even when the provider reuses a track ID.
        let cache = if let Some((generation, store, scope)) = cache
            && chunk.expires.is_some()
            && store.generation() == generation
            && store.fits(chunk.data.len() as u64)
        {
            let tag = chunk.etag.as_deref().unwrap_or_default();
            let version = key(&[&scope, tag.as_bytes(), &chunk.total.to_le_bytes(), &chunk.data]);
            let cache = CachedRanges { store, generation, version };
            cache.put_chunk(&key(&[&version, &0u64.to_le_bytes()]), &chunk, &access);
            Some(cache)
        } else {
            None
        };
        Ok(Self { access, fetch, traffic: Arc::default(), background: false, position: 0, chunk, cache })
    }

    pub(super) fn analysis_reader(&self, cancel: Arc<AtomicBool>) -> Option<Self> {
        let cache = self.cache.as_ref()?;
        let total = self.len_bytes();
        if !cache.current() || !cache.store.fits(total) {
            return None;
        }
        let grant = self.access.clone();
        let budget = cache.clone();
        let allowed = Arc::new(move || budget.current() && budget.store.fits(total) && grant.check().is_ok());
        Some(Self {
            access: Access { allowed, cancelled: cancel },
            fetch: self.fetch.clone(),
            traffic: self.traffic.clone(),
            cache: Some(cache.clone()),
            background: true,
            position: 0,
            chunk: self.chunk.clone(),
        })
    }

    fn active(&self) -> bool {
        self.access.active() && (!self.background || self.cache.as_ref().is_some_and(CachedRanges::current))
    }

    fn range(&self, start: u64) -> io::Result<Chunk> {
        // One decoder and one analysis cursor. Yield before each background
        // range. Playback waits only for the exact bytes already in flight.
        if self.background {
            std::thread::sleep(Duration::from_millis(20));
            while Foreground::busy() {
                self.access.check()?;
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let (state, ready) = &*self.traffic;
        let mut traffic = state.lock().map_err(|_| invalid())?;
        if self.background {
            traffic = ready.wait_while(traffic, |t| t.playing).map_err(|_| invalid())?;
            traffic.analysing = Some(start);
        } else {
            traffic.playing = true;
            traffic = ready.wait_while(traffic, |t| t.analysing == Some(start)).map_err(|_| invalid())?;
        }
        drop(traffic);
        let _foreground = (!self.background).then(Foreground::enter);
        let result = self.cached_range(start);
        let mut traffic = state.lock().map_err(|_| invalid())?;
        if self.background {
            traffic.analysing = None;
        } else {
            traffic.playing = false;
        }
        ready.notify_all();
        result
    }

    fn cached_range(&self, start: u64) -> io::Result<Chunk> {
        // After a clear, playback still has its grant. Only the background
        // reader's grant depends on this generation of the cache.
        let Some(cache) = self.cache.as_ref().filter(|cache| cache.current()) else {
            return load(&self.fetch, &self.access, start, Some(&self.chunk));
        };
        let id = key(&[&cache.version, &start.to_le_bytes()]);
        let total = self.chunk.total;
        let expected = (total - start).min(CHUNK) as usize;
        self.access.check()?;
        if let Some(data) = cache.store.get_audio(&id, expected).filter(|data| data.len() == expected) {
            self.access.check()?;
            return Ok(Chunk { start, data, total, etag: self.chunk.etag.clone(), expires: None });
        }
        let chunk = load(&self.fetch, &self.access, start, Some(&self.chunk))?;
        let stored = cache.put_chunk(&id, &chunk, &self.access);
        if self.background && !stored {
            return Err(invalid());
        }
        self.access.check()?;
        Ok(chunk)
    }

    pub(super) fn fill_cache(&self) {
        // Opening validated and stored range zero. No decoder is needed for successors.
        let Some(cache) = &self.cache else { return };
        // Consecutive tracks share most of their upcoming queue. On a warm
        // preload, commit at most 2 MiB together and yield to foreground reads.
        const BATCH: usize = 8;
        let total = self.len_bytes();
        let mut start = CHUNK;
        while start < total && !Foreground::busy() {
            if self.access.check().is_err() {
                return;
            }
            let blocks = (start..total)
                .step_by(CHUNK as usize)
                .take(BATCH)
                .take_while(|_| self.active() && !Foreground::busy())
                .map(|at| (key(&[&cache.version, &at.to_le_bytes()]), (total - at).min(CHUNK) as usize));
            let hits = cache.store.refresh_prefix(blocks);
            start = start.saturating_add(hits as u64 * CHUNK);
            if hits < BATCH {
                break;
            }
        }
        for start in (start..total).step_by(CHUNK as usize) {
            if self.range(start).is_err() {
                break;
            }
        }
    }

    pub(super) fn analyse(
        self,
        extension: &str,
        entry: crate::queue::EntryId,
        preload: bool,
    ) -> Option<crate::player::Waveform> {
        let cache = self.cache.as_ref()?;
        let peaks = if cache.store.indexes_audio() {
            cache.store.active_record()?.waveform(&cache.version, extension)
        } else {
            WaveformCache::new(&cache.store, cache.generation, &cache.version, extension)
        };
        let store = cache.store.clone();
        let access = self.access.clone();
        access.check().ok()?;
        let wave = if let Some(wave) = peaks.read(entry) {
            // Waveform and audio ranges are evicted independently.
            if preload {
                self.fill_cache();
            }
            wave
        } else {
            let data =
                honeyamp_audio::stream_peaks(Box::new(self), extension, WaveformCache::N, &access.cancelled).ok()?;
            if data.frames == 0 {
                return None;
            }
            access.check().ok()?;
            peaks.save(&data, || access.active() && (!store.indexes_audio() || store.active_record().is_some()));
            Waveform { entry, path: Default::default(), min: data.min, max: data.max, rms: data.rms }
        };
        access.check().ok()?;
        Some(wave)
    }

    pub fn len_bytes(&self) -> u64 {
        self.chunk.total
    }
}

impl honeyamp_audio::MediaSource for StreamReader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len_bytes())
    }
}

impl Read for StreamReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.active() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if buf.is_empty() || self.position >= self.len_bytes() {
            return Ok(0);
        }
        let start = self.position / CHUNK * CHUNK;
        if self.chunk.start != start {
            self.chunk = self.range(start).inspect_err(|_| {
                // A short HTTP body can surface as EOF in a demuxer. Never
                // publish a truncated stream as a complete analysis.
                if self.background {
                    self.access.cancelled.store(true, Ordering::Release);
                }
            })?;
        }
        let offset = (self.position - start) as usize;
        let data = &self.chunk.data[offset..];
        let count = buf.len().min(data.len());
        buf[..count].copy_from_slice(&data[..count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(value) => Some(value),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.len_bytes().checked_add_signed(delta),
        }
        .ok_or(ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn response(range: &str, count: u64, data: Vec<u8>, tag: &str) -> Response<Body> {
        Response::builder()
            .status(206)
            .header("content-range", range)
            .header("content-length", count)
            .header("etag", tag)
            .body(Body::builder().data(data))
            .unwrap()
    }

    const TAG: &str = "\"version-1\"";

    #[test]
    fn throttled_audio_reports_the_wait_without_reading_the_body() {
        let fetch: Fetch = Arc::new(|_, _, _| {
            Ok(Response::builder()
                .status(429)
                .header("retry-after", "37")
                .body(Body::builder().data(b"provider details".to_vec()))
                .unwrap())
        });
        // A simulated 429 must not block other tests' preload workers.
        let after = Mutex::new(None);
        let access = Access { allowed: Arc::new(|| true), cancelled: Arc::default() };
        let before = Instant::now();
        let error = load_range(&fetch, &access, 0, None, |delay| crate::net::playback::defer_preload(&after, delay))
            .err()
            .unwrap();
        assert!(matches!(error.get_ref().and_then(|e| e.downcast_ref::<honeyamp_audio::DecodeError>()),
            Some(honeyamp_audio::DecodeError::RateLimited {delay,..}) if *delay == Duration::from_secs(37)));
        let error = error.to_string();
        assert!(after.into_inner().unwrap().unwrap() >= before + Duration::from_millis(37500));
        assert!(error.contains("37"));
        assert!(!error.contains("provider details"));
    }

    fn redirect(location: &str) -> Response<Body> {
        Response::builder().status(307).header("location", location).body(Body::builder().data(Vec::new())).unwrap()
    }

    #[test]
    fn signed_origin_is_renewed_once_and_reused_for_later_ranges() {
        let mut location = RangeLocation { origin: "https://music.example.org/old".parse().unwrap(), cached: None };
        let targets =
            Targets { renew: Some(Box::new(|_| Ok("https://music.example.org/new".into()))), ..Targets::default() };
        let deadline = Instant::now() + RANGE_TIMEOUT;
        let mut paths = Vec::new();
        for _ in 0..2 {
            location
                .request(&targets, deadline, |uri| {
                    paths.push(uri.path().to_owned());
                    if uri.path() == "/old" {
                        return Ok(Response::builder().status(410).body(Body::builder().data(Vec::new())).unwrap());
                    }
                    Ok(first(TAG))
                })
                .unwrap();
        }
        assert_eq!(paths, ["/old", "/new", "/new"]);
        let mut attempts = 0;
        let mut expired = |_: &Uri| {
            attempts += 1;
            Ok(Response::builder().status(403).body(Body::builder().data(Vec::new())).unwrap())
        };
        assert_eq!(location.request(&targets, deadline, &mut expired).unwrap().status(), 403);
        let unapproved =
            Targets { renew: Some(Box::new(|_| Ok("https://other.example.org/new".into()))), ..Targets::default() };
        assert_eq!(location.request(&unapproved, deadline, expired).unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!(attempts, 3);
    }

    #[test]
    fn reuses_the_final_audio_address_and_renews_it_only_on_expiry() {
        let origin = "https://music.example.org/play".parse().unwrap();
        let mut cached = None;
        let mut requests = Vec::new();
        for _ in 0..3 {
            let targets = Targets::new("", vec!["cdn.example.org".into()], vec![], None);
            range_request(&origin, &targets, &mut cached, |uri| {
                requests.push(uri.path().to_owned());
                Ok(match requests.len() {
                    1 => redirect("https://cdn.example.org/one"),
                    4 => Response::builder().status(403).body(Body::builder().data(Vec::new())).unwrap(),
                    5 => redirect("https://cdn.example.org/two"),
                    _ => first(TAG),
                })
            })
            .unwrap();
        }
        assert_eq!(requests, ["/play", "/one", "/one", "/one", "/play", "/two"]);
    }

    #[test]
    fn a_private_origin_never_participates_in_redirects() {
        let pin = serde_json::from_value::<plugin_http::PrivateServer>(serde_json::json!({
            "plugin": "music", "host": "music.example.org", "address": "192.168.10.2"
        }))
        .unwrap();
        let hosts = vec!["music.example.org".into(), "cdn.example.org".into()];
        let parents = vec!["example.org".into()];
        let direct = Targets::new("music.example.org", hosts.clone(), parents.clone(), Some(pin.clone()));
        assert!(!direct.allows_redirect("cdn.example.org"));
        assert!(direct.redirects.is_empty());
        assert_eq!(direct.server.as_ref(), Some(&pin));
        let public = Targets::new("cdn.example.org", hosts, parents, Some(pin));
        assert!(!public.allows_redirect("music.example.org"));
        assert_eq!(public.redirects, ["cdn.example.org"]);
        assert!(public.server.is_none());
    }

    #[test]
    fn audio_redirects_match_one_label_and_check_each_hop() {
        let targets = Targets::new("", vec![], vec!["cdn.example.org".into()], None);
        let origin = "https://music.example.org/play".parse().unwrap();
        for denied in ["cdn.example.org", "deep.one.cdn.example.org", "badcdn.example.org", "one.cdn.example.org.evil"]
        {
            let mut calls = 0;
            let result = follow(&origin, &targets, |_| {
                calls += 1;
                Ok(if calls == 1 {
                    redirect("https://one.cdn.example.org/file")
                } else {
                    redirect(&format!("https://{denied}/file"))
                })
            });
            assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
            assert_eq!(calls, 2);
        }
    }

    #[test]
    fn audio_redirects_require_an_exact_grant_on_every_hop() {
        let origin = "https://music.example.org/play".parse().unwrap();
        let hosts = Targets::new("", vec!["node.example.org".into(), "cdn.example.org".into()], vec![], None);
        let mut calls = 0;
        let response = follow(&origin, &hosts, |uri| {
            calls += 1;
            Ok(match uri.host().unwrap() {
                "music.example.org" => redirect("https://node.example.org/link"),
                "node.example.org" => redirect("https://cdn.example.org/file"),
                "cdn.example.org" => first(TAG),
                _ => panic!(),
            })
        })
        .unwrap();
        assert_eq!(response.status(), 206);
        assert_eq!(calls, 3);
        for bad in [
            "https://unknown.example.org",
            "https://sub.cdn.example.org",
            "http://cdn.example.org/",
            "https://127.0.0.1",
            "https://user@cdn.example.org",
            "https://cdn.example.org:8000",
            "/relative",
        ] {
            let mut sent = false;
            assert!(
                follow(&origin, &hosts, |_| {
                    assert!(!sent);
                    sent = true;
                    Ok(redirect(bad))
                })
                .is_err()
            );
        }
        assert!(follow(&origin, &hosts, |_| Ok(redirect("https://cdn.example.org/loop"))).is_err());
        let mut n = 0;
        assert!(
            follow(&origin, &hosts, |_| {
                n += 1;
                Ok(redirect(&format!("https://cdn.example.org/{n}")))
            })
            .is_err()
        );
        assert_eq!(n, 4);
    }

    #[test]
    #[ignore = "requires an approved public range URL and its exact redirect hosts"]
    fn live_audio_range_redirects() {
        let url = std::env::var("HONEYAMP_RANGE_URL").unwrap();
        let hosts: Vec<String> = std::env::var("HONEYAMP_RANGE_HOSTS").unwrap().split(',').map(str::to_owned).collect();
        let open = || {
            StreamReader::open_granted(
                url.clone(),
                Arc::new(|| true),
                Arc::default(),
                Targets::new("", hosts.clone(), vec![], None),
            )
            .unwrap()
        };
        let mut reader = open();
        assert!(reader.len_bytes() > CHUNK);
        reader.seek(SeekFrom::End(-2)).unwrap();
        reader.read_exact(&mut [0; 2]).unwrap();
        reader.seek(SeekFrom::Start(0)).unwrap();
        let mut start = [0; 16];
        reader.read_exact(&mut start).unwrap();
        let mut reopened = [0; 16];
        open().read_exact(&mut reopened).unwrap();
        assert_eq!(reopened, start);
    }

    fn first(tag: &str) -> Response<Body> {
        response(&format!("bytes 0-{}/{}", CHUNK - 1, CHUNK + 2), CHUNK, vec![1; CHUNK as usize], tag)
    }

    #[test]
    fn no_store_keeps_even_valid_ranges_off_disk() {
        let root = tempfile::tempdir().unwrap();
        let cache = crate::media_cache::MediaCache::new(root.path(), 1);
        let fetch: Fetch = Arc::new(|_, _, _| {
            let mut response = first(TAG);
            response.headers_mut().insert("cache-control", "no-store".parse().unwrap());
            Ok(response)
        });
        let reader =
            StreamReader::new(fetch, Arc::new(|| true), Arc::default(), Some((cache.audio.clone(), [0; 32]))).unwrap();
        assert!(reader.cache.is_none());
        assert_eq!(cache.usage().unwrap().audio_bytes, 0);
    }

    #[test]
    fn disk_ranges_require_a_fresh_grant_and_matching_version() {
        let root = tempfile::tempdir().unwrap();
        let cache = crate::media_cache::MediaCache::new(root.path(), 1);
        let calls = Arc::new(AtomicUsize::new(0));
        let grant = Arc::new(AtomicBool::new(true));
        let open = |scope, tag: &'static str| {
            let requests = calls.clone();
            let allowed = grant.clone();
            let fetch: Fetch = Arc::new(move |start, _, _| {
                requests.fetch_add(1, Ordering::Relaxed);
                if start == 0 {
                    Ok(first(tag))
                } else {
                    Ok(response(&format!("bytes {CHUNK}-{}/{}", CHUNK + 1, CHUNK + 2), 2, vec![2, 3], tag))
                }
            });
            let mut reader = StreamReader::new(
                fetch,
                Arc::new(move || allowed.load(Ordering::Acquire)),
                Arc::default(),
                Some((cache.audio.clone(), [scope; 32])),
            )
            .unwrap();
            reader.seek(SeekFrom::End(-2)).unwrap();
            reader
        };
        for (scope, tag, count) in [(0, TAG, 2), (0, TAG, 3), (1, TAG, 5), (1, "\"v2\"", 7)] {
            let mut reader = open(scope, tag);
            let mut tail = [0; 2];
            reader.read_exact(&mut tail).unwrap();
            assert_eq!(tail, [2, 3]);
            reader.seek(SeekFrom::Start(0)).unwrap();
            reader.read_exact(&mut tail).unwrap();
            assert_eq!(tail, [1, 1]);
            assert_eq!(calls.load(Ordering::Relaxed), count);
        }
        let mut reader = open(0, TAG);
        grant.store(false, Ordering::Release);
        assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);
    }

    #[test]
    fn seeks_lazily_and_reads_across_ranges() {
        let calls = AtomicUsize::new(0);
        let fetch: Fetch = Arc::new(move |start, end, tag| {
            assert_eq!(end, start + CHUNK - 1);
            let call = calls.fetch_add(1, Ordering::Relaxed);
            assert_eq!(tag, (call != 0).then_some(TAG));
            assert_eq!(start, [0, CHUNK, 0][call]);
            if start == 0 {
                Ok(first(TAG))
            } else {
                Ok(response(&format!("bytes {CHUNK}-{}/{}", CHUNK + 1, CHUNK + 2), 2, vec![2, 3], TAG))
            }
        });
        let mut reader = StreamReader::new(fetch, Arc::new(|| true), Arc::default(), None).unwrap();
        assert_eq!(reader.len_bytes(), CHUNK + 2);
        assert!(reader.seek(SeekFrom::Current(-1)).is_err());
        assert_eq!(reader.seek(SeekFrom::End(-3)).unwrap(), CHUNK - 1);
        let mut buffer = [0; 3];
        reader.read_exact(&mut buffer).unwrap();
        assert_eq!(buffer, [1, 2, 3]);
        assert_eq!(reader.read(&mut buffer).unwrap(), 0);
        reader.seek(SeekFrom::Start(u64::MAX)).unwrap();
        assert!(reader.seek(SeekFrom::Current(1)).is_err());
        assert_eq!(reader.read(&mut buffer).unwrap(), 0);
        reader.rewind().unwrap();
        reader.read_exact(&mut buffer).unwrap();
        assert_eq!(buffer, [1; 3]);
    }

    #[test]
    fn rejects_changed_files_even_at_the_same_length() {
        for (total, tag) in [(CHUNK + 2, "\"new\""), (CHUNK + 3, TAG)] {
            let fetch: Fetch = Arc::new(move |start, _, _| {
                if start == 0 {
                    return Ok(first(TAG));
                }
                let count = total - start;
                Ok(response(&format!("bytes {start}-{}/{total}", total - 1), count, vec![2; count as usize], tag))
            });
            let mut reader = StreamReader::new(fetch, Arc::new(|| true), Arc::default(), None).unwrap();
            reader.seek(SeekFrom::Start(CHUNK)).unwrap();
            assert!(reader.read(&mut [0]).is_err());
        }
    }

    #[test]
    fn rejects_unusable_responses_before_exposing_any_bytes() {
        let valid = || response("bytes 0-1/2", 2, vec![1, 2], TAG);
        let mut full = valid();
        *full.status_mut() = 200.try_into().unwrap();
        let mut duplicate = valid();
        duplicate.headers_mut().append("content-range", "bytes 0-1/2".parse().unwrap());
        for reply in [
            full,
            duplicate,
            first("W/\"weak\""),
            first("\"a\", \"b\""),
            response("bytes 0-1/*", 2, vec![1, 2], TAG),
            response("bytes 1-2/3", 2, vec![1, 2], TAG),
            response("bytes 0-1/2", 2, vec![1], TAG),
            response("bytes 0-1/2", 2, vec![1, 2, 3], TAG),
            response("bytes 0-1/2", 3, vec![1, 2], TAG),
        ] {
            let reply = std::sync::Mutex::new(Some(reply));
            let fetch: Fetch = Arc::new(move |_, _, _| Ok(reply.lock().unwrap().take().unwrap()));
            assert!(StreamReader::new(fetch, Arc::new(|| true), Arc::default(), None).is_err());
        }
    }

    #[test]
    fn checks_consent_on_both_sides_of_each_request() {
        assert!(StreamReader::open("http://example.org/a".into(), Arc::new(|| panic!())).is_err());
        assert!(StreamReader::open("https://example.org/a".into(), Arc::new(|| false)).is_err());
        let fetch: Fetch = Arc::new(|start, _, _| {
            assert_eq!(start, 0);
            Ok(first(TAG))
        });
        let checks = AtomicUsize::new(0);
        let allowed = Arc::new(move || checks.fetch_add(1, Ordering::Relaxed) < 2);
        let mut reader = StreamReader::new(fetch, allowed, Arc::default(), None).unwrap();
        reader.seek(SeekFrom::Start(CHUNK)).unwrap();
        assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);

        let grant = AtomicBool::new(true);
        let allowed = Arc::new(move || grant.swap(false, Ordering::Relaxed));
        let fetch: Fetch = Arc::new(|_, _, _| Ok(first(TAG)));
        assert!(StreamReader::new(fetch, allowed, Arc::default(), None).is_err());
    }

    #[test]
    fn cancels_even_cached_reads() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let fetch: Fetch = Arc::new(|_, _, _| Ok(first(TAG)));
        let mut reader = StreamReader::new(fetch, Arc::new(|| true), cancelled.clone(), None).unwrap();
        cancelled.store(true, Ordering::Release);
        assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);
    }
}

#[cfg(test)]
mod playback_tests {
    use super::*;
    use crate::media_cache::{CacheKind, MediaCache};
    use honeyamp_audio::{Engine, EngineConfig, Event, MediaSource, StreamSource, Track, output::NullSink};
    use std::sync::atomic::AtomicUsize;

    impl StreamReader {
        pub(in crate::net) fn tone(
            allowed: Allowed,
            cancelled: Arc<AtomicBool>,
            cache: Option<RangeCache>,
        ) -> io::Result<Self> {
            let fetch = ranges(tone(10).into(), Arc::default());
            Self::new(fetch, allowed, cancelled, cache)
        }
    }

    fn ranges(bytes: Arc<[u8]>, requests: Arc<AtomicUsize>) -> Fetch {
        Arc::new(move |start, end, tag| {
            let len = bytes.len() as u64;
            let end = end.min(len - 1);
            if tag.is_some_and(|tag| tag != "\"fixture\"") || start > end {
                return Err(invalid());
            }
            requests.fetch_add(1, Ordering::Relaxed);
            Ok(Response::builder()
                .status(206)
                .header("content-range", format!("bytes {start}-{end}/{len}"))
                .header("content-length", end - start + 1)
                .header("etag", "\"fixture\"")
                .body(Body::builder().data(bytes[start as usize..=end as usize].to_vec()))
                .unwrap())
        })
    }

    fn cached_reader(cache: &MediaCache, fetch: Fetch) -> StreamReader {
        StreamReader::new(fetch, Arc::new(|| true), Arc::default(), Some((cache.audio.clone(), [1; 32]))).unwrap()
    }

    struct Ranges {
        sequential: bool,
        audio: Arc<[u8]>,
        extension: String,
        requests: Arc<AtomicUsize>,
    }

    impl std::fmt::Debug for Ranges {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("ranges")
        }
    }

    impl StreamSource for Ranges {
        fn extension(&self) -> &str {
            &self.extension
        }
        fn open(&self) -> io::Result<Box<dyn MediaSource>> {
            if self.sequential {
                self.requests.fetch_add(1, Ordering::Relaxed);
                let response = Response::new(Body::builder().data(self.audio.to_vec()));
                let access = Access { allowed: Arc::new(|| true), cancelled: Arc::default() };
                return Ok(Box::new(sequential::Reader::from_response(response, access)?));
            }
            let fetch = ranges(self.audio.clone(), self.requests.clone());
            Ok(Box::new(StreamReader::new(fetch, Arc::new(|| true), Arc::default(), None)?))
        }
    }

    fn play(audio: Vec<u8>, extension: String) -> u64 {
        decode(audio, extension, false)
    }

    fn decode(audio: Vec<u8>, extension: String, sequential: bool) -> u64 {
        let requests = Arc::new(AtomicUsize::new(0));
        let source = Arc::new(Ranges { audio: audio.into(), extension, requests: requests.clone(), sequential });
        let sink = NullSink::new(48000);
        let frames = sink.frames();
        let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
        let start = if sequential { Duration::ZERO } else { Duration::from_secs(1) };
        engine.play_from(vec![Track::new(1, "").with_stream(source)], start, false);
        loop {
            match events.recv_timeout(Duration::from_secs(30)).unwrap() {
                Event::TrackError { error, .. } | Event::SeekFailed { error, .. } => panic!("{error:?}"),
                Event::QueueEnded => break,
                _ => {}
            }
        }
        drop(engine);
        if sequential {
            assert_eq!(requests.load(Ordering::Relaxed), 1);
        } else {
            assert!(requests.load(Ordering::Relaxed) >= 2);
        }
        frames.load(Ordering::Relaxed)
    }

    // Mono PCM at 48 kHz with a 500 Hz square wave.
    pub(super) fn tone(seconds: u32) -> Vec<u8> {
        let size = 96_000 * seconds;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((size + 36).to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        bytes.extend(48_000_u32.to_le_bytes());
        bytes.extend(96_000_u32.to_le_bytes());
        bytes.extend(b"\x02\0\x10\0data");
        bytes.extend(size.to_le_bytes());
        for frame in 0..size / 2 {
            let sample: i16 = if frame % 96 < 48 { 4000 } else { -4000 };
            bytes.extend(sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn preload_fills_ranges_without_decoding_and_stops_on_cancel() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        let requests = Arc::new(AtomicUsize::new(0));
        let bytes: Arc<[u8]> = tone(7).into();
        let open = || cached_reader(&cache, ranges(bytes.clone(), requests.clone()));
        let reader = open();
        let cancelled = Arc::new(AtomicBool::new(true));
        reader.analysis_reader(cancelled).unwrap().fill_cache();
        assert_eq!(requests.load(Ordering::Relaxed), 1);
        for _ in 0..2 {
            reader.analysis_reader(Arc::default()).unwrap().fill_cache();
            assert_eq!(requests.load(Ordering::Relaxed), 3);
        }
        let mut replay = Vec::new();
        open().read_to_end(&mut replay).unwrap();
        assert_eq!(&replay[..], &bytes[..]);
        assert_eq!(requests.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn warm_preload_repairs_a_short_range_after_a_full_batch() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        let requests = Arc::new(AtomicUsize::new(0));
        let bytes: Arc<[u8]> = vec![47; (CHUNK * 10 + 700) as usize].into();
        let mut reader = cached_reader(&cache, ranges(bytes.clone(), requests.clone()));
        let background = reader.analysis_reader(Arc::default()).unwrap();
        background.fill_cache();
        assert_eq!(requests.load(Ordering::Relaxed), 11);
        let version = &reader.cache.as_ref().unwrap().version;
        let id = key(&[version, &(9 * CHUNK).to_le_bytes()]);
        assert!(cache.audio.put(&id, b"short"));
        background.fill_cache();
        assert_eq!(requests.load(Ordering::Relaxed), 12);
        let mut replay = Vec::new();
        reader.read_to_end(&mut replay).unwrap();
        assert_eq!(&replay[..], &bytes[..]);
        assert_eq!(requests.load(Ordering::Relaxed), 12);
    }

    #[test]
    fn analysis_reuses_playback_ranges_and_validates_the_cached_waveform() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        let requests = Arc::new(AtomicUsize::new(0));
        let grant = Arc::new(AtomicBool::new(true));
        let open = |scope: u8, version: u8| {
            let mut bytes = tone(7);
            bytes[44] = version;
            let allowed = grant.clone();
            StreamReader::new(
                ranges(bytes.into(), requests.clone()),
                Arc::new(move || allowed.load(Ordering::Acquire)),
                Arc::default(),
                Some((cache.audio.clone(), [scope; 32])),
            )
            .unwrap()
        };
        let entry = crate::queue::EntryId(1);
        let mut reader = open(1, 1);
        let analysis = reader.analysis_reader(Arc::default()).unwrap();
        reader.seek(SeekFrom::Start(CHUNK * 2)).unwrap();
        reader.read_exact(&mut [0]).unwrap();
        let wave = analysis.analyse("wav", entry, false).unwrap();
        assert_eq!(wave.rms.len(), 1024);
        assert!(wave.rms.iter().all(|v| (*v - 4000.0 / 32768.0).abs() < 0.001));
        reader.seek(SeekFrom::Start(0)).unwrap();
        reader.read_to_end(&mut Vec::new()).unwrap();
        assert_eq!(requests.load(Ordering::Relaxed), 3);
        // Keep only the analysis to prove a cache hit needs no second decode.
        let CachedRanges { store, version, .. } = reader.cache.as_ref().unwrap();
        let id = key(&[version, b"stream-waveform-v1", b"wav"]);
        let bytes = store.get(&id, 12288).unwrap();
        cache.clear(CacheKind::Audio).unwrap();
        assert!(store.put(&id, &bytes));
        let analyse =
            |reader: StreamReader| reader.analysis_reader(Arc::default()).unwrap().analyse("wav", entry, false);
        assert_eq!(analyse(open(1, 1)), Some(wave));
        assert_eq!(requests.load(Ordering::Relaxed), 4);
        assert!(analyse(open(2, 1)).is_some());
        assert_eq!(requests.load(Ordering::Relaxed), 7);
        assert!(analyse(open(2, 2)).is_some());
        assert_eq!(requests.load(Ordering::Relaxed), 10);
        let preload = open(1, 1).analysis_reader(Arc::default()).unwrap();
        assert!(preload.analyse("wav", entry, true).is_some());
        assert_eq!(requests.load(Ordering::Relaxed), 13);
        let denied = open(1, 1);
        grant.store(false, Ordering::Release);
        assert!(analyse(denied).is_none());
    }

    #[test]
    fn seek_can_pass_a_background_request_and_reuse_its_bytes() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        let requests = Arc::new(AtomicUsize::new(0));
        let fetch = ranges(tone(7).into(), requests.clone());
        let (started, waiting) = std::sync::mpsc::channel();
        let (resume, paused) = std::sync::mpsc::channel();
        let paused = Mutex::new(paused);
        let slow: Fetch = Arc::new(move |start, end, tag| {
            if start == CHUNK {
                started.send(()).unwrap();
                paused.lock().unwrap().recv_timeout(Duration::from_secs(3)).unwrap();
            }
            fetch(start, end, tag)
        });
        let mut reader = cached_reader(&cache, slow);
        let mut analysis = reader.analysis_reader(Arc::default()).unwrap();
        let worker = std::thread::spawn(move || {
            analysis.seek(SeekFrom::Start(CHUNK)).unwrap();
            analysis.read_exact(&mut [0]).unwrap();
        });
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        reader.seek(SeekFrom::Start(CHUNK * 2)).unwrap();
        reader.read_exact(&mut [0]).unwrap();
        resume.send(()).unwrap();
        reader.seek(SeekFrom::Start(CHUNK)).unwrap();
        reader.read_exact(&mut [0]).unwrap();
        worker.join().unwrap();
        assert_eq!(requests.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn cancelled_analysis_leaves_playback_active() {
        let root = tempfile::tempdir().unwrap();
        let cache = MediaCache::new(root.path(), 1);
        let requests = Arc::new(AtomicUsize::new(0));
        let mut reader = cached_reader(&cache, ranges(tone(5).into(), requests.clone()));
        let cancel = Arc::new(AtomicBool::new(false));
        let background = reader.analysis_reader(cancel.clone()).unwrap();
        cancel.store(true, Ordering::Release);
        assert!(background.analyse("wav", crate::queue::EntryId(1), false).is_none());
        assert_eq!(requests.load(Ordering::Relaxed), 1);
        reader.read_to_end(&mut Vec::new()).unwrap();
        assert_eq!(requests.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn clearing_or_disabling_audio_retires_range_jobs_but_keeps_playback() {
        for clear in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let cache = MediaCache::new(root.path(), 1);
            let requests = Arc::new(AtomicUsize::new(0));
            let bytes: Arc<[u8]> = tone(7).into();
            let open = || cached_reader(&cache, ranges(bytes.clone(), requests.clone()));
            let mut reader = open();
            let mut preload = reader.analysis_reader(Arc::default()).unwrap();
            let analysis = reader.analysis_reader(Arc::default()).unwrap();
            let entry = crate::queue::EntryId(1);
            let (done, trimmed) = std::sync::mpsc::channel();
            if clear {
                cache.clear(CacheKind::Audio).unwrap();
            } else {
                cache.set_limit_then(0, move || done.send(()).unwrap());
                cache.set_limit(1);
            }
            assert!(reader.analysis_reader(Arc::default()).is_none());
            assert!(preload.read_exact(&mut [0]).is_err(), "even the first chunk is stale for analysis");
            preload.fill_cache();
            assert!(analysis.analyse("wav", entry, false).is_none());
            assert_eq!(requests.load(Ordering::Relaxed), 1);

            let mut replay = Vec::new();
            reader.read_to_end(&mut replay).unwrap();
            assert_eq!(&replay[..], &bytes[..]);
            assert_eq!(requests.load(Ordering::Relaxed), 3);
            // Keep the old reader live during the trim. Wait only before testing
            // the new one. A busy writer can make it miss its first cache write
            // and fetch that range again when the decoder seeks back.
            if !clear {
                trimmed.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            assert_eq!(cache.usage().unwrap().audio_bytes, 0, "the old reader refilled the cache");
            let fresh = open().analysis_reader(Arc::default()).unwrap();
            assert!(fresh.analyse("wav", entry, false).is_some());
            assert_eq!(requests.load(Ordering::Relaxed), 6, "a fresh reader needs all three ranges");
        }
    }

    #[test]
    fn clearing_during_the_first_get_or_a_preload_rejects_the_late_response() {
        for clear_at in [0, CHUNK] {
            let root = tempfile::tempdir().unwrap();
            let cache = MediaCache::new(root.path(), 1);
            let requests = Arc::new(AtomicUsize::new(0));
            let bytes: Arc<[u8]> = tone(7).into();
            let fetch = ranges(bytes.clone(), requests.clone());
            let during = cache.clone();
            let cleared = AtomicBool::new(false);
            let fetch: Fetch = Arc::new(move |start, end, tag| {
                let response = fetch(start, end, tag)?;
                if start == clear_at && !cleared.swap(true, Ordering::Relaxed) {
                    during.clear(CacheKind::Audio)?;
                }
                Ok(response)
            });
            let mut reader = cached_reader(&cache, fetch);
            if clear_at == CHUNK {
                reader.analysis_reader(Arc::default()).unwrap().fill_cache();
                assert_eq!(requests.load(Ordering::Relaxed), 2, "no request for the final range");
            }
            assert!(reader.analysis_reader(Arc::default()).is_none());
            assert_eq!(cache.usage().unwrap().audio_bytes, 0);
            let mut replay = Vec::new();
            reader.read_to_end(&mut replay).unwrap();
            assert_eq!(&replay[..], &bytes[..]);
            assert_eq!(cache.usage().unwrap().audio_bytes, 0);
        }
    }

    #[test]
    fn decoder_seeks_and_plays_across_http_ranges() {
        assert_eq!(play(tone(4), "wav".into()), 144000);
    }

    #[test]
    fn sequential_decoder_plays_a_whole_track_in_one_response() {
        assert_eq!(decode(tone(4), "wav".into(), true), 192000);
    }

    #[test]
    #[ignore = "requires a local track that can be decoded without seeking"]
    fn real_audio_through_one_response() {
        let path = std::path::PathBuf::from(std::env::var_os("HONEYAMP_RANGE_TRACK").unwrap());
        let audio = std::fs::read(&path).unwrap();
        let frames = decode(audio, path.extension().unwrap().to_string_lossy().into_owned(), true);
        println!("Decoded {frames} frames at 48000 Hz");
        assert!(frames > 0);
    }

    #[test]
    #[ignore = "requires a local track larger than 256 KiB and longer than one second"]
    fn real_audio_through_ranges() {
        let path = std::path::PathBuf::from(std::env::var_os("HONEYAMP_RANGE_TRACK").unwrap());
        assert!(play(std::fs::read(&path).unwrap(), path.extension().unwrap().to_string_lossy().into_owned()) > 0);
    }
}
