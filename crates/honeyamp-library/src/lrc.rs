//! Parser for synced lyrics in the LRC format.
//!
//! Understood:
//!
//! - timestamps `[mm:ss.xx]`, `[mm:ss.xxx]`, `[mm:ss.x]`, `[mm:ss]`, and `[mm:ss:xx]` or
//!   `[mm:ss,xx]` with another separator before the fraction;
//! - several timestamps in front of one line (the line is repeated at each time);
//! - lines in any order (the result is sorted by time);
//! - LF and CRLF line ends, a byte order mark, UTF-8 and UTF-16 text;
//! - metadata tags such as `[ar:...]`, `[ti:...]`, `[length:...]`, which are returned
//!   apart from the lyrics;
//! - `[offset:±ms]`, which is returned and **not** applied to the line times here:
//!   files in the wild carry offsets of many seconds, so whether to honour one is the
//!   caller's decision (the player honours it: `honeyamp-core` shifts the lines with
//!   [`shift_time_ms`] and adds the listener's own offset for the track);
//! - word-level marks `<mm:ss.xx>` inside a line, which are dropped;
//! - timed lines without text, which are kept: they mark instrumental gaps. So do lines
//!   that only say so ([`is_gap_marker`]): `♪`, `(instrumental)`, `...` and the like
//!   come back empty.
//!
//! Lines without a timestamp are ignored. A file without any timed line has no synced
//! lyrics, whatever else it contains.

/// Version of the parser. Raise it whenever the same file parses differently: stored
/// results of the old parser are then thrown away.
pub(crate) const PARSER_VERSION: u32 = 3;

/// Words that, alone on a line (in any case, with any brackets or punctuation around),
/// mark an instrumental part rather than lyrics.
const GAP_WORDS: [&str; 9] =
    ["instrumental", "instrumental break", "music", "inst", "solo", "инструментал", "проигрыш", "музыка", "соло"];

/// Whether `text` only marks an instrumental gap: nothing but music notes, punctuation
/// and brackets, or one of [`GAP_WORDS`] in them.
fn is_gap_marker(text: &str) -> bool {
    let decoration = |c: char| {
        c.is_whitespace()
            || c.is_ascii_punctuation()
            || matches!(c, '♪' | '♫' | '♩' | '♬' | '🎵' | '🎶' | '…' | '–' | '—')
    };
    let words = text.trim_matches(decoration);
    // Most lines differ from every marker in the first few characters.
    // Avoid allocating a lowercase copy of the entire verse for each candidate.
    let mut lower = words.chars().flat_map(char::to_lowercase);
    let Some(first) = lower.next() else { return true };
    GAP_WORDS.iter().any(|gap| gap.strip_prefix(first).is_some_and(|tail| lower.clone().eq(tail.chars())))
}

/// One timed line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LrcLine {
    /// When the line starts, in milliseconds from the start of the track.
    pub time_ms: u32,
    /// The text, trimmed. Empty for a gap.
    pub text: String,
}

/// A parsed LRC file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lrc {
    /// Metadata tags in file order, keys in lower case (`ar`, `ti`, `al`, `by`, `length`,
    /// `offset`, ...).
    pub metadata: Vec<(String, String)>,
    /// The `[offset:]` tag in milliseconds, if the file has a readable one. By convention
    /// a positive value makes the lyrics appear earlier. The times in `lines` are as
    /// written in the file; see [`Lrc::shifted_time_ms`].
    pub offset_ms: Option<i32>,
    /// The timed lines, sorted by time; lines sharing a time keep their file order.
    pub lines: Vec<LrcLine>,
}

impl Lrc {
    /// Whether the file has synced lyrics at all.
    pub fn is_synced(&self) -> bool {
        !self.lines.is_empty()
    }

    /// A line time with the file's offset applied, for callers that decide to honour it.
    pub fn shifted_time_ms(&self, time_ms: u32) -> u32 {
        shift_time_ms(time_ms, self.offset_ms.unwrap_or(0))
    }
}

/// Applies an `[offset:]` value to a line time: a positive offset moves the line earlier.
/// The result does not go below zero.
pub fn shift_time_ms(time_ms: u32, offset_ms: i32) -> u32 {
    u32::try_from((i64::from(time_ms) - i64::from(offset_ms)).max(0)).unwrap_or(u32::MAX)
}

/// The bytes of an LRC file are not text in an encoding the parser knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LrcEncodingError {
    /// Neither UTF-8 nor marked as UTF-16.
    #[error("the text is not valid UTF-8")]
    NotUtf8,
    /// Marked as UTF-16 by its byte order mark, but not valid UTF-16.
    #[error("the text is not valid UTF-16")]
    NotUtf16,
}

/// Parses the bytes of an LRC file: UTF-8 with or without a byte order mark, or UTF-16
/// with one.
pub fn parse_bytes(bytes: &[u8]) -> Result<Lrc, LrcEncodingError> {
    decode_bytes(bytes).map(|text| parse(&text))
}

pub(crate) fn decode_bytes(bytes: &[u8]) -> Result<std::borrow::Cow<'_, str>, LrcEncodingError> {
    let utf16 = |bytes: &[u8], decode: fn([u8; 2]) -> u16| {
        let (pairs, remainder) = bytes.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(LrcEncodingError::NotUtf16);
        }
        let units: Vec<u16> = pairs.iter().map(|pair| decode(*pair)).collect();
        String::from_utf16(&units).map_err(|_| LrcEncodingError::NotUtf16)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return utf16(rest, u16::from_le_bytes).map(std::borrow::Cow::Owned);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return utf16(rest, u16::from_be_bytes).map(std::borrow::Cow::Owned);
    }
    std::str::from_utf8(bytes).map(std::borrow::Cow::Borrowed).map_err(|_| LrcEncodingError::NotUtf8)
}

/// Parses the inside of a `[...]` or `<...>` tag as a timestamp, in milliseconds.
fn parse_timestamp(inner: &str) -> Option<u32> {
    let inner = inner.trim();
    let (minutes, rest) = inner.split_once(':')?;
    let digits =
        |text: &str, max: usize| !text.is_empty() && text.len() <= max && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(minutes, 4) {
        return None;
    }
    let (seconds, fraction) = match rest.find(['.', ':', ',']) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    if !digits(seconds, 2) || fraction.is_some_and(|fraction| !digits(fraction, 3)) {
        return None;
    }
    let minutes: u32 = minutes.parse().ok()?;
    let seconds: u32 = seconds.parse().ok()?;
    if seconds >= 60 {
        return None;
    }
    let fraction_ms = match fraction {
        None => 0,
        Some(fraction) => {
            let value: u32 = fraction.parse().ok()?;
            match fraction.len() {
                1 => value * 100,
                2 => value * 10,
                _ => value,
            }
        }
    };
    Some(minutes * 60_000 + seconds * 1000 + fraction_ms)
}

/// Splits `key:value` when the key looks like the name of a metadata tag.
fn parse_metadata(inner: &str) -> Option<(String, String)> {
    let (key, value) = inner.split_once(':')?;
    let key = key.trim();
    let valid = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic() || c == '#' || c == '_');
    valid.then(|| (key.to_ascii_lowercase(), value.trim().to_string()))
}

/// Copies `text` without its word-level `<mm:ss.xx>` marks. Returns whether any was found.
fn strip_word_marks(text: &str, out: &mut String) -> bool {
    if !text.contains('<') {
        return false;
    }
    out.clear();
    let mut found = false;
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        match after.find(['<', '>']) {
            Some(close) if after.as_bytes()[close] == b'>' && parse_timestamp(&after[..close]).is_some() => {
                out.push_str(&rest[..open]);
                rest = &after[close + 1..];
                found = true;
            }
            Some(next) => {
                // A nested opening bracket ends the current attempt. A closing
                // bracket that did not form a timestamp is literal text.
                let keep = next + usize::from(after.as_bytes()[next] == b'>');
                out.push_str(&rest[..open + 1 + keep]);
                rest = &after[keep..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    found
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

/// Local files and tags can also contain ordinary text. Keep verse breaks, but
/// never treat a header-only file as lyrics or invent timestamps for seeking.
#[derive(Default)]
pub(crate) struct LocalLyrics {
    pub timed: bool,
    pub lyrics: Lrc,
}

impl LocalLyrics {
    pub fn parse(text: &str) -> Self {
        let text = text.trim_start_matches('\u{feff}').trim_matches(['\0', '\n', '\r', ' ']);
        let mut lyrics = parse(text);
        if lyrics.is_synced() {
            return Self { timed: true, lyrics };
        }
        let mut gap = false;
        for line in text.lines().map(str::trim) {
            if line.is_empty() {
                gap = !lyrics.lines.is_empty();
                continue;
            }
            if line.strip_prefix('[').and_then(|s| s.strip_suffix(']')).and_then(parse_metadata).is_some() {
                continue;
            }
            if gap {
                lyrics.lines.push(LrcLine { time_ms: 0, text: String::new() });
                gap = false;
            }
            lyrics.lines.push(LrcLine { time_ms: 0, text: line.to_string() });
        }
        lyrics.offset_ms = None;
        Self { timed: false, lyrics }
    }
}

/// Parses LRC text. Never fails: what makes no sense is skipped.
pub fn parse(input: &str) -> Lrc {
    let mut lrc = Lrc::default();
    // One long line with many time marks can otherwise expand a small tag to
    // gigabytes. Bound the extra copies without truncating ordinary text.
    let mut repeat_budget = 8 * 1024 * 1024_usize;
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut times: Vec<u32> = Vec::new();
    let mut scratch = String::new();

    for line in input.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut rest = line.trim_start();
        times.clear();
        let mut is_metadata = false;

        while let Some(after) = rest.strip_prefix('[') {
            let Some(close) = after.find(']') else { break };
            let inner = &after[..close];
            if let Some(time) = parse_timestamp(inner) {
                times.push(time);
                rest = after[close + 1..].trim_start();
                continue;
            }
            if times.is_empty()
                && let Some((key, value)) = parse_metadata(inner)
            {
                if key == "offset" && lrc.offset_ms.is_none() {
                    lrc.offset_ms = value.parse::<i32>().ok();
                }
                lrc.metadata.push((key, value));
                is_metadata = true;
            }
            // A metadata tag, or text that merely starts with a bracket.
            break;
        }
        if is_metadata || times.is_empty() {
            continue;
        }

        let mut text =
            if strip_word_marks(rest, &mut scratch) { collapse_spaces(&scratch) } else { rest.trim().to_string() };
        if is_gap_marker(&text) {
            text.clear();
        }
        let cost = std::mem::size_of::<LrcLine>() + text.len();
        let copies = (times.len() - 1).min(repeat_budget / cost);
        repeat_budget -= copies * cost;
        for &time_ms in &times[..copies] {
            lrc.lines.push(LrcLine { time_ms, text: text.clone() });
        }
        lrc.lines.push(LrcLine { time_ms: times[copies], text });
    }

    // A stable sort: lines sharing a timestamp keep their file order.
    lrc.lines.sort_by_key(|line| line.time_ms);
    lrc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_timestamps_cannot_multiply_a_large_tag_without_limit() {
        let text = "a".repeat(64 * 1024);
        let parsed = parse(&format!("{}{text}\n[00:02]end", "[00:01]".repeat(4096)));
        assert!(parsed.lines.len() <= 130);
        assert_eq!(parsed.lines.last().unwrap().text, "end");
    }

    fn line(time_ms: u32, text: &str) -> LrcLine {
        LrcLine { time_ms, text: text.to_string() }
    }

    fn times(lrc: &Lrc) -> Vec<u32> {
        lrc.lines.iter().map(|line| line.time_ms).collect()
    }

    #[test]
    fn centiseconds_and_milliseconds() {
        let lrc = parse("[00:12.34] paper boats\n[01:02.345] on a copper lake\n");
        assert_eq!(lrc.lines, [line(12_340, "paper boats"), line(62_345, "on a copper lake")]);
        assert!(lrc.is_synced());
    }

    #[test]
    fn plain_tenths_and_other_separators() {
        let lrc =
            parse("[00:05]no fraction\n[00:06.5]tenths\n[00:07:25]colon\n[00:08,5]comma\n[1:09.000]short minute\n");
        assert_eq!(times(&lrc), [5_000, 6_500, 7_250, 8_500, 69_000]);
    }

    #[test]
    fn several_timestamps_on_one_line_and_lines_out_of_order() {
        let lrc = parse("[00:10.00][01:10.00] [02:10.00]the chorus line\n[00:20.00]a verse\n[00:05.00]an intro\n");
        assert_eq!(
            lrc.lines,
            [
                line(5_000, "an intro"),
                line(10_000, "the chorus line"),
                line(20_000, "a verse"),
                line(70_000, "the chorus line"),
                line(130_000, "the chorus line"),
            ]
        );
    }

    #[test]
    fn equal_times_keep_file_order() {
        let lrc = parse("[00:10.00]first\n[00:10.00]second\n[00:05.00]before\n");
        assert_eq!(lrc.lines, [line(5_000, "before"), line(10_000, "first"), line(10_000, "second")]);
    }

    #[test]
    fn metadata_is_kept_apart() {
        let lrc = parse(
            "[ar: The Tin Foxes]\n[ti:Lanterns]\n[al:Quiet Water]\n[length: 03:15]\n[by:someone]\n[re:an editor]\n[00:01.00]first\n",
        );
        assert_eq!(lrc.metadata.len(), 6);
        assert_eq!(lrc.metadata[0], ("ar".to_string(), "The Tin Foxes".to_string()));
        assert_eq!(lrc.metadata[3], ("length".to_string(), "03:15".to_string()));
        assert_eq!(lrc.lines, [line(1_000, "first")]);
        assert_eq!(lrc.offset_ms, None);
    }

    #[test]
    fn offset_is_exposed_and_not_applied() {
        let lrc = parse("[offset:+250]\n[00:01.00]first\n");
        assert_eq!(lrc.offset_ms, Some(250));
        assert_eq!(lrc.lines[0].time_ms, 1_000, "times stay as written");
        assert_eq!(lrc.shifted_time_ms(lrc.lines[0].time_ms), 750);

        let lrc = parse("[offset: -47700]\n[00:00.10]early\n");
        assert_eq!(lrc.offset_ms, Some(-47_700));
        assert_eq!(lrc.shifted_time_ms(100), 47_800);

        assert_eq!(parse("[offset:900]\n[00:00.10]x\n").shifted_time_ms(100), 0, "clamped at zero");
        assert_eq!(parse("[offset:soon]\n[00:00.10]x\n").offset_ms, None);
        assert_eq!(parse("[offset:10]\n[offset:20]\n").offset_ms, Some(10), "the first offset counts");
        assert_eq!(shift_time_ms(u32::MAX, i32::MIN), u32::MAX);
    }

    #[test]
    fn word_level_marks_are_dropped() {
        let lrc = parse("[00:03.00] <00:03.00> glass <00:03.40> birds <00:04.10> sleeping\n");
        assert_eq!(lrc.lines, [line(3_000, "glass birds sleeping")]);
        let lrc = parse("[00:03.00]a < b and <not a mark> here\n");
        assert_eq!(lrc.lines[0].text, "a < b and <not a mark> here");
    }

    #[test]
    fn empty_timed_lines_are_gaps() {
        let lrc = parse("[00:01.00]one\n[00:05.00]\n[00:07.00]   \n[00:09.00]two\n");
        assert_eq!(lrc.lines, [line(1_000, "one"), line(5_000, ""), line(7_000, ""), line(9_000, "two")]);
    }

    #[test]
    fn lines_that_only_mark_an_instrumental_part_are_gaps() {
        for marker in [
            "♪",
            "♪ ♪",
            "(Instrumental)",
            "[instrumental break]",
            "*Music*",
            "...",
            "…",
            "(проигрыш)",
            "[ПРОИГРЫШ]",
            "- Solo -",
        ] {
            let lrc = parse(&format!("[00:01.00]one\n[00:05.00]{marker}\n"));
            assert_eq!(lrc.lines[1], line(5_000, ""), "{marker}");
        }
        // Words around a note, or a word that merely contains one of them, stay lyrics.
        for text in ["♪ Hey Jude ♪", "Music is my life", "So low", "Ah!", "Музыка играет", "соловей", "♪ 明日"]
        {
            let lrc = parse(&format!("[00:05.00]{text}\n"));
            assert_eq!(lrc.lines[0].text, text);
        }
    }

    #[test]
    fn unsynced_text_is_not_lyrics() {
        let lrc = parse("just words\n[Chorus]\n\nmore words\n");
        assert!(!lrc.is_synced());
        assert!(lrc.lines.is_empty() && lrc.metadata.is_empty());

        let lrc = parse("untimed\n[00:02.00]timed\nuntimed again\n");
        assert_eq!(lrc.lines, [line(2_000, "timed")]);
    }

    #[test]
    fn bracket_text_after_a_timestamp_is_text() {
        let lrc = parse("[00:02.00][Chorus] sing it\n[00:03.00]note: this [is] text\n[00:04.00][ar:not metadata]\n");
        assert_eq!(lrc.lines[0].text, "[Chorus] sing it");
        assert_eq!(lrc.lines[1].text, "note: this [is] text");
        assert_eq!(lrc.lines[2].text, "[ar:not metadata]");
        assert!(lrc.metadata.is_empty());
    }

    #[test]
    fn crlf_bom_and_long_minutes() {
        let lrc = parse("\u{feff}[00:01.00]one\r\n[123:59.99]far away\r\n");
        assert_eq!(lrc.lines, [line(1_000, "one"), line(123 * 60_000 + 59_990, "far away")]);
    }

    #[test]
    fn invalid_timestamps_are_not_timestamps() {
        for bad in [
            "[00:61.00]x",
            "[aa:bb.cc]x",
            "[00:10.]x",
            "[00:10.1234]x",
            "[:10.00]x",
            "[00:100]x",
            "[12345:00]x",
            "[00:10",
        ] {
            assert!(parse(bad).lines.is_empty(), "{bad} must not parse as a timed line");
        }
    }

    #[test]
    fn non_ascii_text() {
        let lrc = parse("[00:01.00]Тихий свет над рекой\n[00:02.00]静かな光\n[00:03.00]♪ ля-ля ♪\n");
        assert_eq!(lrc.lines[0].text, "Тихий свет над рекой");
        assert_eq!(lrc.lines[1].text, "静かな光");
        assert_eq!(lrc.lines[2].text, "♪ ля-ля ♪");
    }

    #[test]
    fn encodings() {
        let text = "[00:01.00]Тихий свет\n";
        assert_eq!(parse_bytes(text.as_bytes()).expect("utf-8").lines, [line(1_000, "Тихий свет")]);

        let mut with_bom = vec![0xef, 0xbb, 0xbf];
        with_bom.extend_from_slice(text.as_bytes());
        assert_eq!(parse_bytes(&with_bom).expect("utf-8 with a mark").lines, [line(1_000, "Тихий свет")]);

        let mut utf16le = vec![0xff, 0xfe];
        utf16le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(parse_bytes(&utf16le).expect("utf-16 le").lines, [line(1_000, "Тихий свет")]);

        let mut utf16be = vec![0xfe, 0xff];
        utf16be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(parse_bytes(&utf16be).expect("utf-16 be").lines, [line(1_000, "Тихий свет")]);

        // Windows-1251 bytes are not UTF-8.
        assert_eq!(parse_bytes(&[b'[', b'0', 0xd2, 0xe8, 0xf5]), Err(LrcEncodingError::NotUtf8));
        assert_eq!(parse_bytes(&[0xff, 0xfe, 0x00, 0xd8]), Err(LrcEncodingError::NotUtf16));
        assert!(!parse_bytes(b"").expect("empty").is_synced());
    }

    #[test]
    fn unterminated_and_nested_word_marks_are_literal_text() {
        let garbage = "<".repeat(100_000);
        let text = format!("[00:01]a {garbage}\r\n[00:02]b {garbage}<00:03> c");
        let parsed = parse(&text);
        assert_eq!(parsed.lines, [line(1000, &format!("a {garbage}")), line(2000, &format!("b {garbage} c"))]);
    }

    #[test]
    fn malformed_lrc_bytes_and_timestamp_lines() {
        let mut random = 0x7b53_419eu32;
        let mut next = || {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random
        };
        let tokens = ["[", "]", "<", ">", ":", ".", ",", "🙂", "♪", "текст", "\n", "\r\n", "\u{feff}", " "];
        for case in 0..256 {
            let mut noise = String::new();
            for _ in 0..(next() % 192) {
                if next() % 3 == 0 {
                    noise.push_str(&next().to_string());
                } else {
                    noise.push_str(tokens[next() as usize % tokens.len()]);
                }
            }
            let text = format!(
                "\u{feff}[offset:9223372036854775808]\r\n[429496729600:01]too late\r\n[9999:59.999]far\r\n{noise}\r\n[00:01]anchor"
            );
            let expected = parse(&text);
            assert_eq!(expected.offset_ms, None);
            assert!(expected.lines.contains(&line(1000, "anchor")));
            assert!(expected.lines.contains(&line(599_999_999, "far")));
            assert!(expected.lines.iter().map(|entry| entry.time_ms).is_sorted());
            assert_eq!(parse_bytes(text.as_bytes()), Ok(expected.clone()));
            let (mut utf16, encode): (_, fn(u16) -> [u8; 2]) =
                if case % 2 == 0 { (vec![0xff, 0xfe], u16::to_le_bytes) } else { (vec![0xfe, 0xff], u16::to_be_bytes) };
            utf16.extend(text.trim_start_matches('\u{feff}').encode_utf16().flat_map(encode));
            assert_eq!(parse_bytes(&utf16), Ok(expected));
            utf16.push(next() as u8);
            assert_eq!(parse_bytes(&utf16), Err(LrcEncodingError::NotUtf16));

            let mut bytes = vec![0xef, 0xbb, 0xbf, 0xff];
            bytes.extend((0..next() % 192).map(|_| next() as u8));
            assert_eq!(parse_bytes(&bytes), Err(LrcEncodingError::NotUtf8));
        }
    }
}
