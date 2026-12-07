//! The loudness of the spectrum's bands, from the samples the output plays.
//!
//! Each band covers a range of frequencies, spaced evenly on a logarithmic scale from
//! the bass to the treble. A band's loudness is measured with a few Goertzel filters
//! across the band over the last few thousand samples: a handful of multiplications
//! per sample and band, cheap enough for every frame. What the bars make of it (the
//! range each band shows, how fast they rise and fall) is up to the shared engine of
//! the views ([`honeyamp_ui::spectrum`]), which asks at most once per frame.

use honeyamp_core::audio::SpectrumTap;
use honeyamp_ui::spectrum::{Analysis, BANDS};

/// Samples analysed: about 46 ms at 44.1 kHz.
const WINDOW: usize = 2048;
/// The lowest and highest frequency shown, in hertz.
const LOW_HZ: f32 = 50.0;
const HIGH_HZ: f32 = 14_000.0;
/// Filters per band; their powers are averaged.
const PROBES: usize = 4;
/// Music is quieter towards the treble; each octave up is lifted by this much, so
/// that the bands are about even for ordinary music.
const TILT_DB_PER_OCTAVE: f32 = 3.0;
/// The loudness of silence, in decibels.
const SILENCE_DB: f32 = -120.0;

/// Turns the output's samples into the loudness of the bands.
pub(crate) struct Analyser {
    tap: SpectrumTap,
    samples: Vec<f32>,
    window: Vec<f32>,
}

impl Analyser {
    pub(crate) fn new(tap: SpectrumTap) -> Self {
        // A Hann window keeps a loud band from leaking into its neighbours.
        let window = (0..WINDOW)
            .map(|index| {
                let phase = std::f32::consts::TAU * index as f32 / (WINDOW - 1) as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();
        Self { tap, samples: vec![0.0; WINDOW], window }
    }

    /// The loudness of each band of what is heard now, in decibels, low frequencies
    /// first.
    pub(crate) fn analysis(&mut self) -> Analysis {
        let read = self.tap.read(&mut self.samples);
        let rate = self.tap.sample_rate();
        if read != WINDOW || rate == 0 {
            return [SILENCE_DB; BANDS];
        }
        for (sample, weight) in self.samples.iter_mut().zip(&self.window) {
            *sample *= weight;
        }
        band_loudness(&self.samples, self.window.iter().sum(), rate as f32)
    }
}

/// The loudness of the bands in windowed samples, in decibels; `gain` is the sum of
/// the window.
fn band_loudness(samples: &[f32], gain: f32, rate: f32) -> Analysis {
    let ratio = HIGH_HZ / LOW_HZ;
    // Band edges, evenly spaced on a logarithmic scale.
    let edge = |index: usize| LOW_HZ * ratio.powf(index as f32 / BANDS as f32);
    std::array::from_fn(|band| {
        let (low, high) = (edge(band), edge(band + 1));
        let mut power = 0.0;
        for probe in 0..PROBES {
            let frequency = low * (high / low).powf((probe as f32 + 0.5) / PROBES as f32);
            power += goertzel(samples, frequency / rate);
        }
        let amplitude = 2.0 * (power / PROBES as f32).sqrt() / gain.max(1.0);
        let octaves = (low * high).sqrt().log2() - 1000.0_f32.log2();
        (20.0 * amplitude.max(1e-6).log10() + TILT_DB_PER_OCTAVE * octaves).max(SILENCE_DB)
    })
}

/// The power of one frequency, given as a fraction of the sample rate, in `samples`.
fn goertzel(samples: &[f32], frequency: f32) -> f32 {
    let coefficient = 2.0 * (std::f32::consts::TAU * frequency).cos();
    let (mut previous, mut before) = (0.0_f32, 0.0_f32);
    for sample in samples {
        let current = sample + coefficient * previous - before;
        before = previous;
        previous = current;
    }
    (previous * previous + before * before - coefficient * previous * before).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f32, rate: f32) -> (Vec<f32>, f32) {
        let window: Vec<f32> = (0..WINDOW)
            .map(|index| 0.5 - 0.5 * (std::f32::consts::TAU * index as f32 / (WINDOW - 1) as f32).cos())
            .collect();
        let samples = (0..WINDOW)
            .map(|index| 0.5 * (std::f32::consts::TAU * frequency * index as f32 / rate).sin() * window[index])
            .collect();
        (samples, window.iter().sum())
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        let (samples, gain) = tone(1000.0, 44_100.0);
        let loudness = band_loudness(&samples, gain, 44_100.0);
        let loudest = loudness.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(band, _)| band);
        let ratio = HIGH_HZ / LOW_HZ;
        let band = (0..BANDS)
            .find(|band| LOW_HZ * ratio.powf((*band + 1) as f32 / BANDS as f32) > 1000.0)
            .expect("1 kHz is in range");
        assert_eq!(loudest, Some(band), "{loudness:?}");
        assert!(loudness[band] > -12.0, "{loudness:?}");
        assert!(loudness[0] < loudness[band] - 30.0, "far bands stay low: {loudness:?}");
        assert!(loudness[BANDS - 1] < loudness[band] - 30.0, "{loudness:?}");
    }

    #[test]
    fn silence_is_silent() {
        let loudness = band_loudness(&vec![0.0; WINDOW], 1024.0, 48_000.0);
        assert!(loudness.iter().all(|db| *db <= -100.0), "{loudness:?}");
    }
}
