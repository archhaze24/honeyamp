//! Waveform similarity overlap-add. Every grain has one position for both channels.

use super::{Frame, History};

#[derive(Clone)]
pub(super) struct Wsola {
    ratio: f64,
    hop: usize,
    overlap: usize,
    search: usize,
    input: History,
    tail: Vec<Frame>,
    attack: Vec<Frame>,
    produced: u64,
}

impl Wsola {
    pub(super) fn new(sample_rate: u32, tempo: f64, pitch: f64) -> Self {
        let rate = sample_rate.clamp(1_000, 384_000) as f64;
        let ratio = tempo / pitch;
        // A 20 ms synthesis hop with a 10 ms overlap. Shorten the hop at high compression
        // so we still visit fast attacks. Search one period of a 25 Hz note in the source,
        // even when resampling lowers it another octave.
        let hop = (0.020 * rate / ratio.max(1.0).sqrt()).round() as usize;
        Self {
            ratio,
            hop,
            overlap: (0.010 * rate).round() as usize,
            search: (0.020 * rate / pitch).round() as usize,
            input: History::default(),
            tail: Vec::new(),
            attack: Vec::new(),
            produced: 0,
        }
    }

    pub(super) fn input_end(&self) -> u64 {
        self.input.end()
    }

    pub(super) fn process(&mut self, frames: &[Frame], target: u64, finish: bool, out: &mut Vec<f32>) {
        self.input.frames.extend_from_slice(frames);
        let mut hop = self.hop;
        if finish && self.produced == 0 {
            // Make room for a first and a last grain. With fewer than three output frames
            // or two input frames, average the source interval for each output frame.
            hop = hop.min(self.input.frames.len() / 2).min((target.saturating_sub(1) / 2) as usize);
            if hop == 0 {
                short_sound(&self.input.frames, target as usize, out);
                self.input.clear();
                return;
            }
        }

        let overlap = self.overlap.min(hop);
        let window = hop + overlap;
        while self.produced < target {
            let remaining = target - self.produced;
            let final_grain = remaining <= window as u64;
            if final_grain && !finish {
                break;
            }
            let size = remaining.min(window as u64) as usize;
            let count = if final_grain { size } else { hop };
            if !self.emit_grain(size, count, finish, out) {
                break;
            }
            self.produced += count as u64;
        }
        self.attack.clear();
        if finish {
            self.input.clear();
            self.produced = 0;
        } else {
            let cursor = (self.produced as f64 * self.ratio) as u64;
            self.input.discard_before(cursor.saturating_sub((window + self.search) as u64));
        }
    }

    /// Append the first `count` frames of a grain and keep its overlap for the next match.
    /// Wait for the whole search region so packet boundaries never affect the result.
    fn emit_grain(&mut self, size: usize, count: usize, finish: bool, out: &mut Vec<f32>) -> bool {
        // Tie each grain's center to the absolute output clock. A good match a few frames
        // early or late must never shift the search for all subsequent grains.
        let center = size as f64 * 0.5;
        let nominal = ((self.produced as f64 + center) * self.ratio - center).round() as u64;
        let upper = nominal + self.search as u64;
        let cursor = (self.produced as f64 * self.ratio) as u64;
        let until = ((self.produced + size as u64) as f64 * self.ratio).ceil() as u64;
        let needed = (upper + size as u64).max(until);
        if !finish && needed > self.input.end() {
            return false;
        }

        let last = self.input.end() - size as u64;
        let lo = nominal.saturating_sub(self.search as u64).min(last);
        let hi = upper.min(last);
        let first = lo.min(cursor);
        let from = (first - self.input.first) as usize;
        let to = (needed.min(self.input.end()) - self.input.first) as usize;
        let region = &self.input.frames[from..to];
        let grain = if let Some(peak) = isolated_attack(region, self.overlap.min(count)) {
            // In the silence surrounding an attack there is no useful correlation.
            // Align its peak to the output clock so adjacent grains play it exactly once.
            let at = ((first + peak as u64) as f64 / self.ratio) as u64;
            let start = peak as i64 + self.produced as i64 - at as i64;
            self.attack.clear();
            for i in 0..size {
                let aligned = start + i as i64;
                let index = if (0..region.len() as i64).contains(&aligned) {
                    aligned as usize
                } else {
                    // Outside the attack, follow the quiet background at its original time.
                    let source = ((self.produced + i as u64) as f64 * self.ratio) as u64;
                    ((source - first) as usize).min(region.len() - 1)
                };
                self.attack.push(region[index]);
            }
            &self.attack[..]
        } else if count == size {
            // Anchor the final grain to the end of the recording.
            &self.input.frames[self.input.frames.len() - size..]
        } else if self.produced == 0 {
            &self.input.frames[..size]
        } else {
            let start = (lo - self.input.first) as usize;
            let end = (hi - self.input.first) as usize + self.tail.len();
            let desired = (nominal.min(hi) - lo) as usize;
            let position = start + best_match(&self.tail, &self.input.frames[start..end], desired);
            &self.input.frames[position..position + size]
        };
        splice(&self.tail, &grain[..count], out);
        self.tail.clear();
        self.tail.extend_from_slice(&grain[count..]);
        true
    }
}

fn short_sound(input: &[Frame], target: usize, out: &mut Vec<f32>) {
    for i in 0..target {
        let start = i * input.len() / target;
        let end = ((i + 1) * input.len() / target).max(start + 1);
        let mut sum = [0.0, 0.0];
        for &[l, r] in &input[start..end] {
            sum[0] += l;
            sum[1] += r;
        }
        out.extend_from_slice(&sum.map(|s| s / (end - start) as f32));
    }
}

/// Only anchor a short, isolated transient. In sustained audio let the stereo match decide.
fn isolated_attack(frames: &[Frame], overlap: usize) -> Option<usize> {
    let mut peak = 0;
    let mut power = 0.0;
    let mut total = 0.0;
    for (i, &[l, r]) in frames.iter().enumerate() {
        let energy = l * l + r * r;
        total += energy;
        if energy > power {
            power = energy;
            peak = i;
        }
    }
    if total == 0.0 || total > power * (overlap as f32 * 0.05).max(3.0) {
        return None;
    }
    let span = overlap / 4;
    let mut outside = frames[..peak.saturating_sub(span)].iter().chain(&frames[(peak + span + 1).min(frames.len())..]);
    outside.all(|[l, r]| l * l + r * r < power * 0.001).then_some(peak)
}

/// Search a coarse grid, then check every lag around the best match. Sample the overlap
/// more sparsely at high device rates to keep the work per second linear.
fn best_match(tail: &[Frame], input: &[Frame], desired: usize) -> usize {
    let last = input.len() - tail.len();
    if last == 0 || tail.iter().all(|&sample| sample == [0.0; 2]) {
        return desired;
    }
    let stride = (last / 320).max(1);
    let sample_step = (tail.len() / 96).max(1);
    let scan = |mut start: usize, end: usize, stride: usize, step, mut best, mut highest| {
        let mut consider = |start, value| {
            if value > highest {
                best = start;
                highest = value;
            }
        };
        while start + 3 * stride <= end {
            let starts = [0, 1, 2, 3].map(|i| start + i * stride);
            let scores = match_scores(tail, input, desired, starts, step);
            // Visit lags in order so the first of two equal scores still wins.
            for (lag, value) in starts.into_iter().zip(scores) {
                consider(lag, value);
            }
            start += 4 * stride;
        }
        while start <= end {
            consider(start, match_scores(tail, input, desired, [start], step)[0]);
            start += stride;
        }
        best
    };
    let [initial] = match_scores(tail, input, desired, [desired], sample_step);
    let best = scan(0, last, stride, sample_step, desired, initial);
    let fine_step = (tail.len() / 480).max(1);
    scan(best.saturating_sub(stride), (best + stride).min(last), 1, fine_step, best, f32::NEG_INFINITY)
}

/// Score independent lags together. Each lag sums stereo frames in playback order
/// so rounding cannot change which grain wins a close match.
fn match_scores<const N: usize>(
    tail: &[Frame],
    input: &[Frame],
    desired: usize,
    starts: [usize; N],
    step: usize,
) -> [f32; N] {
    let candidates = starts.map(|start| &input[start..start + tail.len()]);
    let mut dot = [0.0; N];
    let mut energy = [0.0; N];
    let mut i = 0;
    while i < tail.len() {
        let [l, r] = tail[i];
        let power = l * l + r * r;
        for lane in 0..N {
            let [x, y] = candidates[lane][i];
            // A stereo dot product also works for a signal with opposite channel polarities.
            dot[lane] += l * x + r * y;
            energy[lane] += power + x * x + y * y;
        }
        i += step;
    }
    let last = (input.len() - tail.len()) as f32;
    std::array::from_fn(|lane| {
        let similarity = if energy[lane] > 0.0 { 2.0 * dot[lane] / energy[lane] } else { 0.0 };
        let distance = starts[lane].abs_diff(desired) as f32 / last;
        similarity - 0.04 * distance * distance
    })
}

fn splice(tail: &[Frame], grain: &[Frame], out: &mut Vec<f32>) {
    // Two copies of the same wave need complementary gains. Unrelated sounds need
    // complementary powers, or the level dips in the middle of every overlap.
    let (mut a, mut b, mut dot) = (0.0, 0.0, 0.0);
    for (&[l, r], &[x, y]) in tail.iter().zip(grain) {
        a += l * l + r * r;
        b += x * x + y * y;
        dot += l * x + r * y;
    }
    let norm = a.sqrt() * b.sqrt();
    let correlation = if norm > 0.0 { (dot / norm).clamp(0.0, 1.0) } else { 1.0 };
    for (i, (&[l, r], &[x, y])) in tail.iter().zip(grain).enumerate() {
        let t = (i + 1) as f32 / (tail.len() + 1) as f32;
        let mix = t * t * (3.0 - 2.0 * t);
        let gain = (1.0 - 2.0 * mix * (1.0 - mix) * (1.0 - correlation)).sqrt().recip();
        out.extend_from_slice(&[(l + mix * (x - l)) * gain, (r + mix * (y - r)) * gain]);
    }
    out.extend_from_slice(grain[tail.len()..].as_flattened());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scalar_score(tail: &[Frame], input: &[Frame], desired: usize, start: usize, step: usize) -> f32 {
        let mut dot = 0.0;
        let mut energy = 0.0;
        for (&[l, r], &[x, y]) in tail.iter().zip(&input[start..]).step_by(step) {
            dot += l * x + r * y;
            energy += l * l + r * r + x * x + y * y;
        }
        let similarity = if energy > 0.0 { 2.0 * dot / energy } else { 0.0 };
        let distance = start.abs_diff(desired) as f32 / (input.len() - tail.len()) as f32;
        similarity - 0.04 * distance * distance
    }

    #[test]
    fn scores_and_winning_lags_match_the_scalar_search() {
        let mut state = 0x7af72100_u32;
        let mut sample = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as f32 / u32::MAX as f32 - 0.5
        };
        let cases = [(7, 1), (80, 2), (191, 3), (192, 318), (441, 1764), (480, 1921), (961, 3845), (3840, 30_720)];
        for (len, last) in cases {
            let frames: Vec<_> = (0..2 * len + last).map(|_| [sample(), sample()]).collect();
            let (tail, input) = frames.split_at(len);
            let stride = (last / 320).max(1);
            let coarse = (len / 96).max(1);
            let fine = (len / 480).max(1);
            for desired in [0, last / 2, last] {
                let score = |start, step| scalar_score(tail, input, desired, start, step);
                for step in [coarse, fine] {
                    let starts = [0, desired, last / 3, last];
                    let expected = starts.map(|start| score(start, step).to_bits());
                    assert_eq!(match_scores(tail, input, desired, starts, step).map(f32::to_bits), expected);
                }
                let mut best = desired;
                let mut highest = score(best, coarse);
                for start in (0..=last).step_by(stride) {
                    let value = score(start, coarse);
                    if value > highest {
                        best = start;
                        highest = value;
                    }
                }
                highest = f32::NEG_INFINITY;
                for start in best.saturating_sub(stride)..=(best + stride).min(last) {
                    let value = score(start, fine);
                    if value > highest {
                        best = start;
                        highest = value;
                    }
                }
                assert_eq!(best_match(tail, input, desired), best, "{len}, {last}, {desired}");
            }
        }
    }

    #[test]
    fn ties_keep_the_first_lag_in_each_pass() {
        let tail = [[1.0, -1.0]];
        let mut input = [[0.0; 2]; 641];
        input[3] = tail[0];
        input[5] = tail[0];
        // At stride one the tied lags fall in different batches. At stride two
        // both are off the coarse grid and only compete in the fine pass.
        assert_eq!(best_match(&tail, &input[..9], 4), 3);
        assert_eq!(best_match(&tail, &input, 4), 3);
    }

    #[test]
    fn silent_and_nonfinite_matches_preserve_the_scalar_fallbacks() {
        let tail = [[1.0, 0.0]];
        assert_eq!(best_match(&tail, &tail, 0), 0);
        assert_eq!(best_match(&[[-0.0, 0.0]], &[[1.0; 2]; 9], 5), 5);
        assert_eq!(best_match(&tail, &[[f32::NAN, 0.0]; 9], 5), 5);
        assert_eq!(best_match(&tail, &[[f32::INFINITY, 0.0]; 9], 5), 5);
        // A NaN initial score keeps the coarse search at the desired lag.
        // The fine pass skips it and picks the earlier of two equal neighbors.
        let mut input = [[-1.0, 0.0]; 9];
        input[0] = tail[0];
        input[4] = [f32::INFINITY, 0.0];
        assert_eq!(best_match(&tail, &input, 4), 3);
    }
}
