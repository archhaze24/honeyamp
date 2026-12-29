//! Shared frame for the Settings card and the separate Sound window.

use gpui::{Div, FontWeight, Rgba, Stateful, div, prelude::*, px, rgb};
use honeyamp_ui::{
    theme,
    tint::{Palette, mix},
};

pub(crate) const INK: u32 = 0xfbf7f4;
pub(crate) const DIM: u32 = 0xb8b5b1;
pub(crate) const DIALOG: u32 = 0x262527;

pub(crate) fn white(a: f32) -> Rgba {
    Rgba { a, ..rgb(0xffffff) }
}

pub(crate) fn card() -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .rounded(px(theme::radius::CARD))
        .border_1()
        .border_color(white(0.19))
        .bg(rgb(0x1b1b1d))
        .shadow(theme::drop_shadow(12.0, 50.0, 0.0, 0.72))
}

pub(crate) fn header() -> Div {
    div().flex().items_center().relative().flex_none().h(px(44.0)).pl(px(18.0)).border_b_1().border_color(white(0.09))
}

pub(crate) fn toggle(track: Stateful<Div>, palette: Palette, on: f32) -> Stateful<Div> {
    track
        .flex_none()
        .relative()
        .w(px(34.0))
        .h(px(20.0))
        .rounded_full()
        .bg(mix(rgb(0x555459), palette.accent, on))
        .child(div().absolute().top(px(2.0)).left(px(2.0 + 14.0 * on)).size(px(16.0)).rounded_full().bg(mix(
            rgb(0xffffff),
            palette.ink,
            on,
        )))
}

pub(crate) fn key_hint(key: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(21.0))
        .h(px(21.0))
        .rounded(px(5.0))
        .bg(white(0.06))
        .border_1()
        .border_color(white(0.12))
        .text_color(rgb(DIM))
        .text_size(px(12.0))
        .child(key)
}

pub(crate) fn title(text: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text)
}
