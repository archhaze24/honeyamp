//! Tests of the transport: seeking, pausing, skipping, changing the queue, the position and
//! the events, and what happens when the output device changes.
//!
//! The engine plays into an output that the test pulls from, a chosen number of frames at a
//! time, so every command lands at a known frame. The ramps are switched off where samples are
//! compared, which makes every comparison exact.

use crate::common;

use std::path::PathBuf;
use std::time::Duration;

use common::harness::{PullHandle, drain, events_until, finished, pull_engine, pull_engine_with, started, tracks};
use common::{Encoder, cuts, encode, encode_tracks, pcm_to_f32, signal_pcm};
use honeyamp_audio::output::StreamState;
use honeyamp_audio::{
    DeviceChange, Engine, EngineConfig, Event, OutputDelay, OutputError, PlaybackState, Track, TrackId,
};

const RATE: u32 = 44_100;

/// The test signal as three FLAC tracks, with the uncut signal as the engine should play it.
struct Album {
    files: Vec<PathBuf>,
    /// The uncut signal, interleaved.
    audio: Vec<f32>,
    /// First frame of the second and of the third track.
    a: usize,
    b: usize,
    frames: usize,
}

impl Album {
    fn new(name: &str) -> Self {
        let dir = common::test_dir(name);
        let source = signal_pcm(RATE, 16);
        let files = encode_tracks(&dir, RATE, 16, &source, Encoder::Flac);
        let frames = source.len() / 2;
        let [a, b] = cuts(frames);
        Self { files, audio: pcm_to_f32(&source, 16), a, b, frames }
    }

    fn queue(&self) -> Vec<Track> {
        tracks(&self.files, None)
    }

    /// Frames `from..to` of the uncut signal.
    fn slice(&self, from: usize, to: usize) -> &[f32] {
        &self.audio[from * 2..to * 2]
    }

    /// Track `number` (1 to 3) on its own.
    fn track(&self, number: usize) -> &[f32] {
        let bounds = [0, self.a, self.b, self.frames];
        self.slice(bounds[number - 1], bounds[number])
    }
}

fn position(engine: &Engine) -> (u64, u64) {
    let position = engine.position().expect("a position");
    (position.id.0, position.frame)
}

/// Commands are asynchronous: wait until the engine has acted on them, then take the events.
fn settle(engine: &Engine, events: &std::sync::mpsc::Receiver<Event>) -> Vec<Event> {
    engine.sync();
    drain(events)
}

// ---------------------------------------------------------------------------------------------
// Position and events
// ---------------------------------------------------------------------------------------------

#[test]
fn position_and_events_follow_what_is_heard() {
    require_tools!("flac");
    let album = Album::new("transport_position");
    let (engine, events, mut output) = pull_engine(RATE);
    assert_eq!(engine.position(), None);

    engine.play(album.queue());
    let seen = settle(&engine, &events);
    assert!(matches!(&seen[0], Event::OutputOpened { info } if info.sample_rate == RATE));
    assert!(matches!(&seen[1], Event::TrackStarted { id: TrackId(1), info } if info.frames == Some(album.a as u64)));
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Playing);
    assert_eq!(position(&engine), (1, 0));

    let mut heard = output.pull_exact(1000);
    assert_eq!(position(&engine), (1, 1000));
    let at = engine.position().unwrap();
    assert_eq!(at.sample_rate, RATE);
    assert_eq!(at.frames, Some(album.a as u64));
    assert_eq!(at.time(), Duration::from_nanos((1000 * 1_000_000_000u64).div_ceil(u64::from(RATE))));

    // Up to ten frames before the first boundary: the engine has long decoded past it, but
    // what counts is what was played.
    heard.extend(output.pull_exact(album.a - 1010));
    assert_eq!(position(&engine), (1, album.a as u64 - 10));
    assert!(settle(&engine, &events).is_empty());

    // Across the boundary.
    heard.extend(output.pull_exact(15));
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::TrackFinished { id: TrackId(1) }, Event::TrackStarted { id: TrackId(2), .. }]));
    assert_eq!(position(&engine), (2, 5));

    heard.extend(output.pull_exact(album.b - album.a));
    assert_eq!(position(&engine), (3, 5));
    assert_eq!(engine.position().unwrap().frames, Some((album.frames - album.b) as u64));

    heard.extend(output.pull_to_end());
    let seen = settle(&engine, &events);
    assert_eq!(finished(&seen), [2, 3]);
    assert!(matches!(seen.last(), Some(Event::QueueEnded)));
    assert_eq!(engine.position(), None);
    assert_eq!(engine.state(), PlaybackState::Stopped);
    assert!(heard == album.audio, "the stream is not the uncut signal");
    assert_eq!(engine.underruns(), 0);
}

#[test]
fn position_is_in_track_frames_when_the_output_resamples() {
    require_tools!("flac");
    let album = Album::new("transport_position_resampled");
    let (engine, events, mut output) = pull_engine(48_000);
    engine.play(album.queue());
    settle(&engine, &events);

    // 48 000 output frames are one second, which is 44 100 frames of the track.
    output.pull_exact(48_000);
    assert_eq!(position(&engine), (1, 44_100));
    assert_eq!(engine.position().unwrap().time(), Duration::from_secs(1));

    // The second track starts at the first output frame at or after its exact start.
    let boundary = (album.a * 160).div_ceil(147);
    output.pull_exact(boundary - 48_000 - 1);
    assert_eq!(position(&engine).0, 1);
    assert!(settle(&engine, &events).is_empty());
    output.pull_exact(1);
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [2]);
    assert_eq!(position(&engine), (2, 0));
    output.pull_exact(160 * 10);
    assert_eq!(position(&engine), (2, 1470));
}

// ---------------------------------------------------------------------------------------------
// Seeking
// ---------------------------------------------------------------------------------------------

/// Play one file and seek around in it; after every seek the stream must be what a decode
/// from the start gives at that position.
fn seek_through_the_engine(encoder: Encoder, tolerance: f32) {
    let rate = if encoder == Encoder::Opus { 48_000 } else { RATE };
    let dir = common::test_dir(&format!("transport_seek_{encoder:?}"));
    let source = signal_pcm(rate, 16);
    let file = encode(&dir, "track", rate, 16, &source[..rate as usize * 2 * 12 + 2 * 321], encoder);
    let (_, reference) = common::decode_all(&file);
    let total = reference.len() / 2;

    let (engine, events, mut output) = pull_engine(rate);
    engine.play(vec![Track::new(7, &file)]);
    settle(&engine, &events);
    let start = output.pull_exact(5000);
    assert!(common::max_abs_diff(&start, &reference[..10_000]) <= tolerance);

    let mut worst = 0.0f32;
    for target in [200_000usize, 1, 99_999, 0, total - 30_000, 48_000, 311, total / 2 + 1] {
        engine.seek_to_frame(target as u64);
        let seen = settle(&engine, &events);
        let expected_time = Duration::from_nanos((target as u128 * 1_000_000_000).div_ceil(u128::from(rate)) as u64);
        assert!(
            matches!(seen[..], [Event::Seeked { id: TrackId(7), position, request: None }] if position == expected_time),
            "seek to {target}: {seen:?}"
        );
        // The position is the target at once, before a single frame of it was played.
        assert_eq!(position(&engine), (7, target as u64));
        let heard = output.pull_exact(20_000);
        let diff = common::max_abs_diff(&heard, &reference[target * 2..(target + 20_000) * 2]);
        assert!(diff <= tolerance, "{encoder:?}: after a seek to {target} the stream differs by {diff:e}");
        worst = worst.max(diff);
        assert_eq!(position(&engine), (7, target as u64 + 20_000));
    }
    eprintln!("{encoder:?}: largest difference after a seek {worst:.3e}");

    // A position read as a time and handed back to a seek lands on the very same frame.
    let here = engine.position().expect("a position");
    engine.seek(here.time());
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Seeked { position, .. }] if position == here.time()), "{seen:?}");
    assert_eq!(position(&engine), (7, here.frame));

    // By time, and from there to the end of the track: nothing is missing at the end either.
    engine.seek(Duration::from_secs(11));
    settle(&engine, &events);
    let from = rate as usize * 11;
    let tail = output.pull_to_end();
    assert_eq!(tail.len(), (total - from) * 2);
    assert!(common::max_abs_diff(&tail, &reference[from * 2..]) <= tolerance);
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::TrackFinished { id: TrackId(7) }, Event::QueueEnded]), "{seen:?}");
    assert_eq!(engine.underruns(), 0);
}

#[test]
fn seeking_is_sample_accurate_for_flac() {
    require_tools!("flac");
    seek_through_the_engine(Encoder::Flac, 0.0);
}

#[test]
fn seeking_is_sample_accurate_for_mp3() {
    require_tools!("lame");
    seek_through_the_engine(Encoder::Mp3, 0.0);
}

#[test]
fn seeking_is_sample_accurate_for_opus() {
    require_tools!("opusenc");
    // The Opus decoder is brought to the state of a decode from the start by a second of
    // pre-roll; what is left is far below the 24th bit.
    seek_through_the_engine(Encoder::Opus, 1.0e-6);
}

#[test]
fn targeted_seeks_cannot_cross_a_gapless_boundary_during_output_delay() {
    require_tools!("flac");
    let album = Album::new("transport_targeted_seek");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.set_output_delay(OutputDelay::Fixed { ms: 100 });
    engine.play(album.queue());
    settle(&engine, &events);

    // The device has taken 1000 frames of track 2, but the listener still hears track 1.
    output.pull_exact(album.a + 1000);
    assert_eq!(started(&settle(&engine, &events)), [2]);
    let audible = position(&engine);
    assert_eq!(audible.0, 1);
    engine.seek_for(TrackId(1), Duration::from_secs(1));
    engine.seek_by_millis_for(TrackId(1), 100);
    assert!(settle(&engine, &events).is_empty());
    assert_eq!(position(&engine), audible);
    assert!(output.pull_exact(4410) == album.slice(album.a + 1000, album.a + 5410));
    assert_eq!(position(&engine), (2, 1000));

    engine.seek_for(TrackId(2), Duration::from_millis(500));
    engine.seek_by_millis_for(TrackId(2), -100);
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Seeked { id: TrackId(2), .. }, Event::Seeked { id: TrackId(2), .. }]));
    assert_eq!(position(&engine), (2, 17_640));
    assert!(output.pull_exact(1000) == album.slice(album.a + 17_640, album.a + 18_640));
}

#[test]
fn stale_seeks_leave_a_pending_stream_open_alone() {
    use honeyamp_audio::{MediaSource, StreamSource};
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};

    #[derive(Debug)]
    struct Waiting(mpsc::Sender<(Arc<AtomicBool>, mpsc::Sender<()>)>);

    impl StreamSource for Waiting {
        fn extension(&self) -> &str {
            "wav"
        }

        fn open(&self) -> io::Result<Box<dyn MediaSource>> {
            unreachable!()
        }

        fn open_cancellable(&self, cancelled: Arc<AtomicBool>) -> io::Result<Box<dyn MediaSource>> {
            let (release, wait) = mpsc::channel();
            self.0.send((cancelled, release)).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(10));
            Err(io::ErrorKind::Interrupted.into())
        }
    }

    let (engine, events, _output) = pull_engine(RATE);
    let (started, opened) = mpsc::channel();
    let current = TrackId((1 << 48) | 1);
    engine.play(vec![Track::new(current.0, "pending").with_stream(Arc::new(Waiting(started)))]);
    let (cancelled, release) = opened.recv_timeout(Duration::from_secs(10)).unwrap();
    settle(&engine, &events);
    assert!(engine.position().is_none());
    engine.seek_for(TrackId(1), Duration::from_secs(2));
    engine.seek_by_millis_for(TrackId(1), 100);
    assert!(settle(&engine, &events).is_empty());
    assert!(!cancelled.load(Ordering::Acquire));

    // Only the matching request changes the queued start and cancels this open.
    engine.seek_for(current, Duration::from_secs(1));
    assert!(settle(&engine, &events).is_empty());
    assert!(cancelled.load(Ordering::Acquire));
    engine.stop();
    drop(release);
}

#[test]
fn replacing_a_queue_during_the_last_ramp_never_plays_a_discarded_track() {
    let dir = common::test_dir("flush_before_successor");
    let file = |name: &str, level: i32| {
        let path = dir.join(name);
        common::write_wav_pcm(&path, RATE, 2, 16, &[level, -level].repeat(5000)).unwrap();
        path
    };
    let silent = file("silence.wav", 0);
    let loud = file("loud.wav", 16_384);
    let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
    for left in [882, 881, 200, 1] {
        let (engine, events, mut output) = pull_engine_with(RATE, config.clone());
        engine.play(vec![Track::new(1, &silent), Track::new(2, &loud)]);
        engine.sync();
        assert!(output.pull_exact(5000 - left).iter().all(|&x| x == 0.));
        engine.play_from(vec![Track::new(3, &silent)], Duration::ZERO, false);
        engine.sync();
        let audio = output.pull_to_end();
        assert!(audio.iter().all(|&x| x == 0.), "discarded audio with {left} frames left");
        assert_eq!(audio.len(), 2 * (5000 + left));
        let seen = settle(&engine, &events);
        assert_eq!(started(&seen), [1, 3]);
        assert_eq!(finished(&seen), [3]);
        assert_eq!(engine.underruns(), 0);
    }
}

#[test]
fn a_seek_near_the_end_fits_its_fade_in_the_remaining_frames() {
    let dir = common::test_dir("short_seek_fade");
    let current = dir.join("current.wav");
    let queued = dir.join("next.wav");
    common::write_wav_pcm(&current, RATE, 2, 16, &[16_384, -8192].repeat(5000)).unwrap();
    common::write_wav_pcm(&queued, RATE, 2, 16, &[-16_384, 8192].repeat(5000)).unwrap();
    for left in [881, 450, 154] {
        let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
        let (engine, events, mut output) = pull_engine_with(RATE, config);
        engine.play(vec![Track::new(1, &current), Track::new(2, &queued)]);
        engine.sync();
        output.pull_exact(5000 - left);
        engine.seek_to_frame(0);
        engine.sync();
        let mut fade = output.pull_exact(left / 2);
        fade.extend(output.pull_exact(left - left / 2));
        for (i, pair) in fade.as_chunks::<2>().0.iter().enumerate() {
            let t = (left - i - 1) as f32 / left as f32;
            let expected = 0.5 * t * t * (3.0 - 2.0 * t);
            assert!((pair[0] - expected).abs() < 1e-6, "fade {left} frame {i}: {} vs {expected}", pair[0]);
            assert_eq!(pair[1], -0.5 * pair[0]);
        }
        let audio = output.pull_to_end();
        assert_eq!(audio.len(), 20_000);
        assert!(audio[..10_000].iter().step_by(2).all(|&x| x >= 0.0));
        assert_eq!(finished(&settle(&engine, &events)), [1, 2]);
    }
}

#[test]
fn replacing_a_track_in_the_last_millisecond_has_no_full_scale_step() {
    let dir = common::test_dir("flush_last_sample");
    let file = |name: &str, level: i32| {
        let path = dir.join(name);
        common::write_wav_pcm(&path, RATE, 2, 16, &[level, -level].repeat(5000)).unwrap();
        path
    };
    let current = file("current.wav", 16_384);
    let queued = file("unwanted.wav", -16_384);
    let silent = file("silence.wav", 0);
    for left in [1, 23, 44] {
        let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
        let (engine, events, mut output) = pull_engine_with(RATE, config);
        engine.play(vec![Track::new(1, &current), Track::new(2, &queued)]);
        engine.sync();
        output.pull_exact(5000 - left);
        engine.play_from(vec![Track::new(3, &silent)], Duration::ZERO, false);
        engine.sync();

        // End a callback exactly at the join and another during the release.
        let mut audio = vec![0.5, -0.5];
        audio.extend(output.pull_exact(left));
        audio.extend(output.pull_exact(17));
        audio.extend(output.pull_to_end());
        assert_eq!(audio.len(), 2 * (5000 + left + 1));
        for window in audio.as_chunks::<2>().0.windows(2) {
            let [a, b] = window[1];
            assert_eq!(a, -b);
            assert!(a >= 0. && a <= window[0][0]);
            assert!(window[0][0] - a < 0.01, "step with {left} frames before the join: {window:?}");
        }
        assert!(audio[2 * 120..].iter().all(|&x| x == 0.));
        assert_eq!(finished(&settle(&engine, &events)), [3]);
    }
}

#[test]
fn a_seek_past_the_end_moves_on_to_the_next_track() {
    require_tools!("flac");
    let album = Album::new("transport_seek_end");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    output.pull_exact(100);

    engine.seek(Duration::from_secs(3600));
    engine.sync();
    let heard = output.pull_exact(1000);
    assert!(heard == album.track(2)[..2000], "the next track must start at its first frame");
    let seen = settle(&engine, &events);
    assert!(matches!(seen[0], Event::Seeked { id: TrackId(1), .. }));
    // Not played to its end: reported as skipped, at its end, so that it is not counted as
    // a full play.
    assert!(finished(&seen).is_empty(), "{seen:?}");
    let end = Duration::from_nanos((album.a as u64 * 1_000_000_000).div_ceil(u64::from(RATE)));
    assert!(
        seen.iter().any(|event| matches!(event, Event::TrackSkipped { id: TrackId(1), position } if *position == end)),
        "{seen:?}"
    );
    assert_eq!(started(&seen), [2]);

    // A session restored past the end of its track does the same.
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play_from(album.queue(), Duration::from_secs(3600), false);
    let mut seen = settle(&engine, &events);
    assert!(output.pull_exact(1000) == album.track(2)[..2000]);
    seen.extend(settle(&engine, &events));
    assert!(finished(&seen).is_empty(), "{seen:?}");
    assert!(seen.iter().any(|event| matches!(event, Event::TrackSkipped { id: TrackId(1), .. })), "{seen:?}");
    assert_eq!(started(&seen), [1, 2]);

    // When the tracks behind the current one were already in the stream, a seek back takes
    // them out again and plays them later, from their start.
    let (engine, events, mut output) = pull_engine(RATE);
    let short = common::test_dir("transport_seek_end_short");
    let source = signal_pcm(RATE, 16);
    let first = encode(&short, "first", RATE, 16, &source[..2 * 30_000], Encoder::Flac);
    engine.play(vec![Track::new(1, &first), Track::new(2, &album.files[1])]);
    settle(&engine, &events);
    output.pull_exact(20_000);
    engine.seek_to_frame(10_000);
    settle(&engine, &events);
    let heard = output.pull_exact(20_000 + 500);
    assert!(heard[..40_000] == album.audio[20_000..60_000]);
    assert!(heard[40_000..] == album.track(2)[..1000]);
    let seen = settle(&engine, &events);
    assert_eq!(finished(&seen), [1]);
    assert_eq!(started(&seen), [2]);
}

#[test]
fn a_failed_seek_leaves_playback_alone() {
    require_tools!("flac");
    let album = Album::new("transport_seek_failed");
    let dir = common::test_dir("transport_seek_failed_copy");
    let copy = dir.join("copy.flac");
    std::fs::copy(&album.files[0], &copy).unwrap();
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![Track::new(1, &copy), Track::new(2, &album.files[1])]);
    settle(&engine, &events);
    // Play until the first track is decoded to its end and the second one is being decoded,
    // then take the first file away: a seek in it has to open it again.
    let mut heard = output.pull_exact(album.a - 20_000);
    engine.sync();
    std::fs::remove_file(&copy).unwrap();
    let failed = engine.seek_for(TrackId(1), Duration::from_millis(5));
    let seen = settle(&engine, &events);
    assert!(
        matches!(seen[..], [Event::SeekFailed { id: TrackId(1), request: Some(request), .. }] if request == failed),
        "{seen:?}"
    );
    // Go beyond the buffered prefix of the second track, which still needs its decoder.
    heard.extend(output.pull_to_end());
    assert_eq!(heard.len() / 2, album.b);
    assert!(heard == album.slice(0, album.b), "the stream was disturbed by the failed seek");
    let seen = settle(&engine, &events);
    assert_eq!(finished(&seen), [1, 2]);
    assert!(matches!(seen.last(), Some(Event::QueueEnded)));
}

// ---------------------------------------------------------------------------------------------
// Pause and resume
// ---------------------------------------------------------------------------------------------

#[test]
fn pause_and_resume_lose_and_repeat_nothing() {
    require_tools!("flac");
    let album = Album::new("transport_pause");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);

    let mut heard = output.pull_exact(3333);
    for pause_after in [1usize, 4096, 50_000, 7] {
        engine.pause();
        // Pausing acts on the output at once, before the engine thread has even seen it.
        assert_eq!(output.pull(1000), (Vec::new(), StreamState::Paused));
        let seen = settle(&engine, &events);
        assert!(matches!(seen[..], [Event::Paused]), "{seen:?}");
        assert_eq!(engine.state(), PlaybackState::Paused);
        let at = position(&engine);
        assert_eq!(output.pull(1000), (Vec::new(), StreamState::Paused));
        assert_eq!(position(&engine), at, "the position must stand still while paused");

        engine.resume();
        let seen = settle(&engine, &events);
        assert!(matches!(seen[..], [Event::Resumed]), "{seen:?}");
        assert_eq!(engine.state(), PlaybackState::Playing);
        heard.extend(output.pull_exact(pause_after));
    }
    // Repeated commands change nothing.
    engine.resume();
    engine.pause();
    engine.pause();
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Paused, Event::Resumed]), "{seen:?}");

    heard.extend(output.pull_to_end());
    assert_eq!(heard.len(), album.audio.len());
    assert!(heard == album.audio, "pausing changed the stream");
    assert_eq!(engine.underruns(), 0);
}

#[test]
fn pause_fade_reports_the_last_frame_once_even_at_a_buffer_boundary() {
    require_tools!("flac");
    let album = Album::new("pause_fade");
    let config = EngineConfig::default();
    let ramp = (config.ramp.as_secs_f64() * f64::from(RATE)).round() as usize;
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    engine.play(album.queue());
    settle(&engine, &events);
    output.pull_exact(10_000);

    engine.pause();
    assert!(matches!(settle(&engine, &events)[..], [Event::Paused]));
    output.pull_exact(ramp - 1);
    assert!(settle(&engine, &events).is_empty());
    output.pull_exact(1);
    assert!(matches!(settle(&engine, &events)[..], [Event::PauseFaded]));
    assert_eq!(position(&engine), (1, (10_000 + ramp) as u64));
    assert_eq!(output.pull(64), (Vec::new(), StreamState::Paused));
    assert!(settle(&engine, &events).is_empty());

    engine.resume();
    settle(&engine, &events);
    output.pull_exact(ramp);
    engine.pause();
    settle(&engine, &events);
    output.pull_exact(ramp / 2);
    engine.resume();
    assert!(matches!(settle(&engine, &events)[..], [Event::Resumed]));
    output.pull_exact(ramp);
    assert!(settle(&engine, &events).is_empty());
}

#[test]
fn pause_seek_skip_and_stop_are_ramped() {
    require_tools!("flac");
    let album = Album::new("transport_ramps");
    let config = EngineConfig::default();
    let ramp = (config.ramp.as_secs_f64() * f64::from(RATE)).round() as usize;
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    engine.play(album.queue());
    settle(&engine, &events);
    let exact = output.pull_exact(10_000);
    assert!(exact == album.audio[..20_000], "playback from the start of a track must not be ramped");

    // The gain the engine applied, frame by frame, measured against the untouched signal.
    // Of the two channels the one that is further from zero gives the better measurement.
    let gains = |heard: &[f32], reference: &[f32]| -> Vec<f32> {
        let frames = heard.as_chunks::<2>().0.iter().zip(reference.as_chunks::<2>().0);
        frames.map(|(h, r)| if r[0].abs() >= r[1].abs() { h[0] / r[0] } else { h[1] / r[1] }).collect()
    };
    let falls = |gains: &[f32]| gains.windows(2).all(|w| w[1] <= w[0] + 1e-4) && gains[gains.len() - 1].abs() < 1e-6;
    let rises =
        |gains: &[f32]| gains.windows(2).all(|w| w[1] >= w[0] - 1e-4) && (gains[gains.len() - 1] - 1.0).abs() < 1e-6;

    // Pause: the stream fades to silence over the ramp, and not one frame is dropped.
    engine.pause();
    let (fade_out, state) = output.pull(5000);
    assert_eq!((fade_out.len() / 2, state), (ramp, StreamState::Paused));
    assert!(falls(&gains(&fade_out, album.slice(10_000, 10_000 + ramp))));
    engine.resume();
    engine.sync();
    let fade_in = output.pull_exact(ramp + 100);
    let from = 10_000 + ramp;
    assert!(rises(&gains(&fade_in[..ramp * 2], album.slice(from, from + ramp))));
    assert!(fade_in[ramp * 2..] == *album.slice(from + ramp, from + ramp + 100));

    // Seek: what was playing fades out, then the target fades in.
    let at = from + ramp + 100;
    engine.seek_to_frame(100_000);
    engine.sync();
    let heard = output.pull_exact(2 * ramp + 100);
    assert!(falls(&gains(&heard[..ramp * 2], album.slice(at, at + ramp))));
    assert!(rises(&gains(&heard[ramp * 2..ramp * 4], album.slice(100_000, 100_000 + ramp))));
    assert!(heard[ramp * 4..] == *album.slice(100_000 + ramp, 100_000 + ramp + 100));

    // Skip: the old track fades out, the next one starts untouched with its first frame.
    // After a seek the engine can only refill the buffer once the output has dropped the stale
    // audio, and the pull above took everything there was. Waiting for the refill leaves audio
    // to fade out; without it the next track would be ramped in instead.
    let at = 100_000 + ramp + 100;
    engine.sync();
    engine.next();
    engine.sync();
    let heard = output.pull_exact(ramp + 100);
    assert!(falls(&gains(&heard[..ramp * 2], album.slice(at, at + ramp))));
    assert!(heard[ramp * 2..] == album.track(2)[..200]);

    // Stop: a fade to silence, and the end of the stream.
    engine.sync();
    engine.stop();
    engine.sync();
    let (heard, state) = output.pull(5000);
    assert_eq!((heard.len() / 2, state), (ramp, StreamState::Ended));
    assert!(falls(&gains(&heard, &album.track(2)[200..200 + ramp * 2])));
    // No step anywhere was larger than a smooth ramp makes it.
    assert_eq!(engine.underruns(), 0);
    let seen = settle(&engine, &events);
    assert!(matches!(seen.last(), Some(Event::Stopped)), "{seen:?}");
}

// ---------------------------------------------------------------------------------------------
// Changing the queue
// ---------------------------------------------------------------------------------------------

#[test]
fn the_upcoming_tracks_can_be_replaced_while_one_plays() {
    require_tools!("flac");
    let album = Album::new("transport_upcoming");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    let mut heard = output.pull_exact(12_345);

    // The same file again under another id, then the third track.
    engine.set_upcoming(vec![Track::new(10, &album.files[0]), Track::new(11, &album.files[2])]);
    engine.append(vec![Track::new(12, &album.files[1])]);
    assert!(settle(&engine, &events).is_empty(), "replacing what is upcoming is not an event");
    heard.extend(output.pull_to_end());
    let mut expected = album.track(1).to_vec();
    expected.extend_from_slice(album.track(1));
    expected.extend_from_slice(album.track(3));
    expected.extend_from_slice(album.track(2));
    assert!(heard == expected);
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [10, 11, 12]);
    assert_eq!(finished(&seen), [1, 10, 11, 12]);
    assert!(matches!(seen.last(), Some(Event::QueueEnded)));
}

#[test]
fn replacing_a_next_track_that_is_already_buffered_does_not_touch_the_playing_one() {
    require_tools!("flac");
    let album = Album::new("transport_upcoming_late");
    let dir = common::test_dir("transport_upcoming_late_short");
    let source = signal_pcm(RATE, 16);
    // One second: with two seconds decoded ahead, the next track is in the stream long
    // before this one has played.
    let short_frames = 44_100usize;
    let short = encode(&dir, "short", RATE, 16, &source[..short_frames * 2], Encoder::Flac);
    let short_audio = &album.audio[..short_frames * 2];

    for sink_rate in [RATE, 48_000] {
        // What the engine plays for the final queue when it is given from the start.
        let (engine, events, mut output) = pull_engine(sink_rate);
        engine.play(vec![Track::new(1, &short), Track::new(3, &album.files[2])]);
        settle(&engine, &events);
        let one_pass = output.pull_to_end();
        drop(engine);

        let boundary = (short_frames * sink_rate as usize).div_ceil(RATE as usize);
        let (engine, events, mut output) = pull_engine(sink_rate);
        engine.play(vec![Track::new(1, &short), Track::new(2, &album.files[1])]);
        settle(&engine, &events);
        let mut heard = output.pull_exact(1000);
        // Twice in a row, and then cleared and filled again, all before the boundary.
        engine.set_upcoming(vec![Track::new(8, &album.files[0])]);
        engine.sync();
        heard.extend(output.pull_exact(1000));
        engine.set_upcoming(Vec::new());
        engine.set_upcoming(vec![Track::new(3, &album.files[2])]);
        engine.sync();
        heard.extend(output.pull_to_end());

        // Everything comes out exactly as if the final queue had been given from the start,
        // also when the output resamples: one resampler session runs through the boundary.
        assert_eq!(heard.len(), one_pass.len(), "{sink_rate} Hz");
        assert!(heard == one_pass, "{sink_rate} Hz: the stream differs from a one-pass playback");
        if sink_rate == RATE {
            assert!(heard[..boundary * 2] == *short_audio);
        }
        let seen = settle(&engine, &events);
        assert_eq!(started(&seen), [3], "the replaced tracks must never be announced");
        assert_eq!(finished(&seen), [1, 3]);
        assert_eq!(engine.underruns(), 0);
    }
}

#[test]
fn the_next_file_is_opened_before_the_current_one_ends() {
    require_tools!("flac");
    let album = Album::new("transport_preopen");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    // Two seconds are decoded ahead, and the next file is opened five seconds before the end
    // of the current one: after this much of the first track, the second one is open.
    let mut heard = output.pull_exact(album.a - 6 * RATE as usize);
    engine.sync();
    // An open file stays readable after it was deleted: if it was opened ahead, it plays.
    std::fs::remove_file(&album.files[1]).unwrap();
    heard.extend(output.pull_to_end());
    assert!(heard == album.audio, "the second track did not play from the file opened ahead");
    let seen = settle(&engine, &events);
    assert!(!seen.iter().any(|event| matches!(event, Event::TrackError { .. })), "{seen:?}");
    assert_eq!(finished(&seen), [1, 2, 3]);
}

#[test]
fn a_queue_cleared_and_filled_again_before_the_boundary_stays_gapless() {
    // Clearing the upcoming tracks lets the engine announce the end of the stream. Tracks
    // queued afterwards take it back, also when their audio can only be pushed once playback
    // has passed the dropped audio that still fills the buffer.
    require_tools!("flac");
    let album = Album::new("transport_upcoming_refilled");
    let dir = common::test_dir("transport_upcoming_refilled_short");
    let source = signal_pcm(RATE, 16);
    // Short enough that playback reaches its end while the buffer is still more than half full
    // of the dropped next track, so the engine is not woken to push more before that.
    let short_frames = 30_000usize;
    let short = encode(&dir, "short", RATE, 16, &source[..short_frames * 2], Encoder::Flac);
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![Track::new(1, &short), Track::new(2, &album.files[1])]);
    settle(&engine, &events);
    let mut heard = output.pull_exact(1000);
    // Let the engine top the buffer up, so that not a frame of the new track fits in.
    engine.sync();
    engine.set_upcoming(Vec::new());
    engine.sync();
    engine.set_upcoming(vec![Track::new(3, &album.files[2])]);
    engine.sync();
    heard.extend(output.pull_to_end());
    let mut expected = album.audio[..short_frames * 2].to_vec();
    expected.extend_from_slice(album.track(3));
    assert_eq!(heard.len(), expected.len());
    assert!(heard == expected);
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [3]);
    assert_eq!(finished(&seen), [1, 3]);
}

#[test]
fn a_next_track_that_is_about_to_sound_is_not_replaced() {
    require_tools!("flac");
    let album = Album::new("transport_upcoming_too_late");
    let dir = common::test_dir("transport_upcoming_too_late_short");
    let source = signal_pcm(RATE, 16);
    let short = encode(&dir, "short", RATE, 16, &source[..2 * 20_000], Encoder::Flac);
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![Track::new(1, &short), Track::new(2, &album.files[1])]);
    settle(&engine, &events);
    // A hundred frames before the boundary no output could act on a cut any more.
    let mut heard = output.pull_exact(19_900);
    engine.set_upcoming(vec![Track::new(3, &album.files[2])]);
    engine.sync();
    heard.extend(output.pull_to_end());
    let mut expected = album.audio[..40_000].to_vec();
    expected.extend_from_slice(album.track(2));
    expected.extend_from_slice(album.track(3));
    assert!(heard == expected);
    assert_eq!(started(&settle(&engine, &events)), [2, 3]);
}

#[test]
fn a_next_track_named_again_by_the_new_list_is_not_played_twice() {
    require_tools!("flac");
    let album = Album::new("transport_upcoming_named_again");
    let dir = common::test_dir("transport_upcoming_named_again_short");
    let source = signal_pcm(RATE, 16);
    let short = encode(&dir, "short", RATE, 16, &source[..2 * 20_000], Encoder::Flac);
    // About to sound (inside the quarter second that counts as current), and buffered but
    // further away: either way a list that starts with the next track keeps it once.
    for played in [19_900, 1_000] {
        let (engine, events, mut output) = pull_engine(RATE);
        engine.play(vec![Track::new(1, &short), Track::new(2, &album.files[1])]);
        settle(&engine, &events);
        let mut heard = output.pull_exact(played);
        engine.set_upcoming(vec![Track::new(2, &album.files[1]), Track::new(3, &album.files[2])]);
        engine.sync();
        heard.extend(output.pull_to_end());
        let mut expected = album.audio[..40_000].to_vec();
        expected.extend_from_slice(album.track(2));
        expected.extend_from_slice(album.track(3));
        assert_eq!(heard.len(), expected.len(), "after {played} frames");
        assert!(heard == expected, "after {played} frames");
        let seen = settle(&engine, &events);
        assert_eq!(started(&seen), [2, 3], "after {played} frames");
        assert_eq!(finished(&seen), [1, 2, 3], "after {played} frames");
    }
}

#[test]
fn upcoming_tracks_set_right_after_a_play_follow_its_first_track() {
    require_tools!("flac");
    let album = Album::new("transport_upcoming_after_play");
    let (engine, events, mut output) = pull_engine(RATE);
    // No settling in between: the first track is not decoded yet when the list arrives.
    engine.play(vec![Track::new(1, &album.files[0])]);
    engine.set_upcoming(vec![Track::new(2, &album.files[1]), Track::new(3, &album.files[2])]);
    engine.sync();
    let heard = output.pull_to_end();
    assert!(heard == album.audio, "{} of {} samples", heard.len(), album.audio.len());
    assert_eq!(started(&settle(&engine, &events)), [1, 2, 3]);
}

#[test]
fn a_track_that_stays_is_not_played_again_wherever_the_new_list_names_it() {
    require_tools!("flac");
    let album = Album::new("transport_upcoming_named_later");
    let dir = common::test_dir("transport_upcoming_named_later_short");
    let source = signal_pcm(RATE, 16);
    let short = encode(&dir, "short", RATE, 16, &source[..2 * 20_000], Encoder::Flac);
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![Track::new(1, &short), Track::new(2, &album.files[1])]);
    settle(&engine, &events);
    // Track 2 is about to sound and stays; the list names it after another track, and the
    // current track too.
    let mut heard = output.pull_exact(19_900);
    engine.set_upcoming(vec![Track::new(3, &album.files[2]), Track::new(1, &short), Track::new(2, &album.files[1])]);
    engine.sync();
    heard.extend(output.pull_to_end());
    let mut expected = album.audio[..40_000].to_vec();
    expected.extend_from_slice(album.track(2));
    expected.extend_from_slice(album.track(3));
    assert!(heard == expected);
    assert_eq!(started(&settle(&engine, &events)), [2, 3]);
}

/// Play `queue` to its end in one go, as the reference for changes made on the way.
fn one_pass(rate: u32, queue: Vec<Track>) -> Vec<f32> {
    let (engine, events, mut output) = pull_engine(rate);
    engine.play(queue);
    settle(&engine, &events);
    output.pull_to_end()
}

#[test]
fn tracks_queued_in_time_play_exactly_like_a_one_pass_queue_also_when_resampled() {
    require_tools!("flac");
    let album = Album::new("transport_in_time");
    let dir = common::test_dir("transport_in_time_extra");
    let source = signal_pcm(RATE, 16);
    let short = encode(&dir, "short", RATE, 16, &source[..2 * 30_000], Encoder::Flac);
    let high_source = signal_pcm(48_000, 16);
    let high = encode(&dir, "high", 48_000, 16, &high_source[..2 * 50_000], Encoder::Flac);
    let first = || Track::new(1, &short);
    let second = || Track::new(2, &album.files[1]);
    let third = || Track::new(3, &album.files[2]);
    let other_rate = || Track::new(4, &high);

    for sink_rate in [RATE, 48_000] {
        // Appended after the end of the stream was announced, before it is heard.
        let (engine, events, mut output) = pull_engine(sink_rate);
        engine.play(vec![first()]);
        settle(&engine, &events);
        engine.append(vec![second(), third()]);
        engine.sync();
        let heard = output.pull_to_end();
        let expected = one_pass(sink_rate, vec![first(), second(), third()]);
        assert_eq!(heard.len(), expected.len(), "{sink_rate} Hz, appended");
        assert!(heard == expected, "{sink_rate} Hz, appended");
        assert_eq!(finished(&settle(&engine, &events)), [1, 2, 3]);

        // A buffered next track replaced; a track at another rate replaced by one at the
        // rate of the playing track; and the same list given again.
        for (queued, replacement) in [
            (vec![first(), second()], vec![third()]),
            (vec![first(), other_rate()], vec![third()]),
            (vec![first(), second(), other_rate()], vec![third(), other_rate()]),
            (vec![first(), second()], vec![second()]),
        ] {
            let (engine, events, mut output) = pull_engine(sink_rate);
            engine.play(queued.clone());
            settle(&engine, &events);
            let mut heard = output.pull_exact(1000);
            engine.set_upcoming(replacement.clone());
            engine.sync();
            heard.extend(output.pull_to_end());
            let mut final_queue = vec![first()];
            final_queue.extend(replacement.iter().cloned());
            let expected = one_pass(sink_rate, final_queue.clone());
            let ids: Vec<u64> = final_queue.iter().map(|track| track.id.0).collect();
            assert_eq!(heard.len(), expected.len(), "{sink_rate} Hz, {ids:?}");
            assert!(heard == expected, "{sink_rate} Hz, {ids:?}: differs from a one-pass playback");
            assert_eq!(finished(&settle(&engine, &events)), ids, "{sink_rate} Hz");
            assert_eq!(engine.underruns(), 0);
        }
    }
}

#[test]
fn skipping_and_jumping() {
    require_tools!("flac");
    let album = Album::new("transport_skip");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    output.pull_exact(22_050);

    engine.next();
    let seen = settle(&engine, &events);
    assert!(
        matches!(seen[..], [Event::TrackSkipped { id: TrackId(1), position }, Event::TrackStarted { id: TrackId(2), .. }]
            if position == Duration::from_millis(500)),
        "{seen:?}"
    );
    assert_eq!(position(&engine), (2, 0));
    assert!(output.pull_exact(500) == album.track(2)[..1000]);

    // A jump over nothing, to the track after the current one.
    engine.jump_to(TrackId(3));
    let seen = settle(&engine, &events);
    assert!(matches!(
        seen[..],
        [Event::TrackSkipped { id: TrackId(2), .. }, Event::TrackStarted { id: TrackId(3), .. }]
    ));
    assert!(output.pull_exact(500) == album.track(3)[..1000]);

    // An id that is not queued is ignored; the current one restarts.
    engine.jump_to(TrackId(99));
    assert!(settle(&engine, &events).is_empty());
    engine.jump_to(TrackId(3));
    let seen = settle(&engine, &events);
    assert!(
        matches!(seen[..], [Event::Seeked { id: TrackId(3), position, request: None }] if position.is_zero()),
        "{seen:?}"
    );
    assert!(output.pull_exact(500) == album.track(3)[..1000]);

    // Skipping the last track ends the queue.
    engine.next();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::TrackSkipped { id: TrackId(3), .. }, Event::QueueEnded]), "{seen:?}");
    assert_eq!(output.pull(100), (Vec::new(), StreamState::Ended));
    assert_eq!(engine.state(), PlaybackState::Stopped);
    engine.next();
    assert!(settle(&engine, &events).is_empty());

    // A jump over several tracks, into the part of the queue that was never opened.
    let mut long_queue = album.queue();
    long_queue.extend((0..5).map(|n| Track::new(20 + n, &album.files[(n % 3) as usize])));
    engine.play(long_queue);
    settle(&engine, &events);
    output.pull_exact(100);
    engine.jump_to(TrackId(23));
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [23]);
    assert!(output.pull_exact(500) == album.track(1)[..1000]);
}

#[test]
fn a_new_queue_replaces_everything_and_stop_clears_it() {
    require_tools!("flac");
    let album = Album::new("transport_play_stop");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    output.pull_exact(4410);

    engine.play(vec![Track::new(5, &album.files[2])]);
    let seen = settle(&engine, &events);
    assert!(
        matches!(seen[..], [Event::TrackSkipped { id: TrackId(1), position }, Event::TrackStarted { id: TrackId(5), .. }]
            if position == Duration::from_millis(100)),
        "{seen:?}"
    );
    assert!(output.pull_exact(700) == album.track(3)[..1400]);

    engine.stop();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::TrackSkipped { id: TrackId(5), .. }, Event::Stopped]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Stopped);
    assert_eq!(engine.position(), None);
    assert_eq!(output.pull(100), (Vec::new(), StreamState::Ended));
    engine.stop();
    engine.pause();
    engine.resume();
    engine.seek(Duration::from_secs(1));
    engine.next();
    assert!(settle(&engine, &events).is_empty(), "a stopped engine has nothing to do");

    // Tracks queued on a stopped engine wait for a resume.
    engine.append(album.queue());
    assert!(settle(&engine, &events).is_empty());
    assert_eq!(output.pull(100), (Vec::new(), StreamState::Ended));
    engine.resume();
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [1]);
    assert!(output.pull_to_end() == album.audio);
}

#[test]
fn tracks_appended_in_time_follow_gaplessly() {
    require_tools!("flac");
    let album = Album::new("transport_append");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![Track::new(1, &album.files[0])]);
    settle(&engine, &events);
    // The only track is decoded to its end and the stream's end is announced; then more
    // arrives while it still plays.
    let mut heard = output.pull_exact(album.a - 5000);
    engine.append(vec![Track::new(2, &album.files[1]), Track::new(3, &album.files[2])]);
    engine.sync();
    heard.extend(output.pull_to_end());
    assert!(heard == album.audio);
    let seen = settle(&engine, &events);
    assert_eq!(finished(&seen), [1, 2, 3]);
    assert_eq!(seen.iter().filter(|event| matches!(event, Event::QueueEnded)).count(), 1);
}

// ---------------------------------------------------------------------------------------------
// Starting somewhere else than at the beginning
// ---------------------------------------------------------------------------------------------

#[test]
fn a_session_is_restored_paused_at_its_position() {
    require_tools!("flac");
    let album = Album::new("transport_restore");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play_from(album.queue()[1..].to_vec(), Duration::from_secs(2), true);
    let seen = settle(&engine, &events);
    assert!(matches!(seen[0], Event::OutputOpened { .. }));
    assert!(seen.iter().any(|event| matches!(event, Event::Paused)));
    assert_eq!(started(&seen), [2]);
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert_eq!(position(&engine), (2, 88_200));
    assert_eq!(output.pull(100), (Vec::new(), StreamState::Paused));

    // Still paused: seek, and skip to the next track, which is announced although silent.
    engine.seek_to_frame(1000);
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Seeked { id: TrackId(2), .. }]), "{seen:?}");
    assert_eq!(position(&engine), (2, 1000));
    assert_eq!(output.pull(100), (Vec::new(), StreamState::Paused));

    engine.resume();
    settle(&engine, &events);
    assert!(output.pull_exact(300) == album.track(2)[2000..2600]);
    engine.pause();
    engine.sync();
    engine.next();
    let seen = settle(&engine, &events);
    assert!(matches!(
        seen[..],
        [Event::Paused, Event::TrackSkipped { .. }, Event::TrackStarted { id: TrackId(3), .. }]
    ));
    assert_eq!(position(&engine), (3, 0));
    assert_eq!(output.pull(100), (Vec::new(), StreamState::Paused));
    engine.resume();
    engine.sync();
    assert!(output.pull_to_end() == album.track(3));
}

// ---------------------------------------------------------------------------------------------
// Gain and volume
// ---------------------------------------------------------------------------------------------

#[test]
fn a_gain_change_is_smooth_in_the_playing_track_and_immediate_in_later_ones() {
    require_tools!("flac");
    let album = Album::new("transport_gain");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    let mut heard = output.pull_exact(1000);
    engine.set_gain(TrackId(1), 0.5);
    engine.set_gain(TrackId(3), 0.25);
    engine.sync();
    heard.extend(output.pull_to_end());
    assert_eq!(heard.len(), album.audio.len());

    // The gain of every frame, where the signal is large enough to measure it.
    let gain_at = |frame: usize| heard[frame * 2] / album.audio[frame * 2];
    let measurable = |frame: usize| album.audio[frame * 2].abs() > 0.05;
    let first: Vec<f32> = (0..album.a).filter(|&n| measurable(n)).map(gain_at).collect();
    assert_eq!(first[0], 1.0);
    assert!(first.windows(2).all(|w| w[1] <= w[0] + 1e-4), "the gain must only fall");
    assert!(first.windows(2).all(|w| w[0] - w[1] < 0.01), "the gain must not jump");
    assert!((first[first.len() - 1] - 0.5).abs() < 1e-6);
    // The second track is untouched, the third has its new gain from the first frame on.
    assert!(heard[album.a * 2..album.b * 2] == *album.track(2));
    assert!(heard[album.b * 2..].iter().zip(album.track(3)).all(|(h, s)| *h == *s * 0.25));
}

#[test]
fn volume_is_applied_on_the_way_out() {
    require_tools!("flac");
    let album = Album::new("transport_volume");
    let (engine, events, mut output) = pull_engine(RATE);
    assert_eq!(engine.volume(), 1.0);
    engine.play(album.queue());
    settle(&engine, &events);
    let full = output.pull_exact(1000);
    assert!(full == album.audio[..2000]);
    // No command, no waiting: the next frames pulled have the new volume.
    engine.set_volume(0.5);
    assert_eq!(engine.volume(), 0.5);
    let half = output.pull_exact(1000);
    assert!(half.iter().zip(&album.audio[2000..4000]).all(|(h, s)| *h == *s * 0.5));
}

#[test]
fn the_spectrum_tap_follows_the_output() {
    require_tools!("flac");
    let album = Album::new("transport_tap");
    let (engine, events, mut output) = pull_engine(RATE);
    let tap = engine.spectrum_tap();
    engine.play(album.queue());
    settle(&engine, &events);
    let mut window = vec![0.0f32; 512];
    // Asking is what switches the tap on.
    tap.read(&mut window);
    assert!(window.iter().all(|s| *s == 0.0));
    assert_eq!(tap.sample_rate(), RATE);
    let heard = output.pull_exact(4096);
    assert_eq!(tap.read(&mut window), 512);
    let last = &heard[(4096 - 512) * 2..];
    let expected: Vec<f32> = last.as_chunks::<2>().0.iter().map(|f| (f[0] + f[1]) * 0.5).collect();
    assert!(window == expected);
}

#[test]
fn the_position_and_the_tap_allow_for_the_output_delay() {
    require_tools!("flac");
    let album = Album::new("transport_output_delay");
    let (engine, events, mut output) = pull_engine(RATE);
    let tap = engine.spectrum_tap();
    assert_eq!(engine.output_latency(), None, "nothing is open");
    engine.play(album.queue());
    settle(&engine, &events);
    let mut window = vec![0.0f32; 4];
    tap.read(&mut window);
    let heard = output.pull_exact(20_000);
    assert_eq!(engine.output_latency(), None, "this output has not reported");
    assert_eq!(position(&engine), (1, 20_000));
    let mono = |frame: usize| (heard[frame * 2] + heard[frame * 2 + 1]) * 0.5;

    // 441 frames is 10 ms at 44.1 kHz.
    output.set_latency(441);
    assert_eq!(engine.output_latency(), Some(Duration::from_millis(10)));
    assert_eq!(engine.presentation_delay(), Duration::from_millis(10));
    assert_eq!(position(&engine), (1, 20_000 - 441));
    tap.read(&mut window);
    assert_eq!(window[3], mono(20_000 - 441 - 1), "the tap hands out what is heard");

    // Bluetooth headphones are 90 ms later than the system says.
    engine.set_output_delay(OutputDelay::Reported { correction_ms: 90 });
    assert_eq!(engine.presentation_delay(), Duration::from_millis(100));
    assert_eq!(position(&engine), (1, 20_000 - 4_410));
    tap.read(&mut window);
    assert_eq!(window[3], mono(20_000 - 4_410 - 1));

    // A correction cannot make the sound come before it was rendered.
    engine.set_output_delay(OutputDelay::Reported { correction_ms: -50 });
    assert_eq!(engine.presentation_delay(), Duration::ZERO);
    assert_eq!(position(&engine), (1, 20_000));

    // A fixed delay replaces the report; one beyond the maximum is the maximum.
    engine.set_output_delay(OutputDelay::Fixed { ms: 200 });
    assert_eq!(engine.presentation_delay(), Duration::from_millis(200));
    assert_eq!(position(&engine), (1, 20_000 - 8_820));
    engine.set_output_delay(OutputDelay::Fixed { ms: 60_000 });
    assert_eq!(engine.presentation_delay(), Duration::from_millis(u64::from(OutputDelay::MAX_MS)));

    // Across a track boundary the position names the track that is heard, not the one
    // rendered.
    engine.set_output_delay(OutputDelay::Fixed { ms: 100 });
    output.pull_exact(album.a - 20_000 + 1_000);
    assert_eq!(position(&engine), (1, album.a as u64 + 1_000 - 4_410));
    output.pull_exact(4_410);
    assert_eq!(position(&engine), (2, 1_000));

    // The delay chosen outlives a device change; the report starts over.
    engine.set_output_delay(OutputDelay::Reported { correction_ms: 30 });
    output.device_changed();
    let seen = settle(&engine, &events);
    assert!(seen.iter().any(|event| matches!(event, Event::DeviceChanged { .. })), "{seen:?}");
    output.pull_exact(1_000);
    assert_eq!(engine.output_latency(), None);
    assert_eq!(engine.presentation_delay(), Duration::from_millis(30));
    drop(engine);
}

// ---------------------------------------------------------------------------------------------
// The output device
// ---------------------------------------------------------------------------------------------

/// Pull to the end and check that the whole stream, before and after `before`, is the album.
fn rest_is_intact(album: &Album, mut heard: Vec<f32>, output: &mut PullHandle) {
    heard.extend(output.pull_to_end());
    assert_eq!(heard.len(), album.audio.len());
    assert!(heard == album.audio, "the stream did not continue where it was");
}

#[test]
fn a_device_change_moves_playback_to_the_new_device() {
    require_tools!("flac");
    let album = Album::new("transport_device_change");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    let heard = output.pull_exact(30_000);

    output.device_changed();
    let seen = settle(&engine, &events);
    assert!(matches!(&seen[..], [Event::DeviceChanged { info }] if info.sample_rate == RATE), "{seen:?}");
    assert_eq!(output.opened(), 2);
    assert_eq!(engine.state(), PlaybackState::Playing);
    assert_eq!(position(&engine), (1, 30_000));
    // The new stream continues with the very next frame, and the track is not started twice.
    rest_is_intact(&album, heard, &mut output);
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [2, 3]);
    assert_eq!(finished(&seen), [1, 2, 3]);
}

#[test]
fn a_device_change_can_pause() {
    require_tools!("flac");
    let album = Album::new("transport_device_pause");
    let config = EngineConfig {
        device_change: DeviceChange::Pause,
        ramp: Duration::ZERO,
        volume_ramp: Duration::ZERO,
        ..EngineConfig::default()
    };
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    engine.play(album.queue());
    settle(&engine, &events);
    let heard = output.pull_exact(album.a + 77);
    settle(&engine, &events);

    output.device_changed();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Paused, Event::DeviceChanged { .. }]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert_eq!(position(&engine), (2, 77));
    assert_eq!(output.pull(100), (Vec::new(), StreamState::Paused));

    // The policy can be changed while playing.
    engine.set_device_change(DeviceChange::Continue);
    engine.resume();
    engine.sync();
    let mut heard = heard;
    heard.extend(output.pull_exact(1000));
    output.device_changed();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Resumed, Event::DeviceChanged { .. }]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Playing);
    rest_is_intact(&album, heard, &mut output);
}

#[test]
fn a_reopened_output_suspends_again_while_paused() {
    let path = common::test_dir("transport_suspended_pause").join("track.wav");
    let samples: Vec<i32> = (0..16_384).collect();
    common::write_wav_pcm(&path, RATE, 2, 16, &samples).unwrap();
    let config = EngineConfig {
        idle_suspend: Duration::ZERO,
        ramp: Duration::ZERO,
        volume_ramp: Duration::ZERO,
        ..EngineConfig::default()
    };
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    engine.play(vec![Track::new(1, path)]);
    settle(&engine, &events);
    let mut heard = output.pull_exact(1000);
    engine.pause();
    settle(&engine, &events);
    output.wait_suspended();

    output.device_changed();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::DeviceChanged { .. }]), "{seen:?}");
    assert_eq!(output.opened(), 2);
    output.wait_suspended();
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert_eq!(position(&engine), (1, 1000));

    engine.resume();
    assert!(matches!(settle(&engine, &events)[..], [Event::Resumed]));
    heard.extend(output.pull_exact(1000));
    engine.pause();
    settle(&engine, &events);
    output.wait_suspended();

    // The next replacement fails. Resume must still pick up at the last frame heard.
    output.set_unavailable(true);
    output.device_changed();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::DeviceLost { error: OutputError::NoDevice }]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert_eq!(position(&engine), (1, 2000));
    output.set_unavailable(false);
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::OutputOpened { .. }, Event::Resumed]), "{seen:?}");
    heard.extend(output.pull_to_end());
    assert!(heard == pcm_to_f32(&samples, 16));
}

#[test]
fn a_reopened_output_suspends_again_after_stop() {
    let path = common::test_dir("transport_suspended_stop").join("track.wav");
    common::write_wav_pcm(&path, RATE, 2, 16, &[0; 4096]).unwrap();
    let (engine, events, output) =
        pull_engine_with(RATE, EngineConfig { idle_suspend: Duration::ZERO, ..Default::default() });
    engine.play(vec![Track::new(1, path)]);
    settle(&engine, &events);
    engine.stop();
    settle(&engine, &events);
    output.wait_suspended();

    output.stream_failed();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::DeviceChanged { .. }]), "{seen:?}");
    assert_eq!(output.opened(), 2);
    output.wait_suspended();
    assert_eq!(engine.state(), PlaybackState::Stopped);
    assert!(engine.position().is_none());
}

#[test]
fn a_device_at_another_rate_continues_at_the_same_place() {
    require_tools!("flac");
    let album = Album::new("transport_device_rate");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    output.pull_exact(44_100);

    output.set_rate(48_000);
    output.device_changed();
    let seen = settle(&engine, &events);
    assert!(matches!(&seen[..], [Event::DeviceChanged { info }] if info.sample_rate == 48_000), "{seen:?}");
    assert_eq!(position(&engine), (1, 44_100));
    assert_eq!(engine.spectrum_tap().sample_rate(), 48_000);
    // One more second, now in the new rate's frames.
    output.pull_exact(48_000);
    assert_eq!(position(&engine), (1, 88_200));
    let rest = output.pull_to_end();
    let left = album.frames - 88_200;
    assert_eq!(rest.len() / 2, (left * 160).div_ceil(147));
    assert_eq!(finished(&settle(&engine, &events)), [1, 2, 3]);
}

#[test]
fn a_lost_device_pauses_and_a_resume_brings_playback_back() {
    require_tools!("flac");
    let album = Album::new("transport_device_lost");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    let heard = output.pull_exact(12_000);

    output.set_unavailable(true);
    output.device_lost();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Paused, Event::DeviceLost { error: OutputError::NoDevice }]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert_eq!(position(&engine), (1, 12_000));

    // Still no device: resuming says so and stays paused, with the position kept.
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::DeviceLost { .. }]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert_eq!(position(&engine), (1, 12_000));
    // A seek while there is no device is remembered.
    engine.seek_to_frame(12_500);
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Seeked { id: TrackId(1), .. }]), "{seen:?}");
    assert_eq!(position(&engine), (1, 12_500));
    engine.seek_to_frame(12_000);
    settle(&engine, &events);

    output.set_unavailable(false);
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::OutputOpened { .. }, Event::Resumed]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Playing);
    rest_is_intact(&album, heard, &mut output);
    assert_eq!(started(&settle(&engine, &events)), [2, 3]);
}

/// An engine whose output is gone after 12 000 frames of the album: the current track waits,
/// and resuming has failed once.
fn engine_without_its_device(album: &Album) -> (Engine, std::sync::mpsc::Receiver<Event>, PullHandle, Vec<f32>) {
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    let heard = output.pull_exact(12_000);
    output.set_unavailable(true);
    output.device_lost();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Paused, Event::DeviceLost { .. }]), "{seen:?}");
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::DeviceLost { .. }]), "{seen:?}");
    (engine, events, output, heard)
}

#[test]
fn losing_the_current_file_while_the_device_is_gone_ends_its_listen() {
    require_tools!("flac");
    let album = Album::new("transport_device_gone_file");
    let (engine, events, mut output, _) = engine_without_its_device(&album);
    let at = engine.position().unwrap().time();
    std::fs::remove_file(&album.files[0]).unwrap();
    output.set_unavailable(false);
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(
        matches!(
            seen[..],
            [
                Event::OutputOpened { .. },
                Event::Resumed,
                Event::TrackError { id: TrackId(1), .. },
                Event::TrackSkipped { id: TrackId(1), position },
                Event::TrackStarted { id: TrackId(2), .. },
            ] if position == at
        ),
        "{seen:?}"
    );
    assert!(output.pull_to_end() == album.slice(album.a, album.frames));
    assert_eq!(finished(&settle(&engine, &events)), [2, 3]);
}

#[test]
fn transport_commands_apply_before_the_device_first_opens() {
    require_tools!("flac");
    let album = Album::new("transport_no_device_commands");
    let (engine, events, mut output) = pull_engine(RATE);
    output.set_unavailable(true);
    engine.play(album.queue());
    settle(&engine, &events);
    engine.next();
    engine.seek_to_frame(1234);
    assert!(settle(&engine, &events).is_empty());
    output.set_unavailable(false);
    engine.resume();
    assert_eq!(started(&settle(&engine, &events)), [2]);
    assert_eq!(position(&engine), (2, 1234));
    assert!(output.pull_to_end() == album.slice(album.a + 1234, album.frames));
}

#[test]
fn targeted_seeks_follow_the_current_entry_without_a_device() {
    require_tools!("flac");
    let album = Album::new("transport_targeted_no_device");
    let (engine, events, mut output, _) = engine_without_its_device(&album);
    engine.seek_for(TrackId(2), Duration::from_secs(1));
    engine.seek_by_millis_for(TrackId(2), -100);
    assert!(settle(&engine, &events).is_empty());
    assert_eq!(position(&engine), (1, 12_000));

    let absolute = engine.seek_for(TrackId(1), Duration::from_millis(500));
    let relative = engine.seek_by_millis_for(TrackId(1), -100);
    assert_ne!(absolute, relative);
    let seen = settle(&engine, &events);
    assert!(
        matches!(
            seen[..],
            [Event::Seeked { request: Some(first), .. }, Event::Seeked { request: Some(second), .. }]
                if (first, second) == (absolute, relative)
        ),
        "{seen:?}"
    );
    assert_eq!(position(&engine), (1, 17_640));

    engine.next();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::TrackSkipped { id: TrackId(1), .. }]));
    assert!(engine.position().is_none());
    engine.seek_for(TrackId(2), Duration::from_millis(200));
    let before_open = engine.seek_by_millis_for(TrackId(2), 100);
    engine.seek_for(TrackId(1), Duration::ZERO);
    engine.seek_by_millis_for(TrackId(1), -100);
    assert!(settle(&engine, &events).is_empty());
    output.set_unavailable(false);
    engine.resume();
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [2]);
    // The pending seeks collapse into a single starting position. Only the
    // request for that position should be acknowledged, before TrackStarted.
    let playback: Vec<_> =
        seen.iter().filter(|e| matches!(e, Event::Seeked { .. } | Event::TrackStarted { .. })).collect();
    assert!(
        matches!(
            playback[..],
            [Event::Seeked { id: TrackId(2), request: Some(request), position }, Event::TrackStarted { .. }]
                if *request == before_open && *position == Duration::from_millis(300)
        ),
        "{seen:?}"
    );
    assert_eq!(position(&engine), (2, 13_230));
    assert!(output.pull_exact(1000) == album.slice(album.a + 13_230, album.a + 14_230));
}

#[test]
fn upcoming_tracks_set_without_a_device_follow_the_current_track() {
    require_tools!("flac");
    let album = Album::new("transport_device_gone_upcoming");
    let (engine, events, mut output, mut heard) = engine_without_its_device(&album);
    engine.set_upcoming(vec![Track::new(1, &album.files[0]), Track::new(3, &album.files[2])]);
    let seen = settle(&engine, &events);
    assert!(seen.is_empty(), "{seen:?}");
    assert_eq!(position(&engine), (1, 12_000));

    output.set_unavailable(false);
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::OutputOpened { .. }, Event::Resumed]), "{seen:?}");
    heard.extend(output.pull_to_end());
    // The current track goes on where it was; the new list follows it, without the current
    // track that it named first.
    let mut expected = album.track(1).to_vec();
    expected.extend_from_slice(album.track(3));
    assert!(heard == expected);
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [3]);
    assert_eq!(finished(&seen), [1, 3]);
}

#[test]
fn jumping_to_the_current_track_without_a_device_restarts_it() {
    require_tools!("flac");
    let album = Album::new("transport_device_gone_jump");
    let (engine, events, mut output, _) = engine_without_its_device(&album);
    engine.jump_to(TrackId(1));
    let seen = settle(&engine, &events);
    assert!(
        matches!(seen[..], [Event::Seeked { id: TrackId(1), position: Duration::ZERO, request: None }]),
        "{seen:?}"
    );
    assert_eq!(position(&engine), (1, 0));

    output.set_unavailable(false);
    engine.resume();
    settle(&engine, &events);
    assert!(output.pull_to_end() == album.audio, "the queue must play from the start of the current track");
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [2, 3]);
    assert_eq!(finished(&seen), [1, 2, 3]);
}

#[test]
fn starting_another_track_on_a_missing_suspended_device_does_not_report_resume() {
    require_tools!("flac");
    let album = Album::new("transport_wake_lost");
    let (engine, events, mut output) =
        pull_engine_with(RATE, EngineConfig { idle_suspend: Duration::ZERO, ..Default::default() });
    engine.play_from(album.queue(), Duration::ZERO, true);
    settle(&engine, &events);
    output.wait_suspended();
    output.set_unavailable(true);
    engine.play(album.queue().into_iter().skip(1).collect());
    let seen = settle(&engine, &events);
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert!(seen.iter().any(|e| matches!(e, Event::DeviceLost { .. })), "{seen:?}");
    assert!(!seen.iter().any(|e| matches!(e, Event::Resumed | Event::Paused)), "{seen:?}");
    output.set_unavailable(false);
    engine.resume();
    let seen = settle(&engine, &events);
    assert_eq!(started(&seen), [2]);
    assert_eq!(seen.iter().filter(|e| matches!(e, Event::Resumed)).count(), 1);
    output.pull_exact(300);
    assert_eq!(position(&engine), (2, 300));
}

#[test]
fn a_session_restored_paused_without_a_device_reports_the_pause() {
    require_tools!("flac");
    let album = Album::new("transport_restore_no_device");
    let (engine, events, output) = pull_engine(RATE);
    output.set_unavailable(true);
    engine.play_from(album.queue(), Duration::from_secs(1), true);
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Paused, Event::DeviceLost { .. }]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Paused);

    // With a device it is reported the same way, after the output was opened.
    let (engine, events, _output) = pull_engine(RATE);
    engine.play_from(album.queue(), Duration::from_secs(1), true);
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::OutputOpened { .. }, Event::Paused, Event::TrackStarted { .. }]), "{seen:?}");
}

#[test]
fn a_gain_that_is_not_a_number_plays_at_unity() {
    require_tools!("flac");
    let album = Album::new("transport_gain_nan");
    let (engine, events, mut output) = pull_engine(RATE);
    let mut queue = album.queue();
    queue[0].gain = f32::NAN;
    engine.play(queue);
    settle(&engine, &events);
    let mut heard = output.pull_exact(1000);
    engine.set_gain(TrackId(1), f32::INFINITY);
    engine.set_gain(TrackId(2), f32::NEG_INFINITY);
    engine.sync();
    heard.extend(output.pull_to_end());
    assert!(heard == album.audio);
}

#[test]
fn a_failing_stream_is_reopened_a_few_times_and_then_given_up() {
    require_tools!("flac");
    let album = Album::new("transport_device_failing");
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(album.queue());
    settle(&engine, &events);
    let mut heard = output.pull_exact(5000);
    for attempt in 1..=3 {
        output.stream_failed();
        let seen = settle(&engine, &events);
        assert!(matches!(seen[..], [Event::DeviceChanged { .. }]), "attempt {attempt}: {seen:?}");
        heard.extend(output.pull_exact(1000));
    }
    output.stream_failed();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Paused, Event::DeviceLost { .. }]), "{seen:?}");
    assert_eq!(position(&engine), (1, 8000));
    // The owner can still try again.
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::OutputOpened { .. }, Event::Resumed]), "{seen:?}");
    rest_is_intact(&album, heard, &mut output);
}

#[test]
fn an_engine_without_a_device_reports_it_and_waits() {
    require_tools!("flac");
    let album = Album::new("transport_no_device");
    let (engine, events, mut output) = pull_engine(RATE);
    output.set_unavailable(true);
    engine.play(album.queue());
    let seen = settle(&engine, &events);
    assert!(matches!(seen[..], [Event::Paused, Event::DeviceLost { error: OutputError::NoDevice }]), "{seen:?}");
    assert_eq!(engine.state(), PlaybackState::Paused);
    output.set_unavailable(false);
    engine.resume();
    let seen = settle(&engine, &events);
    assert!(matches!(seen[0], Event::OutputOpened { .. }));
    assert_eq!(started(&seen), [1]);
    assert!(output.pull_to_end() == album.audio);
    events_until(&events, |event| matches!(event, Event::QueueEnded));
}
