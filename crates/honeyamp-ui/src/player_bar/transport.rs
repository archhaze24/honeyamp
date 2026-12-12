//! Pointer feedback and play/pause transitions shared by both transport sizes.

use std::rc::Rc;

use gpui::{App, Div, Entity, MouseButton, Rgba, Stateful, Window, div, prelude::*, px};

use super::PlayerBarEvent;
use crate::{
    icon::{Icon, icon},
    motion::{Clock, Easing, Motion, Time, Tween},
    theme,
    tint::{Palette, mix},
};

/// Which buttons have an action in the current queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransportAvailability {
    /// Play or pause a queued song.
    pub play: bool,
    /// Restart or go back to an earlier song.
    pub previous: bool,
    /// Advance, finish the queue, or automatically continue it.
    pub next: bool,
}

impl TransportAvailability {
    pub(crate) const ALL: Self = Self { play: true, previous: true, next: true };

    pub(super) fn allows(self, glyph: Icon) -> bool {
        match glyph {
            Icon::Previous => self.previous,
            Icon::Next => self.next,
            _ => self.play,
        }
    }
}

type Handler = Rc<dyn Fn(PlayerBarEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(super) struct Compact {
    pub playing: bool,
    pub available: TransportAvailability,
    pub palette: Palette,
    pub on_event: Handler,
}

impl RenderOnce for Compact {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut control = |id, glyph, event| {
            let on_event = self.on_event.clone();
            let enabled = self.available.allows(glyph);
            button(id, glyph, true, enabled, &self.palette, window, cx)
                .when(enabled, |button| button.on_click(move |_, window, cx| on_event(event, window, cx)))
        };
        let toggle = if self.playing { Icon::Pause } else { Icon::Play };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .child(control("row-previous", Icon::Previous, PlayerBarEvent::Previous))
            .child(control("row-play-pause", toggle, PlayerBarEvent::PlayPause))
            .child(control("row-next", Icon::Next, PlayerBarEvent::Next))
    }
}

enum Pointer {
    Hover(bool),
    Press,
    Release,
}

struct Feedback {
    enabled: Tween,
    hover: Tween,
    press: Tween,
    /// Negative shows Play, positive shows Pause. At zero the old glyph has
    /// faded away, so the two shapes never overlap, even on a reversal.
    toggle: Tween,
}

impl Feedback {
    fn new(glyph: Icon, enabled: bool) -> Self {
        Self {
            enabled: Tween::fixed(f32::from(enabled)),
            hover: Tween::fixed(0.0),
            press: Tween::fixed(0.0),
            toggle: Tween::fixed(if glyph == Icon::Pause { 1.0 } else { -1.0 }),
        }
    }

    fn set_enabled(&mut self, enabled: bool, clock: &Clock, now: Time) {
        let target = f32::from(enabled);
        if self.enabled.target() != target {
            self.enabled = clock.tween_at(now, self.enabled.value(now), target, Motion::FADE);
            if !enabled {
                self.pointer(Pointer::Hover(false), clock, now);
                self.pointer(Pointer::Release, clock, now);
            }
        }
    }

    fn pointer(&mut self, event: Pointer, clock: &Clock, now: Time) -> bool {
        let (tween, target, seconds) = match event {
            Pointer::Hover(inside) => (&mut self.hover, f32::from(inside), if inside { 0.09 } else { 0.14 }),
            Pointer::Press => (&mut self.press, 1.0, 0.055),
            Pointer::Release => (&mut self.press, 0.0, 0.11),
        };
        if tween.target() == target {
            return false;
        }
        let motion = Motion { seconds, moves: true, ..Motion::POPUP_SHOW };
        *tween = clock.tween_at(now, tween.value(now), target, motion);
        true
    }

    fn glyph(&mut self, glyph: Icon, clock: &Clock, now: Time) -> (Icon, f32) {
        let target = match glyph {
            Icon::Play => -1.0,
            Icon::Pause => 1.0,
            _ => return (glyph, 1.0),
        };
        if self.toggle.target() != target {
            let from = self.toggle.value(now);
            let motion = Motion { seconds: (target - from).abs() * 0.065, easing: Easing::Linear, moves: true };
            self.toggle = clock.tween_at(now, from, target, motion);
        }
        let phase = self.toggle.value(now);
        (if phase < 0.0 { Icon::Play } else { Icon::Pause }, Easing::OutCubic.apply(phase.abs()))
    }

    fn animating(&self, now: Time) -> bool {
        !self.enabled.done(now) || !self.hover.done(now) || !self.press.done(now) || !self.toggle.done(now)
    }
}

fn pointer(state: &Entity<Feedback>, event: Pointer, cx: &mut App) {
    state.update(cx, |feedback, cx| {
        let clock = Clock::global(cx);
        if feedback.pointer(event, clock, clock.now()) {
            cx.notify();
        }
    });
}

pub(super) fn button(
    id: &'static str,
    glyph: Icon,
    compact: bool,
    enabled: bool,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let state = window.use_keyed_state(id, cx, |_, _| Feedback::new(glyph, enabled));
    let now = Clock::global(cx).now();
    let (glyph, opacity) = state.update(cx, |feedback, cx| {
        // A release in another application may never reach this button.
        if !window.is_window_active() {
            feedback.press = Tween::fixed(0.0);
        }
        feedback.set_enabled(enabled, Clock::global(cx), now);
        feedback.glyph(glyph, Clock::global(cx), now)
    });
    let feedback = state.read(cx);
    if feedback.animating(now) {
        crate::debug::animate(window, cx, "transport");
    }
    let play = matches!(glyph, Icon::Play | Icon::Pause);
    let active = feedback.enabled.value(now);
    let pressed = feedback.press.value(now);
    let hover = feedback.hover.value(now).max(pressed);
    let (side, size, mut ink) = match (play, compact) {
        (true, false) => (54.0, 20.0, palette.ink),
        (true, true) => (44.0, 18.0, palette.ink),
        (false, false) => (32.0, 19.0, palette.text),
        (false, true) => (30.0, 18.0, palette.text_2),
    };
    ink.a *= opacity;
    // Fade the disc independently so the dark play symbol stays legible.
    let mut background = if play { mix(palette.text, palette.white(0.88), hover) } else { palette.white(0.09 * hover) };
    let strength = 0.32 + 0.68 * active;
    if play {
        background.a *= strength;
    } else {
        ink.a *= strength;
    }
    let over = state.clone();
    let down = state.clone();
    let up = state.clone();
    div()
        .id(id)
        .size(px(side))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(background)
        .when(play && !compact, |button| {
            button.shadow(theme::glow(Rgba { a: 0.55 * active, ..palette.accent }, 30.0, -2.0))
        })
        .opacity(1.0 - 0.15 * pressed)
        .child(icon(glyph, size, ink))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .on_hover(move |inside, _, cx| pointer(&over, Pointer::Hover(*inside), cx))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| pointer(&down, Pointer::Press, cx))
                .on_mouse_up(MouseButton::Left, move |_, _, cx| pointer(&up, Pointer::Release, cx))
                .on_mouse_up_out(MouseButton::Left, move |_, _, cx| pointer(&state, Pointer::Release, cx))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_transport_releases_a_pressed_button_and_can_reverse_in_place() {
        let clock = Clock::new();
        let start = Time(0.0);
        let mut feedback = Feedback::new(Icon::Next, true);
        feedback.pointer(Pointer::Hover(true), &clock, start);
        feedback.pointer(Pointer::Press, &clock, start);
        let now = start.after(0.2);
        feedback.set_enabled(false, &clock, now);
        assert_eq!(feedback.press.target(), 0.0);
        assert_eq!(feedback.hover.target(), 0.0);
        let half = now.after(Motion::FADE.seconds / 2.0);
        let before = feedback.enabled.value(half);
        assert!(before > 0.0 && before < 1.0);
        feedback.set_enabled(true, &clock, half);
        assert_eq!(feedback.enabled.value(half), before);
        assert_eq!(feedback.enabled.value(half.after(1.0)), 1.0);
    }

    #[test]
    fn a_reversal_keeps_the_visible_glyph_and_its_opacity() {
        let clock = Clock::new();
        for seconds in [0.03, 0.09] {
            let mut feedback = Feedback::new(Icon::Play, true);
            let start = Time(0.0);
            assert_eq!(feedback.glyph(Icon::Pause, &clock, start), (Icon::Play, 1.0));
            let now = start.after(seconds);
            let before = feedback.glyph(Icon::Pause, &clock, now);
            assert!(before.1 > 0.0 && before.1 < 1.0);
            assert_eq!(feedback.glyph(Icon::Play, &clock, now), before);
            let end = now.after(0.14);
            assert_eq!(feedback.glyph(Icon::Play, &clock, end), (Icon::Play, 1.0));
            assert!(!feedback.animating(end));
        }
    }

    #[test]
    fn a_short_press_releases_from_the_drawn_level() {
        let mut feedback = Feedback::new(Icon::Next, true);
        let clock = Clock::new();
        let now = Time(0.0);
        assert!(feedback.pointer(Pointer::Press, &clock, now));
        let up = now.after(0.02);
        let level = feedback.press.value(up);
        assert!(level > 0.0 && level < 1.0);
        assert!(feedback.pointer(Pointer::Release, &clock, up));
        assert_eq!(feedback.press.value(up), level);
        assert!(!feedback.pointer(Pointer::Release, &clock, up));
        assert!(!feedback.animating(up.after(0.12)));
    }

    #[test]
    fn reduced_motion_shows_the_target_immediately() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut feedback = Feedback::new(Icon::Pause, true);
        let now = Time(0.0);
        feedback.pointer(Pointer::Hover(true), &clock, now);
        feedback.pointer(Pointer::Press, &clock, now);
        assert_eq!(feedback.glyph(Icon::Play, &clock, now), (Icon::Play, 1.0));
        assert!(!feedback.animating(now));
    }
}
