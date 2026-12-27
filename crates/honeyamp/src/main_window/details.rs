//! The full playing title, anchored to the player bar.
use gpui::{Context, ScrollHandle, Window, div, prelude::*, px};
use honeyamp_ui::fades::ChangingLabel;
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::theme::size as sizes;

use super::MainWindow;

pub(super) struct Details {
    shown: Tween,
    scroll: ScrollHandle,
    lines: [ChangingLabel; 3],
}

impl Default for Details {
    fn default() -> Self {
        Self { shown: Tween::fixed(0.0), scroll: ScrollHandle::new(), lines: Default::default() }
    }
}

impl Details {
    pub(super) fn open(&self) -> bool {
        self.shown.target() > 0.0
    }

    pub(super) fn reset_scroll(&mut self) {
        self.scroll.set_offset(Default::default());
    }
}

impl MainWindow {
    pub(super) fn set_details(&mut self, open: bool, cx: &mut Context<Self>) {
        if open == self.details.open() || open && (self.about || self.confirming()) {
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        let (target, motion) = if open {
            self.details.reset_scroll();
            if self.details.shown.done(now) {
                self.details.lines = Default::default();
            }
            (1.0, Motion::CARD_SHOW)
        } else {
            (0.0, Motion::CARD_HIDE)
        };
        self.details.shown = clock.tween_at(now, self.details.shown.value(now), target, motion);
        cx.notify();
    }

    pub(super) fn playing_details_element(
        &mut self,
        now: Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        use honeyamp_ui::theme::{self, Frame, text};

        if !self.details.open() && self.details.shown.done(now) {
            return None;
        }
        let track = self.player_bar.read(cx).track()?;
        let clock = Clock::global(cx);
        let shown = self.details.shown.value(now);
        let fade = honeyamp_ui::fades::CardFade::new(shown);
        let rise = if clock.reduce_motion() { 0.0 } else { (1.0 - shown) * 12.0 };
        let lines = &mut self.details.lines;
        for (line, value) in lines.iter_mut().zip([&track.title, &track.artist, &track.album]) {
            line.set(value.clone(), clock);
        }
        if !self.details.shown.done(now) || lines.iter().any(|line| line.is_animating(now)) {
            honeyamp_ui::debug::animate(window, cx, "playing details");
        }
        let [title, artist, album] = lines.each_ref().map(|line| line.element(now));
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let size = window.viewport_size();
        let bottom = sizes::PLAYER_BAR + self.share_room.value(now);
        Some(
            div()
                .id("full-playing-title")
                .absolute()
                .left(px(18.0))
                .bottom(px(bottom + 14.0 - rise))
                .w((size.width - px(36.0)).min(px(480.0)).max(px(0.0)))
                .max_h((size.height - px(bottom + 62.0)).max(px(0.0)))
                .overflow_y_scroll()
                .track_scroll(&self.details.scroll)
                .opacity(fade.surface)
                .when(self.details.open(), |card| {
                    card.occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.set_details(false, cx);
                    }))
                })
                .flex()
                .flex_col()
                .gap(px(4.0))
                .p(px(14.0))
                .rounded(px(theme::radius::ROW))
                .bg(gpui::Rgba { a: 1.0, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(6.0, 14.0, -3.0, 0.6))
                .font_family(frame.font)
                .text_size(px(text::BODY.size))
                .line_height(px(text::BODY.line))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(palette.text)
                        .opacity(fade.content)
                        .child(title),
                )
                .child(div().text_color(palette.text_2).opacity(fade.content).child(artist))
                .child(div().text_color(palette.text_3).opacity(fade.content).child(album)),
        )
    }
}
