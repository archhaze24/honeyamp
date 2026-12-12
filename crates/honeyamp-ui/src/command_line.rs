//! The search field of the main window's title bar, with how many things match and a
//! note of a corrected spelling: a frame around a [`TextInput`] that the owner keeps
//! and listens to. The `:` command line is the
//! [command palette](crate::command_palette).

use gpui::{App, Entity, Focusable, IntoElement, MouseButton, SharedString, Window, div, prelude::*, px};
use honeyamp_i18n::tr;

use crate::{
    controls::{Kbd, Tooltip, button_surface, palette},
    fades::LiveLabel,
    icon::{Icon, icon},
    motion::{Clock, Motion, Tween},
    text_input::{TextInput, TextInputEvent},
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

fn field_fade(id: &'static str, active: bool, window: &mut Window, cx: &mut App) -> f32 {
    let target = f32::from(active);
    let fade = window.use_keyed_state(id, cx, |_, _| Tween::fixed(target));
    fade.update(cx, |fade, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        if fade.target() != target {
            *fade = clock.tween_at(now, fade.value(now), target, Motion { seconds: 0.12, ..Motion::FADE });
        }
        if !fade.done(now) {
            crate::debug::animate(window, cx, "filter");
        }
        fade.value(now)
    })
}

impl RenderOnce for SearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let (focus, empty, selecting) = {
            let input = self.input.read(cx);
            (input.focus_handle(cx), input.text().is_empty(), input.selecting_with_mouse())
        };
        let focused = focus.is_focused(window);
        let focus_amount = field_fade("filter-focus", focused, window, cx);
        let clear_amount = field_fade("filter-filled", !empty, window, cx);
        let show_hint = !focused && empty;
        // Keep the text origin fixed as the magnifier becomes a clear button.
        let leading = div()
            .relative()
            .flex_none()
            .size(px(24.0))
            .when(clear_amount < 1.0, |slot| {
                slot.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(1.0 - clear_amount)
                        .child(icon(Icon::Search, 13.0, palette.text_3)),
                )
            })
            .when(!empty || clear_amount > 0.0, |slot| {
                let input = self.input.clone();
                let button = button_surface("filter-clear", palette.white(0.0), palette.white(0.12), window, cx)
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(clear_amount)
                    .child(icon(Icon::Close, 14.0, palette.text_2))
                    .when(!empty, |button| {
                        button
                            .when(!selecting, |button| button.tooltip(|_, cx| Tooltip::view(tr("ui-clear-filter"), cx)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| input.update(cx, |_, cx| cx.emit(TextInputEvent::Cancelled)))
                    });
                slot.child(button)
            });
        let correction = self.correction.filter(|_| !empty).map(|corrected| {
            div()
                .flex_none()
                .max_w(px(220.0))
                .truncate()
                .text_size(px(text::TINY.size))
                .line_height(px(text::TINY.line))
                .text_color(palette.text_3)
                .child(LiveLabel::new(
                    "filter-correction",
                    SharedString::from(honeyamp_i18n::format("ui-corrected", &[("query", corrected.as_ref().into())])),
                ))
        });
        let field = div()
            .w(px(self.width))
            .h(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .pl(px(6.0))
            .pr(px(12.0))
            .rounded_full()
            .bg(palette.white(0.09 + 0.05 * focus_amount))
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .text_color(palette.text)
            // The clear button handles its own click.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
            .child(leading)
            .child(div().flex_1().min_w_0().child(self.input))
            .when_some(self.count.filter(|_| !empty), |field, count| {
                field.child(
                    div()
                        .flex_none()
                        .text_size(px(text::TINY.size))
                        .line_height(px(text::TINY.line))
                        .text_color(palette.text_3)
                        .ml(px(5.0))
                        .child(LiveLabel::new("filter-count", count)),
                )
            })
            .when_some(self.key_hint.filter(|_| show_hint), |field, key| field.child(Kbd::new(key).bare()));
        div().flex().flex_none().items_center().gap(px(10.0)).children(correction).child(field)
    }
}
