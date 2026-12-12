use gpui::{App, ElementId, HighlightStyle, IntoElement, RenderOnce, SharedString, StyledText, Window};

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
    /// Skip the entrance so scrolling never makes the text flicker.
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

/// Only animate the arrival of a previously empty label. Once visible,
/// keep every character at the same brightness across live updates.
#[derive(Debug, Default)]
pub struct ChangingLabel {
    text: Option<SharedString>,
    entrance: Option<Tween>,
}

impl ChangingLabel {
    pub(crate) fn text(&self) -> &str {
        self.text.as_deref().unwrap_or_default()
    }

    /// The first value is visible immediately unless an empty label preceded it.
    pub fn set(&mut self, text: SharedString, clock: &Clock) {
        if clock.reduce_motion() || text.is_empty() {
            self.snap(text);
            return;
        }
        if self.text.as_ref().is_some_and(|s| s.is_empty()) {
            self.entrance = Some(clock.tween(0.3, 0.0, Motion::FADE));
        }
        self.text = Some(text);
    }

    /// Skip any entrance in progress.
    pub fn snap(&mut self, text: SharedString) {
        self.text = Some(text);
        self.entrance = None;
    }

    /// Whether the label needs another frame.
    pub fn is_animating(&self, now: Time) -> bool {
        self.entrance.is_some_and(|fade| !fade.done(now))
    }

    /// Shape the current value as one line.
    pub fn element(&self, now: Time) -> StyledText {
        let line = StyledText::new(self.text.clone().unwrap_or_default());
        if let Some(fade) = self.entrance
            && !fade.done(now)
        {
            let style = HighlightStyle { fade_out: Some(fade.value(now)), ..Default::default() };
            return line.with_highlights([(0..self.text().len(), style)]);
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_never_pulse_or_restart_an_entrance() {
        let clock = Clock::new();
        let mut label = ChangingLabel::default();
        for text in ["9%", "10%", "100%", "Muted", "9%"] {
            label.set(text.into(), &clock);
            assert_eq!(label.text(), text);
            assert!(!label.is_animating(clock.now()));
        }
        label.snap("".into());
        label.set("1".into(), &clock);
        let entrance = label.entrance;
        assert!(entrance.is_some());
        label.set("2".into(), &clock);
        assert_eq!(label.entrance, entrance);
    }
}
