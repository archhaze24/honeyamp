//! Marking the matched parts of a search result.

use std::ops::Range;

use gpui::{FontWeight, HighlightStyle, Hsla, SharedString, StyledText};

/// Brings match ranges into the form text styling needs: sorted, merged where they
/// touch or overlap, cut to the text and moved outward to character boundaries.
/// Ranges come from a search over bytes that may have been folded, so none of this
/// can be taken for granted.
///
/// ```
/// use honeyamp_ui::highlight::normalize;
///
/// assert_eq!(normalize("Heaven and Hell", &[11..15, 0..4, 2..6]), vec![0..6, 11..15]);
/// ```
pub fn normalize(text: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = ranges
        .iter()
        .map(|range| {
            let mut start = range.start.min(text.len());
            let mut end = range.end.min(text.len());
            while !text.is_char_boundary(start) {
                start -= 1;
            }
            while !text.is_char_boundary(end) {
                end += 1;
            }
            start..end
        })
        .filter(|range| range.start < range.end)
        .collect();
    ranges.sort_by_key(|range| (range.start, range.end));

    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// Text in which the matched ranges are set in `color` and semibold. The rest keeps
/// the style of the element around it.
pub fn highlighted(text: impl Into<SharedString>, ranges: &[Range<usize>], color: impl Into<Hsla>) -> StyledText {
    let text = text.into();
    let color = color.into();
    let highlights: Vec<(Range<usize>, HighlightStyle)> = normalize(&text, ranges)
        .into_iter()
        .map(|range| {
            let style =
                HighlightStyle { color: Some(color), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
            (range, style)
        })
        .collect();
    StyledText::new(text).with_highlights(highlights)
}

#[cfg(test)]
// The function takes a list of ranges; a list of one range is meant as such.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn sorts_and_merges() {
        let text = "Heaven and Hell";
        assert_eq!(normalize(text, &[11..15, 0..6]), vec![0..6, 11..15]);
        assert_eq!(normalize(text, &[0..4, 2..6, 6..8]), vec![0..8]);
        assert_eq!(normalize(text, &[3..3, 20..25]), Vec::<Range<usize>>::new());
        assert_eq!(normalize(text, &[10..99]), vec![10..15]);
        assert_eq!(normalize("", &[0..3]), Vec::<Range<usize>>::new());
    }

    #[test]
    fn widens_to_character_boundaries() {
        // Each Cyrillic letter is two bytes.
        let text = "дома молчат";
        assert_eq!(normalize(text, &[1..3]), vec![0..4]);
        assert_eq!(normalize(text, &[9..12]), vec![9..13]);
        for range in normalize(text, &[1..2, 5..6, 13..19]) {
            assert!(text.get(range).is_some());
        }
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn reversed_ranges_are_dropped() {
        assert_eq!(normalize("abcdef", &[4..2]), Vec::<Range<usize>>::new());
    }
}
