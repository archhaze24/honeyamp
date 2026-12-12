use std::ops::Range;

use gpui::{App, ElementId, HighlightStyle, IntoElement, RenderOnce, SharedString, StyledText, Window};
use unicode_segmentation::UnicodeSegmentation;

use crate::motion::{Clock, Motion, Time, Tween};

/// A label for transient controls that don't own a view. Only visible labels
/// keep motion state, tied to the same position in the element tree.
#[derive(IntoElement)]
pub(crate) struct LiveLabel {
    id: ElementId,
    text: SharedString,
    fade_in: bool,
}

impl LiveLabel {
    pub(crate) fn new(id: impl Into<ElementId>, text: SharedString) -> Self {
        Self { id: id.into(), text, fade_in: true }
    }

    /// Virtualized rows are already present when scrolled into view.
    /// Animate edits only, so scrolling never makes the text flicker.
    pub(crate) fn row(id: impl Into<ElementId>, text: SharedString) -> Self {
        Self { id: id.into(), text, fade_in: false }
    }
}

impl RenderOnce for LiveLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| {
            let mut label = ChangingLabel::default();
            if self.fade_in {
                label.snap(SharedString::default());
            }
            label
        });
        state.update(cx, |label, cx| {
            let clock = Clock::global(cx);
            let now = clock.now();
            label.set(self.text, clock);
            if label.is_animating(now) {
                crate::debug::animate(window, cx, "live label");
            }
            label.element(now)
        })
    }
}

/// A live label whose changing characters settle to full opacity. A burst of
/// updates always shows the latest value and never blanks out the counter.
#[derive(Debug, Default)]
pub struct ChangingLabel {
    text: Option<SharedString>,
    change: Option<(Vec<Range<usize>>, Tween)>,
}

impl ChangingLabel {
    pub(crate) fn text(&self) -> &str {
        self.text.as_deref().unwrap_or_default()
    }

    /// Shows the first value immediately. Repeating it leaves any fade alone.
    pub fn set(&mut self, text: SharedString, clock: &Clock) {
        if clock.reduce_motion() {
            self.change = None;
            self.text = Some(text);
            return;
        }
        if self.text.as_ref() == Some(&text) {
            return;
        }
        self.change = self.text.as_ref().and_then(|old| {
            let ranges = changes(old, &text);
            let fade = Motion { seconds: 0.12, ..Motion::FADE };
            (!ranges.is_empty()).then(|| (ranges, clock.tween(0.3, 0.0, fade)))
        });
        self.text = Some(text);
    }

    /// Set a live reading, such as a clock, without pulsing on every tick.
    pub fn snap(&mut self, text: SharedString) {
        self.text = Some(text);
        self.change = None;
    }

    /// Whether the label needs another frame.
    pub fn is_animating(&self, now: Time) -> bool {
        self.change.as_ref().is_some_and(|(_, fade)| !fade.done(now))
    }

    /// The whole line, shaped once so unchanged digits keep their places.
    pub fn element(&self, now: Time) -> StyledText {
        let line = StyledText::new(self.text.clone().unwrap_or_default());
        if let Some((ranges, fade)) = &self.change
            && !fade.done(now)
        {
            let style = HighlightStyle { fade_out: Some(fade.value(now)), ..Default::default() };
            return line.with_highlights(ranges.iter().cloned().map(|range| (range, style)));
        }
        line
    }
}

// Keep a shared suffix steady across a change in the width of a count.
fn changes(old: &str, new: &str) -> Vec<Range<usize>> {
    let suffix: usize = new
        .grapheme_indices(true)
        .rev()
        .zip(old.grapheme_indices(true).rev())
        .take_while(|((_, a), (_, b))| a == b)
        .map(|((_, a), _)| a.len())
        .sum();
    let mut previous = old[..old.len() - suffix].grapheme_indices(true);
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (i, glyph) in new[..new.len() - suffix].grapheme_indices(true) {
        if previous.next().is_some_and(|(_, before)| before == glyph) {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.end == i => last.end += glyph.len(),
            _ => ranges.push(i..i + glyph.len()),
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_graphemes_settle() {
        let changed = |old: &str, new: &str| changes(old, new).into_iter().map(|r| &new[r]).collect::<String>();
        assert_eq!(changed("9% · 2 min", "10% · 2 min"), "10");
        assert_eq!(changed("13% · 2 min", "14% · 1 min"), "41");
        assert_eq!(changed("e", "e\u{301}"), "e\u{301}");
    }

    #[test]
    fn a_burst_always_shows_the_latest_text_and_reduced_motion_stops_the_fade() {
        let mut clock = Clock::new();
        let mut label = ChangingLabel::default();
        label.set("1".into(), &clock);
        assert!(!label.is_animating(clock.now()));
        for i in 2..50 {
            label.set(i.to_string().into(), &clock);
        }
        assert_eq!(label.text.as_deref(), Some("49"));
        let change = label.change.clone();
        label.set("49".into(), &clock);
        assert_eq!(label.change, change);
        assert!(label.is_animating(clock.now()));
        assert!(!label.is_animating(clock.now().after(0.13)));
        clock.set_reduce_motion(true);
        label.set("49".into(), &clock);
        assert!(!label.is_animating(clock.now()));
    }
}
