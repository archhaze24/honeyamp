//! A short message at the bottom of the window: what a key just changed (`Shuffle
//! tracks`, `Volume 45%`), or a note and an error the window has for the user.
//!
//! The toast floats where the which-key panel and the `:` command line do, in the
//! same glass. The owner decides when it shows, for how long, and fades it with
//! [`Toast::shown`]; one toast replaces the one before, they never stack. It takes no
//! clicks, no keys and no focus: what lies under it stays usable.

use gpui::{App, FontWeight, IntoElement, Rgba, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::palette,
    fades::changing_digits,
    motion::{Clock, Easing, Motion, Time, Tween},
    theme::{self, tabular, text},
};

/// The colour of an error's text.
const ERROR_TEXT: Rgba = Rgba { r: 1.0, g: 0.56, b: 0.52, a: 1.0 };
const MAX_WIDTH: f32 = 560.0;
const PADDING: f32 = 16.0;
const GAP: f32 = 7.0;
const HALF: f32 = 0.065;

/// What a toast says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastText {
    /// A setting and its new value, the value stressed: `Shuffle` `tracks`.
    Value {
        /// What changed.
        label: SharedString,
        /// What it is now; empty for a message that is all label.
        value: SharedString,
    },
    /// A sentence: a note for the user.
    Note(SharedString),
    /// A sentence about something that went wrong, in the colour of errors.
    Error(SharedString),
}

impl ToastText {
    fn same_label(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Value { label: a, .. }, Self::Value { label: b, .. }) if a == b)
    }

    fn digits_only(&self, other: &Self) -> bool {
        let (Self::Value { value: a, .. }, Self::Value { value: b, .. }) = (self, other) else { return false };
        self.same_label(other)
            && a.len() == b.len()
            && a.bytes().zip(b.bytes()).all(|(a, b)| a == b || a.is_ascii_digit() && b.is_ascii_digit())
    }

    fn width(&self, window: &Window) -> f32 {
        let measure = |text: &SharedString, value: bool| {
            // A multi-line note needs the full wrapping width. shape_line
            // accepts only a single line.
            if text.contains('\n') {
                return MAX_WIDTH;
            }
            let mut run = window.text_style().to_run(text.len());
            if value {
                run.font.weight = FontWeight::SEMIBOLD;
                run.font.features = tabular();
            }
            f32::from(window.text_system().shape_line(text.clone(), px(text::SMALL.size), &[run], None).width).ceil()
        };
        let width = match self {
            Self::Value { label, value } if value.is_empty() => measure(label, false),
            Self::Value { label, value } => measure(label, false) + GAP + measure(value, true),
            Self::Note(text) | Self::Error(text) => measure(text, false),
        };
        (width + 2.0 * (PADDING + 1.0)).min(MAX_WIDTH)
    }
}

/// One replacement in progress. A negative phase shows the previous message.
struct Replacement {
    current: ToastText,
    previous: Option<ToastText>,
    phase: Tween,
    width: Tween,
}

impl Replacement {
    fn new(current: ToastText, width: f32) -> Self {
        Self { current, previous: None, phase: Tween::fixed(1.0), width: Tween::fixed(width) }
    }

    fn show(&mut self, text: ToastText, width: f32, now: Time, clock: &Clock) {
        if clock.reduce_motion() {
            *self = Self::new(text, width);
            return;
        }
        if width != self.width.target() {
            let motion = Motion { moves: true, seconds: 2.0 * HALF, ..Motion::SIDEBAR };
            self.width = clock.tween_at(now, self.width.value(now), width, motion);
        }
        let phase = self.phase.value(now);
        if self.phase.done(now) {
            self.previous = None;
        }
        if self.current == text {
            return;
        }
        // A new target can replace a message that hasn't appeared yet.
        // Once visible, same-width numeric updates belong to changing_digits.
        if (phase < 0.0 && self.previous.as_ref() != Some(&text)) || (phase >= 0.0 && self.current.digits_only(&text)) {
            self.current = text;
            return;
        }
        self.previous = Some(std::mem::replace(&mut self.current, text));
        let motion = Motion { seconds: HALF * (1.0 + phase), easing: Easing::Linear, moves: false };
        self.phase = clock.tween_at(now, -phase, 1.0, motion);
    }

    fn visible(&self, now: Time) -> (&ToastText, f32, bool) {
        let phase = self.phase.value(now);
        let old = self.previous.as_ref().unwrap_or(&self.current);
        let text = if phase < 0.0 { old } else { &self.current };
        (text, Easing::OutCubic.apply(phase.abs()), old.same_label(&self.current))
    }
}

/// A toast at the bottom of the window.
#[derive(IntoElement)]
pub struct Toast {
    text: ToastText,
    shown: f32,
}

impl Toast {
    /// A toast that says `text`.
    pub fn new(text: ToastText) -> Self {
        Self { text, shown: 1.0 }
    }

    /// How far the toast has appeared, from 0 to 1.
    pub fn shown(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }
}

impl RenderOnce for Toast {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let opacity = self.shown.clamp(0.0, 1.0);
        // It rises a few pixels into place, unless motion is reduced: then it only fades.
        let lift = if Clock::global(cx).reduce_motion() { 0.0 } else { (1.0 - opacity) * 8.0 };
        let target = self.text.width(window);
        let state = window.use_keyed_state("toast-message", cx, |_, _| Replacement::new(self.text.clone(), target));
        let (message, fade, keep_label, width) = state.update(cx, |state, cx| {
            let clock = Clock::global(cx);
            let now = clock.now();
            state.show(self.text, target, now, clock);
            if !state.phase.done(now) || !state.width.done(now) {
                crate::debug::animate(window, cx, "toast replacement");
            }
            let (message, fade, keep_label) = state.visible(now);
            (message.clone(), fade, keep_label, state.width.value(now))
        });
        // Wrap at the displayed message's resting width throughout the change.
        // Otherwise a long sentence gains and loses lines as the pill resizes.
        let content_width = (width != target).then(|| message.width(window) - 2.0 * (PADDING + 1.0));
        let content = match message {
            ToastText::Value { label, value } => div()
                .flex()
                .items_baseline()
                .gap(px(GAP))
                .child(
                    div()
                        .flex_none()
                        .opacity(if keep_label { 1.0 } else { fade })
                        .text_color(palette.text_2)
                        .child(label),
                )
                .when(!value.is_empty(), |line| {
                    let value = changing_digits("toast-value", value, fade < 1.0, window, cx);
                    line.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .opacity(fade)
                            .font_features(tabular())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child(value),
                    )
                }),
            ToastText::Note(note) => div().opacity(fade).text_color(palette.text_2).child(note),
            ToastText::Error(error) => div().opacity(fade).text_color(ERROR_TEXT).child(error),
        };
        div().pt(px(lift)).opacity(opacity).child(
            div()
                .w(px(width))
                .max_w_full()
                .overflow_hidden()
                .px(px(PADDING))
                .py(px(8.0))
                // A pill while it is one line; a long note wraps inside the same corners.
                .rounded(px(17.0))
                .bg(Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(14.0, 30.0, -10.0, 0.7))
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line + 2.0))
                .child(content.when_some(content_width, |line, width| line.w(px(width)))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &'static str) -> ToastText {
        ToastText::Value { label: "Volume".into(), value: text.into() }
    }

    #[test]
    fn equal_width_digits_leave_the_label_and_pill_at_rest() {
        let clock = Clock::new();
        let now = Time(0.0);
        let mut state = Replacement::new(value("45%"), 100.0);
        state.show(value("50%"), 100.0, now, &clock);
        assert_eq!(state.visible(now), (&value("50%"), 1.0, true));
        assert!(state.phase.done(now) && state.width.done(now));
        assert!(!value("99%").digits_only(&value("100%")));
        assert!(!value("+1").digits_only(&value("-1")));
    }

    #[test]
    fn a_replacement_keeps_the_current_width_and_skips_unseen_text() {
        let clock = Clock::new();
        let start = Time(0.0);
        let mut state = Replacement::new(value("99%"), 100.0);
        state.show(value("100%"), 108.0, start, &clock);
        let now = start.after(HALF / 2.0);
        let width = state.width.value(now);
        let opacity = state.visible(now).1;
        assert!(width > 100.0 && width < 108.0);
        let note = ToastText::Note("Copied to clipboard".into());
        state.show(note.clone(), 150.0, now, &clock);
        assert_eq!(state.width.value(now), width);
        assert_eq!(state.visible(now), (&value("99%"), opacity, false));
        assert_eq!(state.visible(start.after(HALF * 1.5)).0, &note);
        let end = now.after(1.0);
        state.show(note, 150.0, end, &clock);
        assert!(state.width.done(end) && state.phase.done(end) && state.previous.is_none());
    }

    #[test]
    fn reversal_preserves_opacity_and_reduced_motion_settles_both_changes() {
        let mut clock = Clock::new();
        let start = Time(0.0);
        let mut state = Replacement::new(value("99%"), 100.0);
        state.show(value("100%"), 108.0, start, &clock);
        let now = start.after(HALF / 2.0);
        let opacity = state.visible(now).1;
        state.show(value("99%"), 100.0, now, &clock);
        assert_eq!(state.visible(now), (&value("99%"), opacity, true));
        clock.set_reduce_motion(true);
        state.show(value("0%"), 92.0, now, &clock);
        assert_eq!(state.visible(now), (&value("0%"), 1.0, true));
        assert_eq!(state.width.value(now), 92.0);
        assert!(state.width.done(now) && state.phase.done(now));
    }
}
