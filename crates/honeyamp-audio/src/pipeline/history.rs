//! Recent stereo input for a device change. Effects can be enabled after
//! the decoder has filled the ring, so keep the input even during bypass.
//! The decoder thread does all the work. The renderer never reads this buffer.

use super::{CHANNELS, MAX_DELAY_MS};
use crate::error::DecodeError;
use crate::resample::{Edge, StreamResampler};
use std::collections::VecDeque;

// Six times the longest compressor attack, bounded by the most recent discontinuity.
const WARMUP_MS: usize = 1200;

pub(super) struct History {
    rate: u32,
    limit: usize,
    samples: VecDeque<f32>,
}

impl History {
    pub(super) fn new(rate: u32, capacity: usize, smooth: bool) -> Self {
        // Keep enough for both the device queue and audio the renderer hasn't read yet.
        let extra = (WARMUP_MS + MAX_DELAY_MS as usize) * rate as usize / 1000;
        let limit = if smooth { capacity + extra * CHANNELS } else { 0 };
        Self { rate, limit, samples: VecDeque::new() }
    }

    pub(super) fn clear(&mut self) {
        self.samples.clear();
    }

    pub(super) fn discard_tail(&mut self, frames: u64) {
        let samples = usize::try_from(frames).unwrap_or(usize::MAX).saturating_mul(CHANNELS);
        self.samples.truncate(self.samples.len().saturating_sub(samples));
    }

    pub(super) fn record(&mut self, input: &[f32]) {
        if self.limit == 0 {
            return;
        }
        let keep = self.limit.saturating_sub(input.len());
        self.samples.drain(..self.samples.len().saturating_sub(keep));
        self.samples.extend(&input[input.len().saturating_sub(self.limit)..]);
    }

    pub(super) fn before(&self, ahead: u64) -> Option<Warmup> {
        let skip = usize::try_from(ahead).ok()?.checked_mul(CHANNELS)?;
        let end = self.samples.len().checked_sub(skip)?;
        if end == 0 {
            return None;
        }
        let start = end.saturating_sub(self.rate as usize * WARMUP_MS / 1000 * CHANNELS);
        Some(Warmup { rate: self.rate, samples: self.samples.range(start..end).copied().collect() })
    }
}

/// Input immediately preceding the playback position, before EQ or compression.
pub(crate) struct Warmup {
    rate: u32,
    samples: Vec<f32>,
}

impl Warmup {
    pub(super) fn at_rate(&self, rate: u32) -> Result<Vec<f32>, DecodeError> {
        if self.rate == rate {
            return Ok(self.samples.clone());
        }
        let mut resampler = StreamResampler::new(self.rate, rate, CHANNELS)?;
        let mut converted = Vec::new();
        resampler.start(Edge::RateChange);
        resampler.process(&self.samples, &mut converted)?;
        resampler.finish(Edge::RateChange, &mut converted)?;
        Ok(converted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_excludes_the_renderer_buffer_and_the_device_queue() {
        let mut history = History::new(1_000, 200, true);
        let input: Vec<_> = (0..20_000).map(|i| i as f32).collect();
        for block in input.chunks(42) {
            history.record(block);
        }
        let warmup = history.before(2_100).unwrap();
        assert_eq!(warmup.samples, input[13_400..15_800]);
        assert_eq!(history.samples.len(), history.limit);
        assert!(history.before(3_300).is_none());
        assert!(history.before(u64::MAX).is_none());
        history.clear();
        history.record(&input[..10]);
        assert_eq!(history.before(1).unwrap().samples, input[..8]);
        history.clear();
        assert!(history.before(0).is_none());
    }

    #[test]
    fn unsmoothed_output_needs_no_history() {
        let mut history = History::new(48_000, 96_000, false);
        history.record(&[0.5; 1024]);
        assert_eq!(history.samples.capacity(), 0);
    }
}
