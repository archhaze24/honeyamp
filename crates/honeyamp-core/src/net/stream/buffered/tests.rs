use super::super::playback_tests::tone;
use super::*;
use crate::media_cache::{CacheKind, MediaCache};
use std::time::Instant;

const URL: &str = "https://audio.example.org/song";
const TIMEOUT: Duration = Duration::from_secs(8);

impl Buffer {
    pub(in crate::net) fn tone(
        url: &str,
        allowed: Allowed,
        cancelled: Arc<AtomicBool>,
        targets: &Targets,
    ) -> io::Result<Arc<Self>> {
        Self::open_with(url, Access { allowed, cancelled }, targets.cache.as_ref(), |_| {
            Ok(reply(tone(10), "private, max-age=60"))
        })
    }

    pub(in crate::net) fn long_tone(
        url: &str,
        allowed: Allowed,
        cancelled: Arc<AtomicBool>,
        targets: &Targets,
    ) -> io::Result<Arc<Self>> {
        Self::open_with(url, Access { allowed, cancelled }, targets.cache.as_ref(), |_| {
            // Pad the first ten seconds of mono PCM lazily to keep the fixture small.
            let size = 96_000_u32 * 700;
            let mut wav = tone(10);
            wav[4..8].copy_from_slice(&(size + 36).to_le_bytes());
            wav[40..44].copy_from_slice(&size.to_le_bytes());
            let length = u64::from(size) + 44;
            let tail = io::repeat(0).take(length - wav.len() as u64);
            let body = Body::builder().reader(io::Cursor::new(wav).chain(tail));
            Ok(Response::builder().header("content-length", length).body(body).unwrap())
        })
    }
}

fn access() -> Access {
    Access { allowed: Arc::new(|| true), cancelled: Arc::default() }
}

fn reply(audio: Vec<u8>, policy: &str) -> Response<Body> {
    Response::builder()
        .header("content-length", audio.len())
        .header("cache-control", policy)
        .body(Body::builder().data(audio))
        .unwrap()
}

fn open(response: Response<Body>, cache: &RangeCache) -> Arc<Buffer> {
    Buffer::open_with(URL, access(), Some(cache), |_| Ok(response)).unwrap()
}

#[test]
fn one_get_plays_and_rewinds_the_prefix_before_the_tail_arrives() {
    // The analysis cursor blocks in the network layer. Rewinding playback must
    // use only the bytes already in memory, even with no Content-Length.
    let root = tempfile::tempdir().unwrap();
    let cache = (MediaCache::new(root.path(), 1).audio, [2; 32]);
    let (asked, wait) = std::sync::mpsc::channel();
    let (resume, next) = std::sync::mpsc::channel();
    struct Tail(std::sync::mpsc::Sender<()>, Mutex<std::sync::mpsc::Receiver<()>>, &'static [u8]);
    impl Read for Tail {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.2.len() == 4 {
                self.0.send(()).unwrap();
                self.1.get_mut().unwrap().recv_timeout(TIMEOUT).unwrap();
            }
            self.2.read(out)
        }
    }
    let body = Body::builder().reader(b"start".as_slice().chain(Tail(asked, Mutex::new(next), b"tail")));
    let response = Response::builder().header("transfer-encoding", "chunked").body(body).unwrap();
    let buffer = open(response, &cache);
    let mut player = buffer.clone().reader().unwrap();
    assert!(!player.is_seekable());
    assert_eq!(player.byte_len(), None);
    let mut bytes = [0; 5];
    player.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"start");
    assert_eq!(buffer.check_seek(1), Err(DecodeError::NotBuffered));
    buffer.decoded_to(100);
    buffer.check_seek(99).unwrap();
    assert_eq!(buffer.check_seek(101), Err(DecodeError::NotBuffered));
    let bg = buffer.clone();
    let work = std::thread::spawn(move || {
        let mut tail = [0; 4];
        let n = bg.read_at(5, &mut tail, Some(&AtomicBool::new(false))).unwrap();
        assert_eq!(&tail[..n], b"tail");
    });
    wait.recv_timeout(TIMEOUT).unwrap();
    buffer.clone().reader().unwrap().read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"start");
    assert_eq!(player.seek(SeekFrom::Start(0)).unwrap_err().kind(), ErrorKind::Unsupported);
    resume.send(()).unwrap();
    work.join().unwrap();
    // A chunk without a length is incomplete until EOF.
    assert!(!buffer.is_complete());
    let mut tail = vec![];
    player.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, b"tail");
    assert!(player.is_seekable());
    assert_eq!(player.byte_len(), Some(9));
    assert_eq!(player.seek(SeekFrom::End(-2)).unwrap(), 7);
    player.read_exact(&mut bytes[..2]).unwrap();
    assert_eq!(&bytes[..2], b"il");
    buffer.access.cancelled.store(true, Ordering::Release);
    assert_eq!(player.read(&mut bytes).unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert_eq!(player.rewind().unwrap_err().kind(), ErrorKind::PermissionDenied);
}

#[test]
fn buffered_writes_do_not_compete_across_profiles() {
    use std::sync::mpsc;

    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = Slot::new(&(MediaCache::new(a.path(), 1).audio, [1; 32]), URL).unwrap();
    let second = Slot::new(&(MediaCache::new(b.path(), 1).audio, [1; 32]), URL).unwrap();
    let mut bytes = (unix_now() + 60).to_le_bytes().to_vec();
    bytes.extend(tone(1));
    let bytes = Arc::new(bytes);

    // Hold one write in the first profile and fill its one waiting slot.
    let (started, writing) = mpsc::channel();
    let (release, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let blocked = Access {
        allowed: Arc::new(move || {
            let _ = started.send(());
            let _ = wait.lock().unwrap().recv_timeout(TIMEOUT);
            false
        }),
        cancelled: Arc::default(),
    };
    first.save(bytes.clone(), &blocked);
    writing.recv_timeout(TIMEOUT).unwrap();
    first.save(bytes.clone(), &blocked);

    let (checked, check) = mpsc::channel();
    second.save(bytes, &Access { allowed: Arc::new(move || checked.send(()).is_ok()), cancelled: Arc::default() });
    check.recv_timeout(TIMEOUT).expect("another profile discarded the write");
    drop(release);
    let deadline = Instant::now() + TIMEOUT;
    while second.load().is_none() {
        assert!(Instant::now() < deadline, "the second profile never saved its recording");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn replay_requires_a_complete_decoded_response_and_the_original_grant() {
    let root = tempfile::tempdir().unwrap();
    let media = MediaCache::new(root.path(), 1);
    let scope = (media.audio.clone(), [1; 32]);
    let bytes = tone(3);
    let buffer = open(reply(bytes.clone(), "private, max-age=60"), &scope);
    let mut cursor = buffer.clone().reader().unwrap();
    cursor.read_exact(&mut [0; 16]).unwrap();
    assert!(!buffer.is_complete());
    let entry = EntryId(7);
    let wave = buffer.clone().analyse("wav", entry, Arc::default()).unwrap();
    assert_eq!(wave.entry, entry);
    assert_eq!(wave.rms.len(), 1024);
    assert!(wave.rms.iter().all(|v| v.is_finite() && *v > 0.01));
    assert!(buffer.is_complete());
    let slot = Slot::new(&scope, URL).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while slot.load().is_none() {
        assert!(Instant::now() < deadline, "complete audio was not saved");
        std::thread::sleep(Duration::from_millis(10));
    }
    let consent = Arc::new(AtomicBool::new(true));
    let current = consent.clone();
    let grant = Access { allowed: Arc::new(move || current.load(Ordering::Acquire)), cancelled: Arc::default() };
    let second = Buffer::open_with(URL, grant.clone(), Some(&scope), |_| panic!("unexpected GET")).unwrap();
    assert!(second.is_complete());
    let mut cached = second.reader().unwrap();
    let mut got = vec![];
    cached.read_to_end(&mut got).unwrap();
    assert_eq!(got, bytes);
    assert!(Slot::new(&scope, "https://audio.example.org/other").unwrap().load().is_none());
    assert!(Slot::new(&(media.audio.clone(), [8; 32]), URL).unwrap().load().is_none());
    consent.store(false, Ordering::Release);
    assert_eq!(cached.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert!(Buffer::open_with(URL, grant, Some(&scope), |_| panic!()).is_err());
    media.clear(CacheKind::Audio).unwrap();
    assert!(slot.load().is_none());
}

#[test]
fn no_store_or_no_space_keeps_only_the_live_playback() {
    for (gib, directive) in
        [(0, "max-age=300"), (1, "no-store"), (1, "no-cache"), (1, "must-revalidate"), (1, "max-age=0")]
    {
        let root = tempfile::tempdir().unwrap();
        let media = MediaCache::new(root.path(), gib);
        let scope = (media.audio.clone(), [1; 32]);
        let buffer = open(reply(b"hello".to_vec(), directive), &scope);
        assert!(!buffer.can_analyse());
        let mut cursor = buffer.clone().reader().unwrap();
        cursor.read_exact(&mut [0; 5]).unwrap();
        buffer.decoded_to(3);
        buffer.check_seek(1).unwrap();
        assert!(buffer.is_complete());
        assert!(!buffer.state.lock().unwrap().saved);
        cursor.rewind().unwrap();
        assert_eq!(cursor.read(&mut [0; 5]).unwrap(), 5);
        assert_eq!(media.usage().unwrap().audio_bytes, 0);
    }
}

fn interrupted_tone() -> Response<Body> {
    let mut wav = tone(3);
    let length = wav.len();
    wav.truncate(length / 3);
    Response::builder()
        .header("content-length", length)
        .header("cache-control", "max-age=300")
        .body(Body::builder().data(wav))
        .unwrap()
}

#[test]
fn a_truncated_single_get_never_finishes_the_track() {
    use honeyamp_audio::{Engine, EngineConfig, Event, StreamSource, Track, output::NullSink};

    #[derive(Debug)]
    struct Song {
        buffered: bool,
    }

    impl StreamSource for Song {
        fn extension(&self) -> &str {
            "wav"
        }

        fn open(&self) -> io::Result<Box<dyn MediaSource>> {
            assert!(!self.buffered);
            Ok(Box::new(sequential::Reader::from_response(interrupted_tone(), access())?))
        }

        fn open_buffer(&self, cancelled: Arc<AtomicBool>) -> io::Result<Option<Arc<dyn StreamBuffer>>> {
            if !self.buffered {
                return Ok(None);
            }
            let buffer = Buffer::open_with(URL, Access { cancelled, ..access() }, None, |_| Ok(interrupted_tone()))?;
            Ok(Some(buffer))
        }
    }

    for buffered in [false, true] {
        let sink = NullSink::new(48000);
        let frames = sink.frames();
        let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
        engine.play_from(vec![Track::new(1, "").with_stream(Arc::new(Song { buffered }))], Duration::ZERO, false);
        let mut failed = false;
        loop {
            match events.recv_timeout(TIMEOUT).unwrap() {
                Event::TrackError { error, .. } => {
                    assert!(matches!(error, DecodeError::Io { kind: ErrorKind::ConnectionAborted, .. }), "{error}");
                    failed = true;
                }
                Event::TrackFinished { .. } => panic!("truncated audio reported as complete, buffered={buffered}"),
                Event::QueueEnded => break,
                _ => {}
            }
        }
        drop(engine);
        assert!(failed && frames.load(Ordering::Relaxed) > 0);
    }
}

#[test]
fn a_short_response_or_a_non_audio_body_cannot_be_replayed() {
    let root = tempfile::tempdir().unwrap();
    let media = MediaCache::new(root.path(), 1);
    let scope = (media.audio.clone(), [1; 32]);
    let buffer = open(interrupted_tone(), &scope);
    assert!(buffer.clone().analyse("wav", EntryId(1), Arc::default()).is_none());
    assert!(buffer.decoded.load(Ordering::Acquire) > 0);
    let err = buffer.clone().reader().unwrap().read_to_end(&mut vec![]).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::ConnectionAborted);
    assert!(!buffer.is_complete());
    assert!(!buffer.state.lock().unwrap().saved);
    let buffer = open(reply(b"<html>Error</html>".to_vec(), "max-age=60"), &scope);
    assert!(buffer.clone().analyse("mp3", EntryId(1), Arc::default()).is_none());
    assert!(!buffer.state.lock().unwrap().saved);
    assert_eq!(media.usage().unwrap().audio_bytes, 0);
}

#[test]
fn clearing_or_disabling_the_cache_cancels_analysis_but_not_playback() {
    for clear in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let media = MediaCache::new(root.path(), 1);
        let scope = (media.audio.clone(), [1; 32]);
        let buffer = open(reply(vec![1; 1024], "max-age=300"), &scope);
        assert!(buffer.can_analyse());
        if clear {
            media.clear(CacheKind::Audio).unwrap();
        } else {
            media.set_limit(0);
            media.set_limit(1);
        }
        let err = buffer.read_at(0, &mut [0], Some(&AtomicBool::new(false))).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::ConnectionAborted);
        let mut out = vec![];
        buffer.clone().reader().unwrap().read_to_end(&mut out).unwrap();
        buffer.decoded_to(1024);
        assert!(!buffer.can_analyse());
        assert_eq!(out, vec![1; 1024]);
        assert!(buffer.is_complete());
        assert!(!buffer.slot.as_ref().unwrap().current(1024));
    }
}

#[test]
fn large_responses_continue_on_the_same_reader_without_retaining_bytes() {
    let root = tempfile::tempdir().unwrap();
    let scope = (MediaCache::new(root.path(), 1).audio, [2; 32]);
    let response = Response::builder().header("content-length", LIMIT + 1).body(Body::builder().data(b"abc")).unwrap();
    let buffer = open(response, &scope);
    assert!(!buffer.can_analyse());
    let mut player = buffer.clone().reader().unwrap();
    let mut bytes = [0; 3];
    player.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"abc");
    assert_eq!(buffer.state.lock().unwrap().len(), 0);
    buffer.decoded_to(10);
    assert_eq!(buffer.check_seek(1), Err(DecodeError::BufferLimit));
    assert_eq!(player.read(&mut bytes).unwrap_err().kind(), ErrorKind::ConnectionAborted);
    assert!(!buffer.is_complete());
    assert!(!buffer.state.lock().unwrap().saved);
}

#[test]
fn expiration_uses_the_shorter_of_age_date_and_expires() {
    let now = 784111807; // 08:50:07 GMT. The response is 30 s old despite Age: 20.
    let mut response = Response::builder()
        .header("cache-control", "private, max-age=90")
        .header("age", "20")
        .header("date", "Sun, 06 Nov 1994 08:49:37 GMT")
        .body(())
        .unwrap();
    assert_eq!(cache::expiry(response.headers(), now, false), Some(now + 60));
    response.headers_mut().insert("expires", "Sun, 06 Nov 1994 08:50:17 GMT".parse().unwrap());
    assert_eq!(cache::expiry(response.headers(), now, false), Some(now + 10));
    response.headers_mut().insert("vary", "*".parse().unwrap());
    assert_eq!(cache::expiry(response.headers(), now, false), None);
}

// A finite MP3 may have no length and no seek table. Check actual decoder
// positions, including a rewind after it has already decoded the last block.
fn exercise_player(bytes: Vec<u8>, extension: &'static str, fits_in_output: bool) {
    use honeyamp_audio::{DecodeError, Engine, EngineConfig, Event, StreamSource, Track, output::NullSink};
    use std::sync::atomic::AtomicUsize;

    #[derive(Debug)]
    struct Song {
        bytes: Vec<u8>,
        extension: &'static str,
        requests: AtomicUsize,
    }

    impl StreamSource for Song {
        fn extension(&self) -> &str {
            self.extension
        }
        fn open(&self) -> io::Result<Box<dyn MediaSource>> {
            panic!("opened a second, independent reader")
        }
        fn open_buffer(&self, cancelled: Arc<AtomicBool>) -> io::Result<Option<Arc<dyn StreamBuffer>>> {
            let buffer = Buffer::open_with(URL, Access { cancelled, ..access() }, None, |_| {
                self.requests.fetch_add(1, Ordering::Relaxed);
                Ok(Response::new(Body::builder().data(self.bytes.clone())))
            })?;
            Ok(Some(buffer))
        }
    }

    let song = Arc::new(Song { bytes, extension, requests: AtomicUsize::default() });
    let buffer = Duration::from_secs(if fits_in_output { 3 } else { 1 });
    let config = EngineConfig { buffer, ramp: Duration::ZERO, ..Default::default() };
    let (engine, events) = Engine::with_channel(config, NullSink::paced(48000, 1.0)).unwrap();
    let track = || Track::new(1, "").with_stream(song.clone());
    let skip = Duration::from_secs(8);
    engine.play_from(vec![track()], if fits_in_output { Duration::ZERO } else { skip }, false);
    let next = || loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackError { error, .. } => panic!("{error:?}"),
            event @ (Event::SeekFailed { .. } | Event::Seeked { .. } | Event::QueueEnded) => break event,
            _ => {}
        }
    };
    if !fits_in_output {
        assert!(matches!(next(), Event::SeekFailed { error: DecodeError::NotBuffered, .. }));
    }
    let until = Instant::now() + TIMEOUT;
    while engine.position().is_none_or(|p| p.time() < Duration::from_millis(100)) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.pause();
    engine.sync();
    if !fits_in_output {
        let before = engine.position().unwrap();
        engine.seek(skip);
        assert!(matches!(next(), Event::SeekFailed { error: DecodeError::NotBuffered, .. }));
        assert_eq!(engine.position().unwrap().frame, before.frame);
    }
    for millis in [0, 60, 10] {
        let target = Duration::from_millis(millis);
        engine.seek(target);
        assert!(matches!(next(),Event::Seeked {position,..} if position==target));
        assert_eq!(engine.position().unwrap().time(), target);
    }
    engine.resume();
    let until = Instant::now() + TIMEOUT;
    while engine.position().is_none_or(|p| p.time() < Duration::from_millis(60)) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(song.requests.load(Ordering::Relaxed), 1);
}

#[test]
fn a_seek_outside_the_buffer_leaves_the_decoder_and_position_intact() {
    exercise_player(tone(10), "wav", false);
}

#[test]
fn rewind_after_decoding_the_last_block_reuses_the_uncached_response() {
    // The decoder can finish before the output has played even half a song.
    exercise_player(tone(1), "wav", true);
}

#[test]
#[ignore = "requires a local MP3 longer than eight seconds and larger than the read-ahead buffer"]
fn a_buffered_mp3_seeks_within_a_single_response() {
    let path = std::env::var_os("HONEYAMP_RANGE_TRACK").unwrap();
    exercise_player(std::fs::read(path).unwrap(), "mp3", false);
}
