use std::collections::HashMap;

use crate::net::lrclib::{Line, Lyricsfile};

fn internal_gap(line: &Line) -> Option<usize> {
    let gap = line.words.windows(2).position(|w| w[1].start_ms.saturating_sub(w[0].start_ms) >= 10_000)?;
    // The first word can contain the intro or a return after a break.
    (gap > 0).then_some(gap + 1)
}

// Some files stretch the last few words across an instrumental outro.
// Compare the raw timings before offsets, intro handling or crowded word fixes.
pub(super) struct Repairs<'a> {
    gaps: HashMap<usize, usize>,
    patterns: HashMap<&'a str, (&'a Line, Vec<u32>)>,
}

impl<'a> Repairs<'a> {
    pub(super) fn new(file: &'a Lyricsfile) -> Self {
        if !file.lines.iter().any(|line| internal_gap(line).is_some()) {
            return Self { gaps: HashMap::new(), patterns: HashMap::new() };
        }
        let mut gaps = HashMap::new();
        let mut groups = HashMap::<_, Vec<_>>::new();
        let mut previous_end = 0;
        for (index, line) in file.lines.iter().enumerate() {
            let start = line.timing.start_ms;
            let overlaps = start < previous_end;
            let last = line.words.iter().map(|w| w.end_ms.unwrap_or(w.start_ms)).max().unwrap_or(start);
            previous_end = previous_end.max(last).max(line.timing.end_ms.unwrap_or(start));
            let Some(end) = line.timing.end_ms else { continue };
            if overlaps
                || file.lines.get(index + 1).is_some_and(|next| next.timing.start_ms < end)
                || line.words.len() < 3
                || line.words[0].start_ms != start
                || line.words.iter().any(|w| w.end_ms.is_some())
                || !line.words.is_sorted_by_key(|w| w.start_ms)
                || last > end
            {
                continue;
            }
            let spans = line.words.windows(2).map(|w| w[1].start_ms - w[0].start_ms);
            if let Some(from) = internal_gap(line) {
                gaps.insert(index, from);
            } else if spans.chain([end - last]).all(|span| (50..3000).contains(&span)) {
                groups.entry(line.timing.text.as_str()).or_default().push(line);
            }
        }
        let patterns = groups.into_iter().filter_map(|(text, lines)| Some((text, pattern(&lines)?))).collect();
        Self { gaps, patterns }
    }

    pub(super) fn repair(&self, index: usize, line: &Line) -> Option<(Line, u32)> {
        let &from = self.gaps.get(&index)?;
        let (reference, offsets) = self.patterns.get(line.timing.text.as_str())?;
        let start = line.timing.start_ms;
        if !same_words(reference, line)
            || line.words[..from].iter().zip(offsets).any(|(w, &t)| (w.start_ms - start).abs_diff(t) > 500)
            || offsets[from] < (line.words[from - 1].start_ms - start).saturating_add(50)
        {
            return None;
        }
        let stop = start.checked_add(*offsets.last()?)?;
        if line.timing.end_ms?.saturating_sub(stop) < 6000 {
            return None;
        }
        let mut repaired = line.clone();
        for (word, &offset) in repaired.words[from..].iter_mut().zip(&offsets[from..]) {
            word.start_ms = start + offset;
        }
        Some((repaired, stop))
    }
}

fn same_words(a: &Line, b: &Line) -> bool {
    a.words.iter().map(|w| &w.text).eq(b.words.iter().map(|w| &w.text))
}

// Require two independent readings and agreement on every onset and the end.
fn pattern<'a>(lines: &[&'a Line]) -> Option<(&'a Line, Vec<u32>)> {
    let &[first, _, ..] = lines else { return None };
    if !lines.iter().all(|line| same_words(first, line)) {
        return None;
    }
    let mut offsets = Vec::new();
    let mut times = Vec::with_capacity(lines.len());
    for i in 0..=first.words.len() {
        times.clear();
        for line in lines {
            let time = line.words.get(i).map(|w| w.start_ms).or(line.timing.end_ms)?;
            times.push(time - line.timing.start_ms);
        }
        times.sort_unstable();
        if times.last()? - times[0] > 750 {
            return None;
        }
        let mid = times.len() / 2;
        offsets.push(times[mid].midpoint(times[(times.len() - 1) / 2]));
    }
    Some((first, offsets))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::lyrics::{CurrentLyrics, EntryId};
    use std::time::Duration;

    fn line(start: u32, offsets: &[u32], end: u32) -> Line {
        serde_json::from_value(serde_json::json!({
            "text":"a".repeat(offsets.len()), "start_ms":start, "end_ms":start + end,
            "words":offsets.iter().map(|t| serde_json::json!({"text":"a","start_ms":start+t})).collect::<Vec<_>>()
        }))
        .unwrap()
    }

    fn file(lines: Vec<Line>) -> Lyricsfile {
        serde_json::from_value(serde_json::json!({
            "version":"1.0", "metadata":{"title":"A","artist":"B"}, "lines":lines
        }))
        .unwrap()
    }

    fn show(file: &Lyricsfile, offset: i64) -> CurrentLyrics {
        let key = "h:00000000000000000000000000000000".parse().unwrap();
        CurrentLyrics::from_file(EntryId(1), key, file, offset, false)
    }

    #[test]
    fn a_late_last_word_leaves_room_for_the_outro() {
        let source = file(vec![
            line(35450, &[0, 660, 1380, 2220], 2490),
            line(96970, &[0, 750, 1530, 2340], 2640),
            line(247210, &[0, 540, 1440, 1800], 1980),
            line(262730, &[0, 689, 1440, 1800], 1980),
            line(274310, &[0, 660, 1470, 98190], 98370),
        ]);
        let lyrics = show(&source, -500);
        let ms = Duration::from_millis;
        let last = &lyrics.lines[4];
        assert_eq!(last.time, ms(273810));
        assert_eq!(last.words[2].start, ms(275280));
        assert_eq!(last.words[3].start, ms(275820));
        assert_eq!(last.words[3].end, ms(276045));
        assert_eq!(lyrics.line_at(ms(277044)), Some(4));
        assert_eq!(lyrics.line_at(ms(277045)), None);
        assert_eq!(source.lines[4].words[3].start_ms, 372500);
    }

    #[test]
    fn two_consistent_repeats_recover_a_whole_suffix() {
        let mut source = file(vec![
            line(195610, &[0, 405, 912, 1528, 1633, 2362, 2603, 2836, 3616, 5205, 5416, 5628], 6054),
            line(208300, &[0, 400, 884, 1515, 1612, 2324, 2572, 2777, 3554, 5057, 5340, 5563], 5878),
            line(221850, &[0, 296, 394, 639, 698, 945, 1077, 1107, 1319, 1492, 1583, 1656], 1750),
            line(258320, &[0, 177, 35512, 35701, 35772, 35928, 36033, 36073, 36224, 36423, 36522, 36609], 36768),
        ]);
        let lyrics = show(&source, 100);
        let ms = Duration::from_millis;
        let last = &lyrics.lines[3];
        assert_eq!(last.words[1].start, ms(258597));
        assert_eq!(last.words[2].start, ms(259318));
        assert_eq!(last.words[11].start, ms(264015));
        assert_eq!(last.end, Some(ms(265386)));

        source.lines.remove(0);
        assert_eq!(show(&source, 0).lines[2].words[2].start, ms(293832));
    }

    #[test]
    fn preserve_explicit_overlapping_and_disputed_timings() {
        let mut source = file(vec![
            line(0, &[0, 400, 900], 1200),
            line(2000, &[0, 400, 1900], 2300),
            line(5000, &[0, 400, 20400], 21000),
        ]);
        let third = |f: &Lyricsfile| show(f, 0).lines[2].words[2].start.as_millis();
        assert_eq!(third(&source), 25400);
        source.lines[1] = line(2000, &[0, 400, 900], 1200);
        assert_eq!(third(&source), 5900);
        source.lines[2].words[1].end_ms = Some(6200);
        assert_eq!(third(&source), 25400);
        source.lines[2].words[1].end_ms = None;
        source.lines.push(line(25000, &[0, 400, 900], 1200));
        assert_eq!(third(&source), 25400);
    }
}
