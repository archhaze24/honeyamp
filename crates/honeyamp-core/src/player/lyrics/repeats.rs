use std::collections::HashMap;

use crate::net::lrclib::{Line, Lyricsfile};

fn internal_gap(line: &Line) -> Option<usize> {
    let gap = line.words.windows(2).position(|w| w[1].start_ms.saturating_sub(w[0].start_ms) >= 10_000)?;
    // The first word can contain the intro or a return after a break.
    (gap > 0).then_some(gap + 1)
}

// Some files stretch the last few words across an instrumental outro.
// Compare the raw timings before offsets, intro handling or crowded word fixes.
#[derive(Default)]
pub(super) struct Repairs<'a> {
    line_count: usize,
    gaps: HashMap<usize, usize>,
    patterns: HashMap<&'a str, (&'a Line, Vec<u32>)>,
    ending: HashMap<usize, (Line, u32)>,
}

impl<'a> Repairs<'a> {
    pub(super) fn new(file: &'a Lyricsfile) -> Self {
        if !file.lines.iter().any(|line| internal_gap(line).is_some()) {
            return Self::default();
        }
        let mut gaps = HashMap::new();
        let mut groups = HashMap::<_, Vec<_>>::new();
        let mut previous_end = 0;
        let mut eligible_from = 0;
        for (index, line) in file.lines.iter().enumerate() {
            let start = line.timing.start_ms;
            let overlaps = start < previous_end;
            let last = line.words.iter().map(|w| w.end_ms.unwrap_or(w.start_ms)).max().unwrap_or(start);
            previous_end = previous_end.max(last).max(line.timing.end_ms.unwrap_or(start));
            let end = line.timing.end_ms.unwrap_or(start);
            if line.timing.end_ms.is_none()
                || overlaps
                || file.lines.get(index + 1).is_some_and(|next| next.timing.start_ms < end)
                || line.words.len() < 3
                || line.words[0].start_ms != start
                || line.words.iter().any(|w| w.end_ms.is_some())
                || !line.words.is_sorted_by_key(|w| w.start_ms)
                || last > end
            {
                eligible_from = index + 1;
                continue;
            }
            if let Some(from) = internal_gap(line) {
                gaps.insert(index, from);
            } else if reliable(line) {
                groups.entry(line.timing.text.as_str()).or_default().push(line);
            }
        }
        let patterns = groups.into_iter().filter_map(|(text, lines)| Some((text, pattern(&lines)?))).collect();
        let mut ending = HashMap::new();
        if let Some(lines) = alternating_ending(&file.lines[eligible_from..]) {
            ending.extend((file.lines.len() - 3..).zip(lines));
        }
        Self { line_count: file.lines.len(), gaps, patterns, ending }
    }

    pub(super) fn repair(&mut self, index: usize, line: &Line) -> Option<(Line, u32)> {
        if let Some(repair) = self.ending.remove(&index) {
            return Some(repair);
        }
        let &from = self.gaps.get(&index)?;
        if let Some(repair) = self.match_pattern(line, from) {
            return Some(repair);
        }

        let start = line.timing.start_ms;
        let last = line.words[from - 1].start_ms;
        // Keep ambiguous pauses within the song intact.
        if index + 1 != self.line_count || line.words[from].start_ms - last < 20_000 {
            return None;
        }
        // A single late onset at the end of the song can include the entire
        // outro. Continue the preceding cadence for one word only.
        if from + 1 == line.words.len()
            && from >= 3
            && line.words[..from].windows(2).all(|w| (50..3000).contains(&(w[1].start_ms - w[0].start_ms)))
        {
            let beat = ((last - start) / (from - 1) as u32).clamp(200, 1500);
            let mut fixed = line.clone();
            fixed.words[from].start_ms = last + beat;
            let tail = (line.timing.end_ms? - line.words[from].start_ms).clamp(beat, super::LONG_SWEEP_MS);
            return Some((fixed, last + beat + tail));
        }

        // Without reliable repeats, show the phrase as a whole. Leave time to
        // read the missing tail after the last plausible onset, then show dots.
        let stop = start.saturating_add(4000).max(last.saturating_add(2500)).min(line.timing.end_ms?);
        let mut whole = line.clone();
        whole.words.clear();
        whole.timing.end_ms = Some(stop);
        Some((whole, stop))
    }

    fn match_pattern(&self, line: &Line, from: usize) -> Option<(Line, u32)> {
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

fn reliable(line: &Line) -> bool {
    let (Some(last), Some(end)) = (line.words.last(), line.timing.end_ms) else { return false };
    let spans = line.words.windows(2).map(|w| w[1].start_ms - w[0].start_ms);
    spans.chain([end - last.start_ms]).all(|span| (50..3000).contains(&span))
}

// Two alternating phrases can lose their line starts as well as their words.
// Only extrapolate when both phrases show the same period before the collapse.
fn alternating_ending(lines: &[Line]) -> Option<[(Line, u32); 3]> {
    let [.., a, b, a2, b2, short, late, last] = lines else { return None };
    internal_gap(late)?;
    internal_gap(last)?;
    let matches = |x: &Line, y: &Line| x.timing.text == y.timing.text && same_words(x, y);
    if a.timing.text == b.timing.text
        || ![a2, short, last].iter().all(|l| matches(a, l))
        || !matches(b, b2)
        || !matches(b, late)
        || ![a, b, a2, b2].into_iter().all(reliable)
    {
        return None;
    }
    let (_, offsets) = pattern(&[a, a2])?;
    let duration = *offsets.last()?;
    let start = short.timing.start_ms;
    let period_a = a2.timing.start_ms - a.timing.start_ms;
    let period_b = b2.timing.start_ms - b.timing.start_ms;
    let period = period_a.midpoint(period_b);
    let next = b2.timing.start_ms.checked_add(period)?;
    let final_start = a2.timing.start_ms.checked_add(period)?.checked_add(period)?;
    let stop = final_start.checked_add(duration)?;
    let room = next.checked_sub(start)?;
    if next >= final_start
        || room == 0
        || period_a.abs_diff(period_b) > 500
        || (start - a2.timing.start_ms).abs_diff(period) > 1000
        || late.timing.start_ms - start > duration / 2
        || room < duration / 2
        || room.abs_diff(duration) > 1000
        || last.timing.start_ms < stop
    {
        return None;
    }
    let middle = pattern(&[b, b2]).map(|(_, times)| times).unwrap_or_default();
    Some([
        fit(short, start, next, &offsets),
        fit(late, next, final_start, &middle),
        fit(last, final_start, last.timing.end_ms?, &offsets),
    ])
}

fn fit(source: &Line, start: u32, end: u32, offsets: &[u32]) -> (Line, u32) {
    let mut line = source.clone();
    line.timing.start_ms = start;
    line.timing.end_ms = Some(end);
    let Some(&duration) = offsets.last() else {
        // The line starts agree but the words do not. Highlight the whole line.
        line.words.clear();
        return (line, end);
    };
    let span = (end - start).min(duration);
    for (word, &offset) in line.words.iter_mut().zip(offsets) {
        word.start_ms = start + (u64::from(offset) * u64::from(span) / u64::from(duration)) as u32;
    }
    (line, start + span)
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
        let mut source = refrain();
        source.lines.retain(|line| line.timing.text.starts_with('a'));
        let lyrics = show(&source, 100);
        let ms = Duration::from_millis;
        let last = &lyrics.lines[3];
        assert_eq!(last.words[1].start, ms(258597));
        assert_eq!(last.words[2].start, ms(259318));
        assert_eq!(last.words[11].start, ms(264015));
        assert_eq!(last.end, Some(ms(265386)));

        source.lines.remove(0);
        assert!(show(&source, 0).lines[2].words.is_empty());
    }

    #[test]
    fn alternating_ending_recovers_line_starts_before_the_outro() {
        let mut source = refrain();
        let lyrics = show(&source, -100);
        let ms = Duration::from_millis;
        let [.., short, middle, last] = &lyrics.lines[..] else { panic!() };
        assert_eq!(short.time, ms(221750));
        assert_eq!(short.words[2].start, ms(222574));
        assert_eq!(short.words[11].end, middle.time);
        assert_eq!(short.end, Some(middle.time));
        assert_eq!(middle.time, ms(227230));
        assert!(middle.words.is_empty());
        assert_eq!(middle.end, Some(last.time));
        assert_eq!(last.time, ms(233400));
        assert_eq!(last.words[2].start, ms(234298));
        assert_eq!(last.words[11].end, ms(239366));
        assert_eq!(lyrics.line_at(ms(240365)), Some(6));
        assert_eq!(lyrics.line_at(ms(240366)), None);
        assert_eq!(source.lines[6].timing.start_ms, 258320);

        source.lines[3] = response(214730);
        assert_eq!(show(&source, 0).lines[5].words[2].start, ms(228030));
    }

    fn response(start: u32) -> Line {
        let mut line = line(start, &[0, 206, 700, 1707, 1778, 2072, 2263, 3338, 3908, 4904, 5213, 5363], 6080);
        mark_response(&mut line);
        line
    }

    fn mark_response(line: &mut Line) {
        line.timing.text = "b".repeat(line.words.len());
        for word in &mut line.words {
            word.text = "b".into();
        }
    }

    fn refrain() -> Lyricsfile {
        let mut source = file(vec![
            line(195610, &[0, 405, 912, 1528, 1633, 2362, 2603, 2836, 3616, 5205, 5416, 5628], 6054),
            response(202220),
            line(208300, &[0, 400, 884, 1515, 1612, 2324, 2572, 2777, 3554, 5057, 5340, 5563], 5878),
            line(214730, &[0, 75, 403, 1381, 2143, 2246, 2472, 3499, 6490, 6624, 6770, 6841], 6983),
            line(221850, &[0, 296, 394, 639, 698, 945, 1077, 1107, 1319, 1492, 1583, 1656], 1750),
            line(223600, &[0, 67, 202, 2848, 25339, 25412, 30694, 30911, 31045, 31172, 31488, 31568], 31685),
            line(258320, &[0, 177, 35512, 35701, 35772, 35928, 36033, 36073, 36224, 36423, 36522, 36609], 36768),
        ]);
        mark_response(&mut source.lines[3]);
        mark_response(&mut source.lines[5]);
        source
    }

    #[test]
    fn uncertain_endings_keep_the_original_line_starts() {
        let unchanged = |source: Lyricsfile| {
            let lyrics = show(&source, 0);
            assert_eq!(lyrics.lines[5].time, Duration::from_millis(223600));
            assert_eq!(lyrics.lines[6].time, Duration::from_millis(258320));
        };
        let mut source = refrain();
        source.lines[5].words[1].end_ms = Some(223750);
        unchanged(source);
        let mut source = refrain();
        source.lines[4].timing.end_ms = Some(223601);
        unchanged(source);
        let mut source = refrain();
        source.lines[5].words.remove(1);
        source.lines[5].words[0].text = "bb".into();
        unchanged(source);
        let mut source = refrain();
        source.lines[3] = response(215600);
        unchanged(source);
        let mut source = refrain();
        source.lines[5] = response(223600);
        unchanged(source);
    }

    #[test]
    fn only_the_last_onset_moves_before_a_long_outro() {
        let mut source = file(vec![line(112580, &[0, 320, 520, 1980, 99720], 102360)]);
        let lyrics = show(&source, 0);
        let ms = Duration::from_millis;
        let last = &lyrics.lines[0];
        let starts: Vec<_> = last.words.iter().map(|w| w.start).collect();
        assert_eq!(starts, [112580, 112900, 113100, 114560, 115220].map(ms));
        assert_eq!(last.words[4].end, ms(117220));
        assert_eq!(last.end, Some(ms(118220)));
        assert_eq!(lyrics.line_at(ms(212300)), None);
        assert_eq!(source.lines[0].words[4].start_ms, 212300);

        source.lines.push(line(215000, &[0, 300, 600], 900));
        assert_eq!(show(&source, 0).lines[0].words[4].start, ms(212300));
    }

    #[test]
    fn an_isolated_broken_tail_falls_back_to_one_line_before_the_outro() {
        let source = file(vec![line(112580, &[0, 420, 890, 1980, 99720, 99900], 100000)]);
        let lyrics = show(&source, -500);
        let ms = Duration::from_millis;
        assert_eq!(lyrics.lines[0].time, ms(112080));
        assert_eq!(lyrics.lines[0].text, "aaaaaa");
        assert!(lyrics.lines[0].words.is_empty());
        assert_eq!(lyrics.line_at(ms(116559)), Some(0));
        assert_eq!(lyrics.line_at(ms(116560)), None);
        assert_eq!(lyrics.line_at(ms(212000)), None);
        assert_eq!(source.lines[0].words.len(), 6);
    }

    #[test]
    fn preserve_explicit_and_overlapping_timings_but_skip_disputed_words() {
        let mut source = file(vec![
            line(0, &[0, 400, 900], 1200),
            line(2000, &[0, 400, 1900], 2300),
            line(5000, &[0, 400, 20400], 21000),
        ]);
        let third = |f: &Lyricsfile| show(f, 0).lines[2].words[2].start.as_millis();
        assert!(show(&source, 0).lines[2].words.is_empty());
        source.lines[1] = line(2000, &[0, 400, 900], 1200);
        assert_eq!(third(&source), 5900);
        source.lines[2].words[1].end_ms = Some(6200);
        assert_eq!(third(&source), 25400);
        source.lines[2].words[1].end_ms = None;
        source.lines.push(line(25000, &[0, 400, 900], 1200));
        assert_eq!(third(&source), 25400);
    }
}
