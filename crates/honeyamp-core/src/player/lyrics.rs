//! The playing track's lyrics, with offsets applied to timed lines.

use std::time::Duration;

use honeyamp_library::lrc::{Lrc, shift_time_ms};
use honeyamp_library::{EmbeddedLyrics, Library, LyricsStore, TrackId, TrackKey, TrackLyrics};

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
    /// Lines in display order.
    pub lines: Vec<LyricLine>,
    synced: bool,
    /// The user's offset for this track in milliseconds; positive shows lines later.
    pub offset_ms: i64,
    /// Where the lyrics come from.
    pub source: LyricsSource,
    /// Whether this track is set to show only local lyrics.
    pub local_only: bool,
    /// Whether local lyrics are available, even when showing LRCLIB lyrics.
    pub has_local: bool,
}

/// Where the lyrics of a track come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LyricsSource {
    /// The track's own `.lrc` file.
    #[default]
    File,
    /// Lyrics in the track's tags.
    Embedded,
    /// LRCLIB, fetched because the track has no local synced lyrics.
    Lrclib,
}

/// One line of [`CurrentLyrics`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    /// When the line starts, offsets applied. Ignore for untimed lyrics.
    pub time: Duration,
    /// The text; empty for an instrumental gap.
    pub text: String,
}

impl CurrentLyrics {
    pub(crate) fn plain_stream(entry: EntryId, track: TrackKey, text: &str) -> Self {
        Self {
            entry,
            track,
            lines: text.lines().map(|line| LyricLine { time: Duration::ZERO, text: line.into() }).collect(),
            synced: false,
            offset_ms: 0,
            source: LyricsSource::Lrclib,
            local_only: false,
            has_local: false,
        }
    }

    /// Whether the lines have times for highlighting and seeking.
    pub fn is_synced(&self) -> bool {
        self.synced
    }

    /// Builds the lines from the library's lyrics and the user's offset.
    pub(crate) fn new(
        entry: EntryId,
        track: TrackKey,
        lyrics: &TrackLyrics<'_>,
        offset_ms: i64,
        local_only: bool,
    ) -> CurrentLyrics {
        let synced = lyrics.is_synced();
        let source = if lyrics.is_embedded() { LyricsSource::Embedded } else { LyricsSource::File };
        let file_offset = lyrics.offset_ms().unwrap_or(0);
        let lines = lyrics
            .lines()
            .map(|line| LyricLine {
                time: if synced {
                    apply_user_offset(shift_time_ms(line.time_ms, file_offset), offset_ms)
                } else {
                    Duration::ZERO
                },
                text: line.text.to_string(),
            })
            .collect();
        CurrentLyrics { entry, track, lines, offset_ms, source, synced, local_only, has_local: true }
    }

    /// Builds the lines from lyrics fetched from LRCLIB and the user's offset.
    pub(crate) fn fetched(
        entry: EntryId,
        track: TrackKey,
        lyrics: &Lrc,
        offset_ms: i64,
        has_local: bool,
    ) -> CurrentLyrics {
        let file_offset = lyrics.offset_ms.unwrap_or(0);
        let lines = lyrics
            .lines
            .iter()
            .map(|line| LyricLine {
                time: apply_user_offset(shift_time_ms(line.time_ms, file_offset), offset_ms),
                text: line.text.clone(),
            })
            .collect();
        CurrentLyrics {
            entry,
            track,
            lines,
            offset_ms,
            source: LyricsSource::Lrclib,
            synced: true,
            local_only: false,
            has_local,
        }
    }

    /// The line to highlight at `position`: the last one that has started. `None` before
    /// the first or for untimed lyrics.
    pub fn line_at(&self, position: Duration) -> Option<usize> {
        if !self.synced {
            return None;
        }
        self.lines.partition_point(|line| line.time <= position).checked_sub(1)
    }
}

/// Until the local store is ready a sidecar might still turn out to be synced.
pub(super) fn needs_synced_lyrics(store: Option<&LyricsStore>, library: &Library, id: TrackId) -> bool {
    match store {
        Some(store) => store.get(library, id).is_ok_and(|lyrics| lyrics.is_none_or(|lines| !lines.is_synced())),
        None => library
            .track(id)
            .is_some_and(|track| track.lyrics.is_none() && track.embedded_lyrics != EmbeddedLyrics::Synced),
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
            synced: true,
            local_only: false,
            has_local: true,
        };
        assert_eq!(lyrics.line_at(Duration::from_millis(999)), None);
        assert_eq!(lyrics.line_at(Duration::from_millis(1_000)), Some(0));
        assert_eq!(lyrics.line_at(Duration::from_millis(2_500)), Some(2));
        assert_eq!(lyrics.line_at(Duration::from_secs(60)), Some(3));
    }
}
