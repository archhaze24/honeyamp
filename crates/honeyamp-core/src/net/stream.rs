//! Seekable audio over HTTPS. Keep only the current range and never persist the URL or body.

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ureq::Body;
use ureq::http::{HeaderMap, Response};

use super::plugin_http;

const CHUNK: u64 = 256 * 1024;
// Cancellation is observed between blocking reads on the decoder thread.
const RANGE_TIMEOUT: Duration = Duration::from_secs(5);

type Allowed = Arc<dyn Fn() -> bool + Send + Sync>;
type Fetch = Box<dyn Fn(u64, u64, Option<&str>) -> io::Result<Response<Body>> + Send + Sync>;

/// One immutable audio resource, scoped to a single playback grant.
pub struct StreamReader {
    access: Access,
    fetch: Fetch,
    position: u64,
    chunk: Chunk,
}

struct Chunk {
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
    Ok(Chunk { start, data, total, etag })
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
        let (uri, _) = plugin_http::target(&url).map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
        let agent = plugin_http::agent(RANGE_TIMEOUT);
        let fetch: Fetch = Box::new(move |start, end, etag| {
            let mut request = agent
                .get(uri.clone())
                .header("Accept-Encoding", "identity")
                .header("Range", format!("bytes={start}-{end}"));
            if let Some(tag) = etag {
                request = request.header("If-Match", tag);
            }
            request.call().map_err(|_| io::Error::other("audio request failed"))
        });
        Self::new(fetch, allowed, cancelled)
    }

    fn new(fetch: Fetch, allowed: Allowed, cancelled: Arc<AtomicBool>) -> io::Result<Self> {
        let access = Access { allowed, cancelled };
        let chunk = load(&fetch, &access, 0, None)?;
        Ok(Self { access, fetch, position: 0, chunk })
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
            self.chunk = load(&self.fetch, &self.access, start, Some(&self.chunk))?;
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

    fn first(tag: &str) -> Response<Body> {
        response(&format!("bytes 0-{}/{}", CHUNK - 1, CHUNK + 2), CHUNK, vec![1; CHUNK as usize], tag)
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
            let fetch = ranges(self.audio.clone(), self.requests.clone());
            Ok(Box::new(StreamReader::new(fetch, Arc::new(|| true), Arc::default())?))
        }
    }

    fn play(audio: Vec<u8>, extension: String) -> u64 {
        let requests = Arc::new(AtomicUsize::new(0));
        let source = Arc::new(Ranges { audio: audio.into(), extension, requests: requests.clone() });
        let sink = NullSink::new(48000);
        let frames = sink.frames();
        let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
        engine.play_from(vec![Track::new(1, "").with_stream(source)], Duration::from_secs(1), false);
        loop {
            match events.recv_timeout(Duration::from_secs(30)).unwrap() {
                Event::TrackError { error, .. } | Event::SeekFailed { error, .. } => panic!("{error:?}"),
                Event::QueueEnded => break,
                _ => {}
            }
        }
        drop(engine);
        assert!(requests.load(Ordering::Relaxed) >= 2);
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
    #[ignore = "requires a local track larger than 256 KiB and longer than one second"]
    fn real_audio_through_ranges() {
        let path = std::path::PathBuf::from(std::env::var_os("HONEYAMP_RANGE_TRACK").unwrap());
        assert!(play(std::fs::read(&path).unwrap(), path.extension().unwrap().to_string_lossy().into_owned()) > 0);
    }
}
