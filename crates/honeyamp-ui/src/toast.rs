//! A short message at the bottom of the window: what a key just changed (`Shuffle
//! tracks`, `Volume 45%`), or a note and an error the window has for the user.
//!
//! The toast floats where the which-key panel and the `:` command line do, in the
//! same glass. The owner decides when it shows, for how long, and fades it with
//! [`Toast::shown`]; one toast replaces the one before, they never stack. It takes no
//! focus. An optional action accepts clicks.

use gpui::{App, FontWeight, IntoElement, Rgba, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::palette,
    motion::{Clock, Motion, Time, Tween},
    theme::{self, tabular, text},
};

/// The colour of an error's text.
const ERROR_TEXT: Rgba = Rgba { r: 1.0, g: 0.56, b: 0.52, a: 1.0 };
const MAX_WIDTH: f32 = 560.0;
const PADDING: f32 = 16.0;
const GAP: f32 = 7.0;
const RESIZE_SECONDS: f32 = 0.13;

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

/// Only resize the pill. Dimming the text on each volume step looks like blinking.
fn resize(width: &mut Tween, target: f32, now: Time, clock: &Clock) -> f32 {
    if clock.reduce_motion() {
        *width = Tween::fixed(target);
    } else if target != width.target() {
        let motion = Motion { moves: true, seconds: RESIZE_SECONDS, ..Motion::SIDEBAR };
        *width = clock.tween_at(now, width.value(now), target, motion);
    }
    width.value(now)
}

/// A toast at the bottom of the window.
#[derive(IntoElement)]
pub struct Toast {
    text: ToastText,
    shown: f32,
    action: Option<crate::controls::Button>,
}

impl Toast {
    /// A toast that says `text`.
    pub fn new(text: ToastText) -> Self {
        Self { text, shown: 1.0, action: None }
    }

    /// Show a button beside the message.
    pub fn action(mut self, action: crate::controls::Button) -> Self {
        self.action = Some(action);
        self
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
        let target = if self.action.is_some() { MAX_WIDTH } else { self.text.width(window) };
        let state = window.use_keyed_state("toast-width", cx, |_, _| Tween::fixed(target));
        let width = state.update(cx, |width, cx| {
            let clock = Clock::global(cx);
            let now = clock.now();
            let current = resize(width, target, now, clock);
            if !width.done(now) {
                crate::debug::animate(window, cx, "toast resize");
            }
            current
        });
        // Keep wrapping stable during the resize.
        let content_width = (width != target).then_some(target - 2.0 * (PADDING + 1.0));
        let content = match self.text {
            ToastText::Value { label, value } => div()
                .flex()
                .items_baseline()
                .gap(px(GAP))
                .child(div().flex_none().text_color(palette.text_2).child(label))
                .when(!value.is_empty(), |line| {
                    line.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_features(tabular())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child(value),
                    )
                }),
            ToastText::Note(note) => div().text_color(palette.text_2).child(note),
            ToastText::Error(error) => div().text_color(ERROR_TEXT).child(error),
        };
        // The wrapper is the flex item. Limit it to the space left by the
        // window gutters before wrapping a long message inside the pill.
        div().pt(px(lift)).opacity(opacity).w(px(width)).max_w_full().min_w_0().child(
            div()
                .w_full()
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
                .when(self.action.is_some(), |row| row.flex().items_center().justify_between().gap(px(GAP)))
                .child(content.when_some(content_width, |line, width| line.w(px(width))).min_w_0())
                .children(self.action),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeating_a_value_keeps_the_pill_steady_and_reversing_keeps_its_width() {
        let mut clock = Clock::new();
        let mut width = Tween::fixed(100.0);
        let start = Time(0.0);
        assert_eq!(resize(&mut width, 100.0, start, &clock), 100.0);
        assert!(width.done(start));
        resize(&mut width, 108.0, start, &clock);
        let now = start.after(RESIZE_SECONDS / 2.0);
        let current = width.value(now);
        assert!(current > 100.0 && current < 108.0);
        assert_eq!(resize(&mut width, 100.0, now, &clock), current);
        clock.set_reduce_motion(true);
        assert_eq!(resize(&mut width, 92.0, now, &clock), 92.0);
        assert!(width.done(now));
    }
}
