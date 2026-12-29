use std::io::{self, Cursor, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::decode::TrackDecoder;
use crate::output::NullSink;
use crate::{DecodeError, Engine, EngineConfig, Event, MediaSource, PlaybackSpeed, StreamSource, Track, TrackId};

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
struct Ramp(AtomicUsize);

impl StreamSource for Ramp {
    fn extension(&self) -> &'static str {
        "wav"
    }

    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        // Two seconds of mono PCM at 8 kHz, each sample equal to its frame number.
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(32_036_u32.to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        bytes.extend(8_000_u32.to_le_bytes());
        bytes.extend(16_000_u32.to_le_bytes());
        bytes.extend(b"\x02\0\x10\0data");
        bytes.extend(32_000_u32.to_le_bytes());
        bytes.extend((0..16_000_i16).flat_map(i16::to_le_bytes));
        Ok(Box::new(Cursor::new(bytes)))
    }
}

#[test]
fn seek_and_restart_use_the_stream_even_with_a_different_display_extension() {
    let source = Arc::new(Ramp::default());
    let track = Track::new(1, "display.ape").with_stream(source.clone());
    let mut decoder = TrackDecoder::open_track(&track, &Arc::default()).unwrap();
    assert_eq!(decoder.info().frames, Some(16_000));
    let mut samples = Vec::new();
    for frame in [12_345, 631, 0] {
        assert_eq!(decoder.seek(frame).unwrap(), frame);
        assert!(decoder.next_block(&mut samples).unwrap());
        assert_eq!(samples[0], frame as f32 / 32768.0);
    }
    assert!(source.0.load(Ordering::Relaxed) >= 2);
}

#[derive(Debug)]
struct Unavailable;

impl StreamSource for Unavailable {
    fn extension(&self) -> &'static str {
        "wav"
    }

    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[test]
fn streams_play_through_the_engine_and_skip_a_failed_preopen() {
    let sink = NullSink::new(8000);
    let frames = sink.frames();
    let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
    let source = Arc::new(Ramp::default());
    engine.play(vec![
        Track::new(1, "first").with_stream(source.clone()),
        Track::new(2, "second").with_stream(Arc::new(Unavailable)),
        Track::new(3, "third").with_stream(source.clone()),
    ]);
    let mut finished = Vec::new();
    let mut errors = Vec::new();
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackFinished { id } => finished.push(id.0),
            Event::TrackError { id, path, error } => errors.push((id, path, error)),
            Event::QueueEnded => break,
            _ => {}
        }
    }
    assert_eq!(finished, [1, 3]);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].0, TrackId(2));
    assert_eq!(errors[0].1.to_str(), Some("second"));
    assert!(matches!(errors[0].2, DecodeError::Io { kind: io::ErrorKind::PermissionDenied, .. }));
    assert_eq!(source.0.load(Ordering::Relaxed), 2);
    drop(engine);
    assert_eq!(frames.load(Ordering::Relaxed), 32_000);
}

#[derive(Debug)]
struct Waiting(mpsc::Sender<Arc<AtomicBool>>);

impl StreamSource for Waiting {
    fn extension(&self) -> &'static str {
        "wav"
    }

    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        unreachable!()
    }

    fn open_cancellable(&self, cancelled: Arc<AtomicBool>) -> io::Result<Box<dyn MediaSource>> {
        self.0.send(cancelled.clone()).unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while !cancelled.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(io::ErrorKind::Interrupted.into())
    }
}

#[test]
fn limited_stream_retries_once_without_consuming_the_successor() {
    for failures in [1, 2] {
        let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(8000)).unwrap();
        let source = Arc::new(Limited { failures, attempts: AtomicUsize::new(0) });
        let next = Arc::new(Ramp::default());
        let start = Instant::now();
        engine.play(vec![
            Track::new(1, "limited").with_stream(source.clone()),
            Track::new(2, "next").with_stream(next.clone()),
        ]);
        let mut notices = Vec::new();
        loop {
            match events.recv_timeout(TIMEOUT).unwrap() {
                Event::StreamLimited { id, retrying, .. } => {
                    assert_eq!(id, TrackId(1));
                    notices.push(retrying);
                    if !retrying {
                        break;
                    }
                }
                Event::TrackStarted { id, .. } => {
                    assert_eq!(id, TrackId(1));
                    assert_eq!(failures, 1);
                    break;
                }
                Event::TrackError { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        assert!(start.elapsed() >= Duration::from_millis(80));
        if failures == 2 {
            assert_eq!(notices, [true, false]);
            assert_eq!(engine.state(), super::PlaybackState::Paused);
            assert_eq!(next.0.load(Ordering::Relaxed), 0);
        } else {
            assert_eq!(notices, [true]);
        }
        assert_eq!(source.attempts.load(Ordering::Relaxed), 2);
    }
}

#[derive(Debug)]
struct Limited {
    failures: usize,
    attempts: AtomicUsize,
}

impl StreamSource for Limited {
    fn extension(&self) -> &'static str {
        "wav"
    }

    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        if self.attempts.fetch_add(1, Ordering::Relaxed) < self.failures {
            return Err(io::Error::other(DecodeError::RateLimited {
                delay: Duration::from_millis(80),
                message: "limited".into(),
            }));
        }
        Ramp::default().open()
    }
}

#[test]
fn pause_holds_the_retry_until_resume_and_stop_discards_it() {
    for stop in [false, true] {
        let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(8000)).unwrap();
        let source = Arc::new(Limited { failures: 1, attempts: AtomicUsize::new(0) });
        engine.play(vec![Track::new(1, "limited").with_stream(source.clone())]);
        while !matches!(events.recv_timeout(TIMEOUT).unwrap(), Event::StreamLimited { .. }) {}
        if stop {
            engine.stop();
        } else {
            engine.pause();
        }
        engine.sync();
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(source.attempts.load(Ordering::Relaxed), 1);
        if !stop {
            engine.resume();
            while !matches!(events.recv_timeout(TIMEOUT).unwrap(), Event::TrackStarted { .. }) {}
            assert_eq!(source.attempts.load(Ordering::Relaxed), 2);
        }
    }
}

#[test]
fn replacing_a_throttled_stream_cancels_the_retry() {
    let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(8000)).unwrap();
    let source = Arc::new(Limited { failures: 1, attempts: AtomicUsize::new(0) });
    engine.play(vec![Track::new(1, "limited").with_stream(source.clone())]);
    while !matches!(events.recv_timeout(TIMEOUT).unwrap(), Event::StreamLimited { .. }) {}
    engine.play(vec![Track::new(2, "chosen").with_stream(Arc::new(Ramp::default()))]);
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackStarted { id, .. } => assert_eq!(id, TrackId(2)),
            Event::QueueEnded => break,
            Event::TrackError { error, .. } => panic!("{error}"),
            _ => {}
        }
    }
    assert_eq!(source.attempts.load(Ordering::Relaxed), 1);
}

struct OpenAttempt {
    id: u64,
    started: Instant,
    cancelled: Arc<AtomicBool>,
    release: mpsc::Sender<()>,
}

#[derive(Debug)]
struct GatedStream {
    id: u64,
    opened: mpsc::Sender<OpenAttempt>,
}

impl StreamSource for GatedStream {
    fn extension(&self) -> &'static str {
        "wav"
    }

    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        unreachable!()
    }

    fn open_cancellable(&self, cancelled: Arc<AtomicBool>) -> io::Result<Box<dyn MediaSource>> {
        let started = Instant::now();
        let (release, wait) = mpsc::channel();
        self.opened.send(OpenAttempt { id: self.id, started, cancelled: cancelled.clone(), release }).unwrap();
        if wait.recv_timeout(TIMEOUT).is_err() || cancelled.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ramp::default().open()
    }
}

#[test]
fn rapid_replacements_open_only_the_first_and_last_stream() {
    let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(8000)).unwrap();
    let (started, opened) = mpsc::channel();
    let play = |id| {
        let source = GatedStream { id, opened: started.clone() };
        engine.play(vec![Track::new(id, "stream").with_stream(Arc::new(source))]);
    };
    play(1);
    let first = opened.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(first.id, 1);
    // Keep the first open in flight until the engine has handled every replacement.
    for id in 2..=6 {
        play(id);
        engine.sync();
    }
    let submitted = Instant::now();
    play(7);
    engine.sync();
    assert!(first.cancelled.load(Ordering::Acquire));
    first.release.send(()).unwrap();

    let last = opened.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(last.id, 7);
    // Measure the debounce at the source, before decoding or event delivery can add delay.
    assert!(last.started.duration_since(submitted) >= Duration::from_millis(150));
    last.release.send(()).unwrap();
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackError { error, .. } => panic!("{error}"),
            Event::TrackStarted { id, .. } => {
                assert_eq!(id, TrackId(7));
                break;
            }
            _ => {}
        }
    }
    assert_eq!(opened.try_iter().count(), 0);
}

#[test]
fn stop_interrupts_an_open_without_reporting_a_track_error() {
    let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(8000)).unwrap();
    let (started, opened) = mpsc::channel();
    engine.play(vec![Track::new(1, "waiting").with_stream(Arc::new(Waiting(started)))]);
    let cancelled = opened.recv_timeout(TIMEOUT).unwrap();
    engine.stop();
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackError { error, .. } => panic!("{error}"),
            Event::Stopped => {
                assert!(cancelled.load(Ordering::Acquire));
                break;
            }
            _ => {}
        }
    }
}

#[test]
fn pause_and_skip_during_open_leave_the_next_stream_untouched_until_resume() {
    let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(8000)).unwrap();
    let (started, opened) = mpsc::channel();
    let second = Arc::new(Ramp::default());
    engine.play(vec![
        Track::new(1, "waiting").with_stream(Arc::new(Waiting(started))),
        Track::new(2, "next").with_stream(second.clone()),
    ]);
    let cancelled = opened.recv_timeout(TIMEOUT).unwrap();
    engine.pause();
    engine.next();
    engine.sync();
    assert!(cancelled.load(Ordering::Acquire));
    assert_eq!(second.0.load(Ordering::Relaxed), 0);
    assert_eq!(engine.state(), super::PlaybackState::Paused);
    engine.resume();
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackError { error, .. } => panic!("{error}"),
            Event::TrackStarted { id, .. } => {
                assert_eq!(id, TrackId(2));
                break;
            }
            _ => {}
        }
    }
}

#[test]
fn paused_restore_defers_remote_open_and_seeks_when_resumed() {
    let sink = NullSink::new(8000);
    let frames = sink.frames();
    let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
    let source = Arc::new(Ramp::default());
    engine.play_from(vec![Track::new(1, "first").with_stream(source.clone())], Duration::from_secs(1), true);
    engine.sync();
    assert_eq!(source.0.load(Ordering::Relaxed), 0);
    engine.resume();
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackError { error, .. } | Event::SeekFailed { error, .. } => panic!("{error}"),
            Event::QueueEnded => break,
            _ => {}
        }
    }
    drop(engine);
    assert_eq!(frames.load(Ordering::Relaxed), 8000);
}

#[test]
fn speed_edits_preserve_a_pending_remote_restore_until_resume() {
    let sink = NullSink::new(8000);
    let frames = sink.frames();
    let (engine, events) = Engine::with_channel(EngineConfig::default(), sink).unwrap();
    let source = Arc::new(Ramp::default());
    engine.play_from(vec![Track::new(1, "first").with_stream(source.clone())], Duration::from_millis(500), true);
    engine.sync();
    engine.set_speed(PlaybackSpeed::linked(0.75)).unwrap();
    engine.set_speed(PlaybackSpeed::linked(1.5)).unwrap();
    engine.sync();
    assert_eq!(source.0.load(Ordering::Relaxed), 0);
    assert_eq!(engine.state(), super::PlaybackState::Paused);
    engine.resume();
    let mut started = 0;
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackStarted { .. } => started += 1,
            Event::TrackError { error, .. } | Event::SeekFailed { error, .. } => panic!("{error}"),
            Event::QueueEnded => break,
            _ => {}
        }
    }
    drop(engine);
    assert_eq!(started, 1);
    assert_eq!(frames.load(Ordering::Relaxed), 8000);
}

#[test]
fn a_slow_successor_neither_opens_on_paused_restore_nor_holds_up_local_audio() {
    let path = std::env::temp_dir().join(format!("honeyamp-local-{}.wav", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    let mut bytes = Vec::new();
    Ramp::default().open().unwrap().read_to_end(&mut bytes).unwrap();
    file.write_all(&bytes).unwrap();
    drop(file);
    let config = EngineConfig { buffer: Duration::from_millis(100), ..EngineConfig::default() };
    let (engine, events) = Engine::with_channel(config, NullSink::new(8000)).unwrap();
    let (started, opened) = mpsc::channel();
    engine.play_from(
        vec![Track::new(1, &path), Track::new(2, "waiting").with_stream(Arc::new(Waiting(started)))],
        Duration::ZERO,
        true,
    );
    engine.sync();
    assert!(opened.try_recv().is_err());
    engine.resume();
    let cancelled = opened.recv_timeout(TIMEOUT).unwrap();
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackError { error, .. } => panic!("{error}"),
            Event::TrackFinished { id: TrackId(1) } => break,
            _ => {}
        }
    }
    assert!(!cancelled.load(Ordering::Acquire));
    drop(engine);
    assert!(cancelled.load(Ordering::Acquire));
    std::fs::remove_file(path).unwrap();
}

#[derive(Debug)]
struct Revoked;

impl StreamSource for Revoked {
    fn extension(&self) -> &'static str {
        "wav"
    }

    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        Ramp::default().open()
    }

    fn check_access(&self) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[test]
fn access_is_checked_again_after_a_successful_open() {
    let (engine, events) = Engine::with_channel(EngineConfig::default(), NullSink::new(8000)).unwrap();
    engine.play(vec![Track::new(1, "denied").with_stream(Arc::new(Revoked))]);
    loop {
        match events.recv_timeout(TIMEOUT).unwrap() {
            Event::TrackStarted { .. } | Event::QueueEnded => panic!("missing permission error"),
            Event::TrackError { error, .. } => {
                assert!(matches!(error, DecodeError::Io { kind: io::ErrorKind::PermissionDenied, .. }));
                break;
            }
            _ => {}
        }
    }
}
