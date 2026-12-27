//! Pointer feedback and play/pause transitions shared by both transport sizes.

use std::{cell::Cell, rc::Rc};

use gpui::{App, Div, Entity, MouseButton, PathBuilder, Rgba, Stateful, Window, canvas, div, point, prelude::*, px};

use super::PlayerBarEvent;
use crate::{
    icon::{Icon, icon},
    lyrics_visual::{Bands, MusicLight},
    motion::{Clock, Easing, Motion, Time, Tween, lerp},
    power, spectrum, theme,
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
pub(crate) struct Compact {
    pub playing: bool,
    pub available: TransportAvailability,
    pub palette: Palette,
    pub on_event: Handler,
    pub layout: RowLayout,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RowLayout {
    amount: f32,
    skip: f32,
}

impl RowLayout {
    pub const COMPACT: Self = Self { amount: 1.0, skip: 40.0 };
    const BAR: Self = Self { amount: 0.0, skip: 40.0 };
    pub const BAR_PLAY: f32 = 54.0;
    const ROW_PLAY: f32 = 44.0;

    pub fn width(self) -> f32 {
        self.skip * 2.0 + self.play()
    }

    fn play(self) -> f32 {
        lerp(Self::BAR_PLAY, Self::ROW_PLAY, self.amount)
    }

    fn moving(width: f32, amount: f32) -> Self {
        let start = ((width - Self::BAR_PLAY) / 2.0).clamp(0.0, 40.0);
        Self { amount, skip: lerp(start, Self::COMPACT.skip, amount) }
    }
}

impl Compact {
    /// The bar lays out before this layer, so a resize during the transition
    /// uses the new button positions in the same frame.
    pub fn moving(
        mut self,
        origin: Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
        target: gpui::Point<gpui::Pixels>,
        amount: f32,
    ) -> impl IntoElement {
        crate::sized::sized(move |bounds, _, _| {
            let at = if let Some(bar) = origin.get() {
                let from = bar.center() - bounds.origin;
                self.layout = RowLayout::moving(f32::from(bar.size.width), amount);
                from + (target - from) * amount
            } else {
                target
            };
            let left = at.x - px(self.layout.width() / 2.0);
            let top = at.y - px(self.layout.play() / 2.0);
            div().size_full().child(div().absolute().left(left).top(top).child(self)).into_any_element()
        })
        .absolute()
        .inset_0()
    }
}

impl RenderOnce for Compact {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut control = |id, glyph, event| {
            let on_event = self.on_event.clone();
            let enabled = self.available.allows(glyph);
            button(id, glyph, Style::Row(self.layout), enabled, &self.palette, window, cx)
                .when(enabled, |button| button.on_click(move |_, window, cx| on_event(event, window, cx)))
        };
        let toggle = if self.playing { Icon::Pause } else { Icon::Play };
        let room = self.layout.skip;
        let opacity = ((room - 32.0) / 8.0).clamp(0.0, 1.0);
        let slot = || div().flex().flex_none().w(px(room)).opacity(opacity);
        div()
            .flex()
            .flex_none()
            .items_center()
            .child(slot().when(opacity > 0.0, |row| {
                row.child(control("row-previous", Icon::Previous, PlayerBarEvent::Previous))
            }))
            .child(control("row-play-pause", toggle, PlayerBarEvent::PlayPause))
            .child(
                slot()
                    .justify_end()
                    .when(opacity > 0.0, |row| row.child(control("row-next", Icon::Next, PlayerBarEvent::Next))),
            )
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
    /// Progress from a single triangle to two pause bars.
    toggle: Tween,
}

impl Feedback {
    fn new(glyph: Icon, enabled: bool) -> Self {
        Self {
            enabled: Tween::fixed(f32::from(enabled)),
            hover: Tween::fixed(0.0),
            press: Tween::fixed(0.0),
            toggle: Tween::fixed(f32::from(glyph == Icon::Pause)),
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

    fn progress(&mut self, glyph: Icon, clock: &Clock, now: Time) -> f32 {
        let target = f32::from(glyph == Icon::Pause);
        if self.toggle.target() != target {
            self.toggle = transition(self.toggle.value(now), target, clock, now);
        }
        self.toggle.value(now)
    }

    fn animating(&self, now: Time) -> bool {
        !self.enabled.done(now) || !self.hover.done(now) || !self.press.done(now) || !self.toggle.done(now)
    }
}

pub(super) fn transition(from: f32, target: f32, clock: &Clock, now: Time) -> Tween {
    let motion = Motion { seconds: (target - from).abs() * 0.19, easing: Easing::InOutCubic, moves: true };
    clock.tween_at(now, from, target, motion)
}

fn play_symbol(progress: f32, size: f32, ink: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |x, y| bounds.origin + point(px(x * size / 16.0), px(y * size / 16.0));
            let lerp = |a: f32, b: f32| a + (b - a) * progress;
            // Each half of the triangle grows into a bar. At rest draw a single
            // contour so antialiasing cannot leave a hairline down the middle.
            let mut path = PathBuilder::fill();
            let mut half = |left, top, right, tip| {
                path.move_to(at(left, top));
                path.line_to(at(right, tip));
                path.line_to(at(right, 16.0 - tip));
                path.line_to(at(left, 16.0 - top));
                path.close();
            };
            if progress == 0.0 {
                half(4.0, 2.4, 13.6, 8.0);
            } else {
                let edge = lerp(4.733333, 2.6);
                half(lerp(4.0, 3.4), lerp(2.4, 2.6), lerp(8.0, 6.6), edge);
                half(lerp(8.0, 9.4), edge, lerp(13.6, 12.6), lerp(8.0, 2.6));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, ink);
            }
        },
    )
    .size(px(size))
}

fn pointer(state: &Entity<Feedback>, event: Pointer, cx: &mut App) {
    state.update(cx, |feedback, cx| {
        let clock = Clock::global(cx);
        if feedback.pointer(event, clock, clock.now()) {
            cx.notify();
        }
    });
}

/// The button records its position during layout. Paint the moving light
/// behind the cached player bar without rebuilding the controls on each beat.
#[derive(Default)]
pub(super) struct PlayGlow {
    tick: power::PlayingTick,
    disc: Cell<Option<(gpui::Bounds<gpui::Pixels>, Rgba)>>,
    last: Cell<Option<Time>>,
    light: Cell<MusicLight>,
}

impl PlayGlow {
    pub(super) fn layer(self: &Rc<Self>) -> impl IntoElement + use<> {
        let glow = self.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                let clock = Clock::global(cx);
                let Some((bounds, mut tint)) = glow.disc.get().filter(|_| !clock.reduce_motion() && !power::still(cx))
                else {
                    glow.last.set(None);
                    glow.light.set(MusicLight::default());
                    return;
                };
                if let Some(levels) = spectrum::playing_levels(window, cx, "play glow", &glow.tick) {
                    let now = clock.now();
                    let dt = glow.last.replace(Some(now)).map_or(0.0, |last| now.since(last).min(0.1));
                    glow.light.set(glow.light.get().follow(Bands::of(&levels), dt));
                }
                let light = glow.light.get().level;
                tint.a *= 0.78 * light;
                let radius = gpui::Corners::all(bounds.size.width / 2.0);
                window.paint_drop_shadows(bounds, radius, &theme::glow(tint, 24.0 + 14.0 * light, -2.0 + 14.0 * light));
            },
        )
        .absolute()
        .size_full()
    }
}

pub(super) enum Style<'a> {
    Bar { glow: &'a Rc<PlayGlow>, restoring: bool },
    Row(RowLayout),
}

pub(super) fn button(
    id: &'static str,
    glyph: Icon,
    style: Style<'_>,
    enabled: bool,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let state = window.use_keyed_state(id, cx, |_, _| Feedback::new(glyph, enabled));
    let now = Clock::global(cx).now();
    let progress = state.update(cx, |feedback, cx| {
        // GPUI measures a new window before it receives the player's snapshot.
        // Never animate the placeholder controls from that first layout.
        if matches!(style, Style::Bar { restoring: true, .. }) {
            *feedback = Feedback::new(glyph, enabled);
        }
        // A release in another application may never reach this button.
        if !window.is_window_active() {
            feedback.press = Tween::fixed(0.0);
        }
        feedback.set_enabled(enabled, Clock::global(cx), now);
        feedback.progress(glyph, Clock::global(cx), now)
    });
    let feedback = state.read(cx);
    if feedback.animating(now) {
        crate::debug::animate(window, cx, "transport");
    }
    let play = matches!(glyph, Icon::Play | Icon::Pause);
    let (glow, layout) = match style {
        Style::Bar { glow, .. } => (Some(glow), RowLayout::BAR),
        Style::Row(layout) => (None, layout),
    };
    let active = feedback.enabled.value(now);
    let pressed = feedback.press.value(now);
    let hover = feedback.hover.value(now).max(pressed);
    let t = layout.amount;
    let (side, size, mut ink) = if play {
        (layout.play(), lerp(20.0, 18.0, t), palette.ink)
    } else {
        (lerp(32.0, 30.0, t), lerp(19.0, 18.0, t), mix(palette.text, palette.text_2, t))
    };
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
        .when_some(glow.filter(|_| play), |button, glow| {
            let strength = progress * active;
            if strength == 0.0 {
                glow.disc.set(None);
                return button;
            }
            let glow = glow.clone();
            let tint = palette.accent_wash(strength);
            button.shadow(theme::glow(palette.accent_wash(0.55 * strength), 30.0, -2.0)).child(
                canvas(move |bounds, _, _| glow.disc.set(Some((bounds, tint))), |_, _, _, _| {}).absolute().inset_0(),
            )
        })
        .opacity(1.0 - 0.15 * pressed)
        .child(if play {
            play_symbol(progress, size, ink).into_any_element()
        } else {
            icon(glyph, size, ink).into_any_element()
        })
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
    fn moving_buttons_match_both_layouts_including_a_hidden_skip_pair() {
        for room in [0.0, 12.0, 32.0, 37.0, 40.0] {
            let width = 54.0 + 2.0 * room;
            assert_eq!(RowLayout::moving(width, 0.0).width(), width);
            assert_eq!(RowLayout::moving(width, 1.0), RowLayout::COMPACT);
            let mid = RowLayout::moving(width, 0.5);
            assert_eq!(mid.play(), 49.0);
            assert_eq!(mid.width(), (width + 124.0) * 0.5);
        }
    }

    #[test]
    fn play_glow_swells_gradually_and_falls_more_slowly_at_any_frame_rate() {
        let loud = Bands { bass: 0.8, energy: 0.8, live: 1.0, ..Bands::default() };
        let quiet = Bands { live: 1.0, ..Bands::default() };
        let initial = (0..30).fold(MusicLight::default(), |light, _| light.follow(quiet, 1.0 / 30.0));
        let rise = initial.follow(loud, 1.0 / 30.0);
        assert!(rise.level > 0.0 && rise.level < 0.4);
        let half = initial.follow(loud, 1.0 / 60.0);
        assert!((half.follow(loud, 1.0 / 60.0).level - rise.level).abs() < 0.00001);
        let peak = (0..12).fold(rise, |light, _| light.follow(loud, 1.0 / 30.0));
        let steady = (0..180).fold(peak, |light, _| light.follow(loud, 1.0 / 30.0));
        assert!(peak.level > 0.85 && steady.level > peak.level * 0.88);
        assert!(steady.level < peak.level);
        let dip = (0..3).fold(steady, |light, _| light.follow(quiet, 1.0 / 30.0));
        assert!(dip.level > steady.level * 0.8);
        let faded = (0..60).fold(dip, |light, _| light.follow(quiet, 1.0 / 30.0));
        assert!(faded.level < 0.02);
        assert!(peak.level - peak.follow(Bands::default(), 1.0 / 30.0).level < rise.level);
    }

    #[test]
    fn opening_or_resuming_on_a_steady_note_never_overshoots() {
        for fps in [30, 60] {
            let dt = 1.0 / fps as f32;
            let mut light = MusicLight::default();
            for ramp in [false, true] {
                for frame in 0..(fps * 4) {
                    let live = if ramp { (frame as f32 * dt / 0.45).min(1.0) } else { 1.0 };
                    let bands = Bands { bass: live, energy: live, live, ..Bands::default() };
                    let next = light.follow(bands, dt);
                    assert!(next.level <= 0.86);
                    if live == 1.0 {
                        assert!(next.level >= light.level);
                    }
                    light = next;
                }
                assert!(light.level > 0.85);
                for _ in 0..(fps * 2) {
                    light = light.follow(Bands::default(), dt);
                }
            }
        }
    }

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
    fn a_reversal_keeps_the_current_shape() {
        let clock = Clock::new();
        for seconds in [0.03, 0.09] {
            let mut feedback = Feedback::new(Icon::Play, true);
            let start = Time(0.0);
            assert_eq!(feedback.progress(Icon::Pause, &clock, start), 0.0);
            let now = start.after(seconds);
            let before = feedback.progress(Icon::Pause, &clock, now);
            assert!(before > 0.0 && before < 1.0);
            assert_eq!(feedback.progress(Icon::Play, &clock, now), before);
            let end = now.after(0.2);
            assert_eq!(feedback.progress(Icon::Play, &clock, end), 0.0);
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
        assert_eq!(feedback.progress(Icon::Play, &clock, now), 0.0);
        assert!(!feedback.animating(now));
    }
}
