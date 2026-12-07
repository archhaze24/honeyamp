//! The search field of the main window's title bar, with how many things match and a
//! note of a corrected spelling: a frame around a [`TextInput`] that the owner keeps
//! and listens to. The `:` command line is the
//! [command palette](crate::command_palette).

use gpui::{App, Entity, Focusable, IntoElement, MouseButton, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::{Kbd, palette},
    icon::{Icon, icon},
    text_input::TextInput,
    theme::text,
};

/// The search field of the title bar: a pill with a magnifying glass, the text,
/// and a hint of the key that focuses it.
#[derive(IntoElement)]
pub struct SearchField {
    input: Entity<TextInput>,
    key_hint: Option<SharedString>,
    width: f32,
    count: Option<SharedString>,
    correction: Option<SharedString>,
}

impl SearchField {
    /// A search field around `input`.
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input, key_hint: None, width: 200.0, count: None, correction: None }
    }

    /// Shows how many things match what is typed, such as `12`, at the right end of
    /// the field.
    pub fn count(mut self, count: Option<SharedString>) -> Self {
        self.count = count;
        self
    }

    /// Shows a small note before the field that the search looked for something
    /// else than what is typed (a typo or keyboard layout corrected), such as
    /// `radiohead`. The typed text is never changed.
    pub fn correction(mut self, correction: Option<SharedString>) -> Self {
        self.correction = correction;
        self
    }

    /// Shows the key that focuses the field at its right end while it is empty and
    /// not focused.
    pub fn key_hint(mut self, key: impl Into<SharedString>) -> Self {
        self.key_hint = Some(key.into());
        self
    }

    /// Sets the width of the field.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
}

impl RenderOnce for SearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let (focus, empty) = {
            let input = self.input.read(cx);
            (input.focus_handle(cx), input.text().is_empty())
        };
        let focused = focus.is_focused(window);
        let show_hint = !focused && empty;
        let correction = self.correction.filter(|_| !empty).map(|corrected| {
            div()
                .flex_none()
                .max_w(px(220.0))
                .truncate()
                .text_size(px(text::TINY.size))
                .line_height(px(text::TINY.line))
                .text_color(palette.text_3)
                .child(SharedString::from(format!("corrected to “{corrected}”")))
        });
        let field = div()
            .w(px(self.width))
            .h(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.0))
            .px(px(12.0))
            .rounded_full()
            .bg(palette.white(if focused { 0.14 } else { 0.09 }))
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .text_color(palette.text)
            // A click anywhere on the pill goes to the text.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
            .child(icon(Icon::Search, 13.0, palette.text_3))
            .child(div().flex_1().min_w_0().child(self.input))
            .when_some(self.count.filter(|_| !empty), |field, count| {
                field.child(
                    div()
                        .flex_none()
                        .text_size(px(text::TINY.size))
                        .line_height(px(text::TINY.line))
                        .text_color(palette.text_3)
                        .child(count),
                )
            })
            .when_some(self.key_hint.filter(|_| show_hint), |field, key| field.child(Kbd::new(key).bare()));
        div().flex().flex_none().items_center().gap(px(10.0)).children(correction).child(field)
    }
}
