//! Pull at known frame positions to change controls while all remaining audio is buffered.

use std::time::Duration;

use crate::common::{
    self,
    harness::{drain, pull_engine, pull_engine_with, started},
    pcm_to_f32, write_wav_pcm,
};
use honeyamp_audio::dsp::{Band, Compressor, DspProfile, DspProfiles, DspSettings, FilterKind, Processor};
use honeyamp_audio::loudness::db_to_linear;
use honeyamp_audio::output::StreamState;
use honeyamp_audio::{EngineConfig, Event, OutputError, PlaybackSpeed, PlaybackState, Track};

const RATE: u32 = 48_000;

fn track(name: &str, id: u64, pcm: &[i32]) -> Track {
    let path = common::test_dir(&format!("dsp_{name}_{id}")).join("track.wav");
    write_wav_pcm(&path, RATE, 2, 16, pcm).unwrap();
    Track::new(id, path)
}

pub(super) fn profile() -> DspSettings {
    DspSettings {
        eq_enabled: true,
        preamp_db: 3.0,
        bands: vec![Band { kind: FilterKind::LowShelf, frequency_hz: 200.0, gain_db: 6.0, ..Band::default() }],
        compressor: Compressor { enabled: true, attack_ms: 1.0, ..Compressor::default() },
        mono: false,
    }
}

#[test]
fn live_edits_affect_buffered_audio_and_the_latest_edit_wins_during_pause() {
    let (engine, _, mut output) = pull_engine(RATE);
    let settings = |preamp_db| DspSettings { eq_enabled: true, preamp_db, ..DspSettings::default() };
    assert!(engine.set_dsp(settings(f32::NAN)).is_err());
    engine.play(vec![track("live", 1, &[16384, -8192].repeat(24_000))]);
    engine.sync();
    assert_eq!(output.pull_exact(1), [0.5, -0.25]);
    engine.set_dsp(settings(6.0)).unwrap();
    let fade = output.pull_exact(480);
    assert!((fade[0] - 0.5).abs() < 0.0001);
    assert!(fade.as_chunks::<2>().0.windows(2).all(|pair| pair[0][0] <= pair[1][0]));
    let boosted = db_to_linear(6.0) as f32 * 0.5;
    assert_eq!(fade[958], boosted);
    assert!(engine.set_dsp(settings(7.0)).is_err());
    assert_eq!(output.pull_exact(1), [boosted, -boosted * 0.5]);

    engine.pause();
    engine.sync();
    assert_eq!(output.pull(1).1, StreamState::Paused);
    for edit in 0..=600 {
        engine.set_dsp(settings(-(edit as f32) / 100.0)).unwrap();
    }
    engine.resume();
    engine.sync();
    let quieter = db_to_linear(-6.0) as f32 * 0.5;
    assert_eq!(output.pull_exact(1), [quieter, -quieter * 0.5]);
    assert_eq!(engine.position().unwrap().frame, 483);
}

#[test]
fn assigned_eq_is_active_on_the_first_frame_even_for_identically_named_devices() {
    let (engine, _, mut output) = pull_engine(RATE);
    let mut profiles = route_profiles();
    engine.set_dsp_profiles(profiles.clone()).unwrap();
    output.set_device(Some("usb:a"));
    engine.play(vec![track("assigned", 1, &[16_384, -8192].repeat(24_000))]);
    engine.sync();
    for (device, db) in
        [(Some("usb:a"), 6.0), (Some("usb:b"), -18.0), (None, -3.0), (Some("usb:c"), -3.0), (Some("usb:b"), -18.0)]
    {
        if device != Some("usb:a") {
            output.set_device(device);
            output.device_changed();
            engine.sync();
        }
        let expected = 0.5 * db_to_linear(db) as f32;
        let sample = output.pull_exact(1);
        assert_eq!(sample, [expected, -expected * 0.5], "{device:?}");
    }
    profiles.outputs.get_mut("usb:a").unwrap().settings.preamp_db = 7.0;
    profiles.outputs.remove("usb:b");
    assert!(engine.set_dsp_profiles(profiles.clone()).is_err());
    let expected = 0.5 * db_to_linear(-18.) as f32;
    assert_eq!(output.pull_exact(1), [expected, -0.5 * expected]);
    profiles.outputs.clear();
    engine.set_dsp_profiles(profiles).unwrap();
    output.pull_exact(480);
    let expected = 0.5 * db_to_linear(-3.) as f32;
    assert_eq!(output.pull_exact(1), [expected, -0.5 * expected]);
}

fn route_profiles() -> DspProfiles {
    let at = |preamp_db| DspProfile {
        settings: DspSettings { eq_enabled: true, preamp_db, ..DspSettings::default() },
        auto_preamp: false,
    };
    DspProfiles { fallback: at(-3.0), outputs: [("usb:a".into(), at(6.0)), ("usb:b".into(), at(-18.0))].into() }
}

#[test]
fn a_change_while_opening_discards_the_old_profile_before_the_first_frame() {
    let (engine, events, mut output) = pull_engine(RATE);
    engine.set_dsp_profiles(route_profiles()).unwrap();
    output.set_device(Some("usb:a"));
    output.switch_before_play(Some("usb:b"), RATE);
    engine.play(vec![track("building", 1, &[16384, -8192].repeat(24_000))]);
    engine.sync();
    let seen = drain(&events);
    assert_eq!(started(&seen), [1]);
    let opened: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            Event::OutputOpened { info } => Some(info.device_id.as_deref()),
            Event::DeviceLost { .. } | Event::DeviceChanged { .. } => panic!("{event:?}"),
            _ => None,
        })
        .collect();
    assert_eq!(opened, [Some("usb:b")]);
    let expected = 0.5 * db_to_linear(-18.) as f32;
    assert_eq!(output.pull_exact(1), [expected, -expected * 0.5]);

    output.set_device(Some("usb:a"));
    output.switch_before_play(Some("usb:b"), 96_000);
    output.switch_before_play(None, RATE);
    output.device_changed();
    engine.sync();
    let seen = drain(&events);
    assert!(
        matches!(seen.as_slice(), [Event::DeviceChanged { info }] if info.device_id.is_none() && info.sample_rate == RATE),
        "{seen:?}"
    );
    let expected = 0.5 * db_to_linear(-3.) as f32;
    assert_eq!(output.pull_exact(1), [expected, -expected * 0.5]);
    assert_eq!(engine.position().unwrap().frame, 2);
    assert_eq!(output.opened(), 2);
}

#[test]
fn a_flapping_output_pauses_then_resumes_at_the_first_unheard_frame() {
    let (engine, events, mut output) = pull_engine(RATE);
    let pcm: Vec<i32> = (0..32_000).collect();
    engine.play(vec![track("flapping", 1, &pcm)]);
    engine.sync();
    drain(&events);
    let mut heard = output.pull_exact(1792);
    for id in ["usb:b", "usb:a", "usb:b", "usb:a"] {
        output.switch_before_play(Some(id), RATE);
    }
    output.device_changed();
    engine.sync();
    assert_eq!(engine.state(), PlaybackState::Paused);
    let seen = drain(&events);
    assert!(
        matches!(seen.as_slice(), [Event::Paused, Event::DeviceLost { error: OutputError::DeviceChanged }]),
        "{seen:?}"
    );
    assert_eq!(engine.position().unwrap().frame, 1792);
    assert_eq!(output.opened(), 1);
    engine.resume();
    engine.sync();
    assert_eq!(output.opened(), 2);
    assert!(started(&drain(&events)).is_empty());
    heard.extend(output.pull_to_end());
    assert!(heard == pcm_to_f32(&pcm, 16));
}

#[test]
fn an_output_changed_while_suspended_resumes_with_its_own_eq() {
    let config = EngineConfig {
        idle_suspend: Duration::ZERO,
        ramp: Duration::ZERO,
        volume_ramp: Duration::ZERO,
        ..EngineConfig::default()
    };
    let (engine, events, mut output) = pull_engine_with(RATE, config);
    engine.set_dsp_profiles(route_profiles()).unwrap();
    output.set_device(Some("usb:a"));
    engine.play(vec![track("standby", 1, &[16384, -8192].repeat(24_000))]);
    engine.sync();
    output.pull_exact(503);
    for (device, gain) in [("usb:b", -18.), ("usb:a", 6.)].into_iter().cycle().take(6) {
        engine.pause();
        engine.sync();
        output.wait_suspended();
        drain(&events);
        output.switch_before_play(Some(device), RATE);
        engine.resume();
        engine.sync();
        let seen = drain(&events);
        assert!(
            matches!(seen.as_slice(), [Event::DeviceChanged { info }, Event::Resumed] if info.device_id.as_deref() == Some(device)),
            "{seen:?}"
        );
        let expected = 0.5 * db_to_linear(gain) as f32;
        assert_eq!(output.pull_exact(1), [expected, -expected * 0.5]);
    }
    assert_eq!(engine.position().unwrap().frame, 509);
}

#[test]
fn gapless_dsp_matches_one_pass_after_resampling_and_before_volume() {
    let rate = 44_100;
    let mut pcm = [16_384, -8192].repeat(11_531);
    pcm.extend([-12_345, 7680].repeat(8971));
    let split = 11_531 * 2;
    let (reference, _, mut dry) = pull_engine(rate);
    reference.play(vec![track("reference", 1, &pcm)]);
    let mut expected = dry.pull_to_end();
    Processor::new(profile().prepare(rate).unwrap()).process(&mut expected);
    for sample in &mut expected {
        *sample *= 0.25;
    }

    let (engine, _, mut output) = pull_engine(rate);
    engine.set_dsp(profile()).unwrap();
    engine.set_volume(0.25);
    engine.play(vec![track("split", 1, &pcm[..split]), track("split", 2, &pcm[split..])]);
    let actual = output.pull_to_end();
    assert_eq!(actual.len(), expected.len());
    assert_eq!(common::max_abs_diff(&actual, &expected), 0.0);
}

#[test]
fn seeking_discards_only_the_previous_filter_and_compressor_history() {
    let mut pcm = [16_384, -8192].repeat(4800);
    pcm.extend([128, -128].repeat(4800));
    let (engine, _, mut output) = pull_engine(RATE);
    engine.set_dsp(profile()).unwrap();
    engine.play(vec![track("seek", 1, &pcm)]);
    engine.sync();
    output.pull_exact(4000);
    engine.seek_to_frame(4800);
    engine.sync();
    let mut expected = pcm_to_f32(&pcm[9600..], 16);
    Processor::new(profile().prepare(RATE).unwrap()).process(&mut expected);
    let actual = output.pull_to_end();
    assert_eq!(actual.len(), expected.len());
    assert_eq!(common::max_abs_diff(&actual, &expected), 0.0);
}

fn bass_tone(name: &str) -> Track {
    let pcm: Vec<_> = (0..96_000)
        .flat_map(|frame| {
            let value = (28672. * (std::f64::consts::TAU * frame as f64 / 960.).sin()).round() as i32;
            [value, -value]
        })
        .collect();
    track(name, 1, &pcm)
}

fn peak(audio: &[f32]) -> f32 {
    audio.iter().map(|x| x.abs()).fold(0., f32::max)
}

fn sustained_effects() -> [DspSettings; 2] {
    let compressor = Compressor {
        enabled: true,
        threshold_db: -36.,
        ratio: 12.,
        attack_ms: 200.,
        release_ms: 2000.,
        ..Compressor::default()
    };
    let notch = Band { kind: FilterKind::Notch, frequency_hz: 50., q: 12., ..Band::default() };
    [
        DspSettings { compressor, ..DspSettings::default() },
        DspSettings { eq_enabled: true, bands: vec![notch], ..DspSettings::default() },
    ]
}

#[test]
fn paused_edits_keep_the_compressor_and_unchanged_filters_warm() {
    let source = bass_tone("paused_edits");
    for settings in sustained_effects() {
        for undo in [false, true] {
            let (engine, _, mut output) = pull_engine_with(RATE, EngineConfig::default());
            engine.set_dsp(settings.clone()).unwrap();
            engine.play(vec![source.clone()]);
            engine.sync();
            let audio = output.pull_exact(62_400);
            let before = peak(&audio[2 * 60_960..]);
            engine.pause();
            engine.sync();
            assert_eq!(output.pull(2400).1, StreamState::Paused);
            if undo {
                // Even if the output polls while paused, bypassing and restoring
                // the profile must not discard the history of the last sound.
                engine.set_dsp(DspSettings::default()).unwrap();
                assert_eq!(output.pull(1).1, StreamState::Paused);
                engine.set_dsp(settings.clone()).unwrap();
            } else {
                let mut edit = settings.clone();
                edit.eq_enabled = true;
                edit.bands.push(Band {
                    kind: FilterKind::HighShelf,
                    gain_db: -0.1,
                    frequency_hz: 6000.0,
                    ..Band::default()
                });
                engine.set_dsp(edit).unwrap();
            }
            assert_eq!(output.pull(1).1, StreamState::Paused);
            engine.resume();
            engine.sync();
            let after = peak(&output.pull_exact(2400)[2 * 960..]);
            assert!((after - before).abs() <= before * 0.05 + 0.0005, "undo {undo}: {before} to {after}");
        }
    }
}

#[test]
fn tempo_edits_keep_the_signal_history_while_playing_and_paused() {
    let source = bass_tone("retime");
    for settings in sustained_effects() {
        for paused in [false, true] {
            let (engine, _, mut output) = pull_engine_with(RATE, EngineConfig::default());
            engine.set_dsp(settings.clone()).unwrap();
            engine.play(vec![source.clone()]);
            engine.sync();
            let audio = output.pull_exact(62_400);
            let before = peak(&audio[2 * 60_960..]);
            if paused {
                engine.pause();
                engine.sync();
                assert_eq!(output.pull(2400).1, StreamState::Paused);
            }
            engine.set_speed(PlaybackSpeed { tempo: 1.01, pitch_semitones: 0.0 }).unwrap();
            engine.sync();
            if paused {
                assert_eq!(output.pull(1).1, StreamState::Paused);
                engine.resume();
                engine.sync();
            }
            // After both ramps, the notch should still reject the 50 Hz tone
            // and the compressor should still be at its previous gain.
            let after = peak(&output.pull_exact(3360)[2 * 1920..]);
            assert!((after - before).abs() <= before * 0.05 + 0.0005, "paused {paused}: {before} to {after}");
        }
    }
}

#[test]
fn reconnecting_during_a_tempo_change_aligns_the_filters_with_the_media_clock() {
    let source = bass_tone("retime_device");
    for settings in sustained_effects() {
        for rendered in [0, 320, 960, 1600, 10_000] {
            let (engine, _, mut output) = pull_engine_with(RATE, EngineConfig::default());
            engine.set_dsp(settings.clone()).unwrap();
            engine.play(vec![source.clone()]);
            engine.sync();
            output.set_latency(240);
            let audio = output.pull_exact(62_400);
            let before = peak(&audio[2 * 60_960..]);
            for tempo in [1.02, 1.01] {
                engine.set_speed(PlaybackSpeed { tempo, pitch_semitones: 0.0 }).unwrap();
                engine.sync();
            }
            if rendered > 0 {
                output.pull_exact(rendered);
            }
            let at = engine.position().unwrap().frame;
            output.device_changed();
            engine.sync();
            assert_eq!(engine.position().unwrap().frame, at);
            let after = peak(&output.pull_exact(4800)[2 * 960..]);
            assert!((after - before).abs() <= before * 0.07 + 0.001, "after {rendered} frames: {before} to {after}");
        }
    }
}

#[test]
fn successive_tempo_changes_keep_the_notch_at_the_phase_of_the_restarted_signal() {
    let source = bass_tone("retime_twice");
    let [_, notch] = sustained_effects();
    for tempo in [0.5, 1.25, 1.5, 2.] {
        let (engine, _, mut output) = pull_engine_with(RATE, EngineConfig::default());
        engine.set_dsp(notch.clone()).unwrap();
        engine.play(vec![source.clone()]);
        engine.sync();
        output.set_latency(240);
        let before = output.pull_exact(62_400);
        assert!(peak(&before[2 * 60_960..]) < 0.001);
        engine.set_speed(PlaybackSpeed { tempo, pitch_semitones: 0. }).unwrap();
        engine.sync();
        output.pull_exact(4800);

        engine.set_speed(PlaybackSpeed::default()).unwrap();
        engine.sync();
        let after = peak(&output.pull_exact(4800)[2 * 1920..]);
        assert!(after < 0.001, "50 Hz leaked through after {tempo}x: {after}");
    }
}

#[test]
fn a_tempo_edit_cannot_cancel_a_pending_seek_reset() {
    let mut pcm = [16_384, -8192].repeat(24_000);
    pcm.extend([0, 0].repeat(24_000));
    let source = track("seek_then_retime", 1, &pcm);
    for mid_fade in [false, true] {
        let (engine, _, mut output) = pull_engine_with(RATE, EngineConfig::default());
        let band = Band { kind: FilterKind::HighCut, frequency_hz: 20., q: 12., ..Band::default() };
        engine.set_dsp(DspSettings { eq_enabled: true, bands: vec![band], ..DspSettings::default() }).unwrap();
        engine.play(vec![source.clone()]);
        engine.sync();
        assert!(peak(&output.pull_exact(12_000)) > 0.4);
        engine.seek_to_frame(24_000);
        engine.sync();
        if mid_fade {
            output.pull_exact(320);
        }
        // Both a superseded flush and one already fading must clear the old filter tail.
        engine.set_speed(PlaybackSpeed::linked(1.05)).unwrap();
        engine.sync();
        engine.set_speed(PlaybackSpeed::linked(1.1)).unwrap();
        engine.sync();
        assert_eq!(peak(&output.pull_exact(4800)[2 * 960..]), 0.0, "mid fade: {mid_fade}");
    }
}

#[test]
fn reconnecting_keeps_bass_filters_and_compression_at_the_level_playing_before_the_switch() {
    let source = bass_tone("resume");
    for settings in sustained_effects() {
        for rate in [32000, 44100, RATE, 96000] {
            let (engine, _, mut output) = pull_engine_with(RATE, EngineConfig::default());
            engine.play(vec![source.clone()]);
            engine.sync();
            // The first output has already queued the whole recording before
            // the listener enables the effects.
            engine.set_dsp(settings.clone()).unwrap();
            output.set_latency(240);
            let audio = output.pull_exact(57_600 + 240);
            let before = peak(&audio[2 * 56_640..2 * 57_600]);
            assert_eq!(engine.position().unwrap().frame, 57_600);
            output.set_rate(rate);
            output.device_changed();
            engine.sync();
            let start = output.pull_exact(rate as usize / 10);
            assert!(start[0].abs() < 0.00002);
            let after = peak(&start[rate as usize / 25..]);
            assert!(after <= before * 1.05 + 0.0005, "{rate} Hz: {before} to {after}");
            if settings.compressor.enabled {
                assert!(after > 0.92 * before);
            }
            assert_eq!(engine.position().unwrap().frame, 62_400);
            output.device_changed();
            engine.sync();
            let peak_again = peak(&output.pull_exact(rate as usize / 10));
            assert!(peak_again <= before * 1.05 + 0.0005, "second switch at {rate} Hz: {peak_again}");
        }
    }
}

#[test]
fn reopening_at_a_new_rate_recalculates_filters_that_were_out_of_range() {
    let pcm = [0, 0, 8192, -4096, -8192, 4096].repeat(8000);
    let settings = DspSettings {
        eq_enabled: true,
        bands: vec![Band { frequency_hz: 16000.0, gain_db: 6.0, ..Band::default() }],
        ..DspSettings::default()
    };
    let (engine, _, mut output) = pull_engine(32_000);
    engine.set_dsp(settings.clone()).unwrap();
    engine.play(vec![track("rate", 1, &pcm)]);
    engine.sync();
    output.pull_exact(3200);
    assert_eq!(engine.position().unwrap().frame, 4800);
    output.set_rate(RATE);
    output.device_changed();
    engine.sync();
    assert_eq!(output.opened(), 2);
    let mut expected = pcm_to_f32(&pcm[9600..], 16);
    Processor::new(settings.prepare(RATE).unwrap()).process(&mut expected);
    let actual = output.pull_to_end();
    assert_eq!(actual.len(), expected.len());
    assert_eq!(common::max_abs_diff(&actual, &expected), 0.0);
}
