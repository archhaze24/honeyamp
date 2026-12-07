//! The levels of the player bar's spectrum, from the samples the output plays.
//!
//! Each bar covers a band of frequencies, spaced evenly on a logarithmic scale from
//! the bass to the treble. A band's level is its loudness, measured with a few
//! Goertzel filters across the band over the last few thousand samples: a handful of
//! multiplications per sample and bar, cheap enough for every frame. Bars rise at once
//! and fall back gently.

use std::time::{Duration, Instant};

use honeyamp_core::audio::SpectrumTap;
use honeyamp_ui::player_bar::SPECTRUM_BARS;

/// Samples analysed per frame: about 46 ms at 44.1 kHz.
const WINDOW: usize = 2048;
/// The lowest and highest frequency shown, in hertz.
const LOW_HZ: f32 = 50.0;
const HIGH_HZ: f32 = 14_000.0;
/// Filters per band; their powers are averaged.
const PROBES: usize = 4;
/// The loudness shown as an empty bar and as a full one, in decibels.
const FLOOR_DB: f32 = -66.0;
const CEILING_DB: f32 = -12.0;
/// Music is quieter towards the treble; each octave up is lifted by this much, so
/// that the bars are about even for ordinary music.
const TILT_DB_PER_OCTAVE: f32 = 3.0;
/// How much of its height a bar keeps from one frame to the next as it falls.
const FALL: f32 = 0.86;

/// Asked again within this long, the analyser answers with the levels it measured
/// last: the main window and the search popup may both ask for the same frame, and
/// bars that fell twice per frame would fall too fast.
const FRESH: Duration = Duration::from_millis(20);

/// Turns the output's samples into bar levels.
pub(crate) struct Analyser {
    tap: SpectrumTap,
    samples: Vec<f32>,
    window: Vec<f32>,
    levels: [f32; SPECTRUM_BARS],
    measured: Option<Instant>,
}

/// The levels of a few bands from the bass to the treble, for the small equalizer of
/// the search popup ([`honeyamp_ui::search_popup::EQUALIZER_BARS`]) and the marker of
/// the playing track ([`honeyamp_ui::playing_bars::BARS`]): the bars of the spectrum
/// shared out evenly, each band as loud as its loudest bar. A mean of several bars
/// would hardly move.
pub(crate) fn bands<const N: usize>(levels: &[f32]) -> [f32; N] {
    let count = levels.len();
    std::array::from_fn(|band| {
        let start = band * count / N;
        let end = ((band + 1) * count / N).max(start + 1).min(count);
        levels.get(start..end).unwrap_or_default().iter().copied().fold(0.0, f32::max)
    })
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
        Self { tap, samples: vec![0.0; WINDOW], window, levels: [0.0; SPECTRUM_BARS], measured: None }
    }

    /// The levels for this frame, from 0 to 1, low frequencies first.
    pub(crate) fn levels(&mut self) -> [f32; SPECTRUM_BARS] {
        let now = Instant::now();
        if self.measured.is_some_and(|measured| now.duration_since(measured) < FRESH) {
            return self.levels;
        }
        self.measured = Some(now);
        let read = self.tap.read(&mut self.samples);
        let rate = self.tap.sample_rate();
        let fresh = if read == WINDOW && rate > 0 {
            for (sample, weight) in self.samples.iter_mut().zip(&self.window) {
                *sample *= weight;
            }
            band_levels(&self.samples, self.window.iter().sum(), rate as f32)
        } else {
            [0.0; SPECTRUM_BARS]
        };
        for (level, fresh) in self.levels.iter_mut().zip(fresh) {
            *level = fresh.max(*level * FALL);
        }
        self.levels
    }
}

/// The levels of the bands in windowed samples; `gain` is the sum of the window.
fn band_levels(samples: &[f32], gain: f32, rate: f32) -> [f32; SPECTRUM_BARS] {
    let ratio = HIGH_HZ / LOW_HZ;
    // Band edges, evenly spaced on a logarithmic scale.
    let edge = |index: usize| LOW_HZ * ratio.powf(index as f32 / SPECTRUM_BARS as f32);
    let mut levels = [0.0; SPECTRUM_BARS];
    for (band, level) in levels.iter_mut().enumerate() {
        let (low, high) = (edge(band), edge(band + 1));
        let mut power = 0.0;
        for probe in 0..PROBES {
            let frequency = low * (high / low).powf((probe as f32 + 0.5) / PROBES as f32);
            power += goertzel(samples, frequency / rate);
        }
        let amplitude = 2.0 * (power / PROBES as f32).sqrt() / gain.max(1.0);
        let octaves = (low * high).sqrt().log2() - 1000.0_f32.log2();
        let db = 20.0 * amplitude.max(1e-9).log10() + TILT_DB_PER_OCTAVE * octaves;
        *level = ((db - FLOOR_DB) / (CEILING_DB - FLOOR_DB)).clamp(0.0, 1.0);
    }
    levels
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
        let levels = band_levels(&samples, gain, 44_100.0);
        let loudest = levels.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(band, _)| band);
        let ratio = HIGH_HZ / LOW_HZ;
        let band = (0..SPECTRUM_BARS)
            .find(|band| LOW_HZ * ratio.powf((*band + 1) as f32 / SPECTRUM_BARS as f32) > 1000.0)
            .expect("1 kHz is in range");
        assert_eq!(loudest, Some(band), "{levels:?}");
        assert!(levels[band] > 0.5, "{levels:?}");
        assert!(levels[0] < 0.2 && levels[SPECTRUM_BARS - 1] < 0.2, "far bands stay low: {levels:?}");
    }

    #[test]
    fn bands_take_the_loudest_bar_of_their_share() {
        use honeyamp_ui::search_popup::EQUALIZER_BARS;
        let mut levels = [0.0; SPECTRUM_BARS];
        levels[0] = 0.9;
        levels[SPECTRUM_BARS / 2] = 0.5;
        levels[SPECTRUM_BARS - 1] = 0.7;
        assert_eq!(bands::<3>(&levels), [0.9, 0.5, 0.7]);
        let five: [f32; EQUALIZER_BARS] = bands(&levels);
        assert_eq!((five[0], five[EQUALIZER_BARS - 1]), (0.9, 0.7));
        // More bands than bars: each still has one.
        assert_eq!(bands::<4>(&[0.25, 0.75]), [0.25, 0.25, 0.75, 0.75]);
        assert_eq!(bands::<2>(&[]), [0.0, 0.0]);
    }

    #[test]
    fn silence_is_empty() {
        let levels = band_levels(&vec![0.0; WINDOW], 1024.0, 48_000.0);
        assert!(levels.iter().all(|level| *level == 0.0));
    }
}
