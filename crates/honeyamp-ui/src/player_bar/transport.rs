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

type Handler = Rc<dyn Fn(PlayerBarEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(super) struct Compact {
    pub playing: bool,
    pub palette: Palette,
    pub on_event: Handler,
}

impl RenderOnce for Compact {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut control = |id, glyph, event| {
            let on_event = self.on_event.clone();
            button(id, glyph, true, &self.palette, window, cx)
                .on_click(move |_, window, cx| on_event(event, window, cx))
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
    hover: Tween,
    press: Tween,
    /// Negative shows Play, positive shows Pause. At zero the old glyph has
    /// faded away, so the two shapes never overlap, even on a reversal.
    toggle: Tween,
}

impl Feedback {
    fn new(glyph: Icon) -> Self {
        Self {
            hover: Tween::fixed(0.0),
            press: Tween::fixed(0.0),
            toggle: Tween::fixed(if glyph == Icon::Pause { 1.0 } else { -1.0 }),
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
        !self.hover.done(now) || !self.press.done(now) || !self.toggle.done(now)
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
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let state = window.use_keyed_state(id, cx, |_, _| Feedback::new(glyph));
    let now = Clock::global(cx).now();
    let (glyph, opacity) = state.update(cx, |feedback, cx| {
        // A release in another application may never reach this button.
        if !window.is_window_active() {
            feedback.press = Tween::fixed(0.0);
        }
        feedback.glyph(glyph, Clock::global(cx), now)
    });
    let feedback = state.read(cx);
    if feedback.animating(now) {
        crate::debug::animate(window, cx, "transport");
    }
    let play = matches!(glyph, Icon::Play | Icon::Pause);
    let pressed = feedback.press.value(now);
    let hover = feedback.hover.value(now).max(pressed);
    let (side, size, mut ink) = match (play, compact) {
        (true, false) => (54.0, 20.0, palette.ink),
        (true, true) => (44.0, 18.0, palette.ink),
        (false, false) => (32.0, 19.0, palette.text),
        (false, true) => (30.0, 18.0, palette.text_2),
    };
    ink.a *= opacity;
    let background = if play { mix(palette.text, palette.white(0.88), hover) } else { palette.white(0.09 * hover) };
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
        .when(play && !compact, |button| button.shadow(theme::glow(Rgba { a: 0.55, ..palette.accent }, 30.0, -2.0)))
        .opacity(1.0 - 0.15 * pressed)
        .cursor_pointer()
        .child(icon(glyph, size, ink))
        .on_hover(move |inside, _, cx| pointer(&over, Pointer::Hover(*inside), cx))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| pointer(&down, Pointer::Press, cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| pointer(&up, Pointer::Release, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| pointer(&state, Pointer::Release, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reversal_keeps_the_visible_glyph_and_its_opacity() {
        let clock = Clock::new();
        for seconds in [0.03, 0.09] {
            let mut feedback = Feedback::new(Icon::Play);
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
        let mut feedback = Feedback::new(Icon::Next);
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
        let mut feedback = Feedback::new(Icon::Pause);
        let now = Time(0.0);
        feedback.pointer(Pointer::Hover(true), &clock, now);
        feedback.pointer(Pointer::Press, &clock, now);
        assert_eq!(feedback.glyph(Icon::Play, &clock, now), (Icon::Play, 1.0));
        assert!(!feedback.animating(now));
    }
}
