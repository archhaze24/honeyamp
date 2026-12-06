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
    motion::Clock,
    theme::{self, text},
};

/// The colour of an error's text.
const ERROR_TEXT: Rgba = Rgba { r: 1.0, g: 0.56, b: 0.52, a: 1.0 };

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
        let content = match self.text {
            ToastText::Value { label, value } => div()
                .flex()
                .items_baseline()
                .gap(px(7.0))
                .child(div().flex_none().text_color(palette.text_2).child(label))
                .when(!value.is_empty(), |line| {
                    line.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child(value),
                    )
                }),
            ToastText::Note(note) => div().text_color(palette.text_2).child(note),
            ToastText::Error(error) => div().text_color(ERROR_TEXT).child(error),
        };
        div().pt(px(lift)).opacity(opacity).child(
            div()
                .max_w(px(560.0))
                .px(px(16.0))
                .py(px(8.0))
                // A pill while it is one line; a long note wraps inside the same corners.
                .rounded(px(17.0))
                .bg(Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(14.0, 30.0, -10.0, 0.7))
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line + 2.0))
                .child(content),
        )
    }
}
