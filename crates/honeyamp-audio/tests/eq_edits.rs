use honeyamp_audio::dsp::{Band, DspPlan, DspSettings, FilterKind, Processor, graphic_bands};
use std::f64::consts::TAU;

const RATE: u32 = 48_000;
const FADE_FRAMES: usize = RATE as usize / 100;

fn plan(bands: &[Band]) -> DspPlan {
    DspSettings { eq_enabled: true, bands: bands.to_vec(), ..Default::default() }.prepare(RATE).unwrap()
}

// Different phases exercise both filter histories, including an edit at a signal peak.
fn tone(hz: f32, frames: u32) -> Vec<f32> {
    (0..frames)
        .flat_map(|i| {
            let (sin, cos) = (TAU * f64::from(hz) * f64::from(i) / f64::from(RATE)).sin_cos();
            [sin as f32, -0.5 * cos as f32]
        })
        .collect()
}

#[test]
fn a_settled_notch_stays_quiet_through_treble_and_q_edits() {
    let mut shelf = Band { kind: FilterKind::HighShelf, frequency_hz: 6000.0, gain_db: -1.0, ..Band::default() };
    let mut notch = Band { kind: FilterKind::Notch, frequency_hz: 50.0, q: 12.0, ..Band::default() };
    let mut processor = Processor::new(plan(&[shelf, notch]));
    processor.process(&mut tone(50.0, RATE));

    // At zero gain the shelf drops out of the prepared plan and the notch changes slot.
    for (gain, q) in [(-1.1, 12.0), (-1.1, 11.9), (0.0, 11.9), (0.1, 12.0), (0.1, 1.0), (0.1, 12.0)] {
        shelf.gain_db = gain;
        notch.q = q;
        processor.set_plan(plan(&[shelf, notch]));
        let mut audio = tone(50.0, RATE / 5);
        processor.process(&mut audio);
        let peak = audio.iter().copied().map(f32::abs).fold(0.0, f32::max);
        assert!(peak < 0.002, "gain {gain}, Q {q}, peak {peak}");
    }
}

#[test]
fn a_small_graphic_edit_fades_between_the_two_bass_gains() {
    for count in [3, 10, 32] {
        let mut bands = graphic_bands(count);
        bands[0].gain_db = -12.0;
        let hz = bands[0].frequency_hz;
        let mut processor = Processor::new(plan(&bands));
        processor.process(&mut tone(hz, RATE));
        bands[0].gain_db = -11.9;
        processor.set_plan(plan(&bands));
        let mut audio = tone(hz, RATE / 5);
        processor.process(&mut audio);

        // At the center frequency the two channels are a sine and cosine at the slider gain.
        let before = 10_f32.powf(-12.0 / 20.0);
        let after = 10_f32.powf(-11.9 / 20.0);
        for (i, &[left, right]) in audio.as_chunks::<2>().0.iter().enumerate() {
            let t = ((i + 1) as f32 / FADE_FRAMES as f32).min(1.0);
            let expected = before + (after - before) * t * t * (3.0 - 2.0 * t);
            let gain = left.hypot(2.0 * right);
            assert!((gain - expected).abs() < 0.0001, "{count} bands, frame {i}, gain {gain}, expected {expected}");
        }
    }
}

#[test]
fn replacing_a_profile_does_not_replay_a_boost_through_a_shared_notch() {
    let boost = Band { frequency_hz: 50.0, gain_db: 6.0, ..Band::default() };
    let flat = Band { gain_db: 0.1, ..boost };
    let notch = Band { kind: FilterKind::Notch, frequency_hz: 50.0, q: 12.0, ..Band::default() };
    // This shelf resonates at the notch frequency, well above the nominal 6 dB.
    let shelf = Band { kind: FilterKind::LowShelf, frequency_hz: 59.4, q: 12.0, ..boost };
    let moved = Band { frequency_hz: 100.0, ..shelf };
    let stacked = plan(&[boost, boost, notch]);
    for (before, replacement) in [
        (stacked, plan(&[notch])),
        (stacked, plan(&[flat, flat, notch])),
        (plan(&[shelf, notch]), plan(&[notch])),
        (plan(&[shelf, notch]), plan(&[moved, notch])),
    ] {
        let mut processor = Processor::new(before);
        processor.process(&mut tone(50.0, RATE));
        processor.set_plan(replacement);
        let mut audio = tone(50.0, RATE / 5);
        let mut reference = audio.clone();
        Processor::new(replacement).process(&mut reference);
        processor.process(&mut audio);
        assert!(audio[1].abs() < 0.001, "the fade started at {}", audio[1]);
        let after_fade = 2 * FADE_FRAMES;
        assert!(audio[after_fade..] == reference[after_fade..]);
    }
}

#[test]
fn a_frequency_drag_cannot_amplify_a_ringing_filter_in_silence() {
    let mut band = Band { frequency_hz: 20.0, gain_db: 12.0, q: 12.0, ..Band::default() };
    let mut processor = Processor::new(plan(&[band]));
    let mut input = tone(20.0, RATE);
    input.iter_mut().skip(1).step_by(2).for_each(|right| *right = 0.0);
    processor.process(&mut input);

    // Alternate around a quarter cycle per fade, where a raw delay copy grows on each switch.
    for i in 0..100 {
        band.frequency_hz = if i % 2 == 0 { 30.0 } else { 20.0 };
        processor.set_plan(plan(&[band]));
        let mut tail = [0.0; 2 * FADE_FRAMES];
        processor.process(&mut tail);
        if i == 0 {
            assert!(tail[tail.len() - 2].abs() > 1.0, "the first edit discarded the tail");
        }
        for &[left, right] in tail.as_chunks::<2>().0 {
            assert!(left.abs() < 3.0, "edit {i}, tail {left}");
            assert_eq!(right, 0.0);
        }
    }
}

#[test]
fn a_decaying_filter_returns_to_silence_after_an_invalid_sample() {
    let mut band = Band { gain_db: 6.0, ..Band::default() };
    let mut processor = Processor::new(plan(&[band]));
    processor.process(&mut [0.5, -0.5]);
    band.gain_db = 5.9;
    processor.set_plan(plan(&[band]));
    let mut audio = vec![0.0; 24_000];
    audio[..2].copy_from_slice(&[f32::NAN, f32::INFINITY]);
    processor.process(&mut audio);
    assert!(audio.iter().all(|x| x.is_finite() && !x.is_subnormal()));
    assert_eq!(&audio[audio.len() - 2..], &[0.0; 2]);
}
