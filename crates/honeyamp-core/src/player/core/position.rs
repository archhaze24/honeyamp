//! The main window needs regular positions. In the background the player can
//! sleep longer between updates, while IPC reads the audio clock on demand.

use std::time::Duration;

use honeyamp_audio::{EngineStats, TrackId};

use super::{Core, TICK};
use crate::player::{PlaybackProgress, listen::Stretch};

// The previous media clock forwarded every third tick at normal speed.
const BACKGROUND_TICK: Duration = TICK.saturating_mul(3);

/// A new second and a fast playback speed can both bring the next update forward.
fn interval(position: Duration, tempo: f64) -> Duration {
    let second = Duration::from_secs(1) - Duration::from_nanos(u64::from(position.subsec_nanos()));
    let step = (second.min(BACKGROUND_TICK)).div_f64(tempo);
    step.clamp(TICK, BACKGROUND_TICK)
}

#[derive(Default)]
pub(crate) struct Latest {
    progress: Option<PlaybackProgress>,
    follow: Option<(TrackId, Stretch)>,
    last_read: Option<(u64, Duration)>,
}

impl Latest {
    pub(crate) fn read(&mut self, stats: &EngineStats) -> Option<PlaybackProgress> {
        let mut sample = self.progress?;
        if let Some((id, stretch)) = self.follow
            && let Some((_, heard)) = &mut sample.listen
            && let Some(current) = stats.position().filter(|p| p.id == id)
        {
            sample.position = current.time();
            *heard += stretch.elapsed(sample.position);
        }
        // A new output latency can move the song position back, but it
        // cannot undo audio already reported to a caller for this listen.
        if let Some((id, heard)) = &mut sample.listen {
            if let Some((_, previous)) = self.last_read.filter(|(last, _)| last == id) {
                *heard = (*heard).max(previous);
            }
            self.last_read = Some((*id, *heard));
        }
        Some(sample)
    }
}

impl Core {
    fn background_clock(&self) -> Option<(TrackId, Stretch)> {
        if self.position_visible
            || self.pending_seek.is_some()
            || self.pending_start.is_some()
            || self.awaiting_start.is_some()
            || !self.engine_active
        {
            return None;
        }
        let listening = self.listening.as_ref()?;
        Some((listening.id, listening.listen.stretch()?))
    }

    pub(super) fn position_interval(&self) -> Duration {
        match (self.last_position, self.background_clock()) {
            (Some((_, position)), Some((_, stretch))) => interval(position, stretch.tempo),
            _ => TICK,
        }
    }

    pub(super) fn store_progress(&self, progress: Option<PlaybackProgress>) {
        let follow = progress.and_then(|sample| sample.listen).and_then(|_| self.background_clock());
        let mut slot = self.position_slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.progress = progress;
        slot.follow = follow;
    }

    /// The output can reach a new position or tempo before the next update.
    /// Preserve the last sample with its own listening time until then.
    pub(super) fn split_progress(&self) {
        // A visibility change in the same batch may not have been published yet.
        let mut slot = self.position_slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.follow.take().is_some() {
            slot.progress = self.current_progress();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_clock_respects_tempo_and_wakes_for_second_boundaries() {
        for (ms, tempo, expected) in
            [(0, 1., 99), (960, 1., 40), (990, 1., 33), (1000, 1.5, 66), (1060, 0.5, 99), (1975, 0.5, 50)]
        {
            assert_eq!(interval(Duration::from_millis(ms), tempo), Duration::from_millis(expected));
        }
    }
}
