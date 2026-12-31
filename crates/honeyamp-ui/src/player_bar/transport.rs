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
    pub motion: Option<Rc<PlayMotion>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RowLayout {
    amount: f32,
    skip: f32,
}

impl RowLayout {
    pub const COMPACT: Self = Self { amount: 1.0, skip: 40.0 };
    pub(super) const BAR: Self = Self { amount: 0.0, skip: 40.0 };
    pub const BAR_PLAY: f32 = 54.0;
    const ROW_PLAY: f32 = 44.0;

    pub fn width(self) -> f32 {
        self.skip * 2.0 + self.play()
    }

    fn play(self) -> f32 {
        lerp(Self::BAR_PLAY, Self::ROW_PLAY, self.amount)
    }

    fn glow(self, progress: f32, active: f32) -> f32 {
        progress * active * (1.0 - self.amount)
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
        // The small desktop panel has its own transport in a separate window.
        let motion = self.motion.unwrap_or_else(|| {
            window.use_keyed_state("row-motion", cx, |_, _| Rc::new(PlayMotion::default())).read(cx).clone()
        });
        let mut control = |id, glyph, event| {
            let on_event = self.on_event.clone();
            let enabled = self.available.allows(glyph);
            let style = Style { motion: &motion, layout: self.layout, restoring: false };
            button(id, glyph, style, enabled, &self.palette, window, cx)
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
            .when(self.layout.amount < 1.0, |row| row.child(motion.layer()))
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
}

impl Feedback {
    fn new(enabled: bool) -> Self {
        Self { enabled: Tween::fixed(f32::from(enabled)), hover: Tween::fixed(0.0), press: Tween::fixed(0.0) }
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

    fn animating(&self, now: Time) -> bool {
        !self.enabled.done(now) || !self.hover.done(now) || !self.press.done(now)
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

/// The same play symbol and light follow the disc between the bar and lyrics.
#[derive(Default)]
pub(crate) struct PlayMotion {
    toggle: Cell<Option<Tween>>,
    tick: power::PlayingTick,
    signal: std::cell::OnceCell<Entity<()>>,
    disc: Cell<Option<(gpui::Bounds<gpui::Pixels>, Rgba)>>,
    last: Cell<Option<Time>>,
    light: Cell<MusicLight>,
    base: theme::SoftShadow,
}

impl PlayMotion {
    fn symbol(&self, playing: bool, restoring: bool, clock: &Clock, now: Time) -> Tween {
        let target = f32::from(playing);
        let tween = match self.toggle.get() {
            None => Tween::fixed(target),
            Some(_) if restoring || clock.reduce_motion() => Tween::fixed(target),
            Some(tween) if tween.target() != target => transition(tween.value(now), target, clock, now),
            Some(tween) => tween,
        };
        self.toggle.set(Some(tween));
        tween
    }

    // The disc records its bounds during layout. Paint behind the cached bar
    // or the moving buttons without rebuilding the controls on each beat.
    pub(super) fn layer(self: &Rc<Self>) -> impl IntoElement + use<> {
        let glow = self.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                let signal = glow.signal.get_or_init(|| cx.new(|_| ()));
                let draw = |window: &mut Window, cx: &mut App| glow.paint_glow(window, cx);
                let next = glow.clone();
                window.paint_animation_for(Some(signal), cx, draw, move |window, cx| next.paint_glow(window, cx));
            },
        )
        .absolute()
        .size_full()
    }

    fn paint_glow(&self, window: &mut Window, cx: &mut App) {
        let clock = Clock::global(cx);
        let Some((bounds, mut tint)) = self.disc.get().filter(|_| !clock.reduce_motion() && !power::still(cx)) else {
            self.last.set(None);
            self.light.set(MusicLight::default());
            return;
        };
        if let Some(levels) = spectrum::playing_levels(window, cx, "play glow", &self.tick) {
            let now = clock.now();
            let dt = self.last.replace(Some(now)).map_or(0.0, |last| now.since(last).min(0.1));
            self.light.set(self.light.get().follow(Bands::of(&levels), dt));
        }
        let light = self.light.get().level;
        tint.a *= 0.78 * light;
        let radius = gpui::Corners::all(bounds.size.width / 2.0);
        window.paint_drop_shadows(bounds, radius, &theme::glow(tint, 24.0 + 14.0 * light, -2.0 + 14.0 * light));
    }
}

pub(super) struct Style<'a> {
    pub motion: &'a Rc<PlayMotion>,
    pub layout: RowLayout,
    pub restoring: bool,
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
    let Style { motion, layout, restoring } = style;
    let state = window.use_keyed_state(id, cx, |_, _| Feedback::new(enabled));
    let now = Clock::global(cx).now();
    let play = matches!(glyph, Icon::Play | Icon::Pause);
    let symbol =
        if play { motion.symbol(glyph == Icon::Pause, restoring, Clock::global(cx), now) } else { Tween::fixed(0.0) };
    let progress = symbol.value(now);
    state.update(cx, |feedback, cx| {
        // GPUI measures a new window before it receives the player's snapshot.
        // Never animate the placeholder controls from that first layout.
        if restoring {
            *feedback = Feedback::new(enabled);
        }
        // A release in another application may never reach this button.
        if !window.is_window_active() {
            feedback.press = Tween::fixed(0.0);
        }
        feedback.set_enabled(enabled, Clock::global(cx), now);
    });
    let feedback = state.read(cx);
    if !symbol.done(now) || feedback.animating(now) {
        crate::debug::animate(window, cx, "transport");
    }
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
    let cache_glow =
        play && layout.amount == 0. && progress == 1. && active == 1. && !theme::Theme::global(cx).is_animating(now);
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
        .when(!cache_glow, |b| b.bg(background))
        .when(play && layout.amount < 1.0, |button| {
            let strength = layout.glow(progress, active);
            if strength == 0.0 {
                motion.disc.set(None);
                return button;
            }
            let glow = motion.clone();
            let tint = palette.accent_wash(strength);
            let color = palette.accent_wash(0.55 * strength);
            let button = button.child(
                canvas(move |bounds, _, _| glow.disc.set(Some((bounds, tint))), |_, _, _, _| {}).absolute().inset_0(),
            );
            if !cache_glow {
                return button.shadow(theme::glow(color, 30.0, -2.0));
            }
            let shadow = motion.base.clone();
            let base = canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let radius = side * 0.5;
                    if !shadow.paint(bounds.dilate(px(-2.)), radius, 30., color, window, cx) {
                        window.paint_drop_shadows(
                            bounds,
                            gpui::Corners::all(px(radius)),
                            &theme::glow(color, 30., -2.),
                        );
                    }
                },
            );
            button.child(base.absolute().inset_0()).child(div().absolute().inset_0().rounded_full().bg(background))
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
    fn glow_follows_the_play_symbol_and_the_moving_disc_in_both_directions() {
        let clock = Clock::new();
        let play = PlayMotion::default();
        let now = Time(0.0);
        play.symbol(false, false, &clock, now);
        let started = play.symbol(true, false, &clock, now);
        let halfway = now.after(0.095);
        let progress = play.symbol(true, false, &clock, halfway).value(halfway);
        assert_eq!(progress, started.value(halfway));
        let base = RowLayout::BAR.glow(progress, 0.75);
        assert!(base > 0.);
        for amount in [0.0, 0.3, 0.7, 1.0, 0.7, 0.3, 0.0] {
            let row = RowLayout::moving(114., amount);
            assert_eq!(row.glow(progress, 0.75), base * (1. - amount));
            assert_eq!(row.glow(0., 1.), 0.);
            assert_eq!(row.glow(1., 0.), 0.);
        }
        assert_eq!(play.symbol(true, true, &clock, halfway).value(halfway), 1.0);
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
        let mut feedback = Feedback::new(true);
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
            let play = PlayMotion::default();
            let start = Time(0.0);
            let symbol = |playing, now| play.symbol(playing, false, &clock, now);
            assert_eq!(symbol(false, start).value(start), 0.0);
            assert_eq!(symbol(true, start).value(start), 0.0);
            let now = start.after(seconds);
            let before = symbol(true, now).value(now);
            assert!(before > 0.0 && before < 1.0);
            assert_eq!(symbol(false, now).value(now), before);
            let end = now.after(0.2);
            assert_eq!(symbol(false, end).value(end), 0.0);
            assert!(symbol(false, end).done(end));
        }
    }

    #[test]
    fn a_short_press_releases_from_the_drawn_level() {
        let mut feedback = Feedback::new(true);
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
        let mut feedback = Feedback::new(true);
        let now = Time(0.0);
        feedback.pointer(Pointer::Hover(true), &clock, now);
        feedback.pointer(Pointer::Press, &clock, now);
        let play = PlayMotion::default();
        play.symbol(true, false, &clock, now);
        assert_eq!(play.symbol(false, false, &clock, now).value(now), 0.0);
        assert!(!feedback.animating(now));
    }
}
