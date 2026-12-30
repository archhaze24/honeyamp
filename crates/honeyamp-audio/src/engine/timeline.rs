//! Where playback is: the renderer's stream position mapped back to a track and a frame in it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use super::TrackId;
use crate::decode::frames_to_duration;
use crate::pipeline::Link;
use crate::speed::PlaybackSpeed;

/// A place in a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// The track.
    pub id: TrackId,
    /// The frame that is playing, counted in the track's own sample rate.
    pub frame: u64,
    /// The track's sample rate.
    pub sample_rate: u32,
    /// The length of the track in frames, when its file states it.
    pub frames: Option<u64>,
}

impl Position {
    /// The position as a time from the start of the track.
    pub fn time(&self) -> Duration {
        frames_to_duration(self.frame, self.sample_rate)
    }

    /// The playing time of the track, when its file states the length.
    pub fn duration(&self) -> Option<Duration> {
        self.frames.map(|frames| frames_to_duration(frames, self.sample_rate))
    }
}

/// The stream position at which a track (or the part of it after a seek) starts.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub(crate) start: u64,
    /// A live speed edit continues the previous mark here, skipping buffered samples.
    pub(crate) previous_end: Option<u64>,
    pub(crate) id: TrackId,
    /// Sample rate of the track.
    pub(crate) rate: u32,
    /// How quickly the original media clock advances relative to the output.
    pub(crate) speed: PlaybackSpeed,
    /// Frame of the track that plays at `start`.
    pub(crate) first_frame: u64,
    pub(crate) frames: Option<u64>,
}

impl Mark {
    fn position_at(&self, stream_position: u64, stream_rate: u32) -> Position {
        let elapsed = stream_position.saturating_sub(self.start);
        let in_track = self.speed.media_frames(elapsed, self.rate, stream_rate);
        let frame = self.first_frame.saturating_add(in_track);
        Position {
            id: self.id,
            frame: self.frames.map_or(frame, |total| frame.min(total)),
            sample_rate: self.rate,
            frames: self.frames,
        }
    }
}

/// The marks of the stream that is playing. Written by the engine thread and read by whoever
/// asks for the position; the audio thread only publishes its position in an atomic.
#[derive(Default)]
pub(crate) struct Timeline {
    link: Option<Arc<Link>>,
    marks: VecDeque<Mark>,
    /// The position to report while no stream exists (the output is closed or gone).
    parked: Option<Position>,
}

impl Timeline {
    /// A new stream starts: its positions count from 0 again.
    pub(crate) fn attach(&mut self, link: Arc<Link>) {
        self.link = Some(link);
        self.marks.clear();
    }

    /// The stream is gone. `parked` is what to report until there is a new one.
    pub(crate) fn detach(&mut self, parked: Option<Position>) {
        self.link = None;
        self.marks.clear();
        self.parked = parked;
    }

    pub(crate) fn park(&mut self, parked: Option<Position>) {
        self.parked = parked;
    }

    pub(crate) fn parked(&self) -> Option<Position> {
        self.parked
    }

    pub(crate) fn push(&mut self, mark: Mark) {
        self.parked = None;
        self.marks.push_back(mark);
    }

    /// Keep the marks that may still be audible while the device drains its queue. A second
    /// edit before any new audio played replaces the first edit at the same source frame.
    pub(crate) fn change_speed(&mut self, mut mark: Mark) {
        while self.marks.back().is_some_and(|last| last.id != mark.id) {
            self.marks.pop_back();
        }
        if let Some(last) = self.marks.back()
            && mark.previous_end.is_some_and(|end| end <= last.start)
        {
            // A first edit exactly at a track boundary still needs to account for
            // the preceding track's samples queued on the device.
            mark.previous_end = last.previous_end.or(mark.previous_end);
            self.marks.pop_back();
        }
        self.push(mark);
    }

    /// Project the current track to the end of the fade at its old tempo.
    pub(crate) fn position_at(&self, id: TrackId, at: u64) -> Option<Position> {
        let link = self.link.as_ref()?;
        let mark = self.marks.iter().rev().find(|mark| mark.id == id)?;
        Some(mark.position_at(at, link.sample_rate()))
    }

    pub(crate) fn clear(&mut self) {
        self.marks.clear();
        self.parked = None;
    }

    /// Forget the marks of `ids` that start at `from` or later: their audio was dropped.
    pub(crate) fn remove_from(&mut self, from: u64, ids: &[TrackId]) {
        self.marks.retain(|mark| mark.start < from || !ids.contains(&mark.id));
    }

    /// Move the marks that start at `from` or later by `shift`: the audio from there on was
    /// moved further on in the stream.
    pub(crate) fn shift_from(&mut self, from: u64, shift: u64) {
        for mark in self.marks.iter_mut().filter(|mark| mark.start >= from) {
            mark.start += shift;
        }
    }

    /// Count back through the samples actually sent to the output, skipping the discarded
    /// parts of the ring buffer between a speed change and the audio it replaced.
    fn heard(&self, link: &Link) -> u64 {
        let cursor = link.cursor();
        let mut heard = cursor.saturating_sub(link.controls.latency.frames());
        for mark in self.marks.iter().rev() {
            if mark.start <= heard {
                break;
            }
            if let Some(previous) = mark.previous_end {
                // Consecutive edits at the same source frame share a mark.
                // The renderer may have skipped only the first buffer so far.
                let discarded = cursor.min(mark.start).saturating_sub(previous);
                heard = heard.saturating_sub(discarded);
            }
        }
        heard
    }

    /// Forget marks that the listener left more than a second ago. Counted from what is heard,
    /// not from the cursor: with a long output delay the heard position is far behind.
    pub(crate) fn prune(&mut self) {
        let Some(link) = &self.link else { return };
        let horizon = self.heard(link).saturating_sub(u64::from(link.sample_rate()));
        while self.marks.len() > 1 && self.marks[1].start <= horizon {
            self.marks.pop_front();
        }
    }

    /// The position that is being heard.
    pub(crate) fn position(&self) -> Option<Position> {
        let Some(link) = &self.link else { return self.parked };
        let heard = self.heard(link);
        // The last mark at or before the heard position. Before the first mark (a seek or a
        // new queue that the output has not reached yet) the answer is that mark's start.
        let mark = self.marks.iter().rev().find(|mark| mark.start <= heard).or(self.marks.front());
        mark.map(|mark| mark.position_at(heard, link.sample_rate())).or(self.parked)
    }

    /// The position in the track `id`, which is the one that plays now or is about to.
    pub(crate) fn position_in(&self, id: TrackId) -> Option<Position> {
        let Some(link) = &self.link else { return self.parked.filter(|parked| parked.id == id) };
        let heard = self.heard(link);
        let mut matching = self.marks.iter().rev().filter(|mark| mark.id == id);
        let mark = matching.find(|mark| mark.start <= heard).or_else(|| self.marks.iter().find(|m| m.id == id))?;
        Some(mark.position_at(heard, link.sample_rate()))
    }
}
