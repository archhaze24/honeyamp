use super::*;
use std::f64::consts::TAU;

const RATE: u32 = 48_000;

fn equalizer(bands: Vec<Band>) -> DspSettings {
    DspSettings { eq_enabled: true, bands, ..DspSettings::default() }
}

fn preamp(db: f32, rate: u32) -> DspPlan {
    DspSettings { eq_enabled: true, preamp_db: db, ..DspSettings::default() }.prepare(rate).unwrap()
}

fn close(actual: f32, expected: f32, tolerance: f32) {
    assert!((actual - expected).abs() <= tolerance, "{actual} differs from {expected} by more than {tolerance}");
}

#[test]
fn graphic_sliders_cover_the_range_and_resize_on_a_log_scale() {
    assert_eq!(graphic_bands(0).len(), 3);
    assert_eq!(graphic_bands(usize::MAX).len(), MAX_BANDS);
    let octaves = graphic_bands(10);
    assert_eq!(octaves[5].frequency_hz, 1000.0);
    assert_eq!(octaves[9].frequency_hz, 16000.0);
    for count in 3..=MAX_BANDS {
        let bands = graphic_bands(count);
        assert_eq!(bands.len(), count);
        assert!(bands.windows(2).all(|pair| pair[0].frequency_hz < pair[1].frequency_hz));
        assert!(equalizer(bands).prepare(RATE).unwrap().is_bypassed());
    }

    let mut old = graphic_bands(3);
    old[0].gain_db = -6.0;
    old[1].gain_db = 12.0;
    old[1].enabled = false;
    old[2].gain_db = 6.0;
    assert_eq!(resize_graphic(&old, 3), old);
    let new = resize_graphic(&old, 5);
    for (band, expected) in new.iter().zip([-6.0, -3.0, 0.0, 3.0, 6.0]) {
        close(band.gain_db, expected, 0.01);
    }
    assert_eq!(resize_graphic(&[], 10), octaves);
    old[1].enabled = true;
    old[1].gain_db = -4.000003;
    old[2].gain_db = 12.0;
    assert_eq!(resize_graphic(&old, 5)[4].gain_db, 12.0);
}

#[test]
fn invalid_controls_are_rejected_even_when_disabled() {
    let settings = DspSettings { bands: vec![Band::default()], ..DspSettings::default() };
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -100.0, 20001.0] {
        for field in 0..9 {
            let mut bad = settings.clone();
            match field {
                0 => bad.preamp_db = invalid,
                1 => bad.bands[0].frequency_hz = invalid,
                2 => bad.bands[0].gain_db = invalid,
                3 => bad.bands[0].q = invalid,
                4 => bad.compressor.threshold_db = invalid,
                5 => bad.compressor.ratio = invalid,
                6 => bad.compressor.attack_ms = invalid,
                7 => bad.compressor.release_ms = invalid,
                _ => bad.compressor.makeup_db = invalid,
            }
            assert!(bad.prepare(RATE).is_err(), "{bad:?}");
        }
    }
    assert!(equalizer(vec![Band::default(); MAX_BANDS + 1]).validate().is_err());
    assert!(settings.prepare(0).is_err());
    assert!(settings.prepare(u32::MAX).is_err());
    assert!(DspPlan::bypass(0).is_bypassed());
    assert_eq!(DspPlan::bypass(0).response_db(100.0), 0.0);
}

#[test]
fn bypass_and_flat_controls_preserve_every_bit() {
    let mut disabled = DspSettings { preamp_db: 6.0, ..DspSettings::default() };
    disabled.bands.push(Band { kind: FilterKind::Notch, ..Band::default() });
    let mut flat = equalizer(graphic_bands(10));
    flat.bands.push(Band { kind: FilterKind::LowCut, enabled: false, ..Band::default() });
    flat.compressor = Compressor { enabled: true, ratio: 1.0, ..Compressor::default() };
    for settings in [DspSettings::default(), disabled, flat] {
        let plan = settings.prepare(RATE).unwrap();
        assert!(plan.is_bypassed());
        let mut audio = [0.0, -0.0, 2.0, -1.5, f32::from_bits(1), f32::NAN];
        let bits = audio.map(f32::to_bits);
        Processor::new(plan).process(&mut audio);
        assert_eq!(audio.map(f32::to_bits), bits);
    }
}

#[test]
fn mono_averages_both_channels_with_eq_and_compression_off() {
    let settings = DspSettings { mono: true, preamp_db: 6.0, ..DspSettings::default() };
    let plan = settings.prepare(RATE).unwrap();
    assert!(!plan.is_bypassed());
    let mut processor = Processor::new(plan);
    for (mut frame, expected) in [
        ([1.0, 0.0], 0.5),
        ([0.0, -0.5], -0.25),
        ([0.75, 0.75], 0.75),
        ([1.0, -1.0], 0.0),
        ([-0.75, 0.25], -0.25),
        ([f32::MAX, f32::MAX], f32::MAX),
        ([f32::MAX, -f32::MAX], 0.0),
    ] {
        processor.process(&mut frame);
        assert_eq!(frame, [expected; 2]);
    }
}

#[test]
fn mono_mixes_before_the_float_ceiling_and_leaves_peaks_for_the_output_limiter() {
    let settings = DspSettings { eq_enabled: true, preamp_db: 6.0, mono: true, ..DspSettings::default() };
    let mut audio = [f32::MAX, 0.0, 1.0, 0.5, f32::MAX, f32::MAX];
    Processor::new(settings.prepare(RATE).unwrap()).process(&mut audio);
    let gain = db_to_linear(6.0) as f32;
    close(audio[0] / f32::MAX, gain * 0.5, 1e-6);
    assert_eq!(audio[0], audio[1]);
    close(audio[2], gain * 0.75, 1e-6);
    assert_eq!(audio[2], audio[3]);
    assert_eq!(&audio[4..], &[f32::MAX; 2]);
}

#[test]
fn switching_mono_preserves_stereo_eq_and_compressor_history() {
    let mut settings = equalizer(vec![Band { frequency_hz: 50.0, gain_db: 9.0, q: 12.0, ..Band::default() }]);
    settings.compressor.enabled = true;
    let stereo = settings.prepare(RATE).unwrap();
    let mut reference = Processor::new(stereo);
    let mut processor = Processor::new(stereo);
    let fade = RATE as usize / 100;
    for mono in [false, true, false] {
        settings.mono = mono;
        processor.set_plan(settings.prepare(RATE).unwrap());
        let mut audio = [1.0, 0.0].repeat(2 * fade);
        let mut expected = audio.clone();
        reference.process(&mut expected);
        processor.process(&mut audio);
        for (frame, &pair) in audio.as_chunks::<2>().0.iter().zip(expected.as_chunks::<2>().0).skip(fade) {
            assert_eq!(*frame, if mono { [pair[0] * 0.5; 2] } else { pair });
        }
    }
}

#[test]
fn rapid_mono_switches_fade_both_ways_and_return_to_exact_bypass() {
    let stereo = DspSettings::default().prepare(RATE).unwrap();
    let mono = DspSettings { mono: true, ..DspSettings::default() }.prepare(RATE).unwrap();
    let mut processor = Processor::new(stereo);
    processor.process(&mut [1.0, 0.0]);
    let fade = RATE as usize / 100;
    let mut audio = [1.0, 0.0].repeat(2 * fade);
    processor.set_plan(mono);
    // Interrupt the first fade halfway through, then change the pending edit twice.
    processor.process(&mut audio[..fade]);
    processor.set_plan(stereo);
    processor.set_plan(mono);
    processor.set_plan(stereo);
    processor.process(&mut audio[fade..]);
    let frames = audio.as_chunks::<2>().0;
    assert_eq!(frames[fade / 2 - 1], [0.75, 0.25]);
    assert_eq!(frames[fade - 1], [0.5, 0.5]);
    assert_eq!(frames[fade + fade / 2 - 1], [0.75, 0.25]);
    assert_eq!(frames[2 * fade - 1], [1.0, 0.0]);
    assert!(frames.windows(2).all(|pair| (pair[0][0] - pair[1][0]).abs() < 0.002));
    assert!(frames.iter().all(|[l, r]| l + r == 1.0));

    processor.set_plan(mono);
    processor.set_plan(stereo);
    let mut dry = [-0.0, f32::from_bits(1), f32::NAN, 1.0];
    let bits = dry.map(f32::to_bits);
    processor.process(&mut dry);
    assert_eq!(dry.map(f32::to_bits), bits);
}

#[test]
fn the_float_ceiling_preserves_channel_balance_before_the_output_limiter() {
    let shelf = Band { kind: FilterKind::LowShelf, frequency_hz: 1000., q: 12., gain_db: 12., ..Band::default() };
    let mut settings = equalizer(vec![shelf; MAX_BANDS]);
    settings.preamp_db = -18.;
    let mut processor = Processor::new(settings.prepare(RATE).unwrap());
    let mut last = 0.;
    let mut loud = false;
    for i in 0..RATE / 2 {
        let sample = (TAU * 708. * f64::from(i) / f64::from(RATE)).sin() as f32 * 0.875;
        let mut frame = [sample, -sample * 0.25];
        processor.process(&mut frame);
        assert!(frame[0].is_finite());
        let normalized = frame[0] / f32::MAX;
        loud |= normalized.abs() > 0.99;
        // A 708 Hz sine advances by less than 0.1 per sample. Clamping a channel
        // independently would introduce jumps close to 2 on every zero crossing.
        if i >= RATE / 3 {
            assert!((normalized - last).abs() < 0.1);
        }
        last = normalized;
        assert_eq!(frame[1], -0.25 * frame[0]);
    }
    assert!(loud);
}

#[test]
fn preamp_works_alone_and_leaves_peaks_for_the_output_limiter() {
    let plan = preamp(6.0, RATE);
    let mut audio = [1.0, -0.5, 0.25];
    Processor::new(plan).process(&mut audio);
    close(audio[0], 1.9952623, 1e-6);
    assert_eq!(audio[1], -audio[0] * 0.5);
    assert_eq!(audio[2], 0.25);
    assert_eq!(plan.response_db(1000.0), 6.0);
    assert_eq!(plan.auto_preamp_db(), 0.0);
}

fn response(kind: FilterKind) -> DspPlan {
    equalizer(vec![Band { kind, gain_db: 6.0, q: std::f32::consts::FRAC_1_SQRT_2, ..Band::default() }])
        .prepare(RATE)
        .unwrap()
}

#[test]
fn cuts_notch_and_shelves_have_the_expected_endpoints_and_centers() {
    for (kind, dc, center, nyquist) in [
        (FilterKind::Peak, 0.0, 6.0, 0.0),
        (FilterKind::LowShelf, 6.0, 3.0, 0.0),
        (FilterKind::HighShelf, 0.0, 3.0, 6.0),
        (FilterKind::LowCut, -180.0, -3.0103, 0.0),
        (FilterKind::HighCut, 0.0, -3.0103, -180.0),
        (FilterKind::Notch, 0.0, -180.0, 0.0),
    ] {
        let plan = response(kind);
        close(plan.response_db(0.0), dc, 0.0001);
        close(plan.response_db(1000.0), center, 0.0001);
        close(plan.response_db(24000.0), nyquist, 0.0001);
        assert_eq!(plan.response_db(95000.0), plan.response_db(24000.0));
        assert!(plan.response_db(f32::NAN).is_finite());
    }
}

// Use a whole number of cycles and discard the first half to let the filter settle.
fn measured_db(plan: DspPlan, hz: f32) -> f32 {
    let rate = plan.sample_rate();
    let samples = rate as usize / 5;
    let mut audio = Vec::with_capacity(samples * 2);
    for frame in 0..samples {
        let angle = TAU * f64::from(hz) * frame as f64 / f64::from(rate);
        audio.extend([angle.sin() as f32, 0.0]);
    }
    Processor::new(plan).process(&mut audio);
    let mut energy = 0.0;
    for &[left, right] in audio[samples..].as_chunks::<2>().0 {
        assert_eq!(right, 0.0);
        energy += f64::from(left).powi(2);
    }
    (10.0 * (energy * 4.0 / samples as f64).log10()) as f32
}

#[test]
fn measured_gain_matches_the_graph_for_all_shapes_and_cascades() {
    for kind in [
        FilterKind::Peak,
        FilterKind::LowShelf,
        FilterKind::HighShelf,
        FilterKind::LowCut,
        FilterKind::HighCut,
        FilterKind::Notch,
    ] {
        let plan = response(kind);
        for hz in [500.0, 2000.0] {
            close(measured_db(plan, hz), plan.response_db(hz), 0.001);
        }
    }
    let mut eq = equalizer(vec![
        Band { gain_db: -12.0, q: 4.0, ..Band::default() },
        Band { gain_db: 4.0, kind: FilterKind::HighShelf, frequency_hz: 6000.0, ..Band::default() },
    ]);
    eq.preamp_db = -3.0;
    for rate in [44_100, RATE, 96_000] {
        let plan = eq.prepare(rate).unwrap();
        for hz in [880.0, 1000.0, 8000.0] {
            close(measured_db(plan, hz), plan.response_db(hz), 0.001);
        }
    }
}

#[test]
fn q_controls_peak_width_and_auto_preamp_tracks_combined_boost() {
    let mut eq = equalizer(vec![Band { gain_db: -12.0, q: 4.0, ..Band::default() }]);
    close(measured_db(eq.prepare(RATE).unwrap(), 880.0), -5.86, 0.01);
    eq.bands[0].q = 1.0;
    close(measured_db(eq.prepare(RATE).unwrap(), 880.0), -11.06, 0.01);
    eq.bands[0].gain_db = 6.0;
    eq.bands.push(eq.bands[0]);
    eq.preamp_db = -4.0;
    assert_eq!(eq.prepare(RATE).unwrap().auto_preamp_db(), -12.0);
    eq.bands[1].enabled = false;
    assert_eq!(eq.prepare(RATE).unwrap().auto_preamp_db(), -6.0);
    eq.bands = vec![eq.bands[0]; MAX_BANDS];
    assert_eq!(eq.prepare(RATE).unwrap().auto_preamp_db(), -18.0);
}

#[test]
fn automatic_headroom_ignores_roundoff_on_filters_without_boost() {
    for kind in [FilterKind::LowCut, FilterKind::HighCut, FilterKind::Notch] {
        assert_eq!(response(kind).auto_preamp_db(), 0.0, "{kind:?}");
    }
}

#[test]
fn automatic_headroom_finds_shelf_resonance_just_below_nyquist() {
    let band = Band { kind: FilterKind::HighShelf, frequency_hz: 19999.0, q: 3.0, gain_db: 6.0, enabled: true };
    let plan = equalizer(vec![band]).prepare(40_000).unwrap();
    let peak = (0..=200).map(|i| plan.response_db(19998.0 + i as f32 * 0.01)).fold(0.0, f32::max);
    let residual = peak + plan.auto_preamp_db();
    assert!((-0.11..=0.001).contains(&residual), "peak {peak}, residual {residual}");
}

#[test]
fn changes_of_rate_drop_old_history_and_restore_bands_below_nyquist() {
    let eq = equalizer(vec![Band { gain_db: 6.0, frequency_hz: 16000.0, ..Band::default() }]);
    let high = eq.prepare(96_000).unwrap();
    let low = eq.prepare(32_000).unwrap();
    assert!(low.is_bypassed());
    assert!(eq.prepare(8000).unwrap().is_bypassed());
    close(measured_db(high, 16000.0), 6.0, 0.001);
    let mut processor = Processor::new(high);
    processor.process(&mut [1.0, 1.0]);
    processor.set_plan(low);
    let mut audio = [0.0; 128];
    processor.process(&mut audio);
    assert_eq!(audio, [0.0; 128]);
    processor.set_plan(high);
    audio[0] = 1.0;
    let mut expected = audio;
    Processor::new(high).process(&mut expected);
    processor.process(&mut audio);
    assert_eq!(audio, expected);
}

#[test]
fn compressor_links_channels_and_obeys_attack_ratio_release_and_makeup() {
    let mut settings = DspSettings {
        preamp_db: 6.0,
        compressor: Compressor { enabled: true, attack_ms: 10.0, release_ms: 100.0, ..Compressor::default() },
        ..DspSettings::default()
    };
    for rate in [44_100, RATE, 96_000] {
        let mut processor = Processor::new(settings.prepare(rate).unwrap());
        let mut loud = [1.0, -0.25].repeat(rate as usize / 5);
        processor.process(&mut loud);
        // 18 dB above the threshold at 3:1 gives 12 dB reduction after settling.
        let target = db_to_linear(-12.0) as f32;
        let decay = (-1.0_f32).exp();
        close(loud[(rate as usize / 100 - 1) * 2], target + (1.0 - target) * decay, 1e-6);
        close(loud[loud.len() - 2], target, 1e-6);
        assert!(loud.as_chunks::<2>().0.iter().all(|[l, r]| *r == *l * -0.25));
        let mut quiet = [0.02, -0.04].repeat(rate as usize / 10);
        processor.process(&mut quiet);
        close(quiet[quiet.len() - 1] / -0.04, 1.0 - (1.0 - target) * decay, 1e-6);
    }

    settings.compressor.makeup_db = 6.0;
    let mut loud_right = [-0.5, 1.0].repeat(12_000);
    Processor::new(settings.prepare(RATE).unwrap()).process(&mut loud_right);
    close(loud_right[23999], db_to_linear(-6.0) as f32, 1e-6);
    assert_eq!(loud_right[23998], -0.5 * loud_right[23999]);
}

#[test]
fn preamp_precedes_compression_and_makeup_follows_it() {
    let mut settings = DspSettings {
        eq_enabled: true,
        preamp_db: -6.0,
        compressor: Compressor { enabled: true, ratio: 2.0, makeup_db: 6.0, ..Compressor::default() },
        ..DspSettings::default()
    };
    let mut audio = [1.0; 24000];
    Processor::new(settings.prepare(RATE).unwrap()).process(&mut audio);
    close(audio[23999], db_to_linear(-6.0) as f32, 1e-6);
    settings.compressor.ratio = 1.0;
    let mut frame = [0.25, -0.5];
    Processor::new(settings.prepare(RATE).unwrap()).process(&mut frame);
    assert_eq!(frame, [0.25, -0.5]);
}

#[test]
fn switching_to_unity_ratio_keeps_only_makeup_after_the_fade() {
    let mut settings = DspSettings {
        compressor: Compressor { enabled: true, release_ms: 2000.0, makeup_db: 3.0, ..Compressor::default() },
        ..DspSettings::default()
    };
    let mut processor = Processor::new(settings.prepare(RATE).unwrap());
    processor.process(&mut [1.0; 4096]);
    settings.compressor.ratio = 1.0;
    processor.set_plan(settings.prepare(RATE).unwrap());
    let mut audio = [1.0; 960];
    processor.process(&mut audio);
    close(audio[959], db_to_linear(3.0) as f32, 1e-6);
}

#[test]
fn moving_controls_during_a_fade_keeps_the_latest_edit_without_a_step() {
    for rate in [44_100, RATE, 96_000] {
        let mut processor = Processor::new(DspPlan::bypass(rate));
        processor.process(&mut [1.0, -1.0]);
        let frames = rate as usize / 100;
        let mut audio = [1.0, -1.0].repeat(2 * frames + 1);
        let split = (frames / 2) * 2;
        processor.set_plan(preamp(6.0, rate));
        processor.process(&mut audio[..split]);
        processor.set_plan(preamp(-18.0, rate));
        processor.set_plan(DspPlan::bypass(rate));
        processor.process(&mut audio[split..]);
        let pairs = audio.as_chunks::<2>().0;
        assert!(pairs.iter().all(|[l, r]| *l == -*r));
        assert!(pairs.windows(2).all(|pair| (pair[0][0] - pair[1][0]).abs() < 0.004));
        close(pairs[frames - 1][0], db_to_linear(6.0) as f32, 1e-6);
        assert_eq!(pairs[frames * 2], [1.0, -1.0]);
    }
}

#[test]
fn edits_undone_before_the_next_callback_make_no_sound_change() {
    let mut processor = Processor::new(DspPlan::bypass(RATE));
    processor.process(&mut [0.1, 0.1]);
    processor.set_plan(preamp(6.0, RATE));
    processor.set_plan(preamp(-18.0, RATE));
    processor.set_plan(DspPlan::bypass(RATE));
    let mut audio = [0.125; 2048];
    processor.process(&mut audio);
    assert_eq!(audio, [0.125; 2048]);
}

#[test]
fn bypass_starts_on_the_same_frame_for_any_buffer_size() {
    let mut processor = Processor::new(preamp(-6.0, RATE));
    processor.process(&mut [0.1, 0.1]);
    processor.set_plan(DspPlan::bypass(RATE));
    let mut audio = [0.0; 964];
    audio[960] = -0.0;
    audio[961] = f32::NAN;
    let bits = audio[960..].iter().map(|sample: &f32| sample.to_bits()).collect::<Vec<_>>();
    processor.process(&mut audio);
    assert!(audio[960..].iter().map(|sample| sample.to_bits()).eq(bits));
}

#[test]
fn reset_on_seek_uses_the_last_plan_and_forgets_all_tails() {
    let mut processor = Processor::new(response(FilterKind::Notch));
    processor.process(&mut [1.0, -1.0]);
    processor.set_plan(response(FilterKind::LowCut));
    processor.process(&mut [0.1, 0.1]);
    processor.set_plan(preamp(-6.0, RATE));
    processor.reset();
    let mut audio = [0.0, 0.0, 1.0, -1.0];
    processor.process(&mut audio);
    assert_eq!(&audio[..2], &[0.0, 0.0]);
    close(audio[2], db_to_linear(-6.0) as f32, 1e-6);
    assert_eq!(audio[2], -audio[3]);
}

#[test]
fn equalizer_and_compressor_are_independent_of_callback_boundaries() {
    let mut eq = equalizer(vec![Band { frequency_hz: 42.0, q: 8.0, gain_db: 9.0, ..Band::default() }]);
    eq.compressor.enabled = true;
    let plan = eq.prepare(RATE).unwrap();
    let mut audio: Vec<_> = (0..4096).map(|i| (i as f32 * 0.1).sin()).collect();
    let mut expected = audio.clone();
    Processor::new(plan).process(&mut expected);
    let mut processor = Processor::new(plan);
    for block in audio.chunks_mut(126) {
        processor.set_plan(plan);
        processor.process(block);
    }
    assert_eq!(audio, expected);
}

fn compare_eq_callback(blocks: &mut Processor, single: &mut Processor, samples: usize) {
    let mut audio: Vec<_> = (0..samples)
        .map(|i| match i % 47 {
            0 => f32::from_bits(1),
            1 => -f32::MIN_POSITIVE,
            9 => f32::NAN,
            16 => f32::INFINITY,
            23 => f32::NEG_INFINITY,
            44 => -0.0,
            _ => (i * 131 % 521) as f32 / 261.0 - 1.0,
        })
        .collect();
    if !samples.is_multiple_of(2) {
        audio[samples - 1] = f32::from_bits(0x7fc0_0001);
    }
    let mut expected = audio.clone();
    for frame in expected.as_chunks_mut::<2>().0 {
        single.process(frame);
    }
    blocks.process(&mut audio);
    for (i, (actual, expected)) in audio.into_iter().zip(expected).enumerate() {
        assert_eq!(actual.to_bits(), expected.to_bits(), "sample {i} of {samples}");
    }
}

#[test]
fn stereo_eq_blocks_and_tails_match_single_frames() {
    let cases = [
        (1, 44_100, false, false),
        (5, RATE, true, true),
        (MAX_BANDS, RATE, false, false),
        (MAX_BANDS, 384_000, true, false),
    ];
    for (count, rate, compress, mono) in cases {
        let mut eq = equalizer(graphic_bands(count));
        eq.bands.truncate(count);
        for (i, band) in eq.bands.iter_mut().enumerate() {
            band.gain_db = [2.0, -1.0, 3.0, -2.0][i % 4];
        }
        eq.preamp_db = -3.0;
        eq.compressor.enabled = compress;
        eq.mono = mono;
        let plan = eq.prepare(rate).unwrap();
        let mut blocks = Processor::new(plan);
        let mut single = Processor::new(plan);
        for samples in (0..=17).chain([63, 128, 255, 512, 1024, 1025, 4096]) {
            compare_eq_callback(&mut blocks, &mut single, samples);
        }
    }
}

#[test]
fn stereo_eq_blocks_preserve_history_through_interrupted_edits_and_bypass() {
    let mut eq = equalizer(vec![
        Band { gain_db: 2.0, kind: FilterKind::HighShelf, ..Band::default() },
        Band { frequency_hz: 50.0, q: 12.0, kind: FilterKind::Notch, ..Band::default() },
    ]);
    eq.compressor.enabled = true;
    let start = eq.prepare(RATE).unwrap();
    let mut blocks = Processor::new(start);
    let mut single = Processor::new(start);
    compare_eq_callback(&mut blocks, &mut single, 513);

    eq.bands[0].gain_db = 1.9;
    let retuned = eq.prepare(RATE).unwrap();
    eq.bands[0].gain_db = 0.0;
    eq.mono = true;
    let notch = eq.prepare(RATE).unwrap();
    let dry = DspPlan::bypass(RATE);
    for (plan, samples) in [(retuned, 173), (notch, 2049), (notch, 512), (dry, 1025), (start, 1024), (start, 257)] {
        blocks.set_plan(plan);
        single.set_plan(plan);
        compare_eq_callback(&mut blocks, &mut single, samples);
    }
}

#[test]
fn changing_only_preamp_preserves_the_existing_filter_tail() {
    let mut eq = equalizer(vec![Band { frequency_hz: 20.0, q: 12.0, gain_db: 12.0, ..Band::default() }]);
    let mut processor = Processor::new(eq.prepare(RATE).unwrap());
    let mut audio = [0.0; 2048];
    audio[0] = 1.0;
    let mut expected = audio;
    Processor::new(eq.prepare(RATE).unwrap()).process(&mut expected);
    processor.process(&mut audio[..128]);
    eq.preamp_db = -6.0;
    processor.set_plan(eq.prepare(RATE).unwrap());
    processor.process(&mut audio[128..]);
    assert!(expected[2046].abs() > 0.00001);
    close(audio[2046], expected[2046] * db_to_linear(-6.0) as f32, 1e-9);
}

#[test]
fn invalid_input_cannot_poison_feedback_or_the_compressor() {
    let mut eq = equalizer(vec![Band { kind: FilterKind::HighShelf, gain_db: 6.0, ..Band::default() }]);
    eq.compressor.enabled = true;
    let mut input = [f32::NAN, f32::INFINITY, 0.125, -0.25, 0.0, 0.0];
    Processor::new(eq.prepare(RATE).unwrap()).process(&mut input);
    assert!(input.iter().all(|sample| sample.is_finite()));
    assert!(input[2] > 0.0 && input[3] < 0.0);
}

#[test]
fn maximum_resonance_and_stacked_boosts_keep_the_output_finite() {
    let shelf = Band { kind: FilterKind::LowShelf, gain_db: 12.0, q: 12.0, ..Band::default() };
    let plan = equalizer(vec![shelf; MAX_BANDS]).prepare(RATE).unwrap();
    let mut audio = vec![0.0; 32_000];
    audio[0] = 1.0;
    Processor::new(plan).process(&mut audio);
    assert!(audio.iter().all(|sample| sample.is_finite()));
    assert!(audio.iter().any(|sample| sample.abs() > 1.0));
}
