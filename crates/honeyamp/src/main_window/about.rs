//! The About card: the icon, the name and version, the thanks to MusicBee and Poweramp
//! (the words of the README), and links to the project and its license. It lies over
//! the window in the app's own look, a card like the search popup tinted by the cover
//! that plays, and goes with Escape or a click beside it.

use std::sync::Arc;

use gpui::{
    App, Context, FontWeight, Global, RenderImage, Rgba, SharedString, Window, div, img, linear_color_stop,
    linear_gradient, prelude::*, px,
};
use honeyamp_ui::controls::Kbd;
use honeyamp_ui::icon::{Icon, icon};
use honeyamp_ui::images::{self, ImageStore};
use honeyamp_ui::motion::{Clock, Time};
use honeyamp_ui::theme::{self, Frame, radius, tabular, text};
use honeyamp_ui::tint::Palette;

use super::MainWindow;
use crate::log;

/// The app icon, as large as the card shows it at twice its size.
const ICON: &[u8] =
    include_bytes!("../../../../packaging/linux/icons/hicolor/256x256/apps/io.github.archhaze24.honeyamp.png");
/// How large the icon is drawn.
const ICON_SIZE: f32 = 96.0;
const CARD_WIDTH: f32 = 400.0;
/// How far below its place the card starts as it fades in.
const RISE: f32 = 6.0;

/// The thanks of the README, word for word.
const THANKS: &str = "honeyamp is heavily inspired by MusicBee and Poweramp. The name says it too: the bee and \
                      the amp. Huge thanks to their authors.";
const LINKS: [(&str, &str); 4] = [
    ("MusicBee", "https://getmusicbee.com/"),
    ("Poweramp", "https://powerampapp.com/"),
    ("honeyamp on GitHub", "https://github.com/archhaze24/honeyamp"),
    ("GPL-3.0-or-later", "https://github.com/archhaze24/honeyamp/blob/main/LICENSE"),
];

/// The decoded icon, made once.
struct AboutIcon(Option<Arc<RenderImage>>);

impl Global for AboutIcon {}

fn about_icon(cx: &mut App) -> Option<Arc<RenderImage>> {
    if let Some(icon) = cx.try_global::<AboutIcon>() {
        return icon.0.clone();
    }
    let decoded = crate::tray::decode_png(ICON)
        .inspect_err(|error| log::warn(format_args!("the app icon cannot be shown: {error}")))
        .ok()
        .and_then(|(rgba, width, height)| images::render_image(width, height, rgba));
    cx.set_global(AboutIcon(decoded.clone()));
    decoded
}

impl MainWindow {
    /// The About card over the window, while it shows.
    pub(super) fn about_element(
        &mut self,
        now: Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let shown = self.about_shown.value(now);
        if !self.about_shown.done(now) {
            honeyamp_ui::debug::animate(window, cx, "about card");
        }
        if shown <= 0.0 {
            return None;
        }
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let image = about_icon(cx);
        ImageStore::track_option(cx, image.as_ref());
        let rise = if Clock::global(cx).reduce_motion() { 0.0 } else { (1.0 - shown) * RISE };
        let closer = cx.entity();
        let card = card(image, &palette, &frame.display_font).mt(px(rise)).opacity(shown);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(palette.black(0.32 * shown))
                // A click beside the card closes it; the card keeps its own clicks.
                .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                    closer.update(cx, |this, cx| this.set_about(false, cx));
                })
                .child(card),
        )
    }
}

/// The card itself.
fn card(image: Option<Arc<RenderImage>>, palette: &Palette, display: &SharedString) -> gpui::Div {
    let surface = Rgba { a: 1.0, ..palette.overlay };
    let glow = div().absolute().top_0().left_0().right_0().h(px(190.0)).rounded_t(px(radius::BAR)).bg(linear_gradient(
        180.0,
        linear_color_stop(Rgba { a: 0.26, ..palette.light }, 0.0),
        linear_color_stop(Rgba { a: 0.0, ..palette.light }, 1.0),
    ));
    let link = |index: usize, (label, url): (&'static str, &'static str)| {
        let hover = palette.white(0.14);
        div()
            .id(("about-link", index))
            .h(px(24.0))
            .px(px(10.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .rounded_full()
            .bg(palette.white(0.07))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .text_color(palette.text_2)
            .on_click(move |_, _, cx| cx.open_url(url))
            .child(label)
            .child(icon(Icon::Link, 10.0, palette.text_3))
    };
    let row = |range: std::ops::Range<usize>| {
        div().flex().flex_wrap().justify_center().gap(px(8.0)).children(range.map(|index| link(index, LINKS[index])))
    };
    div()
        .occlude()
        .relative()
        .w(px(CARD_WIDTH))
        .max_w_full()
        .flex()
        .flex_col()
        .items_center()
        .px(px(32.0))
        .pt(px(32.0))
        .pb(px(22.0))
        .rounded(px(radius::BAR))
        .bg(surface)
        .border_1()
        .border_color(palette.white(0.14))
        .shadow(theme::drop_shadow(20.0, 26.0, -6.0, 0.5))
        .text_color(palette.text)
        .child(glow)
        .child(
            div()
                .size(px(ICON_SIZE))
                .flex_none()
                .when_some(image, |frame, image| frame.child(img(image).size(px(ICON_SIZE)))),
        )
        .child(
            div()
                .mt(px(14.0))
                .font_family(display.clone())
                .font_weight(FontWeight::BOLD)
                .text_size(px(30.0))
                .line_height(px(36.0))
                .child("honeyamp"),
        )
        .child(
            div()
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .font_features(tabular())
                .text_color(palette.text_3)
                .child(SharedString::from(format!("Version {}", env!("CARGO_PKG_VERSION")))),
        )
        .child(
            div()
                .mt(px(10.0))
                .text_size(px(text::BODY.size))
                .line_height(px(text::BODY.line))
                .text_color(palette.text_2)
                .child("An album-centric, keyboard-first music player"),
        )
        .child(
            div()
                .mt(px(18.0))
                .text_center()
                .text_size(px(text::SMALL.size))
                .line_height(px(18.0))
                .text_color(palette.text_3)
                .child(THANKS),
        )
        .child(row(0..2).mt(px(10.0)))
        .child(div().mt(px(18.0)).w_full().h(px(1.0)).bg(palette.white(0.08)))
        .child(row(2..4).mt(px(16.0)))
        .child(
            div()
                .mt(px(18.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(text::TINY.size))
                .text_color(palette.text_4)
                .child(Kbd::new("esc"))
                .child("Close"),
        )
}
