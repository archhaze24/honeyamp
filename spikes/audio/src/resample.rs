//! A streaming wrapper around rubato's synchronous FFT resampler.
//!
//! The wrapper hides rubato's fixed chunk size: callers feed blocks of any length and get back
//! whatever output is ready. The resampler's start-up delay is dropped once, at the start of a
//! session, and its tail is recovered by [`StreamResampler::flush`]. Because chunking depends
//! only on the number of frames fed so far, the output of a stream does not depend on how the
//! input was cut into blocks, so a track boundary inside the stream leaves no trace.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use crate::Result;

/// Input frames per rubato call.
const CHUNK_FRAMES: usize = 1024;

pub struct StreamResampler {
    inner: Fft<f32>,
    channels: usize,
    in_rate: u32,
    out_rate: u32,
    /// Interleaved input waiting for a full chunk.
    pending: Vec<f32>,
    /// Interleaved scratch output for one rubato call.
    scratch: Vec<f32>,
    /// Output frames of start-up delay still to drop.
    to_trim: usize,
    frames_in: u64,
    frames_out: u64,
}

impl StreamResampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: usize) -> Result<Self> {
        let inner = Fft::<f32>::new(in_rate as usize, out_rate as usize, CHUNK_FRAMES, channels, FixedSync::Input)?;
        let scratch = vec![0.0; inner.output_frames_max() * channels];
        let to_trim = inner.output_delay();
        Ok(Self {
            inner,
            channels,
            in_rate,
            out_rate,
            pending: Vec::with_capacity(CHUNK_FRAMES * channels * 4),
            scratch,
            to_trim,
            frames_in: 0,
            frames_out: 0,
        })
    }

    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    /// Input frames fed so far.
    pub fn frames_in(&self) -> u64 {
        self.frames_in
    }

    /// Output frames delivered so far.
    pub fn frames_out(&self) -> u64 {
        self.frames_out
    }

    /// Output frames a stream of `frames_in` input frames produces in total (after `flush`).
    pub fn expected_out(&self, frames_in: u64) -> u64 {
        (frames_in * u64::from(self.out_rate)).div_ceil(u64::from(self.in_rate))
    }

    /// The start-up delay of the underlying resampler, in output frames.
    pub fn delay(&self) -> usize {
        self.inner.output_delay()
    }

    /// Feed interleaved input and append the resampled frames that are ready to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        debug_assert_eq!(input.len() % self.channels, 0);
        self.frames_in += (input.len() / self.channels) as u64;
        self.pending.extend_from_slice(input);
        let out_before = out.len();
        let mut consumed = 0;
        loop {
            let need = self.inner.input_frames_next();
            if self.pending.len() - consumed < need * self.channels {
                break;
            }
            let chunk = &self.pending[consumed..consumed + need * self.channels];
            let produced = run_chunk(&mut self.inner, chunk, &mut self.scratch, self.channels, None)?;
            consumed += need * self.channels;
            emit(&self.scratch[..produced * self.channels], self.channels, &mut self.to_trim, out);
        }
        self.pending.drain(..consumed);
        self.frames_out += ((out.len() - out_before) / self.channels) as u64;
        Ok(())
    }

    /// End of the stream: push the remaining input and enough silence through the resampler to
    /// recover its tail, so that the total output is exactly `expected_out(frames_in)`. The
    /// resampler is reset afterwards and can start a new session.
    pub fn flush(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let target = self.expected_out(self.frames_in);
        let mut produced_total = self.frames_out;
        let mut local = Vec::new();
        let mut first = true;
        while produced_total < target {
            let need = self.inner.input_frames_next();
            let have = if first { self.pending.len() / self.channels } else { 0 };
            // rubato reads `partial_len` frames and treats the rest of the chunk as silence, but
            // the buffer it is handed must still hold a whole chunk.
            let mut chunk = vec![0.0f32; need * self.channels];
            chunk[..have * self.channels].copy_from_slice(&self.pending[..have * self.channels]);
            first = false;
            let produced = run_chunk(&mut self.inner, &chunk, &mut self.scratch, self.channels, Some(have))?;
            local.clear();
            emit(&self.scratch[..produced * self.channels], self.channels, &mut self.to_trim, &mut local);
            let frames = (local.len() / self.channels) as u64;
            let take = frames.min(target - produced_total);
            out.extend_from_slice(&local[..take as usize * self.channels]);
            produced_total += take;
        }
        self.pending.clear();
        self.inner.reset();
        self.to_trim = self.inner.output_delay();
        self.frames_in = 0;
        self.frames_out = 0;
        Ok(())
    }
}

/// Run one fixed-size chunk through rubato. Returns the number of output frames written to
/// `scratch`.
fn run_chunk(
    inner: &mut Fft<f32>,
    chunk: &[f32],
    scratch: &mut [f32],
    channels: usize,
    partial_len: Option<usize>,
) -> Result<usize> {
    let frames_in = chunk.len() / channels;
    let frames_out_cap = scratch.len() / channels;
    let input = InterleavedSlice::new(chunk, channels, frames_in)?;
    let mut output = InterleavedSlice::new_mut(scratch, channels, frames_out_cap)?;
    let indexing = partial_len.map(|n| rubato::Indexing::new().partial_len(n));
    let (_, produced) = inner.process_into_buffer(&input, &mut output, indexing.as_ref())?;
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
        resampler.flush(&mut out).unwrap();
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
        ] {
            let input = tone(frames, in_rate);
            let out = resample_in_blocks(&input, in_rate, out_rate, &[4096]);
            let expected = (frames as u64 * u64::from(out_rate)).div_ceil(u64::from(in_rate));
            assert_eq!(out.len() as u64 / 2, expected, "{frames} frames {in_rate} -> {out_rate}");
        }
    }

    #[test]
    fn a_flushed_resampler_starts_a_clean_session() {
        let input = tone(30_000, 44_100);
        let mut resampler = StreamResampler::new(44_100, 48_000, 2).unwrap();
        let mut first = Vec::new();
        resampler.process(&input, &mut first).unwrap();
        resampler.flush(&mut first).unwrap();
        let mut second = Vec::new();
        resampler.process(&input, &mut second).unwrap();
        resampler.flush(&mut second).unwrap();
        assert!(first == second);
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
