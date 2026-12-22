//! The playing track's lyrics, with offsets applied to timed lines.

use std::time::Duration;

use honeyamp_library::lrc::{Lrc, shift_time_ms};
use honeyamp_library::{EmbeddedLyrics, Library, LyricsStore, TrackId, TrackKey, TrackLyrics};

use crate::net::lrclib::{Found, Lyricsfile};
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
    /// Separate unsynchronized edition, including sections and annotations.
    pub plain: Option<String>,
    /// Language supplied by Lyricsfile metadata.
    pub language: Option<String>,
    /// Explicit instrumental marker, distinct from a missing lookup.
    pub instrumental: bool,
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
    /// LRCLIB.
    Lrclib,
}

/// One line of [`CurrentLyrics`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    /// When the line starts, offsets applied. Ignore for untimed lyrics.
    pub time: Duration,
    /// The text; empty for an instrumental gap.
    pub text: String,
    /// Display end for a Lyricsfile line. Legacy LRC follows the next timestamp.
    pub end: Option<Duration>,
    /// Timed segments in text order.
    pub words: Vec<LyricWord>,
}

/// A segment of the displayed UTF-8 line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricWord {
    /// Exclusive byte offset in the line.
    pub until: usize,
    /// Playback interval after the user offset.
    pub start: Duration,
    /// End of the highlight sweep.
    pub end: Duration,
}

impl CurrentLyrics {
    pub(crate) fn plain_stream(entry: EntryId, track: TrackKey, text: &str) -> Self {
        Self {
            entry,
            track,
            lines: text
                .lines()
                .map(|line| LyricLine { time: Duration::ZERO, text: line.into(), end: None, words: vec![] })
                .collect(),
            plain: None,
            language: None,
            instrumental: false,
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
                end: None,
                words: vec![],
                time: if synced {
                    apply_user_offset(shift_time_ms(line.time_ms, file_offset), offset_ms)
                } else {
                    Duration::ZERO
                },
                text: line.text.to_string(),
            })
            .collect();
        CurrentLyrics {
            entry,
            track,
            lines,
            plain: None,
            language: None,
            instrumental: false,
            offset_ms,
            source,
            synced,
            local_only,
            has_local: true,
        }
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
                end: None,
                words: vec![],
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
            plain: None,
            language: None,
            instrumental: false,
            synced: true,
            local_only: false,
            has_local,
        }
    }

    pub(crate) fn online(
        entry: EntryId,
        track: TrackKey,
        answer: &Found,
        offset: i64,
        local_synced: Option<bool>,
    ) -> Option<Self> {
        let local = local_synced.is_some();
        match answer {
            Found::Lyricsfile(file) if local_synced != Some(true) || answer.synced() => {
                Some(Self::from_file(entry, track, file, offset, local))
            }
            Found::Synced(text) if local_synced != Some(true) => {
                let lrc = honeyamp_library::lrc::parse(text);
                lrc.is_synced().then(|| Self::fetched(entry, track, &lrc, offset, local))
            }
            Found::Plain(text) if !local => Some(Self::plain_stream(entry, track, text)),
            Found::Instrumental if !local => Some(Self { instrumental: true, ..Self::plain_stream(entry, track, "") }),
            _ => None,
        }
    }

    fn from_file(entry: EntryId, track: TrackKey, file: &Lyricsfile, offset: i64, local: bool) -> Self {
        let plain = if file.lines.is_empty() { file.plain.as_deref().unwrap_or_default() } else { "" };
        let mut result = Self::plain_stream(entry, track, plain);
        result.has_local = local;
        result.plain.clone_from(&file.plain);
        result.language.clone_from(&file.metadata.language);
        result.instrumental = file.metadata.instrumental;
        if file.lines.is_empty() {
            return result;
        }
        result.synced = true;
        result.offset_ms = offset;
        let shift = |ms| apply_user_offset(ms, offset);
        result.lines = file
            .lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let start = line.timing.start_ms;
                // A missing end is a display hint only. Never truncate a longer vocal
                // just because another voice starts, or light the last line forever.
                let end = line.timing.end_ms.unwrap_or_else(|| {
                    let next = file.lines.get(index + 1).map(|l| l.timing.start_ms).filter(|&t| t > start);
                    let limit = start.saturating_add(5000);
                    let last =
                        line.words.iter().map(|w| w.end_ms.unwrap_or_else(|| w.start_ms.saturating_add(500))).max();
                    next.unwrap_or(limit).min(limit).max(last.unwrap_or(start))
                });
                let text = &line.timing.text;
                let mut until = 0;
                let mut words = Vec::new();
                for (i, word) in line.words.iter().enumerate() {
                    if !text[until..].starts_with(&word.text) {
                        words.clear();
                        break;
                    }
                    until += word.text.len();
                    let stop = word.end_ms.unwrap_or_else(|| {
                        line.words.get(i + 1).map_or(end, |next| next.start_ms).min(end).max(word.start_ms)
                    });
                    words.push(LyricWord { until, start: shift(word.start_ms), end: shift(stop) });
                }
                if until != text.len() {
                    words.clear();
                }
                LyricLine { time: shift(start), end: Some(shift(end)), text: text.clone(), words }
            })
            .collect();
        result
    }

    /// The latest active voice at this position, or none during a gap or for plain lyrics.
    pub fn line_at(&self, position: Duration) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let started = self.lines.partition_point(|line| line.time <= position);
        self.lines[..started].iter().rposition(|line| line.end.is_none_or(|end| position < end))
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
        let line =
            |ms: u64| LyricLine { time: Duration::from_millis(ms), text: String::new(), end: None, words: vec![] };
        let lyrics = CurrentLyrics {
            entry: EntryId(1),
            plain: None,
            language: None,
            instrumental: false,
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

    #[test]
    fn untimed_lyricsfile_never_hides_synced_local_lyrics() {
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        let file = serde_json::from_value(serde_json::json!({
            "version":"1.0","metadata":{"title":"A","artist":"B"},"plain":"Words"
        }))
        .unwrap();
        let answer = Found::Lyricsfile(file);
        let show = |local| CurrentLyrics::online(EntryId(1), key, &answer, 0, local);
        assert!(show(Some(true)).is_none());
        assert_eq!(show(Some(false)).unwrap().plain.as_deref(), Some("Words"));
        assert_eq!(show(None).unwrap().plain.as_deref(), Some("Words"));
    }

    #[test]
    fn lyricsfile_overrides_local_lrc_and_shifts_all_voices_without_changing_the_file() {
        let file: Lyricsfile = serde_json::from_value(serde_json::json!({
            "version":"1.0","metadata":{"title":"A","artist":"B","language":"ja"},
            "plain":"[Verse]\n\nBlue\n",
            "lines":[
                {"text":"Echo","start_ms":1400,"end_ms":1800},
                {"text":"あい","start_ms":1000,"end_ms":2500,"words":[
                    {"text":"あ","start_ms":1000,"end_ms":1700},{"text":"い","start_ms":1500}
                ]},
                {"text":"Late","start_ms":5000,"words":[{"text":"Mismatch","start_ms":5000}]}
            ]
        }))
        .unwrap();
        let file = file.validated().unwrap();
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        let show = |answer: &Found| CurrentLyrics::online(EntryId(1), key, answer, -100, Some(true));
        assert!(show(&Found::Synced("[00:01] Legacy".into())).is_none());
        let lyrics = show(&Found::Lyricsfile(Box::new(file.clone()))).unwrap();
        assert!(lyrics.has_local && lyrics.is_synced());
        assert_eq!(lyrics.language.as_deref(), Some("ja"));
        assert_eq!(lyrics.plain, file.plain);
        let ms = Duration::from_millis;
        assert_eq!(
            lyrics.lines[0].words,
            [
                LyricWord { until: 3, start: ms(900), end: ms(1600) },
                LyricWord { until: 6, start: ms(1400), end: ms(2400) }
            ]
        );
        assert_eq!(lyrics.line_at(ms(1450)), Some(1));
        assert_eq!(lyrics.line_at(ms(1700)), Some(0));
        assert_eq!(lyrics.line_at(ms(2400)), None);
        assert!(lyrics.lines[2].words.is_empty());
        assert_eq!(lyrics.lines[2].end, Some(ms(9900)));
        assert_eq!(file.lines[2].timing.end_ms, None);
    }
}
