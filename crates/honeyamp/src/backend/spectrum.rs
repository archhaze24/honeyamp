//! The loudness of the spectrum's bands, from the samples the output plays.
//!
//! Each band covers a range of frequencies, spaced evenly on a logarithmic scale from
//! the bass to the treble. A band's loudness is measured with a few Goertzel filters
//! across the band over the last samples: a handful of multiplications per sample and
//! band, cheap enough for every frame. A band looks only as far back as its lowest
//! frequency needs ([`WINDOWS`]): the bass over the last 2048 samples, the treble over
//! the last 512, so that a beat in the upper bands shows without the lag of a long
//! window. What the bars make of it (the range each band shows, how fast they rise and
//! fall) is up to the shared engine of the views ([`honeyamp_ui::spectrum`]), which
//! asks at most once per frame.

use honeyamp_core::audio::SpectrumTap;
use honeyamp_ui::spectrum::{BANDS, DETAIL, Reading};

/// The lengths a band can look back over, in samples (2048 is about 46 ms at 44.1 kHz).
/// A band takes the shortest that holds [`CYCLES`] periods of its lowest frequency.
const WINDOWS: [usize; 3] = [512, 1024, 2048];
const CYCLES: f32 = 6.0;
/// Samples read: the longest window.
const WINDOW: usize = WINDOWS[2];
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
    windows: Windows,
    windowed: Vec<f32>,
}

/// A Hann window of each length of [`WINDOWS`], with its sum. The window keeps a loud
/// band from leaking into its neighbours.
type Windows = [(Vec<f32>, f32); 3];

fn hann_windows() -> Windows {
    WINDOWS.map(|length| {
        let window: Vec<f32> = (0..length)
            .map(|index| 0.5 - 0.5 * (std::f32::consts::TAU * index as f32 / (length - 1) as f32).cos())
            .collect();
        let sum = window.iter().sum();
        (window, sum)
    })
}

impl Analyser {
    pub(crate) fn new(tap: SpectrumTap) -> Self {
        Self { tap, samples: vec![0.0; WINDOW], windows: hann_windows(), windowed: Vec::with_capacity(WINDOW) }
    }

    /// The loudness of each band of what is heard now, in decibels, low frequencies
    /// first.
    pub(crate) fn analysis(&mut self) -> Reading {
        let read = self.tap.read(&mut self.samples);
        let rate = self.tap.sample_rate();
        if read != WINDOW || rate == 0 {
            return Reading { compact: [SILENCE_DB; BANDS], detail: [SILENCE_DB; DETAIL] };
        }
        band_loudness(&self.samples, &self.windows, &mut self.windowed, rate as f32)
    }
}

/// The loudness of the bands in the last [`WINDOW`] `samples`, in decibels; each band
/// takes the end of them that its window covers (`windowed` is room for that).
fn band_loudness(samples: &[f32], windows: &Windows, windowed: &mut Vec<f32>, rate: f32) -> Reading {
    let ratio = HIGH_HZ / LOW_HZ;
    // Band edges, evenly spaced on a logarithmic scale.
    let edge = |index: usize| LOW_HZ * ratio.powf(index as f32 / BANDS as f32);
    let mut detail = [SILENCE_DB; DETAIL];
    let compact = std::array::from_fn(|band| {
        let (low, high) = (edge(band), edge(band + 1));
        let needed = CYCLES * rate / low;
        let (window, gain) =
            windows.iter().find(|(window, _)| window.len() as f32 >= needed).unwrap_or(&windows[windows.len() - 1]);
        let recent = &samples[samples.len().saturating_sub(window.len())..];
        windowed.clear();
        windowed.extend(recent.iter().zip(window).map(|(sample, weight)| sample * weight));
        let mut powers = [0.0; PROBES];
        for (probe, power) in powers.iter_mut().enumerate() {
            let frequency = low * (high / low).powf((probe as f32 + 0.5) / PROBES as f32);
            *power = goertzel(windowed, frequency / rate);
        }
        let octaves = (low * high).sqrt().log2() - 1000.0_f32.log2();
        // A shorter window reads broadband sound (music) louder, 3 dB per halving: even
        // it out so that the bands keep their balance.
        let shorter = 10.0 * (WINDOW as f32 / window.len() as f32).log10();
        let db = |power: f32| {
            let amplitude = 2.0 * power.sqrt() / gain.max(1.0);
            (20.0 * amplitude.max(1e-6).log10() + TILT_DB_PER_OCTAVE * octaves - shorter).max(SILENCE_DB)
        };
        for (i, power) in powers.iter().enumerate() {
            detail[PROBES * band + i] = db(*power);
        }
        db(powers.iter().sum::<f32>() / PROBES as f32)
    });
    Reading { compact, detail }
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

    /// `WINDOW` samples, silent but for a tone in the last `last` of them.
    fn tone(frequency: f32, rate: f32, last: usize) -> Vec<f32> {
        (0..WINDOW)
            .map(|index| {
                let sounding = index >= WINDOW - last;
                if sounding { 0.5 * (std::f32::consts::TAU * frequency * index as f32 / rate).sin() } else { 0.0 }
            })
            .collect()
    }

    fn band_of(frequency: f32) -> usize {
        let ratio = HIGH_HZ / LOW_HZ;
        (0..BANDS).find(|band| LOW_HZ * ratio.powf((*band + 1) as f32 / BANDS as f32) > frequency).expect("in range")
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        // A pure tone in the treble shows where it meets a filter (music is never that
        // narrow): the third filter of the second highest band.
        let ratio = HIGH_HZ / LOW_HZ;
        let edge = |index: usize| LOW_HZ * ratio.powf(index as f32 / BANDS as f32);
        let treble = edge(BANDS - 2) * (edge(BANDS - 1) / edge(BANDS - 2)).powf(2.5 / PROBES as f32);
        for frequency in [63.0, 1000.0, treble] {
            let loudness =
                band_loudness(&tone(frequency, 44_100.0, WINDOW), &hann_windows(), &mut Vec::new(), 44_100.0).compact;
            let loudest = loudness.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(band, _)| band);
            let band = band_of(frequency);
            assert_eq!(loudest, Some(band), "{frequency} Hz: {loudness:?}");
            // Half full scale is -6 dB; a tone between probes reads lower, the tilt
            // lowers the bands below 1 kHz, and the evening out of short windows the
            // bands above (by up to 6 dB, for a tone).
            let tilt = TILT_DB_PER_OCTAVE * (frequency / 1000.0).log2().min(0.0);
            assert!(loudness[band] > -19.0 + tilt, "{frequency} Hz: {loudness:?}");
            for far in [0, BANDS - 1].into_iter().filter(|far| far.abs_diff(band) > 3) {
                assert!(loudness[far] < loudness[band] - 30.0, "far bands stay low: {loudness:?}");
            }
        }
    }

    #[test]
    fn a_treble_onset_shows_within_a_few_milliseconds() {
        // 6 ms of a 6 kHz tone at the very end: the short window of the treble shows it
        // at about half its strength already (a 2048-sample window: an eighth).
        let analyse =
            |last| band_loudness(&tone(6000.0, 44_100.0, last), &hann_windows(), &mut Vec::new(), 44_100.0).compact;
        let (onset, steady) = (analyse(256), analyse(WINDOW));
        let band = band_of(6000.0);
        assert!(onset[band] > steady[band] - 9.0, "{onset:?} against {steady:?}");
    }

    #[test]
    fn treble_probes_resolve_neighbours_inside_one_band() {
        let frequency = LOW_HZ * (HIGH_HZ / LOW_HZ).powf(10.125 / BANDS as f32);
        let reading = band_loudness(&tone(frequency, 44_100.0, WINDOW), &hann_windows(), &mut Vec::new(), 44_100.0);
        assert!(reading.detail[40] > reading.detail[41] + 15.0);
    }

    #[test]
    fn silence_is_silent() {
        let loudness = band_loudness(&vec![0.0; WINDOW], &hann_windows(), &mut Vec::new(), 48_000.0).compact;
        assert!(loudness.iter().all(|db| *db <= -100.0), "{loudness:?}");
    }
}
