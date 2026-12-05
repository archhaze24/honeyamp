//! Frame time and memory bookkeeping for the HUD and the bench report.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How many recent frames the HUD looks at.
pub const WINDOW: usize = 300;

#[derive(Clone, Copy, Default)]
pub struct Summary {
    pub count: usize,
    pub avg: f32,
    pub p50: f32,
    pub p99: f32,
    pub max: f32,
}

impl Summary {
    pub fn of(samples: impl IntoIterator<Item = f32>) -> Self {
        let mut sorted: Vec<f32> = samples.into_iter().collect();
        if sorted.is_empty() {
            return Self::default();
        }
        sorted.sort_by(f32::total_cmp);
        let percentile = |percent: usize| sorted[(sorted.len() - 1) * percent / 100];
        Self {
            count: sorted.len(),
            avg: sorted.iter().sum::<f32>() / sorted.len() as f32,
            p50: percentile(50),
            p99: percentile(99),
            max: sorted[sorted.len() - 1],
        }
    }
}

/// Refresh slots that passed without a new frame: an interval of two refresh periods
/// counts as one dropped frame, three periods as two, and so on.
pub fn dropped_frames(intervals_ms: impl IntoIterator<Item = f32>, refresh_ms: f32) -> usize {
    if refresh_ms <= 0.0 {
        return 0;
    }
    intervals_ms.into_iter().map(|interval| ((interval / refresh_ms).round() as usize).saturating_sub(1)).sum()
}

/// Times of the frames drawn back to back.
///
/// `interval` is the time between the starts of two consecutive renders; while the
/// window redraws every frame it follows the display's refresh. `work` is the main
/// thread time from the start of `render` to the end of painting: building the element
/// tree, layout and paint, but not the GPU submission that follows.
#[derive(Default)]
pub struct FrameStats {
    last_start: Option<Instant>,
    pub intervals: VecDeque<f32>,
    pub work: VecDeque<f32>,
    /// Everything since `start_recording`, for the bench report.
    recording: Option<Recording>,
}

#[derive(Default)]
pub struct Recording {
    pub intervals: Vec<f32>,
    pub work: Vec<f32>,
}

impl FrameStats {
    /// Call at the start of every render. `continuous` tells whether the previous
    /// frame asked for this one; an interval after an idle period is not a frame time.
    pub fn frame_started(&mut self, now: Instant, continuous: bool) {
        if continuous && let Some(last) = self.last_start {
            let interval = millis(now - last);
            push_bounded(&mut self.intervals, interval);
            if let Some(recording) = &mut self.recording {
                recording.intervals.push(interval);
            }
        }
        self.last_start = Some(now);
    }

    pub fn work_measured(&mut self, work: Duration) {
        let work = millis(work);
        push_bounded(&mut self.work, work);
        if let Some(recording) = &mut self.recording {
            recording.work.push(work);
        }
    }

    pub fn start_recording(&mut self) {
        self.recording = Some(Recording::default());
    }

    pub fn finish_recording(&mut self) -> Recording {
        self.recording.take().unwrap_or_default()
    }

    /// The refresh period if the display reports none: the median frame interval,
    /// which is the refresh period as long as most frames are on time.
    pub fn estimated_refresh_ms(intervals: &[f32]) -> f32 {
        Summary::of(intervals.iter().copied()).p50
    }
}

fn push_bounded(samples: &mut VecDeque<f32>, value: f32) {
    if samples.len() == WINDOW {
        samples.pop_front();
    }
    samples.push_back(value);
}

pub fn millis(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1000.0
}

/// Resident memory of this process in megabytes.
pub fn resident_megabytes() -> Option<f32> {
    memory_stats::memory_stats().map(|stats| stats.physical_mem as f32 / (1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_of_samples() {
        let summary = Summary::of((1..=100).map(|value| value as f32));
        assert_eq!(summary.count, 100);
        assert_eq!(summary.avg, 50.5);
        assert_eq!(summary.p50, 50.0);
        assert_eq!(summary.p99, 99.0);
        assert_eq!(summary.max, 100.0);
        assert_eq!(Summary::of([]).count, 0);
    }

    #[test]
    fn dropped_frames_count_missed_refreshes() {
        let refresh = 1000.0 / 60.0;
        assert_eq!(dropped_frames([16.7, 16.5, 17.9], refresh), 0);
        assert_eq!(dropped_frames([33.3, 16.7, 50.0], refresh), 3);
        assert_eq!(dropped_frames([33.3], 0.0), 0);
    }

    #[test]
    fn idle_gaps_are_not_frame_times() {
        let start = Instant::now();
        let mut stats = FrameStats::default();
        stats.frame_started(start, false);
        stats.frame_started(start + Duration::from_millis(16), true);
        stats.frame_started(start + Duration::from_secs(5), false);
        assert_eq!(stats.intervals.len(), 1);
    }
}
