//! The playing track's lyrics, with offsets applied to timed lines.

use std::time::Duration;

use honeyamp_library::lrc::{Lrc, shift_time_ms};
use honeyamp_library::{EmbeddedLyrics, Library, LyricsStore, TrackId, TrackKey, TrackLyrics};

use crate::command::LyricsSync;
use crate::net::lrclib::{Found, LineEdition, Lyricsfile};
use crate::queue::EntryId;

mod repeats;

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
    /// The listener marked the track as instrumental.
    Instrumental,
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
    pub(crate) fn instrumental(entry: EntryId, track: TrackKey) -> Self {
        Self { source: LyricsSource::Instrumental, instrumental: true, ..Self::plain_stream(entry, track, "") }
    }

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
        sync: LyricsSync,
        synced_only: bool,
    ) -> Option<Self> {
        let local = local_synced.is_some();
        if sync == LyricsSync::Lines && local_synced == Some(true) {
            return None;
        }
        match answer {
            Found::Lyricsfile(file) if synced_only && file.lines.is_empty() && !file.metadata.instrumental => None,
            Found::Lyricsfile(file) if local_synced != Some(true) || answer.synced() => {
                if sync == LyricsSync::Words {
                    return Some(Self::from_file(entry, track, file, offset, local));
                }
                match &file.line_edition {
                    Some(LineEdition::File(lines)) if !synced_only || !lines.lines.is_empty() => {
                        return Some(Self::from_file(entry, track, lines, offset, local));
                    }
                    Some(LineEdition::Lrc(text)) => {
                        let lrc = honeyamp_library::lrc::parse(text);
                        if lrc.is_synced() {
                            return Some(Self::fetched(entry, track, &lrc, offset, local));
                        }
                    }
                    Some(LineEdition::File(_)) | None => {}
                }
                // Old cache entries may have just the word edition. Keep its
                // repaired intro and outro boundaries, but light whole lines.
                let mut lyrics = Self::from_file(entry, track, file, offset, local);
                for line in &mut lyrics.lines {
                    line.words.clear();
                }
                Some(lyrics)
            }
            Found::Synced(text) if local_synced != Some(true) => {
                let lrc = honeyamp_library::lrc::parse(text);
                lrc.is_synced().then(|| Self::fetched(entry, track, &lrc, offset, local))
            }
            Found::Plain(text) if !local && !synced_only => Some(Self::plain_stream(entry, track, text)),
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
        let mut repeats = repeats::Repairs::new(file);
        result.lines = file
            .lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let repair = repeats.repair(index, line);
                let line = repair.as_ref().map_or(line, |(fixed, _)| fixed);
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
                let stop = repair.as_ref().map_or(end, |(_, stop)| *stop);
                let words = display_words(line, stop, offset);
                LyricLine { time: shift(start), end: Some(shift(end)), text: line.timing.text.clone(), words }
            })
            .collect();
        restore_breaks(&mut result.lines, file);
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

const LONG_SWEEP_MS: u32 = 2000;

fn display_words(line: &crate::net::lrclib::Line, end: u32, offset: i64) -> Vec<LyricWord> {
    let Some(first) = line.words.first() else { return Vec::new() };
    let text = &line.timing.text;
    let mut starts: Vec<_> = line.words.iter().map(|w| w.start_ms).collect();
    // In start-only files the next onset doubles as the previous word's end.
    // Make room for crowded starts, then work back from the fixed line end.
    // Explicit spans can represent independent, overlapping voices.
    if line.words.iter().all(|w| w.end_ms.is_none()) {
        if first.start_ms < line.timing.start_ms || !starts.is_sorted() || starts.last().is_some_and(|&s| s > end) {
            return Vec::new();
        }
        let room = (end - first.start_ms) as usize / starts.len();
        if room < 50 {
            return Vec::new();
        }
        // Keep deliberate fast syllables. Only collapsed spans need extra time.
        let step = |i: usize| {
            let next = line.words.get(i + 1).map_or(end, |w| w.start_ms);
            let span = next - line.words[i].start_ms;
            let target = room.min(100) as u32;
            if span < 50 { target } else { span.min(target) }
        };
        let mut earliest = first.start_ms;
        for (i, start) in starts.iter_mut().enumerate() {
            *start = (*start).max(earliest);
            earliest = start.saturating_add(step(i));
        }
        let mut latest = end;
        for (i, start) in starts.iter_mut().enumerate().rev() {
            latest -= step(i);
            *start = (*start).min(latest);
            latest = *start;
        }
    }
    let shift = |ms| apply_user_offset(ms, offset);
    let mut until = 0;
    let mut words = Vec::with_capacity(starts.len());
    for (i, word) in line.words.iter().enumerate() {
        if !text[until..].starts_with(&word.text) {
            return Vec::new();
        }
        until += word.text.len();
        let start = starts[i];
        let next = starts.get(i + 1).copied().unwrap_or(end).min(end).max(start);
        let mut stop = word.end_ms.unwrap_or(next);
        // The first and last words often inherit an intro or a break.
        // Hold the tint after the sweep, keeping the line and seek times.
        let edge = i == 0 || i + 1 == starts.len();
        let limit = match (word.end_ms, edge) {
            (None, true) => 3000,
            (None, false) => 5000,
            (Some(_), true) => 10000,
            (Some(_), false) => u32::MAX,
        };
        if stop.saturating_sub(start) >= limit {
            stop = start.saturating_add(LONG_SWEEP_MS);
        }
        words.push(LyricWord { until, start: shift(start), end: shift(stop) });
    }
    if until == text.len() { words } else { Vec::new() }
}

// A provider can assign an entire interlude to the last word, or split it
// between that word and the next line's first word. Only infer a return
// when consecutive voices do not overlap and both word ends are missing.
fn restore_breaks(lines: &mut [LyricLine], file: &Lyricsfile) {
    // An opening word can inherit the entire intro. Keep its capped sweep
    // immediately before the second onset, leaving explicit holds alone.
    if let Some(i) = lines.iter().position(|line| !line.text.trim().is_empty()) {
        let (opening, rest) = lines.split_at_mut(i + 1);
        let line = &mut opening[i];
        if let [first, second, ..] = &mut line.words[..]
            && first.start == line.time
            && file.lines[i].words[0].end_ms.is_none()
            && second.start.saturating_sub(first.start) >= Duration::from_secs(10)
            && rest.first().is_none_or(|next| second.start <= next.time)
        {
            first.start = second.start - Duration::from_millis(u64::from(LONG_SWEEP_MS));
            first.end = second.start;
            line.time = first.start;
        }
    }
    for (i, source) in file.lines.iter().enumerate() {
        let (before, after) = lines.split_at_mut(i + 1);
        let line = &mut before[i];
        let Some(end) = line.end else { continue };
        let Some(last) = line.words.iter().map(|word| word.end).max() else { continue };
        // Let the listener read the completed line before the dots take over.
        let held = last.saturating_add(Duration::from_secs(1));
        if end.saturating_sub(held) < Duration::from_secs(5)
            || after.first().is_some_and(|next| end > next.time)
            || source.words.last().is_some_and(|word| word.end_ms.is_some())
        {
            continue;
        }
        line.end = Some(held);
        let next_start = after.get(1).map(|line| line.time);
        let Some(next) = after.first_mut() else { break };
        if end == next.time
            && let [first, second, ..] = &mut next.words[..]
            && first.start == next.time
            && file.lines[i + 1].words[0].end_ms.is_none()
            && second.start.saturating_sub(first.start) >= Duration::from_secs(10)
            && next_start.is_none_or(|start| second.start <= start)
        {
            // Give the returning word one second before the next reliable onset.
            first.start = second.start - Duration::from_secs(1);
            first.end = second.start;
            next.time = first.start;
        }
    }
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
    fn line_preference_uses_the_second_edition_or_keeps_the_repaired_intro() {
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        let mut file: Lyricsfile = serde_json::from_value(serde_json::json!({
            "version":"1.0","metadata":{"title":"A","artist":"B"},
            "lines":[{"text":"ab","start_ms":0,"end_ms":74000,
                "words":[{"text":"a","start_ms":0},{"text":"b","start_ms":72000}]}]
        }))
        .unwrap();
        let show = |file: &Lyricsfile, sync| {
            CurrentLyrics::online(EntryId(1), key, &Found::Lyricsfile(Box::new(file.clone())), 100, None, sync, false)
                .unwrap()
        };
        let fallback = show(&file, LyricsSync::Lines);
        assert!(fallback.lines[0].words.is_empty());
        assert_eq!(fallback.lines[0].time, Duration::from_millis(70100));
        file.line_edition = Some(LineEdition::Lrc("[01:09.00] Line".into()));
        let lrc = show(&file, LyricsSync::Lines);
        assert_eq!(lrc.lines[0].text, "Line");
        assert_eq!(lrc.lines[0].time, Duration::from_millis(69100));
        let mut lines = file.clone();
        lines.lines[0].words.clear();
        lines.lines[0].timing.start_ms = 68500;
        lines.line_edition = None;
        file.line_edition = Some(LineEdition::File(Box::new(lines)));
        assert_eq!(show(&file, LyricsSync::Lines).lines[0].time, Duration::from_millis(68600));
        assert_eq!(show(&file, LyricsSync::Words).lines[0].words.len(), 2);
    }

    #[test]
    fn untimed_lyricsfile_never_hides_synced_local_lyrics() {
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        let file = serde_json::from_value(serde_json::json!({
            "version":"1.0","metadata":{"title":"A","artist":"B"},"plain":"Words"
        }))
        .unwrap();
        let answer = Found::Lyricsfile(file);
        let show = |local| CurrentLyrics::online(EntryId(1), key, &answer, 0, local, LyricsSync::Words, false);
        assert!(show(Some(true)).is_none());
        assert_eq!(show(Some(false)).unwrap().plain.as_deref(), Some("Words"));
        assert_eq!(show(None).unwrap().plain.as_deref(), Some("Words"));
    }

    #[test]
    fn synced_only_keeps_both_instrumental_formats_and_timed_lyrics() {
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        let untimed = |instrumental: bool| {
            serde_json::from_value::<Lyricsfile>(serde_json::json!({
                "version":"1.0", "metadata":{"title":"A","artist":"B","instrumental":instrumental},
                "plain":(!instrumental).then_some("Rain"),
            }))
            .unwrap()
            .validated()
            .unwrap()
        };
        let instrumental = untimed(true);
        let plain = untimed(false);
        for sync in [LyricsSync::Words, LyricsSync::Lines] {
            let show = |answer: &Found| CurrentLyrics::online(EntryId(1), key, answer, 0, None, sync, true);
            assert!(show(&Found::Plain("Rain".into())).is_none());
            assert!(show(&Found::Lyricsfile(Box::new(plain.clone()))).is_none());
            assert!(show(&Found::Instrumental).unwrap().instrumental);
            assert!(show(&Found::Lyricsfile(Box::new(instrumental.clone()))).unwrap().instrumental);
            assert!(show(&Found::Synced("[00:00.00] Rain".into())).unwrap().is_synced());
        }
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
        let show =
            |answer: &Found| CurrentLyrics::online(EntryId(1), key, answer, -100, Some(true), LyricsSync::Words, false);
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

    fn sweep(starts: &[u32], end: u32) -> Vec<(u128, u128)> {
        let line = serde_json::from_value(serde_json::json!({
            "text":"a".repeat(starts.len()), "start_ms":0, "end_ms":end,
            "words":starts.iter().map(|s| serde_json::json!({"text":"a","start_ms":s})).collect::<Vec<_>>()
        }))
        .unwrap();
        display_words(&line, end, 0).iter().map(|w| (w.start.as_millis(), w.end.as_millis())).collect()
    }

    #[test]
    fn crowded_words_borrow_only_the_time_they_need() {
        assert_eq!(
            sweep(&[0, 150, 168, 187, 800, 990, 1000], 1000),
            [(0, 150), (150, 250), (250, 350), (350, 700), (700, 800), (800, 900), (900, 1000)]
        );
        assert_eq!(sweep(&[0, 0, 0], 240), [(0, 80), (80, 160), (160, 240)]);
        assert_eq!(sweep(&[0, 125, 250], 400), [(0, 125), (125, 250), (250, 400)]);
        assert_eq!(sweep(&[0, 60, 110], 500), [(0, 60), (60, 110), (110, 500)]);
        assert_eq!(sweep(&[0, 60, 400, 400], 800), [(0, 60), (60, 400), (400, 500), (500, 800)]);
        assert!(sweep(&[0, 40, 53], 60).is_empty());
        assert!(sweep(&[0, 500, 300], 900).is_empty());
        assert!(sweep(&[0, 500, 950], 900).is_empty());
    }

    #[test]
    fn inferred_words_do_not_sweep_through_long_breaks() {
        assert_eq!(sweep(&[0, 10000, 10400], 40400), [(0, 2000), (10000, 10400), (10400, 12400)]);
        assert_eq!(sweep(&[u32::MAX - 200, u32::MAX], u32::MAX).last().unwrap().1, u128::from(u32::MAX));
    }

    #[test]
    fn only_extreme_explicit_edge_times_are_shortened() {
        let line = serde_json::from_value(serde_json::json!({
            "text":"abc", "start_ms":0, "end_ms":60000,
            "words":[{"text":"a","start_ms":0,"end_ms":5000},
                     {"text":"b","start_ms":4000,"end_ms":30000},
                     {"text":"c","start_ms":30000,"end_ms":60000}]
        }))
        .unwrap();
        let words = display_words(&line, 60000, -500);
        assert_eq!(words[0].end, Duration::from_millis(4500));
        assert_eq!(words[1].end, Duration::from_millis(29500));
        assert_eq!(words[2].end, Duration::from_millis(31500));
    }

    #[test]
    fn a_stretched_opening_word_follows_the_intro() {
        let mut file: Lyricsfile = serde_json::from_value(serde_json::json!({
            "version":"1.0","metadata":{"title":"A","artist":"B"},
            "lines":[{"text":"ab","start_ms":700,"end_ms":74000,
                "words":[{"text":"a","start_ms":700},{"text":"b","start_ms":72000}]}]
        }))
        .unwrap();
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        let show = |f: &Lyricsfile| CurrentLyrics::from_file(EntryId(1), key, f, 100, false);
        let ms = Duration::from_millis;
        let lyrics = show(&file);
        assert_eq!(lyrics.line_at(ms(70099)), None);
        assert_eq!(lyrics.lines[0].time, ms(70100));
        assert_eq!(lyrics.lines[0].words[0].start, ms(70100));
        assert_eq!(lyrics.lines[0].words[0].end, ms(72100));
        assert_eq!(lyrics.lines[0].words[1].start, ms(72100));
        file.lines[0].words[0].end_ms = Some(1700);
        assert_eq!(show(&file).lines[0].time, ms(800));
        file.lines[0].words[0].end_ms = None;
        file.lines[0].words[1].start_ms = 2700;
        assert_eq!(show(&file).lines[0].time, ms(800));
    }

    #[test]
    fn interlude_can_straddle_two_inferred_words() {
        let mut file: Lyricsfile = serde_json::from_value(serde_json::json!({
            "version":"1.0","metadata":{"title":"A","artist":"B"},
            "lines":[
                {"text":"ab","start_ms":1000,"end_ms":61000,
                 "words":[{"text":"a","start_ms":1000},{"text":"b","start_ms":2000}]},
                {"text":"cd","start_ms":61000,"end_ms":82000,
                 "words":[{"text":"c","start_ms":61000},{"text":"d","start_ms":81000}]}
            ]
        }))
        .unwrap();
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        let show = |f: &Lyricsfile| CurrentLyrics::from_file(EntryId(1), key, f, -500, false);
        let ms = Duration::from_millis;
        let lyrics = show(&file);
        assert_eq!(lyrics.lines[0].words[1].end, ms(3500));
        assert_eq!(lyrics.line_at(ms(4499)), Some(0));
        assert_eq!(lyrics.lines[0].end, Some(ms(4500)));
        assert_eq!(lyrics.line_at(ms(4500)), None);
        assert_eq!(lyrics.line_at(ms(61000)), None);
        assert_eq!(lyrics.lines[1].time, ms(79500));
        assert_eq!(lyrics.lines[1].words[0].start, ms(79500));
        assert_eq!(lyrics.lines[1].words[0].end, ms(80500));
        assert_eq!(lyrics.line_at(ms(79500)), Some(1));
        file.lines[1].words[0].end_ms = Some(62000);
        assert_eq!(show(&file).lines[1].time, ms(60500));
        file.lines[0].timing.end_ms = Some(65000);
        assert_eq!(show(&file).lines[0].end, Some(ms(64500)));
        file.lines[0].timing.end_ms = Some(61000);
        file.lines[0].words[1].end_ms = Some(61000);
        assert_eq!(show(&file).lines[0].end, Some(ms(60500)));
        file.lines.truncate(1);
        file.lines[0].words[1].end_ms = None;
        assert_eq!(show(&file).lines[0].end, Some(ms(4500)));
    }
}
