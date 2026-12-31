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

use std::{sync::LazyLock, time::Instant};

use honeyamp_core::audio::SpectrumTap;
use honeyamp_core::queue::EntryId;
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
    reference: Option<(EntryId, Correction)>,
}

#[derive(Clone, Copy)]
struct Correction {
    start: Instant,
    from: f32,
    to: f32,
}

impl Correction {
    fn at(self, now: Instant) -> f32 {
        let t = (now.duration_since(self.start).as_secs_f32() / 0.4).min(1.0);
        self.from + (self.to - self.from) * t * t * (3.0 - 2.0 * t)
    }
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
        Self {
            tap,
            samples: vec![0.0; WINDOW],
            windows: hann_windows(),
            windowed: Vec::with_capacity(WINDOW),
            reference: None,
        }
    }

    pub(crate) fn set_reference(&mut self, entry: EntryId, rms: &[f32]) {
        let now = Instant::now();
        let previous = self.reference.filter(|(id, _)| *id == entry);
        let to = track_correction(rms).unwrap_or_default();
        if previous.is_none_or(|(_, correction)| correction.to != to) {
            let from = previous.map_or(0.0, |(_, correction)| correction.at(now));
            self.reference = Some((entry, Correction { start: now, from, to }));
        }
    }

    /// The loudness of each band of what is heard now, in decibels, low frequencies
    /// first.
    pub(crate) fn analysis(&mut self, entry: Option<EntryId>, gain: f32) -> Reading {
        let read = self.tap.read(&mut self.samples);
        let rate = self.tap.sample_rate();
        if read != WINDOW || rate == 0 {
            return Reading { compact: [SILENCE_DB; BANDS], detail: [SILENCE_DB; DETAIL] };
        }
        // The tap includes playback gain but precedes the volume control.
        // Old caches and streams without RMS use a fixed full-scale reference.
        let correction =
            self.reference.filter(|(id, _)| Some(*id) == entry).map_or(0.0, |(_, db)| db.at(Instant::now()));
        let mut reading = band_loudness(&self.samples, &self.windows, &mut self.windowed, rate as f32);
        for db in reading.compact.iter_mut().chain(&mut reading.detail) {
            *db = (*db - gain + correction).max(SILENCE_DB);
        }
        reading
    }
}

/// Anchor the display to sustained music so one loud hit cannot shrink every bar.
/// The waveform stores unweighted RMS, so this is gated power in dBFS, not LUFS.
fn track_correction(rms: &[f32]) -> Option<f32> {
    // Missing stream buckets are NaN. A running maximum would change the
    // scale on every louder passage and depend on where playback started.
    // Drop pauses below -70 dBFS and passages more than 10 dB below the
    // remaining mean. Limit the lift on very quiet recordings.
    let mean_power = |gate: f32| {
        let mut sum = 0.0;
        let mut count = 0;
        for &value in rms {
            let power = value * value;
            if !power.is_finite() {
                return None;
            }
            if power >= gate {
                sum += power;
                count += 1;
            }
        }
        if count == 0 { None } else { Some(sum / count as f32) }
    };
    let gate = (0.1 * mean_power(1e-7)?).max(1e-7);
    Some((-12.0 - 10.0 * mean_power(gate)?.log10()).min(24.0))
}

/// Power response of the two K-weighting stages in ITU-R BS.1770-5,
/// Annex 1, Tables 1 and 2. Evaluate the 48 kHz reference curve at each
/// probe's physical frequency, independent of the output sample rate.
/// The -0.691 dB offset keeps a 1 kHz tone at its original level.
fn k_weight(frequency: f32) -> f32 {
    let (sin, cos) = (std::f64::consts::TAU * f64::from(frequency) / 48_000.0).sin_cos();
    // Squared magnitude of a biquad polynomial after factoring out e^-jw.
    let power = |a: f64, b: f64, c: f64| ((a + c) * cos + b).powi(2) + ((a - c) * sin).powi(2);
    let shelf =
        power(1.53512485958697, -2.69169618940638, 1.19839281085285) / power(1.0, -1.69065929318241, 0.73248077421585);
    let high_pass = power(1.0, -2.0, 1.0) / power(1.0, -1.99004745483398, 0.99007225036621);
    (shelf * high_pass * 10_f64.powf(-0.691 / 10.0)) as f32
}

static PROBE_WEIGHTS: LazyLock<[(f32, f32); DETAIL]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let frequency = LOW_HZ * (HIGH_HZ / LOW_HZ).powf((i as f32 + 0.5) / DETAIL as f32);
        (frequency, k_weight(frequency))
    })
});

/// Band edges, evenly spaced on a logarithmic scale.
fn edge(index: usize) -> f32 {
    LOW_HZ * (HIGH_HZ / LOW_HZ).powf(index as f32 / BANDS as f32)
}

fn window_indices(rate: f32) -> [usize; BANDS] {
    std::array::from_fn(|band| {
        let needed = CYCLES * rate / edge(band);
        WINDOWS.iter().position(|&length| length as f32 >= needed).unwrap_or(WINDOWS.len() - 1)
    })
}

/// The loudness of the bands in the last [`WINDOW`] `samples`, in decibels; each band
/// takes the end of them that its window covers (`windowed` is room for that).
fn band_loudness(samples: &[f32], windows: &Windows, windowed: &mut Vec<f32>, rate: f32) -> Reading {
    let mut detail = [SILENCE_DB; DETAIL];
    let window_indices = window_indices(rate);

    // Neighbouring bands with the same window can share one pass over the samples.
    let all_powers = probe_powers(samples, windows, windowed, rate, &window_indices);

    let compact = std::array::from_fn(|band| {
        let (low, high) = (edge(band), edge(band + 1));
        let (window, gain) = &windows[window_indices[band]];
        let probes = PROBE_WEIGHTS.as_chunks::<PROBES>().0[band];
        let mut powers = all_powers[band];
        for (power, (_, weight)) in powers.iter_mut().zip(probes) {
            *power *= weight;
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

fn probe_powers(
    samples: &[f32],
    windows: &Windows,
    windowed: &mut Vec<f32>,
    rate: f32,
    window_indices: &[usize; BANDS],
) -> [[f32; PROBES]; BANDS] {
    let mut result = [[0.0; PROBES]; BANDS];
    let mut first = 0;
    for group in window_indices.chunk_by(|a, b| a == b) {
        let (window, _) = &windows[group[0]];
        let recent = &samples[samples.len() - window.len()..];
        windowed.clear();
        windowed.extend(recent.iter().zip(window).map(|(sample, weight)| sample * weight));

        // Interleave up to eight bands so the CPU can advance other filters while
        // each recurrence waits for the previous sample. Keep the loop width static.
        let end = first + group.len();
        const BATCH: usize = 8;
        for (index, bands) in result[first..end].chunks_mut(BATCH).enumerate() {
            let start = (first + index * BATCH) * PROBES;
            let count = bands.len();
            let powers = bands.as_flattened_mut();
            match count {
                1 | 2 => goertzel::<{ 2 * PROBES }>(windowed, start, rate, powers),
                3 | 4 => goertzel::<{ 4 * PROBES }>(windowed, start, rate, powers),
                5 | 6 => goertzel::<{ 6 * PROBES }>(windowed, start, rate, powers),
                7 | 8 => goertzel::<{ 8 * PROBES }>(windowed, start, rate, powers),
                _ => unreachable!(),
            }
        }
        first = end;
    }
    result
}

fn goertzel<const N: usize>(samples: &[f32], start: usize, rate: f32, powers: &mut [f32]) {
    // Round each batch up to an even number of bands for the vectorized loop.
    // Leave unused coefficients at zero and return only the requested powers.
    let probes = &PROBE_WEIGHTS[start..start + powers.len()];
    let mut coefficients = [0.0; N];
    for (out, probe) in coefficients.iter_mut().zip(probes) {
        *out = 2.0 * (std::f32::consts::TAU * (probe.0 / rate)).cos();
    }
    let (mut previous, mut before) = ([0.0; N], [0.0; N]);
    for &sample in samples {
        let current = std::array::from_fn(|i| sample + coefficients[i] * previous[i] - before[i]);
        before = previous;
        previous = current;
    }
    for (i, power) in powers.iter_mut().enumerate() {
        let (p, b) = (previous[i], before[i]);
        *power = (p * p + b * b - coefficients[i] * p * b).max(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correction_glides_to_the_full_track_reference() {
        let start = Instant::now();
        let correction = Correction { start, from: 0.0, to: -12.0 };
        let frames = [0, 100, 200, 300, 400, 800].map(|ms| correction.at(start + std::time::Duration::from_millis(ms)));
        assert_eq!(frames, [0.0, -1.875, -6.0, -10.125, -12.0, -12.0]);
    }

    #[test]
    fn track_reference_requires_complete_music_and_limits_boost() {
        assert_eq!(track_correction(&[]), None);
        assert_eq!(track_correction(&[0.0; 8]), None);
        assert_eq!(track_correction(&[0.1, f32::NAN, 0.5]), None);
        assert_eq!(track_correction(&[0.0, f32::NAN, f32::INFINITY]), None);
        assert_eq!(track_correction(&[1e-8]), None);
        assert_eq!(track_correction(&[0.001]), Some(24.0));
    }

    #[test]
    fn pauses_and_an_isolated_hit_do_not_rescale_the_song() {
        let mut track = [0.2; 256];
        let reference = track_correction(&track).unwrap();
        assert!((reference - 1.9794).abs() < 0.001);
        track[..32].fill(0.0);
        track[32..64].fill(0.01);
        assert!((track_correction(&track).unwrap() - reference).abs() < 0.001);
        track[255] = 0.9;
        assert!((track_correction(&track).unwrap() - reference).abs() < 0.5);
    }

    /// `WINDOW` samples, silent but for a tone in the last `last` of them.
    fn tone(frequency: f32, rate: f32, last: usize) -> Vec<f32> {
        (0..WINDOW)
            .map(|index| {
                let sounding = index >= WINDOW - last;
                if sounding { 0.5 * (std::f32::consts::TAU * frequency * index as f32 / rate).sin() } else { 0.0 }
            })
            .collect()
    }

    #[test]
    fn repeated_peaks_stay_high_before_and_after_track_analysis() {
        use honeyamp_ui::spectrum::{ANALYSIS_EVERY, Meter};

        let mut samples = tone(PROBE_WEIGHTS[25].0, 48_000.0, WINDOW);
        for (sample, bass) in samples.iter_mut().zip(tone(100.0, 48_000.0, WINDOW)) {
            *sample = 0.6 * *sample + 0.4 * bass;
        }
        let reading = band_loudness(&samples, &hann_windows(), &mut Vec::new(), 48_000.0);
        let mut meter = Meter::new();
        let mut at = 0.0;
        for correction in [0.0, track_correction(&[0.2; 256]).unwrap()] {
            let mut passage = |gain: f32| {
                let bands = reading.compact.map(|db| db + correction + gain);
                for _ in 0..60 {
                    meter.push(&bands, at);
                    meter.step(at);
                    at += ANALYSIS_EVERY;
                }
                meter.levels().bands.into_iter().fold(0.0, f32::max)
            };
            let peak = passage(0.0);
            assert!((0.9..1.0).contains(&peak), "{peak}");
            assert!(passage(-24.0) < 0.55);
            assert!((passage(0.0) - peak).abs() < 0.001);
        }
    }

    fn band_of(frequency: f32) -> usize {
        let ratio = HIGH_HZ / LOW_HZ;
        (0..BANDS).find(|band| LOW_HZ * ratio.powf((*band + 1) as f32 / BANDS as f32) > frequency).expect("in range")
    }

    #[test]
    fn k_weighting_preserves_the_midrange_and_lifts_the_treble() {
        for (hz, expected_db) in [(63.0, -3.35), (1000.0, 0.01), (4000.0, 3.28)] {
            let db = 10.0 * k_weight(hz).log10();
            assert!((db - expected_db).abs() < 0.01, "{hz} Hz: {db} dB");
        }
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
    fn grouped_filters_match_individual_bands() {
        let windows = hann_windows();
        let mut windowed = Vec::new();
        for rate in [8_000.0, 16_000.0, 22_050.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
            let samples = tone(750.0, rate, 380);
            let indices = window_indices(rate);
            let grouped = probe_powers(&samples, &windows, &mut windowed, rate, &indices);
            for (band, index) in indices.into_iter().enumerate() {
                let (window, _) = &windows[index];
                let recent = &samples[WINDOW - window.len()..];
                let input: Vec<_> = recent.iter().zip(window).map(|(s, w)| s * w).collect();
                let mut expected = [0.0; PROBES];
                goertzel::<PROBES>(&input, band * PROBES, rate, &mut expected);
                assert_eq!(grouped[band], expected, "{rate} Hz, band {band}");
            }
        }
    }

    #[test]
    fn silence_is_silent() {
        let loudness = band_loudness(&vec![0.0; WINDOW], &hann_windows(), &mut Vec::new(), 48_000.0).compact;
        assert!(loudness.iter().all(|db| *db <= -100.0), "{loudness:?}");
    }
}
