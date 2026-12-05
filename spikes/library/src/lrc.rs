//! Parser for synced `.lrc` lyrics.
//!
//! Supported: `[mm:ss.xx]`, `[mm:ss.xxx]`, `[mm:ss]`, several timestamps on one line,
//! `[offset:±ms]`, metadata tags such as `[ar:...]`, and word-level `<mm:ss.xx>` marks
//! (recognized, counted and removed from the text).

use crate::model::LyricLine;

/// What a file contained, for the format report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LrcStats {
    /// Timestamps with a two-digit fraction (`[mm:ss.xx]`).
    pub ts_centis: u32,
    /// Timestamps with a three-digit fraction (`[mm:ss.xxx]`).
    pub ts_millis: u32,
    /// Timestamps without a fraction (`[mm:ss]`).
    pub ts_plain: u32,
    /// Timestamps with a one-digit fraction (`[mm:ss.x]`).
    pub ts_tenths: u32,
    /// Timestamps using `:` or `,` before the fraction (`[mm:ss:xx]`).
    pub ts_odd_separator: u32,
    /// Lines carrying more than one timestamp.
    pub multi_ts_lines: u32,
    /// Word-level `<mm:ss.xx>` marks that were dropped.
    pub word_marks: u32,
    /// Timed lines with empty text (instrumental gaps).
    pub empty_timed_lines: u32,
    /// Non-empty lines without any timestamp (ignored).
    pub untimed_lines: u32,
    /// The file starts with a UTF-8 byte order mark.
    pub bom: bool,
    /// The file uses CRLF line endings.
    pub crlf: bool,
    /// Timestamps were not in ascending order in the file.
    pub unsorted: bool,
    /// The file has an `[offset:]` tag.
    pub has_offset: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lrc {
    /// Metadata tags in file order, keys lower-cased (`ar`, `ti`, `al`, `by`, `length`, ...).
    pub meta: Vec<(String, String)>,
    /// `[offset:]` in milliseconds; a positive value makes the lyrics appear earlier.
    pub offset_ms: i32,
    /// Timed lines sorted by time. One entry per timestamp.
    pub lines: Vec<LyricLine>,
    pub stats: LrcStats,
}

impl Lrc {
    /// Time of a line with the file's offset applied.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn effective_ms(&self, line: &LyricLine) -> u32 {
        (i64::from(line.time_ms) - i64::from(self.offset_ms)).max(0) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fraction {
    None,
    Tenths,
    Centis,
    Millis,
}

struct Timestamp {
    ms: u32,
    fraction: Fraction,
    odd_separator: bool,
}

/// Parses the inside of a `[...]` or `<...>` tag as a timestamp.
fn parse_timestamp(inner: &str) -> Option<Timestamp> {
    let inner = inner.trim();
    let (min, rest) = inner.split_once(':')?;
    if min.is_empty() || min.len() > 4 || !min.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (sec, frac, odd_separator) = match rest.find(['.', ':', ',']) {
        Some(i) => (&rest[..i], &rest[i + 1..], rest.as_bytes()[i] != b'.'),
        None => (rest, "", false),
    };
    if sec.is_empty() || sec.len() > 2 || !sec.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if frac.is_empty() && rest.len() != sec.len() {
        // A separator with nothing after it.
        return None;
    }
    let min: u32 = min.parse().ok()?;
    let sec: u32 = sec.parse().ok()?;
    if sec >= 60 {
        return None;
    }
    let (frac_ms, fraction) = match frac.len() {
        0 => (0, Fraction::None),
        1 => (frac.parse::<u32>().ok()? * 100, Fraction::Tenths),
        2 => (frac.parse::<u32>().ok()? * 10, Fraction::Centis),
        _ => (frac.parse::<u32>().ok()?, Fraction::Millis),
    };
    Some(Timestamp { ms: min * 60_000 + sec * 1000 + frac_ms, fraction, odd_separator })
}

/// Splits `key:value` when the key looks like a metadata tag name.
fn parse_meta(inner: &str) -> Option<(String, String)> {
    let (key, value) = inner.split_once(':')?;
    let key = key.trim();
    let valid = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic() || c == '#' || c == '_');
    valid.then(|| (key.to_ascii_lowercase(), value.trim().to_string()))
}

/// Removes word-level `<mm:ss.xx>` marks from a line's text. Returns how many were removed.
fn strip_word_marks(text: &str, out: &mut String) -> u32 {
    out.clear();
    let mut removed = 0;
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        match after.find('>') {
            Some(close) if parse_timestamp(&after[..close]).is_some() => {
                out.push_str(&rest[..open]);
                rest = &after[close + 1..];
                removed += 1;
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    removed
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Parses LRC text. Never fails: lines that make no sense are counted in the stats and skipped.
pub fn parse(input: &str) -> Lrc {
    let mut lrc = Lrc::default();
    let input = match input.strip_prefix('\u{feff}') {
        Some(rest) => {
            lrc.stats.bom = true;
            rest
        }
        None => input,
    };
    let mut times: Vec<u32> = Vec::new();
    let mut scratch = String::new();
    let mut last_time = 0u32;

    for raw_line in input.split('\n') {
        let line = match raw_line.strip_suffix('\r') {
            Some(l) => {
                lrc.stats.crlf = true;
                l
            }
            None => raw_line,
        };
        let mut rest = line.trim_start();
        times.clear();
        let mut was_meta = false;

        while let Some(after) = rest.strip_prefix('[') {
            let Some(close) = after.find(']') else { break };
            let inner = &after[..close];
            if let Some(ts) = parse_timestamp(inner) {
                match ts.fraction {
                    Fraction::None => lrc.stats.ts_plain += 1,
                    Fraction::Tenths => lrc.stats.ts_tenths += 1,
                    Fraction::Centis => lrc.stats.ts_centis += 1,
                    Fraction::Millis => lrc.stats.ts_millis += 1,
                }
                if ts.odd_separator {
                    lrc.stats.ts_odd_separator += 1;
                }
                times.push(ts.ms);
                rest = after[close + 1..].trim_start();
                continue;
            }
            if times.is_empty() {
                if let Some((key, value)) = parse_meta(inner) {
                    if key == "offset" {
                        if let Ok(v) = value.trim_start_matches('+').parse::<i32>() {
                            lrc.offset_ms = v;
                            lrc.stats.has_offset = true;
                        }
                    }
                    lrc.meta.push((key, value));
                    was_meta = true;
                }
            }
            // Either a metadata tag or text that merely starts with a bracket.
            break;
        }

        if was_meta {
            continue;
        }
        if times.is_empty() {
            if !rest.trim().is_empty() {
                lrc.stats.untimed_lines += 1;
            }
            continue;
        }
        if times.len() > 1 {
            lrc.stats.multi_ts_lines += 1;
        }

        let marks = strip_word_marks(rest, &mut scratch);
        lrc.stats.word_marks += marks;
        let text = if marks > 0 { collapse_spaces(&scratch) } else { rest.trim().to_string() };
        if text.is_empty() {
            lrc.stats.empty_timed_lines += times.len() as u32;
        }
        for &t in &times {
            if t < last_time {
                lrc.stats.unsorted = true;
            }
            last_time = t;
            lrc.lines.push(LyricLine { time_ms: t, text: text.clone() });
        }
    }

    // Stable: lines sharing a timestamp keep their file order.
    lrc.lines.sort_by_key(|l| l.time_ms);
    lrc
}

/// Outcome of reading one `.lrc` file from disk.
#[derive(Debug)]
pub enum LrcFile {
    Parsed(Lrc),
    /// Not valid UTF-8 (the detected reason, e.g. a UTF-16 byte order mark).
    BadEncoding(&'static str),
    Unreadable(String),
}

pub fn read_file(path: &std::path::Path) -> LrcFile {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return LrcFile::Unreadable(e.to_string()),
    };
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return LrcFile::BadEncoding("UTF-16 byte order mark");
    }
    match std::str::from_utf8(&bytes) {
        Ok(text) => LrcFile::Parsed(parse(text)),
        Err(_) => LrcFile::BadEncoding("invalid UTF-8"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(ms: u32, text: &str) -> LyricLine {
        LyricLine { time_ms: ms, text: text.to_string() }
    }

    #[test]
    fn centiseconds_and_milliseconds() {
        let lrc = parse("[00:12.34] paper boats\n[01:02.345] on a copper lake\n");
        assert_eq!(lrc.lines, vec![line(12_340, "paper boats"), line(62_345, "on a copper lake")]);
        assert_eq!(lrc.stats.ts_centis, 1);
        assert_eq!(lrc.stats.ts_millis, 1);
        assert!(!lrc.stats.unsorted);
    }

    #[test]
    fn plain_tenths_and_odd_separators() {
        let lrc = parse("[00:05]no fraction\n[00:06.5]tenths\n[00:07:25]colon\n[00:08,5]comma\n");
        let times: Vec<u32> = lrc.lines.iter().map(|l| l.time_ms).collect();
        assert_eq!(times, vec![5_000, 6_500, 7_250, 8_500]);
        assert_eq!(lrc.stats.ts_plain, 1);
        assert_eq!(lrc.stats.ts_tenths, 2);
        assert_eq!(lrc.stats.ts_centis, 1);
        assert_eq!(lrc.stats.ts_odd_separator, 2);
    }

    #[test]
    fn several_timestamps_on_one_line() {
        let lrc = parse("[00:10.00][01:10.00][02:10.00]the chorus line\n[00:20.00]a verse\n");
        assert_eq!(
            lrc.lines,
            vec![
                line(10_000, "the chorus line"),
                line(20_000, "a verse"),
                line(70_000, "the chorus line"),
                line(130_000, "the chorus line"),
            ]
        );
        assert_eq!(lrc.stats.multi_ts_lines, 1);
        assert!(lrc.stats.unsorted);
    }

    #[test]
    fn metadata_and_offset() {
        let lrc = parse(
            "[ar: The Tin Foxes]\n[ti:Lanterns]\n[al:Quiet Water]\n[length: 03:15]\n[offset:+250]\n[by:someone]\n[00:01.00]first\n",
        );
        assert_eq!(lrc.offset_ms, 250);
        assert!(lrc.stats.has_offset);
        assert_eq!(lrc.meta.len(), 6);
        assert_eq!(lrc.meta[0], ("ar".to_string(), "The Tin Foxes".to_string()));
        assert_eq!(lrc.meta[3], ("length".to_string(), "03:15".to_string()));
        assert_eq!(lrc.lines, vec![line(1_000, "first")]);
        assert_eq!(lrc.effective_ms(&lrc.lines[0]), 750);
    }

    #[test]
    fn negative_offset_and_clamping() {
        let lrc = parse("[offset:-500]\n[00:00.10]early\n");
        assert_eq!(lrc.offset_ms, -500);
        assert_eq!(lrc.effective_ms(&lrc.lines[0]), 600);
        let lrc = parse("[offset: 900]\n[00:00.10]early\n");
        assert_eq!(lrc.effective_ms(&lrc.lines[0]), 0);
    }

    #[test]
    fn word_level_marks_are_dropped() {
        let lrc = parse("[00:03.00] <00:03.00> glass <00:03.40> birds <00:04.10> sleeping\n");
        assert_eq!(lrc.lines, vec![line(3_000, "glass birds sleeping")]);
        assert_eq!(lrc.stats.word_marks, 3);
    }

    #[test]
    fn angle_brackets_that_are_not_marks_stay() {
        let lrc = parse("[00:03.00]a < b and <not a mark> here\n");
        assert_eq!(lrc.lines[0].text, "a < b and <not a mark> here");
        assert_eq!(lrc.stats.word_marks, 0);
    }

    #[test]
    fn empty_timed_lines_are_kept() {
        let lrc = parse("[00:01.00]one\n[00:05.00]\n[00:09.00]two\n");
        assert_eq!(lrc.lines.len(), 3);
        assert_eq!(lrc.lines[1], line(5_000, ""));
        assert_eq!(lrc.stats.empty_timed_lines, 1);
    }

    #[test]
    fn untimed_text_is_counted_and_skipped() {
        let lrc = parse("just words\n[Chorus]\n\n[00:02.00]timed\n");
        assert_eq!(lrc.lines, vec![line(2_000, "timed")]);
        assert_eq!(lrc.stats.untimed_lines, 2);
        assert!(lrc.meta.is_empty());
    }

    #[test]
    fn bracket_text_after_timestamp_is_text() {
        let lrc = parse("[00:02.00][Chorus] sing it\n[00:03.00]note: this [is] text\n");
        assert_eq!(lrc.lines[0].text, "[Chorus] sing it");
        assert_eq!(lrc.lines[1].text, "note: this [is] text");
        assert!(lrc.meta.is_empty());
    }

    #[test]
    fn bom_crlf_and_long_minutes() {
        let lrc = parse("\u{feff}[00:01.00]one\r\n[123:59.99]far away\r\n");
        assert!(lrc.stats.bom);
        assert!(lrc.stats.crlf);
        assert_eq!(lrc.lines[0].text, "one");
        assert_eq!(lrc.lines[1].time_ms, 123 * 60_000 + 59_990);
    }

    #[test]
    fn invalid_timestamps_are_not_timestamps() {
        for bad in ["[00:61.00]x", "[aa:bb.cc]x", "[00:10.]x", "[00:10.1234]x", "[:10.00]x"] {
            let lrc = parse(bad);
            assert!(lrc.lines.is_empty(), "{bad} must not parse as a timed line");
        }
    }

    #[test]
    fn non_ascii_text() {
        let lrc = parse("[00:01.00]Тихий свет над рекой\n[00:02.00]静かな光\n");
        assert_eq!(lrc.lines[0].text, "Тихий свет над рекой");
        assert_eq!(lrc.lines[1].text, "静かな光");
    }
}
