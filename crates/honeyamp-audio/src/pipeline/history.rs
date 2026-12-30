//! Recent stereo input for a device change. Effects can be enabled after
//! the decoder has filled the ring, so keep the input even during bypass.
//! The decoder thread does all the work. The renderer never reads this buffer.

use super::{CHANNELS, FilterHistory, MAX_DELAY_MS};
use crate::PlaybackSpeed;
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
        self.tail(ahead, self.rate as usize * WARMUP_MS / 1000)
    }

    fn tail(&self, ahead: u64, frames: usize) -> Option<Warmup> {
        let skip = usize::try_from(ahead).ok()?.checked_mul(CHANNELS)?;
        let end = self.samples.len().checked_sub(skip)?;
        if end == 0 {
            return None;
        }
        let start = end.saturating_sub(frames * CHANNELS);
        Some(Warmup { rate: self.rate, samples: self.samples.range(start..end).copied().collect() })
    }
}

/// Independent tempo uses overlapping grains. When a new stream starts at
/// the media clock, its first sample can be at a different phase from the
/// last grain. Remember the input to the stretcher for that exact position.
pub(super) struct MediaHistory {
    start: u64,
    frames: u64,
    speed: PlaybackSpeed,
    input: History,
}

impl MediaHistory {
    pub(super) fn record(
        slot: &mut Option<Self>,
        dry: &History,
        start: u64,
        offset: u64,
        speed: PlaybackSpeed,
        samples: &[f32],
    ) {
        if dry.limit == 0 || samples.is_empty() {
            return;
        }
        if slot
            .as_ref()
            .is_some_and(|history| history.start != start || history.frames != offset || history.speed != speed)
        {
            *slot = None;
        }
        let current = slot.get_or_insert_with(|| {
            // At double tempo and an octave down, one output frame
            // consumes four frames from the pitch resampler.
            let pitch = (f64::from(speed.pitch_semitones) / 12.0).exp2();
            let factor = (speed.tempo_factor() / pitch).ceil() as usize;
            Self {
                start,
                frames: offset,
                speed,
                input: History { rate: dry.rate, limit: dry.limit * factor, samples: VecDeque::new() },
            }
        });
        current.input.record(samples);
        current.frames += (samples.len() / CHANNELS) as u64;
    }

    fn pitched_frame(&self, played: u64) -> f64 {
        let pitch = (f64::from(self.speed.pitch_semitones) / 12.0).exp2();
        self.speed.media_frames(played, self.input.rate, self.input.rate) as f64 / pitch
    }

    /// The cut is still moving. Prepare up to a whole pitched frame so
    /// that the remaining input can be appended without a phase change.
    pub(super) fn whole_frames(&self, at: u64, dry: &History, ahead: u64) -> Option<(u64, Warmup)> {
        let played = at.checked_sub(self.start).filter(|frames| *frames > 0)?;
        let end = self.pitched_frame(played).floor();
        Some((end as u64, self.tail(played, end, dry, ahead)?))
    }

    pub(super) fn catch_up(&self, mut state: FilterHistory, from: u64, at: u64) -> Option<FilterHistory> {
        let end = self.pitched_frame(at.checked_sub(self.start)?);
        let skip = self.frames.checked_sub(end as u64)?;
        let count = usize::try_from((end as u64).checked_sub(from)?).ok()?;
        let fraction = end.fract();
        let extra = usize::from(fraction > 0. && skip > 0);
        if count + extra > 0 {
            let tail = self.input.tail(skip - extra as u64, count + extra)?;
            let (samples, next) = tail.samples.split_at_checked(count.checked_mul(CHANNELS)?)?;
            state.advance(samples);
            if extra != 0 {
                state.advance_fraction(next.try_into().ok()?, fraction);
            }
        }
        Some(state)
    }

    /// Keep the audio before the last tempo edit and replace only its
    /// stretched part with the input up to the exact frame about to play.
    pub(super) fn before(&self, at: u64, dry: &History, ahead: u64) -> Option<Warmup> {
        let played = at.checked_sub(self.start).filter(|frames| *frames > 0)?;
        self.tail(played, self.pitched_frame(played), dry, ahead)
    }

    fn tail(&self, played: u64, end: f64, dry: &History, ahead: u64) -> Option<Warmup> {
        let rate = self.input.rate;
        let skip = self.frames.checked_sub(end as u64)?;
        let limit = rate as usize * WARMUP_MS / 1000;
        // A restart on a whole media frame can lie between two pitched
        // samples. Interpolate each channel up to that boundary.
        let fraction = end.fract() as f32;
        let extra = usize::from(fraction > 0. && skip > 0);
        let mut tail = self.input.tail(skip - extra as u64, limit + extra)?.samples;
        if extra != 0 {
            for i in 0..tail.len() - CHANNELS {
                tail[i] += (tail[i + CHANNELS] - tail[i]) * fraction;
            }
            tail.truncate(tail.len() - CHANNELS);
        }
        let missing = limit.saturating_sub(tail.len() / CHANNELS);
        if missing > 0
            && let Some(mut prefix) = dry.tail(ahead.saturating_add(played), missing)
        {
            prefix.samples.extend(tail);
            Some(prefix)
        } else {
            Some(Warmup { rate, samples: tail })
        }
    }
}

/// Input immediately preceding the playback position, before EQ or compression.
pub(crate) struct Warmup {
    rate: u32,
    pub(super) samples: Vec<f32>,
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
    fn warmup_preserves_the_previous_tempo_and_interpolates_both_channels_at_the_restart() {
        let mut dry = History::new(1_000, 200, true);
        dry.record(&[0.1, -0.1, 0.2, -0.2, 0.7, -0.7, 0.8, -0.8, 0.9, -0.9, 1., -1.]);
        let mut slot = None;
        let speed = PlaybackSpeed { tempo: 1.5, pitch_semitones: 12. };
        MediaHistory::record(&mut slot, &dry, 100, 0, speed, &[0.25, -0.5, 0.75, -1.]);
        MediaHistory::record(&mut slot, &dry, 100, 2, speed, &[0.5, -0.75, 0.25, -0.5]);
        let history = slot.as_ref().unwrap();
        assert!(history.before(100, &dry, 4).is_none());
        // After two frames we need the first 1.5 pitched frames, plus the
        // earlier dry prefix. Neither of the queued frames should leak in.
        assert_eq!(history.before(102, &dry, 2).unwrap().samples, [0.1, -0.1, 0.2, -0.2, 0.5, -0.75]);
        assert!(history.before(150, &dry, 0).is_none());

        // Reopening a checkpoint must not blend the discarded tail back in.
        MediaHistory::record(&mut slot, &dry, 104, 0, speed, &[0.0; 8]);
        assert_eq!(slot.unwrap().before(108, &dry, 0).unwrap().samples, [0.1, -0.1, 0.2, -0.2, 0., 0., 0., 0., 0., 0.]);
    }

    #[test]
    fn unsmoothed_output_needs_no_history() {
        let mut history = History::new(48_000, 96_000, false);
        history.record(&[0.5; 1024]);
        assert_eq!(history.samples.capacity(), 0);
        let mut media = None;
        MediaHistory::record(&mut media, &history, 0, 0, PlaybackSpeed::default(), &[0.5; 1024]);
        assert!(media.is_none());
    }
}
