//! Fractional delay filters for changing the playback rate without changing the device rate.

use std::f64::consts::PI;
use std::sync::Arc;

use super::{Frame, History};

const MAX_PHASES: usize = 256;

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

        while self.produced < target {
            let position = self.produced as f64 * self.ratio;
            let start = (position as u64 - self.input.first) as usize;
            let Some(window) = self.input.frames.get(start..start + self.taps) else { break };
            let phase = position.fract() * self.phases as f64;
            let offset = phase as usize * self.taps;
            let (a, b) = self.filters[offset..offset + self.taps * 2].split_at(self.taps);
            let mix = phase.fract() as f32;
            let (mut left, mut right) = (0.0, 0.0);
            for (&[l, r], (&first, &second)) in window.iter().zip(a.iter().zip(b)) {
                let weight = first + mix * (second - first);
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
