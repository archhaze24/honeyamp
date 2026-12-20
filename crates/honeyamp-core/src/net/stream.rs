//! HTTPS audio. Use stable ranges unless the provider explicitly selects a single response.

pub(super) mod sequential;

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ureq::Body;
use ureq::http::{HeaderMap, Response, Uri};

use super::plugin_http;
use crate::media_cache::{Store, key};

type RangeCache = (Store, [u8; 32]);

const CHUNK: u64 = 256 * 1024;
// Cancellation is observed between blocking reads on the decoder thread.
const RANGE_TIMEOUT: Duration = Duration::from_secs(5);

type Allowed = Arc<dyn Fn() -> bool + Send + Sync>;
type Fetch = Box<dyn Fn(u64, u64, Option<&str>) -> io::Result<Response<Body>> + Send + Sync>;
type Renew = Box<dyn Fn(Instant) -> io::Result<String> + Send + Sync>;

#[derive(Default)]
pub(super) struct Targets {
    pub(super) cache: Option<RangeCache>,
    pub(super) renew: Option<Renew>,
    pub(super) redirects: Vec<String>,
    server: Option<plugin_http::PrivateServer>,
}

impl Targets {
    pub(super) fn cacheable(&self) -> bool {
        self.server.is_none()
    }

    pub(super) fn new(origin: &str, mut redirects: Vec<String>, server: Option<plugin_http::PrivateServer>) -> Self {
        // A private pin applies only to a direct request. Neither side can redirect to the other.
        if let Some(pin) = &server {
            if pin.matches(origin) {
                return Self { redirects: Vec::new(), server, ..Self::default() };
            }
            redirects.retain(|host| !pin.matches(host));
        }
        Self { redirects, ..Self::default() }
    }
}

/// One immutable audio resource, scoped to a single playback grant.
pub struct StreamReader {
    cache: Option<RangeCache>,
    access: Access,
    fetch: Fetch,
    position: u64,
    chunk: Chunk,
}

struct Chunk {
    cacheable: bool,
    start: u64,
    data: Vec<u8>,
    total: u64,
    etag: Option<String>,
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid or changed audio range")
}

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

fn header<'a>(headers: &'a HeaderMap, name: &str) -> io::Result<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next().ok_or_else(invalid)?;
    if values.next().is_some() {
        return Err(invalid());
    }
    value.to_str().map_err(|_| invalid())
}

fn load(fetch: &Fetch, access: &Access, start: u64, previous: Option<&Chunk>) -> io::Result<Chunk> {
    let last = start.saturating_add(CHUNK - 1);
    access.check()?;
    let response = fetch(start, last, previous.and_then(|c| c.etag.as_deref()))?;
    let headers = response.headers();
    let cacheable = plugin_http::storage_lifetime(headers).is_some();
    if response.status() != 206
        || headers.contains_key("transfer-encoding")
        || (headers.contains_key("content-encoding") && header(headers, "content-encoding")? != "identity")
    {
        return Err(invalid());
    }
    let range = header(headers, "content-range")?;
    let total = range.rsplit_once('/').and_then(|(_, n)| n.parse::<u64>().ok()).ok_or_else(invalid)?;
    if total <= start || previous.is_some_and(|c| c.total != total) {
        return Err(invalid());
    }
    let end = last.min(total - 1);
    let count = usize::try_from(end - start + 1).map_err(|_| invalid())?;
    // Require explicit framing. The client also strips Content-Length on automatic decompression.
    if range != format!("bytes {start}-{end}/{total}") || header(headers, "content-length")? != count.to_string() {
        return Err(invalid());
    }
    let etag = if total > CHUNK {
        let tag = header(headers, "etag")?;
        let opaque = tag.strip_prefix('"').and_then(|s| s.strip_suffix('"')).ok_or_else(invalid)?;
        if opaque.bytes().any(|b| b <= b' ' || b == b'"') || previous.is_some_and(|c| c.etag.as_deref() != Some(tag)) {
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
    Ok(Chunk { start, data, total, etag, cacheable })
}

// Keep the final address only for this reader. If a signed link expires,
// resolve it once more within the same deadline and keep the original ETag.
fn range_request(
    origin: &Uri,
    hosts: &[String],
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
    follow(origin, hosts, |target| {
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
    hosts: &[String],
    mut send: impl FnMut(&Uri) -> io::Result<Response<Body>>,
) -> io::Result<Response<Body>> {
    let mut seen = vec![origin.clone()];
    loop {
        let response = send(seen.last().ok_or_else(invalid)?)?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let location = header(response.headers(), "location")?;
        if seen.len() > 3 || location.len() > 8192 {
            return Err(invalid());
        }
        let (next, host) = plugin_http::target(location).map_err(|_| invalid())?;
        if !hosts.contains(&host) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if seen.contains(&next) {
            return Err(invalid());
        }
        seen.push(next);
    }
}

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
        let response = range_request(&self.origin, &targets.redirects, &mut self.cached, &mut send)?;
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
        range_request(&self.origin, &targets.redirects, &mut self.cached, send)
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
        let fetch: Fetch = Box::new(move |start, end, etag| {
            let deadline = Instant::now() + RANGE_TIMEOUT;
            let mut location = location.lock().map_err(|_| invalid())?;
            location.request(&targets, deadline, |target| {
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
            })
        });
        let mut reader = Self::new(fetch, allowed, cancelled)?;
        reader.attach(cache);
        Ok(reader)
    }

    fn new(fetch: Fetch, allowed: Allowed, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        let access = Access { allowed, cancelled };
        let chunk = load(&fetch, &access, 0, None)?;
        Ok(Self { access, fetch, position: 0, chunk, cache: None })
    }

    // Always validate the first response online. A changed validator or prefix
    // starts a new representation, even when the provider reuses a track ID.
    fn attach(&mut self, cache: Option<RangeCache>) {
        if let Some((store, scope)) = cache
            && self.chunk.cacheable
            && let Some(tag) = &self.chunk.etag
        {
            let version = key(&[&scope, tag.as_bytes(), &self.chunk.total.to_le_bytes(), &self.chunk.data]);
            store.put(&key(&[&version, &0u64.to_le_bytes()]), &self.chunk.data);
            self.cache = Some((store, version));
        }
    }

    fn range(&self, start: u64) -> io::Result<Chunk> {
        let Some((store, version)) = &self.cache else {
            return load(&self.fetch, &self.access, start, Some(&self.chunk));
        };
        let id = key(&[version, &start.to_le_bytes()]);
        let total = self.chunk.total;
        let expected = (total - start).min(CHUNK) as usize;
        self.access.check()?;
        if let Some(data) = store.get(&id, expected).filter(|data| data.len() == expected) {
            self.access.check()?;
            return Ok(Chunk { start, data, total, etag: self.chunk.etag.clone(), cacheable: true });
        }
        let chunk = load(&self.fetch, &self.access, start, Some(&self.chunk))?;
        if chunk.cacheable {
            store.put(&id, &chunk.data);
        }
        self.access.check()?;
        Ok(chunk)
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
        if !self.access.active() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if buf.is_empty() || self.position >= self.len_bytes() {
            return Ok(0);
        }
        let start = self.position / CHUNK * CHUNK;
        if self.chunk.start != start {
            self.chunk = self.range(start)?;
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
            range_request(&origin, &["cdn.example.org".into()], &mut cached, |uri| {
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
        let direct = Targets::new("music.example.org", hosts.clone(), Some(pin.clone()));
        assert!(direct.redirects.is_empty());
        assert_eq!(direct.server.as_ref(), Some(&pin));
        let public = Targets::new("cdn.example.org", hosts, Some(pin));
        assert_eq!(public.redirects, ["cdn.example.org"]);
        assert!(public.server.is_none());
    }

    #[test]
    fn audio_redirects_require_an_exact_grant_on_every_hop() {
        let origin = "https://music.example.org/play".parse().unwrap();
        let hosts = ["node.example.org".into(), "cdn.example.org".into()];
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
                Targets::new("", hosts.clone(), None),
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
        let fetch: Fetch = Box::new(|_, _, _| {
            let mut response = first(TAG);
            response.headers_mut().insert("cache-control", "no-store".parse().unwrap());
            Ok(response)
        });
        let mut reader = StreamReader::new(fetch, Arc::new(|| true), Arc::default()).unwrap();
        reader.attach(Some((cache.audio.clone(), [0; 32])));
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
            let fetch: Fetch = Box::new(move |start, _, _| {
                requests.fetch_add(1, Ordering::Relaxed);
                if start == 0 {
                    Ok(first(tag))
                } else {
                    Ok(response(&format!("bytes {CHUNK}-{}/{}", CHUNK + 1, CHUNK + 2), 2, vec![2, 3], tag))
                }
            });
            let mut reader =
                StreamReader::new(fetch, Arc::new(move || allowed.load(Ordering::Acquire)), Arc::default()).unwrap();
            reader.attach(Some((cache.audio.clone(), [scope; 32])));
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
        let fetch: Fetch = Box::new(move |start, end, tag| {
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
        let mut reader = StreamReader::new(fetch, Arc::new(|| true), Arc::default()).unwrap();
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
            let fetch: Fetch = Box::new(move |start, _, _| {
                if start == 0 {
                    return Ok(first(TAG));
                }
                let count = total - start;
                Ok(response(&format!("bytes {start}-{}/{total}", total - 1), count, vec![2; count as usize], tag))
            });
            let mut reader = StreamReader::new(fetch, Arc::new(|| true), Arc::default()).unwrap();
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
            let fetch: Fetch = Box::new(move |_, _, _| Ok(reply.lock().unwrap().take().unwrap()));
            assert!(StreamReader::new(fetch, Arc::new(|| true), Arc::default()).is_err());
        }
    }

    #[test]
    fn checks_consent_on_both_sides_of_each_request() {
        assert!(StreamReader::open("http://example.org/a".into(), Arc::new(|| panic!())).is_err());
        assert!(StreamReader::open("https://example.org/a".into(), Arc::new(|| false)).is_err());
        let fetch: Fetch = Box::new(|start, _, _| {
            assert_eq!(start, 0);
            Ok(first(TAG))
        });
        let checks = AtomicUsize::new(0);
        let allowed = Arc::new(move || checks.fetch_add(1, Ordering::Relaxed) < 2);
        let mut reader = StreamReader::new(fetch, allowed, Arc::default()).unwrap();
        reader.seek(SeekFrom::Start(CHUNK)).unwrap();
        assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);

        let grant = AtomicBool::new(true);
        let allowed = Arc::new(move || grant.swap(false, Ordering::Relaxed));
        let fetch: Fetch = Box::new(|_, _, _| Ok(first(TAG)));
        assert!(StreamReader::new(fetch, allowed, Arc::default()).is_err());
    }

    #[test]
    fn cancels_even_cached_reads() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let fetch: Fetch = Box::new(|_, _, _| Ok(first(TAG)));
        let mut reader = StreamReader::new(fetch, Arc::new(|| true), cancelled.clone()).unwrap();
        cancelled.store(true, Ordering::Release);
        assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);
    }
}

#[cfg(test)]
mod playback_tests {
    use super::*;
    use honeyamp_audio::{Engine, EngineConfig, Event, MediaSource, StreamSource, Track, output::NullSink};
    use std::sync::atomic::AtomicUsize;

    impl StreamReader {
        pub(in crate::net) fn tone(allowed: Allowed, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
            let fetch = ranges(tone(10).into(), Arc::default());
            Self::new(fetch, allowed, cancelled)
        }
    }

    fn ranges(bytes: Arc<[u8]>, requests: Arc<AtomicUsize>) -> Fetch {
        Box::new(move |start, end, tag| {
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
            Ok(Box::new(StreamReader::new(fetch, Arc::new(|| true), Arc::default())?))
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
    fn tone(seconds: u32) -> Vec<u8> {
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
