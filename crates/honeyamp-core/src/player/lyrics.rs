//! The synced lyrics of the playing track, with both offsets applied.

use std::time::Duration;

use honeyamp_library::lrc::{Lrc, shift_time_ms};
use honeyamp_library::{TrackKey, TrackLyrics};

use crate::queue::EntryId;

/// The lyrics of the playing track, ready to show.
///
/// Line times have the file's `[offset:]` tag and the user's offset for the track applied:
/// a line is shown from its [`LyricLine::time`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentLyrics {
    /// The queue entry that is playing.
    pub entry: EntryId,
    /// The track.
    pub track: TrackKey,
    /// The lines in order of time.
    pub lines: Vec<LyricLine>,
    /// The user's offset for this track in milliseconds; positive shows lines later.
    pub offset_ms: i64,
    /// Where the lyrics come from.
    pub source: LyricsSource,
}

/// Where the lyrics of a track come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LyricsSource {
    /// The track's own `.lrc` file.
    #[default]
    File,
    /// LRCLIB, fetched because the track has no `.lrc` file.
    Lrclib,
}

/// One line of [`CurrentLyrics`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    /// When the line starts, offsets applied.
    pub time: Duration,
    /// The text; empty for an instrumental gap.
    pub text: String,
}

impl CurrentLyrics {
    /// Builds the lines from the library's lyrics and the user's offset.
    pub(crate) fn new(entry: EntryId, track: TrackKey, lyrics: &TrackLyrics<'_>, offset_ms: i64) -> CurrentLyrics {
        let file_offset = lyrics.offset_ms().unwrap_or(0);
        let lines = lyrics
            .lines()
            .map(|line| LyricLine {
                time: apply_user_offset(shift_time_ms(line.time_ms, file_offset), offset_ms),
                text: line.text.to_string(),
            })
            .collect();
        CurrentLyrics { entry, track, lines, offset_ms, source: LyricsSource::File }
    }

    /// Builds the lines from lyrics fetched from LRCLIB and the user's offset.
    pub(crate) fn fetched(entry: EntryId, track: TrackKey, lyrics: &Lrc, offset_ms: i64) -> CurrentLyrics {
        let file_offset = lyrics.offset_ms.unwrap_or(0);
        let lines = lyrics
            .lines
            .iter()
            .map(|line| LyricLine {
                time: apply_user_offset(shift_time_ms(line.time_ms, file_offset), offset_ms),
                text: line.text.clone(),
            })
            .collect();
        CurrentLyrics { entry, track, lines, offset_ms, source: LyricsSource::Lrclib }
    }

    /// The line to highlight at `position`: the last one that has started. `None` before
    /// the first.
    pub fn line_at(&self, position: Duration) -> Option<usize> {
        self.lines.partition_point(|line| line.time <= position).checked_sub(1)
    }
}

/// A line time in milliseconds with the user's offset added, never before the start.
pub(crate) fn apply_user_offset(time_ms: u32, offset_ms: i64) -> Duration {
    let shifted = i64::from(time_ms).saturating_add(offset_ms).max(0);
    Duration::from_millis(u64::try_from(shifted).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_and_lookup() {
        assert_eq!(apply_user_offset(1_000, 500), Duration::from_millis(1_500));
        assert_eq!(apply_user_offset(1_000, -2_000), Duration::ZERO);
        let line = |ms: u64| LyricLine { time: Duration::from_millis(ms), text: String::new() };
        let lyrics = CurrentLyrics {
            entry: EntryId(1),
            track: "h:00000000000000000000000000000000".parse().expect("key"),
            lines: vec![line(1_000), line(2_000), line(2_000), line(5_000)],
            offset_ms: 0,
            source: LyricsSource::File,
        };
        assert_eq!(lyrics.line_at(Duration::from_millis(999)), None);
        assert_eq!(lyrics.line_at(Duration::from_millis(1_000)), Some(0));
        assert_eq!(lyrics.line_at(Duration::from_millis(2_500)), Some(2));
        assert_eq!(lyrics.line_at(Duration::from_secs(60)), Some(3));
    }
}
