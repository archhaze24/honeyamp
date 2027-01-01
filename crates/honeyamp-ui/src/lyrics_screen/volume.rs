//! Keep the waveform still while the compact volume control opens above it.

use gpui::{Context, Div, MouseButton, Rgba, Window, div, prelude::*, px};
use honeyamp_i18n::tr;

use super::LyricsScreen;
use crate::{
    controls::Tooltip,
    fades::Reveal,
    motion::{Clock, Motion, Time, Tween},
    player_bar::{VolumeHost, VolumeSlider},
    theme::{self, Frame},
};

const COMPACT_BELOW: f32 = 824.0;
const INLINE_WIDTH: f32 = 85.0;

pub(super) struct ScreenVolume {
    slider: VolumeSlider,
    available: bool,
    inline: Reveal,
    popup: Tween,
}

impl ScreenVolume {
    pub(super) fn new() -> Self {
        Self { slider: VolumeSlider::new(), available: true, inline: Reveal::new(true), popup: Tween::fixed(0.0) }
    }

    pub(super) fn reset_layout(&mut self, width: f32) {
        self.inline = Reveal::new(width >= COMPACT_BELOW);
    }

    fn compact(&self) -> bool {
        !self.inline.wanted()
    }

    fn open(&self) -> bool {
        self.popup.target() > 0.0
    }

    fn active(&self) -> bool {
        self.available && (!self.compact() || self.open())
    }

    fn set_open(&mut self, open: bool, clock: &Clock, now: Time) -> bool {
        if !self.compact() || !self.available || self.open() == open {
            return false;
        }
        let motion = if open { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
        self.popup = clock.tween_at(now, self.popup.value(now), f32::from(open), motion);
        if !open {
            self.slider.finish(clock);
        }
        true
    }

    pub(super) fn cancel(&mut self, clock: &Clock) -> bool {
        let changed = self.slider.finish(clock) || self.open() || !self.popup.done(clock.now());
        self.popup = Tween::fixed(0.0);
        changed
    }

    fn layout(&mut self, compact: bool, available: bool, clock: &Clock) {
        if self.compact() != compact || self.available != available {
            // A release over the old slider must not change the new one.
            self.cancel(clock);
            if available && self.available {
                self.inline.set(!compact, clock);
            } else {
                self.inline = Reveal::new(!compact);
            }
            self.available = available;
        }
    }
}

impl VolumeHost for LyricsScreen {
    fn volume(&self) -> &VolumeSlider {
        &self.volume.slider
    }

    fn active_volume(&mut self) -> Option<&mut VolumeSlider> {
        (!self.layout_frozen && self.volume.active()).then_some(&mut self.volume.slider)
    }
}

impl LyricsScreen {
    /// Show the same output level as the player bar.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        if self.volume.slider.report(volume, Clock::global(cx)) {
            cx.notify();
        }
    }

    /// Keep the saved volume visible while the output is muted.
    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        if self.volume.slider.set_muted(muted, Clock::global(cx)) {
            cx.notify();
        }
    }

    /// Hide the controls when a connected device cannot adjust volume.
    pub fn set_volume_available(&mut self, available: bool, cx: &mut Context<Self>) {
        if self.volume.available != available {
            self.volume.layout(self.volume.compact(), available, Clock::global(cx));
            cx.notify();
        }
    }

    fn set_volume_popup(&mut self, open: bool, cx: &mut Context<Self>) -> bool {
        let clock = Clock::global(cx);
        if self.layout_frozen || !self.volume.set_open(open, clock, clock.now()) {
            return false;
        }
        cx.notify();
        true
    }

    /// Escape dismisses the compact volume control before leaving lyrics.
    pub fn collapse_volume(&mut self, cx: &mut Context<Self>) -> bool {
        self.set_volume_popup(false, cx)
    }

    pub(super) fn cancel_volume_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.volume.slider.finish(Clock::global(cx)) {
            return false;
        }
        if !self.collapse_volume(cx) {
            cx.notify();
        }
        true
    }

    pub(super) fn volume_control(
        &mut self,
        width: f32,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        self.volume.layout(width < COMPACT_BELOW, self.volume.available, Clock::global(cx));
        if !self.volume.available {
            return None;
        }
        let inline = self.volume.inline;
        if inline.is_animating(frame.now) {
            crate::debug::animate(window, cx, "lyrics volume");
        }
        // Keep the time labels in view if a single resize jumps straight to a narrow window.
        let space = (INLINE_WIDTH * inline.room(frame.now)).min((width - 400.0).max(0.0));
        let opacity = inline.opacity(frame.now);
        if !self.volume.compact() {
            return Some(self.volume.slider.controls("lyrics-mute", space, opacity, frame, window, cx));
        }
        let open = self.volume.open();
        let alpha = self.volume.popup.value(frame.now);
        let palette = frame.palette;
        if !self.volume.popup.done(frame.now) {
            crate::debug::animate(window, cx, "lyrics volume");
        }
        let speaker = self
            .volume
            .slider
            .speaker("lyrics-volume", frame, window, cx)
            .when(!open, |button| button.tooltip(|_, cx| Tooltip::view(tr("card-volume"), cx)))
            .when(open, |button| button.bg(palette.white(0.12)))
            // The outside listener also runs on this press. Both use the same frame's state.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.set_volume_popup(!open, cx);
                }),
            );
        let mut slot = div().relative().flex_none().child(speaker);
        if alpha > 0.0 {
            let popup = div()
                .absolute()
                .right_0()
                .bottom(px(popup_bottom(alpha, Clock::global(cx))))
                .opacity(alpha)
                .rounded(px(12.0))
                .bg(Rgba { a: 0.97, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(8.0, 20.0, -6.0, 0.7))
                .p(px(6.0))
                .pr(px(14.0))
                .when(open, |popup| {
                    popup.occlude().on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.collapse_volume(cx);
                    }))
                })
                .child(self.volume.slider.controls("lyrics-popup-mute", 113.0, 1.0, frame, window, cx));
            slot = slot.child(popup);
        }
        if space > 0.0 {
            let track = self.volume.slider.track(space, opacity, false, frame, window, cx);
            slot = div().flex_none().flex().items_center().child(slot).child(div().w(px(space)).children(track));
        }
        Some(slot)
    }
}

fn popup_bottom(alpha: f32, clock: &Clock) -> f32 {
    if clock.reduce_motion() { 36.0 } else { 30.0 + 6.0 * alpha }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_uses_the_window_width_and_resizes_fade_without_stale_input() {
        for reduced in [false, true] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduced);
            let mut volume = ScreenVolume::new();
            volume.reset_layout(COMPACT_BELOW - 1.0);
            assert!(volume.inline.is_closed(clock.now()));
            assert!(!volume.active());
            volume.reset_layout(COMPACT_BELOW);
            assert_eq!(volume.inline.opacity(clock.now()), 1.0);
            assert!(!volume.inline.is_animating(clock.now()));

            volume.layout(true, true, &clock);
            assert!(!volume.active());
            let half = clock.now().after(Motion::FADE.seconds * 0.5);
            let alpha = volume.inline.opacity(half);
            assert!(alpha > 0.0 && alpha < 1.0);
            if !reduced {
                assert_eq!(volume.inline.room(half), 1.0);
                let closing = half.after((Motion::FADE.seconds + Motion::SIDEBAR.seconds) * 0.5);
                assert_eq!(volume.inline.opacity(closing), 0.0);
                assert!((0.0..1.0).contains(&volume.inline.room(closing)));
            }
            assert!(volume.inline.is_closed(half.after(1.0)));
            assert!(!volume.inline.is_animating(half.after(1.0)));

            volume.reset_layout(COMPACT_BELOW - 1.0);
            volume.layout(false, true, &clock);
            let start = clock.now();
            let delay = if reduced { 0.0 } else { Motion::SIDEBAR.seconds };
            let mid = start.after(delay + Motion::FADE.seconds * 0.5);
            assert_eq!(volume.inline.room(mid), 1.0);
            assert!(volume.inline.opacity(mid) > 0.0 && volume.inline.opacity(mid) < 1.0);
            assert_eq!(volume.inline.opacity(start.after(1.0)), 1.0);
            assert!(!volume.inline.is_animating(start.after(1.0)));
        }
    }

    #[test]
    fn compact_volume_reverses_in_place_and_releases_input_on_escape() {
        let clock = Clock::new();
        let start = Time(0.0);
        let mut volume = ScreenVolume::new();
        volume.layout(true, true, &clock);
        assert!(!volume.active());
        assert!(volume.set_open(true, &clock, start));
        assert!(volume.active());
        let now = start.after(Motion::POPUP_SHOW.seconds * 0.5);
        let alpha = volume.popup.value(now);
        assert!(alpha > 0.0 && alpha < 1.0);
        assert!(volume.set_open(false, &clock, now));
        assert!(!volume.active());
        assert_eq!(volume.popup.value(now), alpha);
        assert!(!volume.set_open(false, &clock, now));
        let later = now.after(Motion::POPUP_HIDE.seconds * 0.5);
        let fading = volume.popup.value(later);
        assert!(fading < alpha);
        assert!(volume.set_open(true, &clock, later));
        assert_eq!(volume.popup.value(later), fading);
        assert_eq!(volume.popup.value(later.after(1.0)), 1.0);
    }

    #[test]
    fn reduced_motion_keeps_the_fade_in_place() {
        let mut clock = Clock::new();
        assert!(popup_bottom(0.25, &clock) < popup_bottom(0.75, &clock));
        clock.set_reduce_motion(true);
        let mut volume = ScreenVolume::new();
        volume.layout(true, true, &clock);
        let start = Time(0.0);
        volume.set_open(true, &clock, start);
        let midway = volume.popup.value(start.after(Motion::POPUP_SHOW.seconds * 0.5));
        assert!(midway > 0.0 && midway < 1.0);
        assert_eq!(popup_bottom(midway, &clock), popup_bottom(1.0, &clock));
    }

    #[test]
    fn resizing_or_losing_device_volume_forgets_the_popup_but_preserves_mute() {
        let clock = Clock::new();
        for (compact, available) in [(false, true), (true, false)] {
            let mut volume = ScreenVolume::new();
            volume.slider.set_muted(true, &clock);
            volume.layout(true, true, &clock);
            assert!(volume.set_open(true, &clock, clock.now()));
            volume.layout(compact, available, &clock);
            assert_eq!(volume.active(), available);
            assert!(!volume.set_open(true, &clock, clock.now()));
            volume.layout(true, true, &clock);
            assert!(!volume.open());
            assert!(!volume.active());
            assert_eq!(volume.popup, Tween::fixed(0.0));
            assert!(volume.slider.muted());
        }
    }
}
