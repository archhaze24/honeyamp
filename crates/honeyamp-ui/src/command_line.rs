//! The two places text is typed in the main window: the search field of the title
//! bar and the command line, a pill that floats over the content while a `:`
//! command is typed.
//!
//! Both are frames around a [`TextInput`] that the owner keeps and listens to.

use gpui::{App, Entity, Focusable, IntoElement, MouseButton, Rgba, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::{Kbd, palette},
    icon::{Icon, icon},
    text_input::TextInput,
    theme::{self, text},
};

/// The search field of the title bar: a pill with a magnifying glass, the text,
/// and a hint of the key that focuses it.
#[derive(IntoElement)]
pub struct SearchField {
    input: Entity<TextInput>,
    key_hint: Option<SharedString>,
    width: f32,
}

impl SearchField {
    /// A search field around `input`.
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input, key_hint: None, width: 200.0 }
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
        div()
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
            .when_some(self.key_hint.filter(|_| show_hint), |field, key| field.child(Kbd::new(key).bare()))
    }
}

/// The command line: a floating pill with a prompt, the typed command, a
/// completion hint and the key that takes it.
#[derive(IntoElement)]
pub struct CommandLine {
    input: Entity<TextInput>,
    prompt: SharedString,
    shown: f32,
    completion_key: Option<SharedString>,
}

impl CommandLine {
    /// A command line around `input` with a `:` prompt.
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input, prompt: ":".into(), shown: 1.0, completion_key: Some("tab".into()) }
    }

    /// Sets the prompt shown before the text.
    pub fn prompt(mut self, prompt: impl Into<SharedString>) -> Self {
        self.prompt = prompt.into();
        self
    }

    /// How far the pill has appeared, from 0 to 1: the owner animates it in and
    /// out. Values above 1 (an overshooting curve) lift it a little further.
    pub fn shown(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }

    /// Sets the key named at the right end as the one that takes the completion,
    /// or hides the hint.
    pub fn completion_key(mut self, key: Option<SharedString>) -> Self {
        self.completion_key = key;
        self
    }
}

impl RenderOnce for CommandLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let opacity = self.shown.clamp(0.0, 1.0);
        // The pill rises a few pixels into place as it appears.
        let lift = (1.0 - self.shown) * 14.0;
        div().pt(px(lift.max(0.0))).mt(px(lift.min(0.0))).opacity(opacity).child(
            div()
                .h(px(38.0))
                .min_w(px(340.0))
                .max_w(px(560.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(16.0))
                .rounded_full()
                // Nearly opaque: nothing blurs the covers under the pill.
                .bg(Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.16))
                .shadow(theme::drop_shadow(18.0, 40.0, -12.0, 0.8))
                // Clicks on the pill do not reach what it floats over.
                .occlude()
                .text_size(px(text::BODY.size))
                .line_height(px(text::BODY.line))
                .text_color(palette.text)
                .child(div().flex_none().text_color(palette.accent).child(self.prompt))
                .child(div().flex_1().min_w_0().child(self.input))
                .when_some(self.completion_key, |pill, key| pill.child(div().pl(px(14.0)).child(Kbd::new(key).bare()))),
        )
    }
}
