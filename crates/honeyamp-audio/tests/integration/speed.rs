//! Check the decoder's playback clock against a device the test advances by hand.

use std::io::{self, Cursor};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use crate::common::harness::{drain, finished, pull_engine, pull_engine_with, started};
use crate::common::{self, Encoder, encode, pcm_to_f32, write_wav_pcm};
use honeyamp_audio::dsp::{DspSettings, Processor};
use honeyamp_audio::output::StreamState;
use honeyamp_audio::{
    DecodeError, Engine, EngineConfig, Event, MediaSource, PlaybackSpeed, PlaybackState, StreamBuffer, StreamSource,
    Track,
};

const RATE: u32 = 16_000;

fn track(name: &str, id: u64, rate: u32, pcm: &[i32]) -> Track {
    let path = common::test_dir(&format!("speed_{name}_{id}")).join("track.wav");
    write_wav_pcm(&path, rate, 2, 16, pcm).unwrap();
    Track::new(id, path)
}

fn tone(frames: usize) -> Vec<i32> {
    (0..frames)
        .flat_map(|i| {
            let phase = std::f64::consts::TAU * 200.0 * i as f64 / f64::from(RATE);
            let sample = (phase.sin() * 12_000.0).round() as i32;
            [sample, -sample]
        })
        .collect()
}

fn position(engine: &Engine) -> (u64, u64) {
    let position = engine.position().unwrap();
    (position.id.0, position.frame)
}

fn render(queue: Vec<Track>, rate: u32, speed: PlaybackSpeed) -> Vec<f32> {
    let (engine, _, mut output) = pull_engine(rate);
    engine.set_speed(speed).unwrap();
    engine.play(queue);
    output.pull_to_end()
}

#[test]
fn linked_and_independent_controls_change_the_right_properties() {
    let pcm = tone(RATE as usize);
    let source = track("tone", 1, RATE, &pcm);
    for (speed, hz) in [
        (PlaybackSpeed::default(), 200.0),
        (PlaybackSpeed::linked(1.25), 250.0),
        (PlaybackSpeed { tempo: 1.25, pitch_semitones: 0.0 }, 200.0),
        (PlaybackSpeed { tempo: 1.0, pitch_semitones: 12.0 }, 400.0),
        (PlaybackSpeed { tempo: 0.75, pitch_semitones: -12.0 }, 100.0),
    ] {
        let output = render(vec![source.clone()], RATE, speed);
        assert_eq!(output.len() as u64, speed.output_frames(u64::from(RATE)) * 2);
        if speed == PlaybackSpeed::default() {
            assert!(output == pcm_to_f32(&pcm, 16));
        }
        let frames = output.as_chunks::<2>().0;
        let middle = &frames[1600..frames.len() - 1600];
        let cycles = middle.windows(2).filter(|pair| pair[0][0] <= 0.0 && pair[1][0] > 0.0).count();
        let measured = cycles as f64 * f64::from(RATE) / middle.len() as f64;
        assert!((measured - hz).abs() < 3.0, "{speed:?}: {measured} Hz");
    }
}

#[test]
fn a_speed_edit_before_loading_and_a_seek_use_source_time_even_when_resampled() {
    let (engine, events, mut output) = pull_engine(24_000);
    let speed = PlaybackSpeed::linked(1.5);
    engine.set_speed(speed).unwrap();
    assert!(engine.set_speed(PlaybackSpeed::linked(f32::NAN)).is_err());
    assert_eq!(engine.speed(), speed);
    engine.play(vec![track("seek", 1, RATE, &tone(32_000))]);
    engine.sync();
    output.pull_exact(4000);
    let here = engine.position().unwrap();
    assert_eq!(here.frame, 4000);
    assert_eq!(here.time(), Duration::from_millis(250));
    assert_eq!(here.duration(), Some(Duration::from_secs(2)));
    engine.seek_by_millis(750);
    engine.sync();
    assert_eq!(position(&engine), (1, 16_000));
    assert_eq!(output.pull_to_end().len(), 16_000 * 2);
    engine.sync();
    let seen = drain(&events);
    assert_eq!(started(&seen), [1]);
    assert_eq!(finished(&seen), [1]);
    assert!(seen.iter().any(|e| matches!(e, Event::Seeked { position, .. } if *position == Duration::from_secs(1))));
}

#[test]
fn a_paused_speed_change_replaces_buffered_audio_without_losing_eq_or_advancing() {
    let (engine, events, mut output) = pull_engine(RATE);
    let settings = DspSettings { eq_enabled: true, preamp_db: -6.0, ..DspSettings::default() };
    engine.set_dsp(settings.clone()).unwrap();
    let pcm = tone(32_000);
    engine.play_from(vec![track("pause", 1, RATE, &pcm)], Duration::from_secs(1), true);
    engine.sync();
    engine.set_speed(PlaybackSpeed::linked(0.5)).unwrap();
    engine.sync();
    assert_eq!(engine.state(), PlaybackState::Paused);
    assert_eq!(output.pull(1).1, StreamState::Paused);
    assert_eq!(position(&engine), (1, 16_000));
    engine.resume();
    engine.sync();
    output.pull_exact(1600);
    assert_eq!(position(&engine), (1, 16_800));
    engine.set_speed(PlaybackSpeed::default()).unwrap();
    engine.sync();
    assert_eq!(position(&engine), (1, 16_800));
    let mut expected = pcm_to_f32(&pcm[16_800 * 2..], 16);
    Processor::new(settings.prepare(RATE).unwrap()).process(&mut expected);
    assert!(output.pull_to_end() == expected);
    engine.sync();
    let seen = drain(&events);
    assert_eq!(started(&seen), [1]);
    assert_eq!(finished(&seen), [1]);
    assert!(!seen.iter().any(|e| matches!(e, Event::Seeked { .. } | Event::TrackSkipped { .. })));
}

#[test]
fn a_gapless_split_keeps_the_same_pcm_and_moves_the_track_boundary_with_tempo() {
    let rate = 22_050;
    let speed = PlaybackSpeed { tempo: 0.82, pitch_semitones: -2.5 };
    let pcm = tone(27_321);
    let split = 10_003;
    let whole = render(vec![track("whole", 1, RATE, &pcm)], rate, speed);
    let (engine, events, mut output) = pull_engine(rate);
    engine.set_speed(speed).unwrap();
    engine.play(vec![track("split", 1, RATE, &pcm[..split * 2]), track("split", 2, RATE, &pcm[split * 2..])]);
    engine.sync();
    let resampled = (split as u64 * u64::from(rate)).div_ceil(u64::from(RATE));
    let boundary = speed.output_frames(resampled) as usize;
    let mut heard = output.pull_exact(boundary - 1);
    assert_eq!(position(&engine).0, 1);
    heard.extend(output.pull_exact(1));
    assert_eq!(position(&engine), (2, 0));
    heard.extend(output.pull_to_end());
    engine.sync();
    assert_eq!(finished(&drain(&events)), [1, 2]);
    assert_eq!(heard.len(), whole.len());
    assert_eq!(common::max_abs_diff(&heard, &whole), 0.0);
}

#[test]
fn mixed_rates_and_codec_trimming_preserve_boundaries_across_a_seek() {
    require_tools!("flac", "opusenc", "lame");
    let dir = common::test_dir("speed_mixed");
    let source = |id, rate, encoder| {
        let path = encode(&dir, &format!("track{id}"), rate, 16, &tone(rate as usize), encoder);
        Track::new(id, path)
    };
    let (engine, events, mut output) = pull_engine(24_000);
    engine.set_speed(PlaybackSpeed { tempo: 1.5, pitch_semitones: -2.0 }).unwrap();
    engine.play(vec![
        source(1, 16_000, Encoder::Flac),
        source(2, 48_000, Encoder::Opus),
        source(3, 44_100, Encoder::Mp3),
    ]);
    engine.sync();
    output.pull_exact(16_000);
    engine.sync();
    assert_eq!(position(&engine), (2, 0));
    engine.seek_to_frame(24_000);
    engine.sync();
    assert_eq!(position(&engine), (2, 24_000));
    output.pull_exact(8000);
    assert_eq!(position(&engine), (3, 0));
    assert_eq!(output.pull_to_end().len(), 16_000 * 2);
    engine.sync();
    assert_eq!(finished(&drain(&events)), [1, 2, 3]);
}

#[test]
fn replacing_upcoming_audio_restores_the_stretch_and_resampler_checkpoint() {
    let speed = PlaybackSpeed { tempo: 1.25, pitch_semitones: 5.0 };
    let first = track("rewind", 1, RATE, &tone(17_003));
    let discarded = track("rewind", 2, RATE, &[-16_384, 0].repeat(5000));
    let next = track("rewind", 3, RATE, &[4096, 12_288].repeat(5001));
    let expected = render(vec![first.clone(), next.clone()], 22_050, speed);
    let (engine, events, mut output) = pull_engine(22_050);
    engine.set_speed(speed).unwrap();
    engine.play(vec![first, discarded]);
    engine.sync();
    let mut heard = output.pull_exact(1000);
    engine.set_upcoming(vec![next]);
    engine.sync();
    heard.extend(output.pull_to_end());
    engine.sync();
    assert_eq!(finished(&drain(&events)), [1, 3]);
    assert_eq!(heard.len(), expected.len());
    assert_eq!(common::max_abs_diff(&heard, &expected), 0.0);
}

#[test]
fn live_edits_keep_the_playing_entry_even_if_the_decoder_has_already_finished_the_next_track() {
    let (engine, events, mut output) = pull_engine(RATE);
    engine.set_speed(PlaybackSpeed::linked(1.25)).unwrap();
    engine.play(vec![track("live", 1, RATE, &tone(8000)), track("live", 2, RATE, &tone(12_000))]);
    engine.sync();
    output.pull_exact(800);
    assert_eq!(position(&engine), (1, 1000));
    for tempo in [0.8, 1.0, 1.3, 1.5] {
        engine.set_speed(PlaybackSpeed { tempo, pitch_semitones: 0.0 }).unwrap();
    }
    engine.sync();
    assert_eq!(position(&engine), (1, 1000));
    assert_eq!(output.pull_to_end().len(), (19_000_usize * 2).div_ceil(3) * 2);
    engine.sync();
    let seen = drain(&events);
    assert_eq!(started(&seen), [1, 2]);
    assert_eq!(finished(&seen), [1, 2]);
    assert!(!seen.iter().any(|e| matches!(e, Event::Seeked { .. } | Event::TrackSkipped { .. })));
}

#[test]
fn repeated_speed_changes_while_paused_never_count_discarded_audio() {
    let source = tone(16_000 * 14);
    for latency in [0, 240, 2400] {
        let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
        let (engine, _, mut output) = pull_engine_with(RATE, config);
        engine.set_speed(PlaybackSpeed { tempo: 2.0, pitch_semitones: -3.0 }).unwrap();
        engine.play(vec![track("paused_edits", 1, RATE, &source)]);
        engine.sync();
        output.set_latency(latency);
        output.pull_exact(16_000);
        engine.pause();
        engine.sync();
        let (tail, state) = output.pull(1024);
        assert_eq!(state, StreamState::Paused);
        let cursor = 16_000 + tail.len() as u64 / 2;
        let before = (1, (cursor - u64::from(latency)) * 2);
        assert_eq!(position(&engine), before);

        for (tempo, pitch_semitones) in [(1.0, 0.0), (0.5, 0.0), (0.5, 5.0), (1.0, 0.0)] {
            engine.set_speed(PlaybackSpeed { tempo, pitch_semitones }).unwrap();
            engine.sync();
            // The renderer skipped the last discarded buffer, but it has not
            // seen this edit yet. Reading the clock in between must be safe.
            assert_eq!(position(&engine), before, "before the callback at {tempo}x with {latency} frames of delay");
            assert_eq!(output.pull(1).1, StreamState::Paused);
            engine.sync();
            assert_eq!(position(&engine), before, "after the callback at {tempo}x with {latency} frames of delay");
        }
        engine.resume();
        engine.sync();
        output.pull_exact(latency as usize + 160);
        assert_eq!(position(&engine), (1, cursor * 2 + 160));
    }
}

#[test]
fn live_speed_change_counts_the_fade_and_does_not_repeat_the_device_queue() {
    let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
    let (engine, _, mut output) = pull_engine_with(RATE, config);
    engine.play(vec![track("delay", 1, RATE, &tone(32_000))]);
    engine.sync();
    output.set_latency(800);
    output.pull_exact(2400);
    assert_eq!(position(&engine), (1, 1600));
    engine.set_speed(PlaybackSpeed::linked(2.0)).unwrap();
    engine.sync();
    assert_eq!(position(&engine), (1, 1600));

    // At 16 kHz the fade plays 320 frames at the old tempo. The device still has 800
    // frames in flight when the renderer switches to the new tempo.
    output.pull_exact(470);
    assert_eq!(position(&engine), (1, 2070));
    output.pull_exact(650);
    assert_eq!(position(&engine), (1, 2720));
    output.pull_exact(300);
    assert_eq!(position(&engine), (1, 3320));
    assert_eq!(output.pull_to_end().len(), ((32_000 - 2720) / 2 - 1100) * 2);
}

#[test]
fn fading_a_speed_change_across_a_track_boundary_plays_each_frame_only_once() {
    // At 16 kHz a 20 ms fade covers 320 frames. Test both sides of that boundary,
    // a single frame before the join, and a second edit before the first takes effect.
    for left in [321u64, 320, 319, 80, 1] {
        let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
        let (engine, events, mut output) = pull_engine_with(RATE, config);
        let source = [16_384, -8192].repeat(4000);
        engine.play(vec![track("seam", 1, RATE, &source), track("seam", 2, RATE, &source)]);
        engine.sync();
        output.set_latency(160);
        output.pull_exact(4000 - left as usize);
        engine.sync();
        let before = position(&engine);
        assert_eq!(before, (1, 4000 - left - 160));
        engine.set_speed(PlaybackSpeed::linked(1.25)).unwrap();
        engine.set_speed(PlaybackSpeed::linked(2.0)).unwrap();
        engine.sync();
        assert_eq!(position(&engine), before);
        let start = output.pull_exact(320);
        assert!(start[0] > 0.499, "abrupt fade with {left} frames left: {}", start[0]);
        assert_eq!(start[638], 0.);
        for pair in start.as_chunks::<2>().0 {
            assert_eq!(pair[1], -0.5 * pair[0]);
        }
        let played = 4000 - left + 320 - 160;
        let expected = if played < 4000 { (1, played) } else { (2, played - 4000) };
        assert_eq!(position(&engine), expected);
        output.pull_exact(64);
        let played = played + 64;
        let expected = if played < 4000 { (1, played) } else { (2, played - 4000) };
        assert_eq!(position(&engine), expected, "{left} left, device still playing the old tempo");
        let remaining = (4000 + left - 320).div_ceil(2);
        let rest = output.pull_to_end();
        assert_eq!(rest.len() / 2 + 64, remaining as usize, "left {left}");
        engine.sync();
        let seen = drain(&events);
        assert_eq!(started(&seen), [1, 2]);
        assert_eq!(finished(&seen), [1, 2]);
        assert!(!seen.iter().any(|e| matches!(e, Event::Seeked { .. } | Event::TrackSkipped { .. })));
    }
}

#[test]
fn a_live_speed_edit_can_fade_across_a_short_track_into_a_buffered_stream() {
    require_tools!("flac");
    let dir = common::test_dir("speed_multiple_joins");
    let path = encode(&dir, "end", 48_000, 16, &tone(12_000), Encoder::Flac);
    let (response, decoded) = Response::encoded(std::fs::read(path).unwrap(), "flac", true);
    let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    engine.play(vec![
        track("first", 1, RATE, &tone(4_000)),
        track("short", 2, RATE, &tone(40)),
        Track::new(3, "buffered").with_stream(response.clone()),
    ]);
    while decoded.recv_timeout(Duration::from_secs(5)).unwrap() < 12_000 {}
    engine.sync();
    output.pull_exact(3_900);
    engine.set_speed(PlaybackSpeed::linked(2.0)).unwrap();
    engine.sync();
    output.pull_exact(320);
    // 100 frames in the first song, all 40 frames in the next and 180 at the
    // old tempo in the 48 kHz stream. After the join each output frame spans six.
    output.pull_exact(50);
    assert_eq!(position(&engine), (3, 180 * 3 + 50 * 6));
    assert_eq!(output.pull_to_end().len() / 2, (4000 - 180) / 2 - 50);
    engine.sync();
    let seen = drain(&events);
    assert_eq!(started(&seen), [1, 2, 3]);
    assert_eq!(finished(&seen), [1, 2, 3]);
    assert_eq!(response.requests.load(Ordering::Relaxed), 1);
}

#[test]
fn a_speed_edit_in_the_last_ramp_leaves_the_natural_ending_intact() {
    let config = EngineConfig { ramp: Duration::from_millis(20), ..EngineConfig::default() };
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    let source = tone(4_000);
    engine.play(vec![track("ending", 1, RATE, &source)]);
    engine.sync();
    output.pull_exact(3_900);
    engine.sync();
    engine.set_speed(PlaybackSpeed::linked(2.0)).unwrap();
    engine.sync();
    assert!(output.pull_to_end() == pcm_to_f32(&source[7_800..], 16));
    engine.sync();
    assert_eq!(finished(&drain(&events)), [1]);
    engine.play(vec![track("following", 2, RATE, &source)]);
    engine.sync();
    assert_eq!(output.pull_to_end().len(), source.len() / 2);
}

#[test]
fn a_device_rate_change_resumes_at_the_current_source_frame() {
    let (engine, events, mut output) = pull_engine(8000);
    engine.set_speed(PlaybackSpeed::linked(1.5)).unwrap();
    engine.play(vec![track("reopen", 1, RATE, &tone(32_000))]);
    engine.sync();
    output.pull_exact(1600);
    assert_eq!(position(&engine), (1, 4800));
    output.set_rate(24_000);
    output.device_changed();
    engine.sync();
    assert_eq!(position(&engine), (1, 4800));
    assert_eq!(output.pull_to_end().len(), (32_000 - 4800) * 2);
    engine.sync();
    let seen = drain(&events);
    assert_eq!(started(&seen), [1]);
    assert_eq!(finished(&seen), [1]);
}

#[derive(Clone, Debug)]
struct Response {
    bytes: Vec<u8>,
    extension: &'static str,
    rewind: bool,
    requests: Arc<AtomicUsize>,
    revoked: Arc<AtomicBool>,
    decoded: mpsc::Sender<u64>,
}

impl Response {
    fn new(name: &str, frames: usize, rewind: bool) -> (Arc<Self>, mpsc::Receiver<u64>) {
        let bytes = std::fs::read(track(name, 2, RATE, &tone(frames)).path).unwrap();
        Self::encoded(bytes, "wav", rewind)
    }

    fn encoded(bytes: Vec<u8>, extension: &'static str, rewind: bool) -> (Arc<Self>, mpsc::Receiver<u64>) {
        let (decoded, rx) = mpsc::channel();
        (Arc::new(Self { bytes, extension, rewind, requests: Arc::default(), revoked: Arc::default(), decoded }), rx)
    }
}

impl StreamSource for Response {
    fn extension(&self) -> &'static str {
        self.extension
    }

    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        unreachable!()
    }

    fn open_buffer(&self, _: Arc<AtomicBool>) -> io::Result<Option<Arc<dyn StreamBuffer>>> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        Ok(Some(Arc::new(self.clone())))
    }
}

impl StreamBuffer for Response {
    fn reader(self: Arc<Self>) -> io::Result<Box<dyn MediaSource>> {
        Ok(Box::new(Cursor::new(self.bytes.clone())))
    }

    fn check_access(&self) -> io::Result<()> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    fn decoded_to(&self, frame: u64) {
        let _ = self.decoded.send(frame);
    }

    fn is_complete(&self) -> bool {
        self.rewind
    }

    fn check_seek(&self, _: u64) -> Result<(), DecodeError> {
        self.rewind.then_some(()).ok_or(DecodeError::BufferLimit)
    }
}

#[test]
fn buffered_flac_and_opus_keep_their_samples_and_timing_when_effects_change() {
    require_tools!("flac", "opusenc");
    let dir = common::test_dir("speed_stream_dsp");
    let rate = 48_000;
    let pcm = tone(rate as usize);
    let speed = PlaybackSpeed { tempo: 1.25, pitch_semitones: -3.0 };
    for (codec, extension) in [(Encoder::Flac, "flac"), (Encoder::Opus, "opus")] {
        let path = encode(&dir, extension, rate, 16, &pcm, codec);
        let (_, decoded) = common::decode_all(&path);
        let (response, _) = Response::encoded(std::fs::read(&path).unwrap(), extension, true);
        let (engine, events, mut output) = pull_engine(rate);
        engine.play(vec![Track::new(1, "stream").with_stream(response.clone())]);
        engine.sync();
        let dry = output.pull_exact(9600);
        assert!(dry == decoded[..dry.len()], "{codec:?} changed while bypassed");

        engine.pause();
        engine.sync();
        engine.set_speed(speed).unwrap();
        engine.set_dsp(crate::dsp::profile()).unwrap();
        engine.seek_to_frame(24_000);
        engine.sync();
        assert_eq!(output.pull(1).1, StreamState::Paused);
        assert_eq!(position(&engine), (1, 24_000));
        engine.resume();
        engine.sync();
        let actual = output.pull_to_end();
        assert_eq!(actual.len(), 19_200 * 2, "{codec:?}");
        engine.sync();
        let seen = drain(&events);
        assert_eq!(started(&seen), [1]);
        assert_eq!(finished(&seen), [1]);
        assert_eq!(response.requests.load(Ordering::Relaxed), 1, "{codec:?}");

        // Start a local file at the same source frame and apply the filters separately.
        let (local, _, mut reference) = pull_engine(rate);
        local.set_speed(speed).unwrap();
        local.play_from(vec![Track::new(1, path)], Duration::from_millis(500), false);
        let mut expected = reference.pull_to_end();
        assert_eq!(actual.len(), expected.len());
        Processor::new(crate::dsp::profile().prepare(rate).unwrap()).process(&mut expected);
        assert_eq!(common::max_abs_diff(&actual, &expected), 0.0, "{codec:?}");
    }
}

#[test]
fn a_new_output_picks_up_the_buffered_track_at_the_heard_frame_with_the_same_effects() {
    let (response, decoded) = Response::new("new_output", 16_000, true);
    let config = crate::dsp::profile();
    let speed = PlaybackSpeed::linked(1.25);
    let (engine, events, mut output) = pull_engine(RATE);
    engine.set_speed(speed).unwrap();
    engine.set_dsp(config.clone()).unwrap();
    engine.play(vec![Track::new(1, "first").with_stream(response.clone())]);
    while decoded.recv_timeout(Duration::from_secs(5)).unwrap() < 16_000 {}
    engine.sync();
    output.pull_exact(3200);
    assert_eq!(position(&engine), (1, 4000));
    output.set_rate(24_000);
    output.device_changed();
    engine.sync();
    let heard = output.pull_to_end();
    engine.sync();
    assert_eq!(response.requests.load(Ordering::Relaxed), 1);
    let seen = drain(&events);
    assert_eq!(started(&seen), [1]);
    assert_eq!(finished(&seen), [1]);
    let mut expected = render(vec![track("expected", 1, RATE, &tone(16_000)[8000..])], 24_000, speed);
    Processor::new(config.prepare(24_000).unwrap()).process(&mut expected);
    assert_eq!(heard.len(), expected.len());
    assert_eq!(common::max_abs_diff(&heard, &expected), 0.0);
}

#[test]
fn seeking_skipping_or_changing_output_keeps_the_next_buffered_response() {
    for action in ["seek", "device", "next", "jump"] {
        let (response, decoded) = Response::new("next_buffered", 3200, true);
        let (engine, events, mut output) = pull_engine(RATE);
        engine.play(vec![track("ahead", 1, RATE, &tone(4000)), Track::new(2, "next").with_stream(response.clone())]);
        while decoded.recv_timeout(Duration::from_secs(5)).unwrap() < 3200 {}
        engine.sync();
        output.pull_exact(1600);
        match action {
            "device" => output.device_changed(),
            "next" => engine.next(),
            "jump" => engine.jump_to(honeyamp_audio::TrackId(2)),
            _ => engine.seek_to_frame(1200),
        }
        engine.sync();
        let actual = output.pull_to_end();
        engine.sync();
        assert_eq!(response.requests.load(Ordering::Relaxed), 1, "{action}");
        let mut expected = if matches!(action, "next" | "jump") {
            assert_eq!(finished(&drain(&events)), [2]);
            Vec::new()
        } else {
            assert_eq!(finished(&drain(&events)), [1, 2]);
            let frame = if action == "seek" { 1200 } else { 1600 };
            pcm_to_f32(&tone(4000)[frame * 2..], 16)
        };
        expected.extend(pcm_to_f32(&tone(3200), 16));
        assert!(actual == expected);
    }
}

#[test]
fn skipping_to_a_stream_that_discarded_its_start_opens_a_new_response() {
    let (response, decoded) = Response::new("discarded", 3200, false);
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![track("before", 1, RATE, &tone(4000)), Track::new(2, "next").with_stream(response.clone())]);
    while decoded.recv_timeout(Duration::from_secs(5)).unwrap() < 3200 {}
    engine.sync();
    output.pull_exact(1600);
    engine.next();
    engine.sync();
    assert!(output.pull_to_end() == pcm_to_f32(&tone(3200), 16));
    engine.sync();
    assert_eq!(response.requests.load(Ordering::Relaxed), 2);
    assert_eq!(finished(&drain(&events)), [2]);
}

#[test]
fn a_new_output_cannot_play_a_revoked_buffer() {
    let (response, decoded) = Response::new("revoke", 3200, true);
    let next = tone(2400);
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![Track::new(1, "revoked").with_stream(response.clone()), track("permitted", 2, RATE, &next)]);
    while decoded.recv_timeout(Duration::from_secs(5)).unwrap() < 3200 {}
    engine.sync();
    output.pull_exact(1600);
    response.revoked.store(true, Ordering::Release);
    output.device_changed();
    engine.sync();
    assert!(output.pull_to_end() == pcm_to_f32(&next, 16));
    engine.sync();
    let seen = drain(&events);
    assert_eq!(response.requests.load(Ordering::Relaxed), 1);
    assert!(seen.iter().any(|e| matches!(e, Event::TrackError { id, .. } if id.0 == 1)));
    assert_eq!(finished(&seen), [2]);
}

#[test]
fn a_failed_resume_cannot_carry_filter_history_into_the_next_song() {
    let (response, decoded) = Response::new("revoke_effects", 3200, true);
    let (engine, events, mut output) = pull_engine_with(RATE, EngineConfig::default());
    engine.set_dsp(crate::dsp::profile()).unwrap();
    engine.play(vec![Track::new(1, "revoked").with_stream(response.clone()), track("silence", 2, RATE, &[0; 4800])]);
    while decoded.recv_timeout(Duration::from_secs(5)).unwrap() < 3200 {}
    engine.sync();
    output.pull_exact(1600);
    response.revoked.store(true, Ordering::Release);
    output.device_changed();
    engine.sync();
    let audio = output.pull_to_end();
    assert_eq!(audio.len(), 4800);
    assert!(audio.iter().all(|&x| x == 0.), "old filter response reached a different track");
    engine.sync();
    assert_eq!(response.requests.load(Ordering::Relaxed), 1);
    assert_eq!(finished(&drain(&events)), [2]);
}

#[test]
fn a_speed_edit_reuses_the_already_downloaded_next_track() {
    let (response, decoded) = Response::new("download", 8000, true);
    let (engine, events, mut output) = pull_engine(RATE);
    engine.play(vec![track("download", 1, RATE, &tone(8000)), Track::new(2, "next").with_stream(response.clone())]);
    while decoded.recv_timeout(Duration::from_secs(5)).unwrap() < 8000 {}
    engine.sync();
    output.pull_exact(1600);
    engine.set_speed(PlaybackSpeed::linked(2.0)).unwrap();
    engine.sync();
    assert_eq!(output.pull_to_end().len(), 7200 * 2);
    engine.sync();
    assert_eq!(response.requests.load(Ordering::Relaxed), 1);
    assert_eq!(finished(&drain(&events)), [1, 2]);
}

#[test]
fn a_forward_only_stream_changes_speed_after_the_buffered_part_without_seeking() {
    let (response, decoded) = Response::new("forward", 32_000, false);
    let config = EngineConfig { buffer: Duration::from_millis(100), ramp: Duration::ZERO, ..EngineConfig::default() };
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    engine.play(vec![Track::new(1, "forward").with_stream(response.clone())]);
    let first = decoded.recv_timeout(Duration::from_secs(5)).unwrap();
    engine.sync();
    let buffered = decoded.try_iter().last().unwrap_or(first);
    assert!(buffered < 32_000);
    engine.set_speed(PlaybackSpeed::linked(2.0)).unwrap();
    engine.sync();
    output.pull_exact(buffered as usize);
    assert_eq!(position(&engine), (1, buffered));
    output.pull_exact(100);
    assert_eq!(position(&engine), (1, buffered + 200));
    let remaining = (32_000 - buffered).div_ceil(2) - 100;
    assert_eq!(output.pull_to_end().len() as u64, remaining * 2);
    engine.sync();
    assert_eq!(response.requests.load(Ordering::Relaxed), 1);
    let seen = drain(&events);
    assert_eq!(finished(&seen), [1]);
    assert!(!seen.iter().any(|e| matches!(e, Event::SeekFailed { .. } | Event::TrackError { .. })));
}
