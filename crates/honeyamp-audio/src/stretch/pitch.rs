//! Fractional delay filters for changing the playback rate without changing the device rate.

use std::f64::consts::PI;
use std::sync::Arc;

use super::{Frame, History};

const MAX_PHASES: usize = 256;
const LANES: usize = 4;

#[derive(Clone, Copy, PartialEq)]
struct Phase {
    offset: usize,
    mix: f32,
}

#[derive(Clone)]
pub(super) struct Pitch {
    pub(super) ratio: f64,
    taps: usize,
    phases: usize,
    filters: Arc<[f32]>,
    input: History,
    produced: u64,
}

impl Pitch {
    pub(super) fn new(ratio: f64) -> Self {
        // Keep the transition band a constant fraction of the lower Nyquist frequency.
        let scale = ratio.max(1.0);
        let taps = 2 * (48.0 * scale).ceil() as usize;
        // A rational rate such as 1.25 visits just four fractional delays.
        let phases = (1..=MAX_PHASES).find(|&n| (ratio * n as f64).fract() == 0.0).unwrap_or(MAX_PHASES);
        let filters = filters(taps, phases, 0.925 / scale);
        Self { ratio, taps, phases, filters, input: History::default(), produced: 0 }
    }

    pub(super) fn process(&mut self, frames: &[Frame], target: u64, finish: bool, out: &mut Vec<f32>) {
        // Extend the edge values only under the filter. Its center is at input frame zero
        // for the first output sample, and no filter delay gets added to the stream.
        if self.input.end() == 0 && !frames.is_empty() {
            self.input.frames.resize(self.taps / 2 - 1, frames[0]);
        }
        self.input.frames.extend_from_slice(frames);
        if finish && let Some(&last) = self.input.frames.last() {
            self.input.frames.extend(std::iter::repeat_n(last, self.taps / 2 + 1));
        }

        // Short cycles let four windows share a filter. For longer cycles, process
        // consecutive outputs to keep the input windows close together in memory.
        let stride = if self.phases <= 16 { self.phases } else { 1 };
        let batch = LANES * stride;
        while target.saturating_sub(self.produced) >= batch as u64 {
            let last = self.produced + (batch - 1) as u64;
            if self.window(last).is_none() {
                break;
            }
            let start = out.len();
            out.resize(start + batch * 2, 0.0);
            let frames = out[start..].as_chunks_mut::<2>().0;
            for i in 0..stride {
                let outputs = self.parallel(self.produced + i as u64, stride);
                for (lane, frame) in outputs.into_iter().enumerate() {
                    frames[i + lane * stride] = frame;
                }
            }
            self.produced += batch as u64;
        }

        // Emit the partial batch immediately so packet boundaries never delay audio.
        while self.produced < target {
            let Some((window, phase)) = self.window(self.produced) else { break };
            let (mut left, mut right) = (0.0, 0.0);
            for (&[l, r], weight) in window.iter().zip(self.weights(phase)) {
                left += l * weight;
                right += r * weight;
            }
            out.extend_from_slice(&[left, right]);
            self.produced += 1;
        }
        if finish {
            debug_assert_eq!(self.produced, target);
            self.input.clear();
            self.produced = 0;
        } else {
            self.input.discard_before((self.produced as f64 * self.ratio) as u64);
        }
    }

    fn window(&self, output: u64) -> Option<(&[Frame], Phase)> {
        let position = output as f64 * self.ratio;
        let start = (position as u64 - self.input.first) as usize;
        let window = self.input.frames.get(start..start + self.taps)?;
        let phase = position.fract() * self.phases as f64;
        Some((window, Phase { offset: phase as usize * self.taps, mix: phase.fract() as f32 }))
    }

    fn weights(&self, phase: Phase) -> impl Iterator<Item = f32> {
        let (a, b) = self.filters[phase.offset..phase.offset + self.taps * 2].split_at(self.taps);
        a.iter().zip(b).map(move |(&first, &second)| first + phase.mix * (second - first))
    }

    fn parallel(&self, first: u64, stride: usize) -> [Frame; LANES] {
        let windows =
            std::array::from_fn(|lane| self.window(first + (lane * stride) as u64).expect("the last window fits"));
        let input = windows.map(|(frames, _)| frames);
        let [a, b, c, d] = windows.map(|(_, phase)| phase);
        // Even a rational rate like 0.8 can round to different interpolation
        // fractions at different absolute positions. Only share exact matches.
        if a == b && a == c && a == d {
            return convolve(input, self.weights(a).map(|w| [w; LANES]));
        }
        let ab = self.weights(a).zip(self.weights(b));
        let cd = self.weights(c).zip(self.weights(d));
        convolve(input, ab.zip(cd).map(|((a, b), (c, d))| [a, b, c, d]))
    }
}

// Accumulate independent stereo outputs in parallel. Each sum visits every tap
// in the original order, so rounding stays the same as for one window at a time.
fn convolve(input: [&[Frame]; LANES], weights: impl Iterator<Item = [f32; LANES]>) -> [Frame; LANES] {
    let [a, b, c, d] = input;
    let frames = a.iter().zip(b).zip(c.iter().zip(d));
    let mut sums = [[0.0; 2]; LANES];
    for (((&a, &b), (&c, &d)), weights) in frames.zip(weights) {
        let samples = [a, b, c, d];
        for i in 0..LANES {
            sums[i][0] += samples[i][0] * weights[i];
            sums[i][1] += samples[i][1] * weights[i];
        }
    }
    sums
}

/// Blackman-Harris windowed sinc, normalized for unity DC gain at every fractional delay.
/// Interpolate adjacent phases so each checkpoint can share a small immutable table.
fn filters(taps: usize, phases: usize, cutoff: f64) -> Arc<[f32]> {
    let mut table = Vec::with_capacity((phases + 1) * taps);
    for phase in 0..=phases {
        let center = (taps / 2 - 1) as f64 + phase as f64 / phases as f64;
        let mut sum = 0.0;
        for i in 0..taps {
            let x = PI * (i as f64 - center);
            let sinc = if x == 0.0 { cutoff } else { (cutoff * x).sin() / x };
            let t = x * 2.0 / taps as f64;
            let window = 0.35875 + 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() + 0.01168 * (3.0 * t).cos();
            let weight = sinc * window;
            sum += weight;
            table.push(weight as f32);
        }
        for weight in &mut table[phase * taps..] {
            *weight /= sum as f32;
        }
    }
    table.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(len: usize) -> Vec<Frame> {
        (0..len).map(|i| [((i * 131) % 521) as f32 / 261.0 - 1.0, ((i * 173) % 401) as f32 / 201.0 - 1.0]).collect()
    }

    // Keep the original one-window calculation independent of the batch code.
    fn reference(pitch: &Pitch, input: &[Frame], first: u64, output: u64) -> [u32; 2] {
        let position = output as f64 * pitch.ratio;
        let start = (position as u64 - first) as usize;
        let window = &input[start..start + pitch.taps];
        let phase = position.fract() * pitch.phases as f64;
        let offset = phase as usize * pitch.taps;
        let (a, b) = pitch.filters[offset..offset + pitch.taps * 2].split_at(pitch.taps);
        let mix = phase.fract() as f32;
        let (mut left, mut right) = (0.0, 0.0);
        for (&[l, r], (&first, &second)) in window.iter().zip(a.iter().zip(b)) {
            let weight = first + mix * (second - first);
            left += l * weight;
            right += r * weight;
        }
        [left.to_bits(), right.to_bits()]
    }

    #[test]
    fn batches_and_partial_packets_match_every_scalar_output_bit() {
        let input = signal(4_099);
        for ratio in [0.5, 0.8, 1.25, 1.3, 2.0, (2.0_f64 / 12.0).exp2()] {
            let mut pitch = Pitch::new(ratio);
            let mut padded = vec![input[0]; pitch.taps / 2 - 1];
            let mut output = vec![0.25, -0.5];
            let mut target = 0;
            for packet in input.chunks(137) {
                padded.extend_from_slice(packet);
                let count = padded.len() - (pitch.taps / 2 - 1);
                target = (count as f64 / ratio).ceil() as u64;
                pitch.process(packet, target, false, &mut output);
                let next = (pitch.produced as f64 * ratio) as usize;
                assert!(pitch.produced == target || next + pitch.taps > padded.len());
            }
            pitch.process(&[], target, true, &mut output);
            padded.extend(std::iter::repeat_n(*input.last().unwrap(), pitch.taps / 2 + 1));
            assert_eq!(output.len(), 2 + target as usize * 2);
            assert_eq!(output[..2], [0.25, -0.5]);
            for (i, &frame) in output[2..].as_chunks::<2>().0.iter().enumerate() {
                let expected = reference(&pitch, &padded, 0, i as u64);
                assert_eq!(frame.map(f32::to_bits), expected, "ratio {ratio}, output {i}");
            }
        }
    }

    #[test]
    fn decimal_phases_match_the_absolute_clock_across_a_power_of_two() {
        let mut pitch = Pitch::new(0.8);
        let input = signal(512);
        let start = (5_u64 << 36) - 43;
        let first = (start as f64 * pitch.ratio) as u64;
        pitch.produced = start;
        pitch.input.first = first;
        let mut output = Vec::new();
        pitch.process(&input, start + 101, false, &mut output);
        assert_eq!(output.len(), 202);
        for (i, &frame) in output.as_chunks::<2>().0.iter().enumerate() {
            let expected = reference(&pitch, &input, first, start + i as u64);
            assert_eq!(frame.map(f32::to_bits), expected, "offset {i}");
        }
    }
}
