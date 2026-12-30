//! Pull at known frame positions to change controls while all remaining audio is buffered.

use crate::common::{self, harness::pull_engine, pcm_to_f32, write_wav_pcm};
use honeyamp_audio::Track;
use honeyamp_audio::dsp::{Band, Compressor, DspProfile, DspProfiles, DspSettings, FilterKind, Processor};
use honeyamp_audio::loudness::db_to_linear;
use honeyamp_audio::output::StreamState;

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
    let at = |preamp_db| DspProfile {
        settings: DspSettings { eq_enabled: true, preamp_db, ..DspSettings::default() },
        auto_preamp: false,
    };
    let mut profiles =
        DspProfiles { fallback: at(-3.0), outputs: [("usb:a".into(), at(6.0)), ("usb:b".into(), at(-18.0))].into() };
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
    profiles.outputs.insert("usb:a".into(), at(7.0));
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

#[test]
fn reconnecting_keeps_bass_filters_and_compression_at_the_level_playing_before_the_switch() {
    use crate::common::harness::pull_engine_with;
    use honeyamp_audio::EngineConfig;
    let pcm: Vec<_> = (0..96_000)
        .flat_map(|frame| {
            let value = (28672. * (std::f64::consts::TAU * frame as f64 / 960.).sin()).round() as i32;
            [value, -value]
        })
        .collect();
    let source = track("resume", 1, &pcm);
    let compressor = Compressor {
        enabled: true,
        threshold_db: -36.,
        ratio: 12.,
        attack_ms: 200.,
        release_ms: 2000.,
        ..Compressor::default()
    };
    let notch = Band { kind: FilterKind::Notch, frequency_hz: 50., q: 12., ..Band::default() };
    let peak = |audio: &[f32]| audio.iter().map(|x| x.abs()).fold(0., f32::max);
    for settings in [
        DspSettings { compressor, ..DspSettings::default() },
        DspSettings { eq_enabled: true, bands: vec![notch], ..DspSettings::default() },
    ] {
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
