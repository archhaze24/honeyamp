//! A streaming wrapper around rubato's synchronous FFT resampler.
//!
//! The wrapper hides rubato's fixed chunk size: callers feed blocks of any length and get back
//! whatever output is ready. The resampler's start-up delay is dropped once, at the start of a
//! session, and its tail is recovered by [`StreamResampler::finish`]. Because chunking depends
//! only on the number of frames fed so far, the output of a stream does not depend on how the
//! input was cut into blocks, so a track boundary inside the stream leaves no trace.
//!
//! A session can be taken back to an earlier point: [`StreamResampler::checkpoint`] records
//! the state after the input fed so far, and [`StreamResampler::restore`] returns to it, so
//! that a session continues as if the input fed in between had never been there. This works
//! because the chunk handed to rubato is a whole number of its FFT blocks: after every call
//! rubato holds no input of its own, and its only state is the overlap left by the last block,
//! which processing the last chunk again recreates exactly.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler, WindowFunction};

use crate::error::DecodeError;

/// Input frames per FFT block that rubato's default constructor aims at.
const BLOCK_TARGET_FRAMES: usize = 256;

/// The least number of input frames per rubato call.
const CHUNK_MIN_FRAMES: usize = 1024;

fn error(e: impl std::fmt::Display) -> DecodeError {
    DecodeError::Resampler(e.to_string())
}

fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// At a rate change, padding either side with silence would put a step under the
/// filter. Each session continues its own signal at its own rate instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Silence,
    RateChange,
}

/// Where a session was, to come back to it.
#[derive(Clone, Debug)]
pub(crate) struct ResamplerCheckpoint {
    /// The last chunk handed to rubato, which determines its state.
    last: Vec<f32>,
    pending: Vec<f32>,
    start_edge: Edge,
    to_trim: usize,
    frames_in: u64,
    frames_out: u64,
}

/// One resampling session: a continuous stream at one input rate.
pub(crate) struct StreamResampler {
    inner: Fft<f32>,
    channels: usize,
    in_rate: u32,
    out_rate: u32,
    /// Interleaved input waiting for a full chunk.
    pending: Vec<f32>,
    /// Interleaved scratch output for one rubato call.
    scratch: Vec<f32>,
    /// One chunk of synthetic input before or after a rate change.
    padding: Vec<f32>,
    /// The last full chunk handed to rubato, empty until the first call.
    last: Vec<f32>,
    start_edge: Edge,
    /// Output frames of start-up delay still to drop.
    to_trim: usize,
    frames_in: u64,
    frames_out: u64,
}

impl StreamResampler {
    pub(crate) fn new(in_rate: u32, out_rate: u32, channels: usize) -> Result<Self, DecodeError> {
        let (input, output) = (in_rate as usize, out_rate as usize);
        if input == 0 || output == 0 || channels == 0 {
            return Err(error(format!("cannot resample {in_rate} Hz to {out_rate} Hz")));
        }
        // The FFT block that rubato's default constructor picks for these rates, and a chunk of
        // whole blocks, at least `CHUNK_MIN_FRAMES` long.
        let smallest_block = input / gcd(input, output);
        let block = BLOCK_TARGET_FRAMES.div_ceil(smallest_block).max(1) * smallest_block;
        let blocks = CHUNK_MIN_FRAMES.div_ceil(block).max(1);
        let inner = Fft::<f32>::new_custom(
            input,
            output,
            blocks * block,
            blocks,
            channels,
            WindowFunction::BlackmanHarris2,
            FixedSync::Input,
        )
        .map_err(error)?;
        let scratch = vec![0.0; inner.output_frames_max() * channels];
        let padding = vec![0.0; inner.input_frames_max() * channels];
        let to_trim = inner.output_delay();
        Ok(Self {
            channels,
            in_rate,
            out_rate,
            pending: Vec::with_capacity(blocks * block * channels),
            scratch,
            padding,
            last: Vec::with_capacity(blocks * block * channels),
            start_edge: Edge::Silence,
            to_trim,
            frames_in: 0,
            frames_out: 0,
            inner,
        })
    }

    /// Input frames fed since the session started.
    pub(crate) fn frames_in(&self) -> u64 {
        self.frames_in
    }

    /// Output frames put out since the session started.
    #[cfg(test)]
    pub(crate) fn frames_out(&self) -> u64 {
        self.frames_out
    }

    /// Output frames a session of `frames_in` input frames produces in total (after `finish`).
    pub(crate) fn expected_out(&self, frames_in: u64) -> u64 {
        expected_out(frames_in, self.in_rate, self.out_rate)
    }

    /// Feed interleaved input and append the resampled frames that are ready to `out`.
    pub(crate) fn process(&mut self, mut input: &[f32], out: &mut Vec<f32>) -> Result<(), DecodeError> {
        debug_assert_eq!(input.len() % self.channels, 0);
        self.frames_in += (input.len() / self.channels) as u64;
        let out_before = out.len();
        while !input.is_empty() {
            let need = self.inner.input_frames_next() * self.channels;
            let take = input.len().min(need - self.pending.len());
            self.pending.extend_from_slice(&input[..take]);
            input = &input[take..];
            if self.pending.len() < need {
                break;
            }
            self.prime_overlap()?;
            let produced = run_chunk(&mut self.inner, &self.pending, &mut self.scratch, self.channels)?;
            // Keep the checkpoint chunk without copying it or moving a partial chunk.
            std::mem::swap(&mut self.last, &mut self.pending);
            self.pending.clear();
            emit(&self.scratch[..produced * self.channels], self.channels, &mut self.to_trim, out);
        }
        self.frames_out += ((out.len() - out_before) / self.channels) as u64;
        Ok(())
    }

    /// The state after everything fed so far.
    pub(crate) fn checkpoint(&self) -> ResamplerCheckpoint {
        ResamplerCheckpoint {
            last: self.last.clone(),
            pending: self.pending.clone(),
            start_edge: self.start_edge,
            to_trim: self.to_trim,
            frames_in: self.frames_in,
            frames_out: self.frames_out,
        }
    }

    /// Return to a state recorded by [`checkpoint`](Self::checkpoint) of a resampler for the
    /// same rates. What follows comes out exactly as it would have after the checkpoint.
    pub(crate) fn restore(&mut self, checkpoint: &ResamplerCheckpoint) -> Result<(), DecodeError> {
        self.inner.reset();
        self.start_edge = checkpoint.start_edge;
        self.last.clone_from(&checkpoint.last);
        if !self.last.is_empty() {
            // Processing the last chunk again leaves rubato in the state it had after it; the
            // output was put out before.
            run_chunk(&mut self.inner, &self.last, &mut self.scratch, self.channels)?;
        }
        self.pending.clear();
        self.pending.extend_from_slice(&checkpoint.pending);
        self.to_trim = checkpoint.to_trim;
        self.frames_in = checkpoint.frames_in;
        self.frames_out = checkpoint.frames_out;
        Ok(())
    }

    /// Seed only the FFT overlap. A whole chunk leaves the phase unchanged. Discard its
    /// output without counting any padding towards the duration or the startup delay.
    fn prime_overlap(&mut self) -> Result<(), DecodeError> {
        if self.start_edge == Edge::RateChange && self.last.is_empty() && !self.pending.is_empty() {
            for ch in 0..self.channels {
                let input = self.pending.chunks_exact(self.channels).map(|frame| frame[ch]);
                let padding = self.padding[ch..].iter_mut().step_by(self.channels).rev();
                extrapolate(input, padding);
            }
            run_chunk(&mut self.inner, &self.padding, &mut self.scratch, self.channels)?;
        }
        Ok(())
    }

    /// Recover the tail up to exactly `expected_out(frames_in)`, then reset the session.
    pub(crate) fn finish(&mut self, end: Edge, out: &mut Vec<f32>) -> Result<(), DecodeError> {
        self.prime_overlap()?;
        let mut padding = if end == Edge::RateChange {
            let input = self.last.chunks_exact(self.channels).chain(self.pending.chunks_exact(self.channels));
            for ch in 0..self.channels {
                let padding = self.padding[ch..].iter_mut().step_by(self.channels);
                extrapolate(input.clone().rev().map(|frame| frame[ch]), padding);
            }
            &self.padding[..]
        } else {
            &[]
        };
        let target = self.expected_out(self.frames_in);
        let mut produced_total = self.frames_out;
        while produced_total < target {
            let need = self.inner.input_frames_next() * self.channels;
            // The overlap can reach into a second chunk when the pending one is nearly full.
            let take = padding.len().min(need - self.pending.len());
            self.pending.extend_from_slice(&padding[..take]);
            padding = &padding[take..];
            self.pending.resize(need, 0.0);
            let produced = run_chunk(&mut self.inner, &self.pending, &mut self.scratch, self.channels)?;
            self.pending.clear();
            let before = out.len();
            emit(&self.scratch[..produced * self.channels], self.channels, &mut self.to_trim, out);
            let frames = ((out.len() - before) / self.channels) as u64;
            let take = frames.min(target - produced_total);
            out.truncate(before + take as usize * self.channels);
            produced_total += take;
        }
        self.reset();
        Ok(())
    }

    /// Forget everything: the next input starts a new session.
    pub(crate) fn reset(&mut self) {
        self.start(Edge::Silence);
    }

    pub(crate) fn start(&mut self, edge: Edge) {
        self.pending.clear();
        self.inner.reset();
        self.last.clear();
        self.start_edge = edge;
        self.to_trim = self.inner.output_delay();
        self.frames_in = 0;
        self.frames_out = 0;
    }
}

/// Extend one channel under the FFT filter. Both iterators start next to the join
/// and move away from it, into the real samples and the padding respectively.
fn extrapolate<'a>(input: impl Iterator<Item = f32>, padding: impl Iterator<Item = &'a mut f32>) {
    const ORDER: usize = 8;
    let mut forward = [0.0; BLOCK_TARGET_FRAMES];
    let mut peak = 0.0_f64;
    let mut n = 0;
    for (slot, sample) in forward.iter_mut().zip(input) {
        if !sample.is_finite() {
            break;
        }
        *slot = f64::from(sample);
        peak = peak.max(slot.abs());
        n += 1;
    }
    if n < 2 {
        for sample in padding {
            *sample = forward[0] as f32;
        }
        return;
    }

    // Fit a short linear predictor by Burg's method. At each order, minimize the
    // combined forward and backward prediction error over the available pairs.
    let mut backward = forward;
    let mut reflection = [0.0; ORDER];
    for (k, coefficient) in reflection.iter_mut().enumerate().take(n / 2) {
        let f = &mut forward[..n - k - 1];
        let b = &mut backward[k + 1..n];
        let (mut cross, mut energy) = (0.0, 0.0);
        for (&x, &y) in f.iter().zip(b.iter()) {
            cross += x * y;
            energy += x * x + y * y;
        }
        if energy == 0.0 {
            break;
        }
        let r = (2.0 * cross / energy).clamp(-1.0, 1.0);
        *coefficient = r;
        for (x, y) in f.iter_mut().zip(b) {
            (*x, *y) = (*x - r * *y, *y - r * *x);
        }
    }

    // The unused prefix of `backward` holds the errors at the edge for each order.
    // Run the filter in reverse and bound only the padding to the observed peak.
    for sample in padding {
        let mut next = 0.0;
        for (k, &r) in reflection.iter().enumerate().rev() {
            next += r * backward[k];
            backward[k + 1] = backward[k] - r * next;
        }
        backward[0] = next;
        *sample = next.clamp(-peak, peak) as f32;
    }
}

/// Output frames that `frames_in` input frames become: the ratio, rounded up.
pub(crate) fn expected_out(frames_in: u64, in_rate: u32, out_rate: u32) -> u64 {
    (u128::from(frames_in) * u128::from(out_rate)).div_ceil(u128::from(in_rate.max(1))) as u64
}

/// Run one fixed-size chunk through rubato. Returns the number of output frames written to
/// `scratch`.
fn run_chunk(inner: &mut Fft<f32>, chunk: &[f32], scratch: &mut [f32], channels: usize) -> Result<usize, DecodeError> {
    let frames_in = chunk.len() / channels;
    let frames_out_cap = scratch.len() / channels;
    let input = InterleavedSlice::new(chunk, channels, frames_in).map_err(error)?;
    let mut output = InterleavedSlice::new_mut(scratch, channels, frames_out_cap).map_err(error)?;
    let (_, produced) = inner.process_into_buffer(&input, &mut output, None).map_err(error)?;
    Ok(produced)
}

/// Append `block` to `out`, dropping what is left of the start-up delay first.
fn emit(block: &[f32], channels: usize, to_trim: &mut usize, out: &mut Vec<f32>) {
    let frames = block.len() / channels;
    let skip = (*to_trim).min(frames);
    *to_trim -= skip;
    out.extend_from_slice(&block[skip * channels..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic stereo test tone.
    fn tone(frames: usize, rate: u32) -> Vec<f32> {
        (0..frames)
            .flat_map(|n| {
                let t = n as f32 / rate as f32;
                [(t * 440.0 * std::f32::consts::TAU).sin() * 0.5, (t * 1000.0 * std::f32::consts::TAU).sin() * 0.3]
            })
            .collect()
    }

    fn resample_in_blocks(input: &[f32], in_rate: u32, out_rate: u32, block_frames: &[usize]) -> Vec<f32> {
        let mut resampler = StreamResampler::new(in_rate, out_rate, 2).unwrap();
        let mut out = Vec::new();
        let mut pos = 0;
        let mut i = 0;
        while pos < input.len() {
            let len = (block_frames[i % block_frames.len()] * 2).min(input.len() - pos);
            resampler.process(&input[pos..pos + len], &mut out).unwrap();
            pos += len;
            i += 1;
        }
        resampler.finish(Edge::Silence, &mut out).unwrap();
        out
    }

    #[test]
    fn output_does_not_depend_on_how_the_input_is_cut() {
        let input = tone(100_003, 44_100);
        let whole = resample_in_blocks(&input, 44_100, 48_000, &[100_003]);
        let flac_like = resample_in_blocks(&input, 44_100, 48_000, &[4096]);
        let ragged = resample_in_blocks(&input, 44_100, 48_000, &[1, 960, 7, 4096, 1023, 1025, 33_333]);
        assert_eq!(whole.len(), flac_like.len());
        assert!(whole == flac_like);
        assert!(whole == ragged);
    }

    #[test]
    fn total_length_is_the_rounded_up_ratio() {
        for (frames, in_rate, out_rate) in [
            (44_100, 44_100, 48_000),
            (100_003, 44_100, 48_000),
            (1, 44_100, 48_000),
            (50_001, 48_000, 44_100),
            (12_345, 96_000, 48_000),
            (9_999, 8_000, 48_000),
            (77_777, 352_800, 48_000),
            (5_000, 44_100, 44_101),
        ] {
            let input = tone(frames, in_rate);
            let out = resample_in_blocks(&input, in_rate, out_rate, &[4096]);
            let expected = (frames as u64 * u64::from(out_rate)).div_ceil(u64::from(in_rate));
            assert_eq!(out.len() as u64 / 2, expected, "{frames} frames {in_rate} -> {out_rate}");
        }
    }

    #[test]
    fn rate_changes_keep_short_tracks_level_even_after_a_rewind() {
        let frame = [0.75, -0.1875];
        for rate in [32_000, 44_100, 96_000] {
            let mut resampler = StreamResampler::new(rate, 48_000, 2).unwrap();
            let chunk = resampler.inner.input_frames_next();
            for frames in [0, 1, 37, chunk - 1, chunk, chunk + 1, 2 * chunk - 1] {
                resampler.start(Edge::RateChange);
                let mut out = Vec::new();
                for block in frame.repeat(frames).chunks(31 * 2) {
                    resampler.process(block, &mut out).unwrap();
                }
                let checkpoint = resampler.checkpoint();
                let mut replay = out.clone();
                resampler.finish(Edge::RateChange, &mut out).unwrap();
                assert_eq!(out.len(), (frames * 48_000).div_ceil(rate as usize) * 2);
                for pair in out.as_chunks::<2>().0 {
                    assert!(
                        (pair[0] - frame[0]).abs() < 1e-5 && pair[1] == -0.25 * pair[0],
                        "{rate} Hz, {frames} frames"
                    );
                }
                resampler.restore(&checkpoint).unwrap();
                resampler.finish(Edge::RateChange, &mut replay).unwrap();
                assert!(out == replay, "{rate} Hz, {frames} frames");
            }
        }
    }

    #[test]
    fn a_finished_resampler_starts_a_clean_session() {
        let input = tone(30_000, 44_100);
        let mut resampler = StreamResampler::new(44_100, 48_000, 2).unwrap();
        let mut first = Vec::new();
        resampler.process(&input, &mut first).unwrap();
        resampler.finish(Edge::Silence, &mut first).unwrap();
        let mut second = Vec::new();
        resampler.process(&input, &mut second).unwrap();
        resampler.finish(Edge::Silence, &mut second).unwrap();
        assert!(first == second);
    }

    #[test]
    fn a_restored_checkpoint_continues_exactly() {
        for (in_rate, out_rate) in [(44_100, 48_000), (48_000, 44_100), (96_000, 48_000), (8_000, 44_100)] {
            let input = tone(60_000, in_rate);
            let detour = tone(20_000, 22_050);
            for split in [0usize, 1, 999, 1176, 4410, 31_337] {
                // One pass over the whole input.
                let one_pass = resample_in_blocks(&input, in_rate, out_rate, &[4096]);

                // The first part, a detour that is then taken back, and the rest. The detour
                // goes through another resampler object, as after a session at another rate.
                let mut first = StreamResampler::new(in_rate, out_rate, 2).unwrap();
                let mut out = Vec::new();
                first.process(&input[..split * 2], &mut out).unwrap();
                let checkpoint = first.checkpoint();
                let mut discarded = Vec::new();
                first.process(&detour, &mut discarded).unwrap();
                first.finish(Edge::Silence, &mut discarded).unwrap();
                let mut second = StreamResampler::new(in_rate, out_rate, 2).unwrap();
                second.restore(&checkpoint).unwrap();
                assert_eq!(second.frames_out(), (out.len() / 2) as u64);
                for block in input[split * 2..].chunks(3000 * 2) {
                    second.process(block, &mut out).unwrap();
                }
                second.finish(Edge::Silence, &mut out).unwrap();
                assert_eq!(out.len(), one_pass.len(), "{in_rate} -> {out_rate}, split at {split}");
                assert!(out == one_pass, "{in_rate} -> {out_rate}, split at {split}: the output changed");
            }
        }
    }

    #[test]
    fn the_signal_is_not_delayed() {
        // A 1 kHz tone resampled 44.1 -> 48 kHz must line up with the same tone generated at
        // 48 kHz: the start-up delay of the FFT resampler is trimmed exactly.
        let frames = 44_100;
        let input: Vec<f32> = (0..frames)
            .flat_map(|n| {
                let s = (n as f32 / 44_100.0 * 1000.0 * std::f32::consts::TAU).sin() * 0.5;
                [s, s]
            })
            .collect();
        let out = resample_in_blocks(&input, 44_100, 48_000, &[4096]);
        let mut worst = 0.0f32;
        // Skip the first and last 50 ms, where the tone starts and stops abruptly.
        for n in 2400..(48_000 - 2400) {
            let ideal = (n as f32 / 48_000.0 * 1000.0 * std::f32::consts::TAU).sin() * 0.5;
            worst = worst.max((out[n * 2] - ideal).abs());
        }
        assert!(worst < 1e-3, "worst error {worst}");
    }
}
