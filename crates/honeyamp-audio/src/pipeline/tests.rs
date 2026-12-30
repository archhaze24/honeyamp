//! Tests of the stream on its own: one thread plays both the engine and the output.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;

use super::*;

const RATE: u32 = 48_000;
const RAMP: u32 = 48;

fn make(ramp_frames: u32, buffer_frames: usize) -> (Feeder, Renderer, Arc<Link>) {
    let config = StreamConfig { sample_rate: RATE, buffer_frames, ramp_frames, volume_ramp_frames: ramp_frames };
    stream(config, Arc::new(Controls::new(1.0)), thread::current(), None)
}

/// Frames `from..to` of a signal whose left sample is the frame number and whose right sample
/// is its negative: every frame says where it came from.
fn ramp_signal(from: usize, to: usize) -> Vec<f32> {
    (from..to).flat_map(|n| [n as f32, -(n as f32)]).collect()
}

/// Pull `frames` frames without waiting; panics if the stream gives fewer.
fn pull_exact(renderer: &mut Renderer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * CHANNELS];
    let pulled = renderer.pull(&mut out);
    assert_eq!(pulled.frames, frames, "{:?}", pulled.state);
    out
}

fn left(samples: &[f32]) -> Vec<f32> {
    samples.iter().step_by(2).copied().collect()
}

#[test]
fn audio_passes_through_untouched() {
    let (mut feeder, mut renderer, link) = make(RAMP, 4096);
    feeder.push(&ramp_signal(0, 3000));
    assert!(feeder.pump());
    assert_eq!(feeder.produced(), 3000);
    let out = pull_exact(&mut renderer, 3000);
    assert!(out == ramp_signal(0, 3000));
    assert_eq!(link.cursor(), 3000);
    // Nothing more: the engine has not said that the stream ended, so this is a wait.
    let mut more = [0.0; 8];
    assert_eq!(renderer.pull(&mut more), Pulled { frames: 0, state: StreamState::Waiting });
}

#[test]
fn only_the_tail_that_did_not_fit_needs_a_copy() {
    let (mut feeder, mut renderer, _) = make(RAMP, 1024);
    feeder.push(&ramp_signal(0, 1000));
    assert!(feeder.carry.is_empty());
    feeder.push(&ramp_signal(1000, 1100));
    assert_eq!(feeder.carry, ramp_signal(1024, 1100));
    assert_eq!(pull_exact(&mut renderer, 1024), ramp_signal(0, 1024));
    feeder.push(&ramp_signal(1100, 1200));
    assert_eq!(pull_exact(&mut renderer, 176), ramp_signal(1024, 1200));
}

#[test]
fn what_does_not_fit_is_carried_and_pushed_later() {
    let (mut feeder, mut renderer, _link) = make(RAMP, 1024);
    feeder.push(&ramp_signal(0, 5000));
    assert!(!feeder.pump(), "the ring buffer holds 1024 frames");
    assert_eq!(feeder.produced(), 5000);
    let mut all = Vec::new();
    while all.len() < 5000 * CHANNELS {
        let mut out = vec![0.0; 700 * CHANNELS];
        let pulled = renderer.pull(&mut out);
        all.extend_from_slice(&out[..pulled.frames * CHANNELS]);
        feeder.pump();
    }
    assert!(all == ramp_signal(0, 5000));
}

#[test]
fn the_end_is_not_an_underrun_and_can_be_continued() {
    let (mut feeder, mut renderer, link) = make(RAMP, 4096);
    feeder.push(&ramp_signal(0, 1000));
    feeder.end();
    let mut out = vec![0.0; 1500 * CHANNELS];
    assert_eq!(renderer.render(&mut out), 1000);
    assert!(out[..1000 * CHANNELS] == ramp_signal(0, 1000));
    assert!(out[1000 * CHANNELS..].iter().all(|s| *s == 0.0));
    assert_eq!(renderer.pull(&mut out).state, StreamState::Ended);
    assert_eq!(link.controls.underruns.load(Ordering::Relaxed), 0);

    // More audio after the announced end simply continues the stream.
    feeder.push(&ramp_signal(1000, 1200));
    assert!(pull_exact(&mut renderer, 200) == ramp_signal(1000, 1200));
}

#[test]
fn an_end_that_was_taken_back_is_not_the_end() {
    let (mut feeder, mut renderer, link) = make(RAMP, 4096);
    feeder.push(&ramp_signal(0, 1000));
    feeder.end();
    feeder.resume();
    assert!(pull_exact(&mut renderer, 1000) == ramp_signal(0, 1000));
    let mut out = vec![0.0; 100 * CHANNELS];
    assert_eq!(renderer.pull(&mut out), Pulled { frames: 0, state: StreamState::Waiting });
    feeder.push(&ramp_signal(1000, 1100));
    assert!(pull_exact(&mut renderer, 100) == ramp_signal(1000, 1100));
    assert_eq!(link.controls.underruns.load(Ordering::Relaxed), 0);
}

#[test]
fn running_dry_while_playing_is_an_underrun() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    let underruns = || link.controls.underruns.load(Ordering::Relaxed);
    let mut out = vec![1.0; 256 * CHANNELS];

    // Before anything was played, an empty buffer is just the start.
    assert_eq!(renderer.render(&mut out), 0);
    assert!(out.iter().all(|s| *s == 0.0));
    assert_eq!(underruns(), 0);

    // A device does not start on a trickle (20 ms is 960 frames here).
    feeder.push(&ramp_signal(0, 100));
    assert_eq!(renderer.render(&mut out), 0);
    feeder.push(&ramp_signal(100, 1100));
    assert_eq!(renderer.render(&mut out), 256);
    assert!(out == ramp_signal(0, 256));

    // Play what is there and run dry.
    let mut rest = vec![0.0; 2000 * CHANNELS];
    assert_eq!(renderer.render(&mut rest), 1100 - 256);
    assert_eq!(underruns(), 1);
    assert_eq!(link.controls.underrun_frames.load(Ordering::Relaxed), 2000 - (1100 - 256));
    // The same dry spell is counted once.
    assert_eq!(renderer.render(&mut out), 0);
    assert_eq!(underruns(), 1);

    // When audio is back it comes in with a ramp, and nothing was skipped.
    feeder.push(&ramp_signal(1100, 3100));
    let mut back = vec![0.0; 2000 * CHANNELS];
    assert_eq!(renderer.render(&mut back), 2000);
    let heard = left(&back);
    assert!(heard[0] < 1100.0 * 0.01, "the first frame after an underrun is almost silent");
    assert_eq!(heard[RAMP as usize - 1], (1100 + RAMP as usize - 1) as f32);
    assert!(back[RAMP as usize * CHANNELS..] == ramp_signal(1100 + RAMP as usize, 3100));
    assert_eq!(underruns(), 1);
}

#[test]
fn suspension_allows_for_one_more_callback_and_the_actual_output_delay() {
    let (_, renderer, link) = make(RAMP, 4096);
    assert_eq!(link.drain_time(), Duration::ZERO);
    renderer.set_device_timing(0, 480);
    assert_eq!(link.drain_time(), Duration::from_millis(10));
    // A user correction changes the displayed time, not the hardware buffer.
    link.controls.latency.set(Some(0), 0);
    renderer.set_device_timing(480, 960);
    assert_eq!(link.drain_time(), Duration::from_millis(30));
    assert_eq!(link.controls.latency.frames(), 0);
}

#[test]
fn pause_fades_out_and_resume_continues_with_the_next_frame() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    let constant: Vec<f32> = vec![1.0; 4000 * CHANNELS];
    feeder.push(&constant);
    assert!(pull_exact(&mut renderer, 1000).iter().all(|s| *s == 1.0));

    link.controls.paused.store(true, Ordering::Release);
    let mut out = vec![9.0; 500 * CHANNELS];
    let pulled = renderer.pull(&mut out);
    assert_eq!(pulled, Pulled { frames: RAMP as usize, state: StreamState::Paused });
    let fade = left(&out[..RAMP as usize * CHANNELS]);
    assert!(fade.windows(2).all(|w| w[1] < w[0]), "the fade-out must fall monotonically");
    assert!(fade[0] < 1.0 && fade[0] > 0.99);
    assert_eq!(fade[RAMP as usize - 1], 0.0);
    // The largest step is a small fraction of full scale: no click.
    assert!(fade.windows(2).all(|w| w[0] - w[1] < 0.04));
    assert_eq!(link.cursor(), 1000 + u64::from(RAMP));

    // While paused nothing is consumed.
    assert_eq!(renderer.pull(&mut out), Pulled { frames: 0, state: StreamState::Paused });
    assert_eq!(renderer.render(&mut out), 0);
    assert!(out.iter().all(|s| *s == 0.0));
    assert_eq!(link.cursor(), 1000 + u64::from(RAMP));

    link.controls.paused.store(false, Ordering::Release);
    let out = pull_exact(&mut renderer, 500);
    let fade = left(&out);
    assert!(fade[..RAMP as usize].windows(2).all(|w| w[1] > w[0]), "the fade-in must rise monotonically");
    assert!(fade[0] > 0.0 && fade[0] < 0.01);
    assert!(fade[RAMP as usize - 1..].iter().all(|s| *s == 1.0));
    assert_eq!(link.cursor(), 1500 + u64::from(RAMP));
    assert_eq!(link.controls.underruns.load(Ordering::Relaxed), 0);
}

#[test]
fn pause_and_resume_lose_and_repeat_nothing() {
    // With the ramps off, the samples themselves show it.
    let (mut feeder, mut renderer, link) = make(0, 8192);
    feeder.push(&ramp_signal(0, 4000));
    let mut all = pull_exact(&mut renderer, 1234);
    link.controls.paused.store(true, Ordering::Release);
    let mut out = vec![0.0; 100 * CHANNELS];
    assert_eq!(renderer.pull(&mut out), Pulled { frames: 0, state: StreamState::Paused });
    link.controls.paused.store(false, Ordering::Release);
    all.extend(pull_exact(&mut renderer, 4000 - 1234));
    assert!(all == ramp_signal(0, 4000));
}

#[test]
fn mono_dsp_switch_affects_buffered_frames_and_the_first_frame_after_resume() {
    let (mut feeder, mut renderer, link) = make(0, 2048);
    let stereo = [0.75, -0.25];
    feeder.push(&stereo.repeat(2048));
    assert_eq!(pull_exact(&mut renderer, 1), stereo);

    let mut profiles = DspProfiles::default();
    profiles.fallback.settings.mono = true;
    link.controls.set_dsp(profiles).unwrap();
    let fade = pull_exact(&mut renderer, RATE as usize / 100);
    assert!(fade[0] > 0.749 && fade[1] < -0.249);
    assert_eq!(&fade[fade.len() - CHANNELS..], &[0.25; 2]);

    link.controls.paused.store(true, Ordering::Release);
    assert_eq!(renderer.pull(&mut [0.0; 2]).state, StreamState::Paused);
    link.controls.set_dsp(DspProfiles::default()).unwrap();
    link.controls.paused.store(false, Ordering::Release);
    assert_eq!(pull_exact(&mut renderer, 1), stereo);
}

#[test]
fn filters_catch_up_if_playback_advances_during_tempo_preparation() {
    use crate::PlaybackSpeed;
    use crate::dsp::{Band, FilterKind};

    let mut profiles = DspProfiles::default();
    profiles.fallback.settings.eq_enabled = true;
    profiles.fallback.settings.bands =
        vec![Band { kind: FilterKind::Notch, frequency_hz: 50., q: 12., ..Band::default() }];
    let plan = profiles.prepare(None, RATE).unwrap();
    let input: Vec<f32> = (0..8192)
        .flat_map(|i| {
            let v = (std::f32::consts::TAU * i as f32 / 960.).sin();
            [v, -0.75 * v]
        })
        .collect();
    for pitch_semitones in [0., 12., -12., 3.5] {
        let (mut feeder, mut renderer, link) = make(RAMP, 8192);
        link.controls.set_dsp(profiles.clone()).unwrap();
        let speed = PlaybackSpeed { tempo: 1.5, pitch_semitones };
        feeder.remember_input(0, 0, speed, &input);
        feeder.push(&vec![0.; 4096 * CHANNELS]);
        pull_exact(&mut renderer, 611);
        let mut change = feeder.prepare_retime();

        // Another callback finished while the decoder was warming the EQ.
        pull_exact(&mut renderer, 640);
        change.end = feeder.fade_end();
        let mut prefix = feeder
            .media
            .as_ref()
            .unwrap()
            .before(change.end, &feeder.history, feeder.pushed - change.end)
            .unwrap()
            .samples;
        let mut reference = Processor::new(plan);
        reference.process(&mut prefix);
        let mut tail = [0.42, 0.19, 0.21, 0.34];
        let mut expected = tail;
        reference.process(&mut expected);

        feeder.commit_retime(change);
        let correction = feeder.alignment.unwrap();
        let mut actual = Processor::new(plan);
        actual.align_filters(&correction);
        actual.process(&mut tail);
        for (sample, expected) in tail.into_iter().zip(expected) {
            assert!((sample - expected).abs() < 1e-6, "pitch {pitch_semitones}: {sample} vs {expected}");
        }
        let mut bypass = Processor::new(DspPlan::bypass(RATE));
        bypass.align_filters(&correction);
        let original = tail;
        bypass.process(&mut tail);
        assert_eq!(tail, original);
    }
}

#[test]
fn a_flush_fades_out_drops_the_rest_and_continues_at_the_new_audio() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    feeder.push(&vec![1.0; 3000 * CHANNELS]);
    pull_exact(&mut renderer, 500);

    // A seek: everything queued is stale, new audio follows.
    let to = feeder.flush(true, true, None);
    assert_eq!(to, 3000);
    feeder.push(&vec![0.5; 1000 * CHANNELS]);
    let out = pull_exact(&mut renderer, 400);
    let heard = left(&out);
    let ramp = RAMP as usize;
    // First the old audio fading out ...
    assert!(heard[..ramp].windows(2).all(|w| w[1] < w[0]));
    assert_eq!(heard[ramp - 1], 0.0);
    // ... then, without a single frame of the dropped rest, the new audio fading in.
    assert!(heard[ramp..2 * ramp].windows(2).all(|w| w[1] > w[0]));
    assert!(heard[ramp] > 0.0 && heard[ramp] < 0.01);
    assert!(heard[2 * ramp - 1..].iter().all(|s| *s == 0.5));
    // The cursor jumped over the dropped frames.
    assert_eq!(link.cursor(), 3000 + 400 - RAMP as u64);
}

#[test]
fn a_flush_to_a_track_start_does_not_fade_in() {
    let (mut feeder, mut renderer, _link) = make(RAMP, 8192);
    feeder.push(&vec![1.0; 3000 * CHANNELS]);
    pull_exact(&mut renderer, 500);
    feeder.flush(true, false, None);
    feeder.push(&ramp_signal(7000, 8000));
    let out = pull_exact(&mut renderer, RAMP as usize + 200);
    assert!(out[RAMP as usize * CHANNELS..] == ramp_signal(7000, 7200), "the new track must start untouched");
}

#[test]
fn a_flush_with_nothing_left_to_fade_out_ramps_the_new_audio_in() {
    let (mut feeder, mut renderer, _link) = make(RAMP, 8192);
    feeder.push(&vec![1.0; 3000 * CHANNELS]);
    // Everything buffered was played at full level: there is nothing to fade out.
    pull_exact(&mut renderer, 3000);
    feeder.flush(true, false, None);
    feeder.push(&vec![0.5; 1000 * CHANNELS]);
    let heard = left(&pull_exact(&mut renderer, 300));
    let ramp = RAMP as usize;
    assert!(heard[0] > 0.0 && heard[0] < 0.05, "the new audio must not start at full level: {}", heard[0]);
    assert!(heard[..ramp].windows(2).all(|w| w[1] > w[0]));
    assert!(heard[ramp..].iter().all(|s| *s == 0.5));
}

#[test]
fn a_flush_after_the_end_of_the_stream_starts_the_new_track_untouched() {
    let (mut feeder, mut renderer, _link) = make(RAMP, 8192);
    feeder.push(&vec![1.0; 3000 * CHANNELS]);
    feeder.end();
    pull_exact(&mut renderer, 3000);
    let mut out = vec![0.0; 100 * CHANNELS];
    assert_eq!(renderer.pull(&mut out).state, StreamState::Ended);
    // A new queue after the old one played to its end.
    feeder.flush(true, false, None);
    feeder.push(&ramp_signal(500, 900));
    assert!(pull_exact(&mut renderer, 400) == ramp_signal(500, 900));
}

#[test]
fn a_flush_while_paused_is_immediate_and_stays_silent() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    feeder.push(&vec![1.0; 3000 * CHANNELS]);
    pull_exact(&mut renderer, 500);
    link.controls.paused.store(true, Ordering::Release);
    let mut out = vec![0.0; 200 * CHANNELS];
    renderer.pull(&mut out);

    feeder.flush(true, false, None);
    feeder.push(&ramp_signal(100, 1100));
    assert_eq!(renderer.pull(&mut out), Pulled { frames: 0, state: StreamState::Paused });
    assert_eq!(link.cursor(), 3000, "the stale audio is dropped although playback is paused");

    link.controls.paused.store(false, Ordering::Release);
    let out = pull_exact(&mut renderer, 300);
    let heard = left(&out);
    // Resuming ramps in, starting with the first new frame.
    assert!(heard[0] < 1.0);
    assert!(out[RAMP as usize * CHANNELS..] == ramp_signal(100 + RAMP as usize, 400));
}

#[test]
fn instant_ramps_make_a_flush_sample_exact() {
    let (mut feeder, mut renderer, _link) = make(0, 8192);
    feeder.push(&ramp_signal(0, 3000));
    let mut all = pull_exact(&mut renderer, 700);
    feeder.flush(true, true, None);
    feeder.push(&ramp_signal(9000, 9500));
    all.extend(pull_exact(&mut renderer, 500));
    let mut expected = ramp_signal(0, 700);
    expected.extend(ramp_signal(9000, 9500));
    assert!(all == expected);
}

#[test]
fn a_cut_jumps_seamlessly_at_its_position() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    // A track of 1000 frames, then 500 frames of a next track that is then replaced.
    feeder.push(&ramp_signal(0, 1000));
    feeder.push(&ramp_signal(50_000, 50_500));
    pull_exact(&mut renderer, 300);
    assert_eq!(feeder.truncate(1000), 1500);
    feeder.push(&ramp_signal(70_000, 70_400));
    feeder.end();

    let out = pull_exact(&mut renderer, 700 + 400);
    let mut expected = ramp_signal(300, 1000);
    expected.extend(ramp_signal(70_000, 70_400));
    assert!(out == expected, "the playing track must end untouched and the new one follow at once");
    assert_eq!(link.cursor(), 1900);
    let mut more = [0.0; 4];
    assert_eq!(renderer.pull(&mut more).state, StreamState::Ended);
}

#[test]
fn a_cut_of_audio_that_never_reached_the_ring_needs_no_instruction() {
    let (mut feeder, mut renderer, _link) = make(RAMP, 1024);
    feeder.push(&ramp_signal(0, 1000));
    // The ring is nearly full: most of the next track waits in the feeder.
    feeder.push(&ramp_signal(50_000, 51_000));
    assert_eq!(feeder.produced(), 2000);
    assert_eq!(feeder.truncate(1500), 1500);
    assert_eq!(feeder.produced(), 1500);
    // And a cut before what was pushed.
    assert_eq!(feeder.truncate(1000), 1024);
    feeder.push(&ramp_signal(70_000, 70_100));
    let mut all = Vec::new();
    while all.len() < 1100 * CHANNELS {
        let mut out = vec![0.0; 256 * CHANNELS];
        let pulled = renderer.pull(&mut out);
        all.extend_from_slice(&out[..pulled.frames * CHANNELS]);
        feeder.pump();
    }
    let mut expected = ramp_signal(0, 1000);
    expected.extend(ramp_signal(70_000, 70_100));
    assert!(all == expected);
}

#[test]
fn repeated_cuts_before_playback_arrives_merge() {
    let (mut feeder, mut renderer, _link) = make(RAMP, 8192);
    feeder.push(&ramp_signal(0, 1000));
    feeder.push(&ramp_signal(50_000, 50_300));
    assert_eq!(feeder.truncate(1000), 1300);
    // The replacement is replaced again before the output got to see any of it.
    feeder.push(&ramp_signal(60_000, 60_200));
    assert_eq!(feeder.truncate(1300), 1500);
    feeder.push(&ramp_signal(70_000, 70_100));
    feeder.end();
    let out = pull_exact(&mut renderer, 1100);
    let mut expected = ramp_signal(0, 1000);
    expected.extend(ramp_signal(70_000, 70_100));
    assert!(out == expected);
}

#[test]
fn a_flush_supersedes_pending_cuts_and_ends() {
    let (mut feeder, mut renderer, link) = make(0, 8192);
    feeder.push(&ramp_signal(0, 1000));
    feeder.push(&ramp_signal(50_000, 50_300));
    feeder.truncate(1000);
    feeder.end();
    pull_exact(&mut renderer, 100);
    let to = feeder.flush(true, false, None);
    feeder.push(&ramp_signal(80_000, 80_050));
    assert!(pull_exact(&mut renderer, 50) == ramp_signal(80_000, 80_050));
    assert_eq!(link.cursor(), to + 50);
    // The end that was announced before the flush is forgotten.
    let mut more = [0.0; 4];
    assert_eq!(renderer.pull(&mut more).state, StreamState::Waiting);
}

#[test]
fn volume_is_ramped_and_exact_at_unity() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    feeder.push(&vec![1.0; 4000 * CHANNELS]);
    assert!(pull_exact(&mut renderer, 100).iter().all(|s| *s == 1.0));

    link.controls.set_volume(0.25);
    let out = left(&pull_exact(&mut renderer, 200));
    assert!(out[0] < 1.0 && out[0] > 0.97, "a volume change must not jump");
    assert!(out[..RAMP as usize].windows(2).all(|w| w[1] < w[0]));
    assert!(out[RAMP as usize - 1..].iter().all(|s| *s == 0.25));

    link.controls.set_volume(1.0);
    let out = left(&pull_exact(&mut renderer, 200));
    assert!(out[..RAMP as usize].windows(2).all(|w| w[1] > w[0]));
    assert!(out[RAMP as usize - 1..].iter().all(|s| *s == 1.0));

    // Nonsense values are made harmless.
    link.controls.set_volume(f32::NAN);
    assert_eq!(link.controls.volume(), 1.0);
    link.controls.set_volume(-3.0);
    assert_eq!(link.controls.volume(), 0.0);
}

#[test]
fn the_tap_sees_the_audio_before_the_volume() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    let tap = link.controls.tap.clone();
    assert_eq!(tap.sample_rate(), RATE);
    link.controls.set_volume(0.5);
    feeder.push(&vec![0.8; 4000 * CHANNELS]);
    let mut seen = [0.0f32; 16];
    tap.read(&mut seen);
    pull_exact(&mut renderer, 1000);
    tap.read(&mut seen);
    assert!(seen.iter().all(|s| (*s - 0.8).abs() < 1e-6), "{seen:?}");
}

#[test]
fn the_tap_hears_the_silence_a_device_renders() {
    let (mut feeder, mut renderer, link) = make(0, 8192);
    let tap = link.controls.tap.clone();
    feeder.push(&vec![0.8; 2000 * CHANNELS]);
    let mut seen = [0.0f32; 16];
    tap.read(&mut seen);
    // A device asks for more than there is: the rest is silence, and it is heard as such
    // once the latency has passed.
    let mut out = vec![1.0f32; 3000 * CHANNELS];
    assert_eq!(renderer.render(&mut out), 2000);
    tap.read(&mut seen);
    assert_eq!(seen, [0.0; 16]);
    // 994 frames back the last 16 samples heard are the end of the audio and the start of
    // the silence.
    link.controls.latency.report(994);
    tap.read(&mut seen);
    assert!(seen[..10].iter().all(|s| (*s - 0.8).abs() < 1e-6) && seen[10..] == [0.0; 6], "{seen:?}");
    // A pull, for an output without a clock, inserts no silence.
    feeder.push(&vec![0.5; 100 * CHANNELS]);
    link.controls.latency.report(0);
    pull_exact(&mut renderer, 100);
    tap.read(&mut seen);
    assert!(seen.iter().all(|s| (*s - 0.5).abs() < 1e-6), "{seen:?}");
}

#[test]
fn the_engine_is_woken_at_the_low_water_mark_and_at_the_position_it_asked_for() {
    // The "engine" is this thread: a wake-up leaves a token that makes the next park return.
    let (mut feeder, mut renderer, link) = make(RAMP, 1024);
    feeder.push(&ramp_signal(0, 3000));
    assert!(feeder.sleep_until_low(), "the ring is full: the engine may sleep");
    pull_exact(&mut renderer, 600);
    thread::park();
    assert!(!link.want_data.load(Ordering::SeqCst));
    assert!(!feeder.sleep_until_low(), "below the mark the engine must not sleep");

    feeder.pump();
    link.wake_at(Some(link.cursor() + 100));
    pull_exact(&mut renderer, 50);
    link.wake_at(Some(link.cursor() + 50));
    pull_exact(&mut renderer, 50);
    thread::park();
}

#[test]
fn a_blocked_pull_is_released_by_data_and_by_closing() {
    let (mut feeder, mut renderer, link) = make(RAMP, 8192);
    let consumer = thread::spawn(move || {
        let mut out = vec![0.0; 500 * CHANNELS];
        let first = renderer.pull_blocking(&mut out, true);
        let first_samples = out.clone();
        let second = renderer.pull_blocking(&mut out, true);
        (first, first_samples, second)
    });
    thread::sleep(std::time::Duration::from_millis(30));
    feeder.push(&ramp_signal(0, 200));
    thread::sleep(std::time::Duration::from_millis(30));
    feeder.push(&ramp_signal(200, 500));
    thread::sleep(std::time::Duration::from_millis(30));
    link.close();
    let (first, samples, second) = consumer.join().unwrap();
    assert_eq!(first, Pulled { frames: 500, state: StreamState::Running });
    assert!(samples == ramp_signal(0, 500));
    assert_eq!(second, Pulled { frames: 0, state: StreamState::Closed });
}

#[test]
fn closing_releases_a_blocked_pull_whenever_it_happens() {
    // The close can land at any point of the pulling thread's register-look-sleep sequence.
    // A missed wake-up would hang this test.
    for round in 0..2000u32 {
        let (_feeder, mut renderer, link) = make(RAMP, 1024);
        let consumer = thread::spawn(move || {
            let mut out = vec![0.0; 64 * CHANNELS];
            renderer.pull_blocking(&mut out, true)
        });
        if round % 3 == 1 {
            thread::yield_now();
        } else if round % 3 == 2 {
            thread::sleep(std::time::Duration::from_micros(u64::from(round % 50)));
        }
        link.close();
        assert_eq!(consumer.join().unwrap(), Pulled { frames: 0, state: StreamState::Closed });
    }
}

#[test]
fn an_end_found_before_its_flush_is_kept() {
    // The renderer looks for a flush, finds none, and only then does the engine flush, push
    // the new audio and announce its end. The renderer finds the end in the queue before it
    // sees the flush; the flush must not wipe it out afterwards.
    let (mut feeder, mut renderer, link) = make(0, 8192);
    feeder.push(&ramp_signal(0, 2000));
    feeder.end();
    let mut out = vec![0.0; 500 * CHANNELS];
    assert_eq!(renderer.render(&mut out), 500);

    renderer.take_flush();
    let to = feeder.flush(false, false, None);
    feeder.push(&ramp_signal(10_000, 10_300));
    feeder.end();
    renderer.take_queued();

    let mut out = vec![0.0; 1000 * CHANNELS];
    assert_eq!(renderer.render(&mut out), 300);
    assert!(out[..300 * CHANNELS] == ramp_signal(10_000, 10_300));
    assert_eq!(link.cursor(), to + 300);
    assert_eq!(renderer.pull(&mut out).state, StreamState::Ended);
    assert_eq!(renderer.render(&mut out), 0);
    assert_eq!(link.controls.underruns.load(Ordering::Relaxed), 0, "the end of the stream is not an underrun");
}

#[test]
fn instructions_sent_before_a_flush_stay_superseded() {
    let (mut feeder, mut renderer, _link) = make(0, 8192);
    feeder.push(&ramp_signal(0, 2000));
    feeder.end();
    // The flush is taken first; the end from before it is still queued.
    feeder.flush(false, false, None);
    renderer.take_flush();
    renderer.take_queued();
    feeder.push(&ramp_signal(10_000, 10_100));
    assert!(pull_exact(&mut renderer, 100) == ramp_signal(10_000, 10_100));
    let mut more = [0.0; 4];
    assert_eq!(renderer.pull(&mut more).state, StreamState::Waiting);
}

#[test]
fn an_output_releases_the_last_sample_even_while_the_replacement_is_loading() {
    let (mut feeder, mut renderer, link) = make(960, 8192);
    feeder.push(&[0.75; 1501 * CHANNELS]);
    feeder.push(&[-0.5; 500 * CHANNELS]);
    link.controls.set_volume(0.5);
    assert_eq!(renderer.render(&mut [0.0; 1500 * CHANNELS]), 1500);
    feeder.flush(true, false, Some(1501));

    // The device asks for real time audio before the next song has been decoded.
    let mut out = vec![0.0; 240 * CHANNELS];
    let mut rendered = 0;
    for chunk in out.chunks_mut(17 * CHANNELS) {
        rendered += renderer.render(chunk);
    }
    assert_eq!(rendered, 120);
    assert_eq!(link.cursor(), 2001);
    let heard = left(&out);
    assert!((heard[0] - 0.375).abs() < 0.001);
    assert!(heard[..120].windows(2).all(|s| s[0] > s[1] && s[0] - s[1] < 0.005));
    assert!(heard[119..].iter().all(|&x| x == 0.0));
    assert_eq!(link.controls.underruns.load(Ordering::Relaxed), 0);
    feeder.push(&[0.0; 1000 * CHANNELS]);
    assert_eq!(renderer.render(&mut out), 240);
    assert!(out.iter().all(|&x| x == 0.0));
}

#[test]
fn the_last_sample_does_not_reappear_after_a_pause_in_a_pulled_output() {
    let (mut feeder, mut renderer, link) = make(960, 8192);
    feeder.push(&[0.75; 1501 * CHANNELS]);
    pull_exact(&mut renderer, 1500);
    feeder.flush(true, true, Some(1501));
    feeder.push(&[0.0; 1000 * CHANNELS]);
    pull_exact(&mut renderer, 1);
    link.controls.paused.store(true, Ordering::Release);
    assert_eq!(renderer.pull(&mut [0.0; 128]).state, StreamState::Paused);
    link.controls.paused.store(false, Ordering::Release);
    assert!(pull_exact(&mut renderer, 256).iter().all(|&x| x == 0.0));
}

#[test]
fn repeated_flushes_keep_the_first_boundary_and_the_last_destination() {
    for already_faded in [0, 7, 18] {
        let (mut feeder, mut renderer, link) = make(RAMP, 8192);
        feeder.push(&[0.5; 119 * CHANNELS]);
        feeder.push(&[-0.5; 271 * CHANNELS]);
        pull_exact(&mut renderer, 100);
        feeder.flush(true, false, Some(119));
        let mut fade = Vec::new();
        if already_faded > 0 {
            fade = pull_exact(&mut renderer, already_faded);
        }
        feeder.push(&[-0.8; 100 * CHANNELS]);
        let to = feeder.flush(true, true, Some(490));
        feeder.push(&[0.25; 120 * CHANNELS]);
        fade.extend(pull_exact(&mut renderer, 19 - already_faded));
        let heard = left(&fade);
        assert!(heard.windows(2).all(|pair| pair[0] > pair[1]));
        assert_eq!(heard.last(), Some(&0.0));
        let start = left(&pull_exact(&mut renderer, RAMP as usize));
        assert!(start[0] > 0. && start[0] < 0.01);
        assert_eq!(start.last(), Some(&0.25));
        assert_eq!(link.cursor(), to + u64::from(RAMP));
    }
}

#[test]
fn the_latest_flush_carries_both_positions_and_its_epoch_together() {
    let (mut feeder, mut renderer, _) = make(RAMP, 8192);
    feeder.pushed = u64::MAX - 3;
    feeder.epoch = u16::MAX - 1;
    let to = feeder.flush(true, true, Some(u64::MAX - 7));
    renderer.take_flush();
    assert_eq!(
        renderer.flush,
        Some(Flush { to, fade_until: u64::MAX - 7, epoch: u16::MAX, discontinuity: 1, fade_out: true, fade_in: true })
    );
    feeder.flush(false, false, None);
    renderer.take_flush();
    assert_eq!(renderer.flush, Some(Flush { to, discontinuity: 2, ..Default::default() }));
}
