//! Shared by the player bar and the controls below full-screen lyrics.

use gpui::{
    App, Bounds, Context, Div, EventEmitter, Pixels, Rgba, Stateful, Window, canvas, div, fill, prelude::*, px,
};
use honeyamp_i18n::tr;

use super::{PlayerBarEvent, transport};
use crate::{
    controls::{Tooltip, button_surface},
    icon::{Icon, icon},
    motion::{Clock, Motion, Tween},
    pointer::{self, Pointer},
    theme::{Frame, radius},
};

pub(crate) trait VolumeHost: EventEmitter<PlayerBarEvent> {
    fn volume(&self) -> &VolumeSlider;
    /// Ignore input from the previous frame if the control just closed.
    fn active_volume(&mut self) -> Option<&mut VolumeSlider>;
}

pub(crate) struct VolumeSlider {
    muted: Tween,
    level: Tween,
    // Keep the latest backend level while the pointer controls the display.
    reported: f32,
    drag: Option<pointer::Drag>,
}

impl VolumeSlider {
    const BUTTON_SIZE: f32 = 28.0;

    pub(crate) fn new() -> Self {
        Self { muted: Tween::fixed(0.0), level: Tween::fixed(1.0), reported: 1.0, drag: None }
    }

    pub(crate) fn muted(&self) -> bool {
        self.muted.target() > 0.0
    }

    pub(crate) fn set_muted(&mut self, muted: bool, clock: &Clock) -> bool {
        if self.muted() == muted {
            return false;
        }
        let now = clock.now();
        self.muted = transport::transition(self.muted.value(now), f32::from(muted), clock, now);
        true
    }

    pub(crate) fn report(&mut self, volume: f32, clock: &Clock) -> bool {
        let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        self.reported = volume;
        if self.drag.is_some() || self.level.target() == volume {
            return false;
        }
        let now = clock.now();
        self.level = if (self.level.target() - volume).abs() <= 0.005 {
            Tween::fixed(volume)
        } else {
            clock.tween_at(now, self.level.value(now), volume, Motion { seconds: 0.1, moves: true, ..Motion::FADE })
        };
        true
    }

    pub(crate) fn finish(&mut self, clock: &Clock) -> bool {
        if self.drag.take().is_none() {
            return false;
        }
        self.report(self.reported, clock);
        true
    }

    fn pointer(&mut self, pointer: Pointer, bounds: Bounds<Pixels>, clock: &Clock) -> Option<f32> {
        let at = match pointer {
            Pointer::Down(at) => {
                self.drag = Some(pointer::Drag::new(at, bounds));
                if self.level.target() == at && !self.muted() {
                    return None;
                }
                at
            }
            Pointer::Move { at, .. } | Pointer::Up { at, .. } => {
                let previous = self.drag?;
                if previous.displaced(bounds) {
                    self.finish(clock);
                    return None;
                }
                if matches!(pointer, Pointer::Up { .. }) {
                    self.finish(clock);
                } else {
                    self.drag = Some(pointer::Drag::new(at, bounds));
                }
                if previous.at == at {
                    return None;
                }
                at
            }
        };
        // A new pointer position supersedes any earlier volume reports.
        self.set_muted(false, clock);
        self.reported = at;
        self.level = Tween::fixed(at);
        Some(at)
    }

    pub(crate) fn speaker(&self, id: &'static str, frame: &Frame, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        if !self.muted.done(frame.now) {
            crate::debug::animate(window, cx, "mute");
        }
        let palette = frame.palette;
        button_surface(id, palette.white(0.0), palette.white(0.1), window, cx)
            .size(px(Self::BUTTON_SIZE))
            .flex_none()
            .rounded(px(radius::ROW))
            .flex()
            .items_center()
            .justify_center()
            .child(speaker_icon(self.muted.value(frame.now), palette.text_2))
    }

    pub(crate) fn controls<V: VolumeHost>(
        &self,
        id: &'static str,
        space: f32,
        opacity: f32,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Div {
        let source = cx.entity();
        let speaker = self
            .speaker(id, frame, window, cx)
            .tooltip(move |_, cx| {
                Tooltip::observing(
                    &source,
                    |view| if view.volume().muted() { tr("ui-unmute") } else { tr("ui-mute") }.into(),
                    cx,
                )
            })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.active_volume().is_some() {
                    cx.emit(PlayerBarEvent::ToggleMute);
                }
            }));
        let row = div().flex().flex_none().w(px(Self::BUTTON_SIZE + space)).items_center().child(speaker);
        row.children(self.track(space, opacity, true, frame, window, cx))
    }

    /// The inline track can still be fading out while the speaker already opens the popup.
    pub(crate) fn track<V: VolumeHost>(
        &self,
        space: f32,
        opacity: f32,
        interactive: bool,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Option<Div> {
        if opacity <= 0.0 || space <= 1.0 {
            return None;
        }
        if !self.level.done(frame.now) {
            crate::debug::animate(window, cx, "volume");
        }
        let volume = self.level.value(frame.now);
        let filled = frame.palette.text;
        let empty = frame.palette.white(0.2);
        let entity = cx.entity();
        let slider = canvas(
            move |bounds, window, _| interactive.then(|| pointer::hitbox(bounds, window)),
            move |bounds: Bounds<Pixels>, hitbox, window: &mut Window, _| {
                // A 4 px line in a taller area that is easier to hit.
                let line = Bounds {
                    origin: gpui::point(bounds.origin.x, bounds.origin.y + (bounds.size.height - px(4.0)) / 2.0),
                    size: gpui::size(bounds.size.width, px(4.0)),
                };
                window.paint_quad(fill(line, empty).corner_radii(px(2.0)));
                let mut played = line;
                played.size.width = line.size.width * volume;
                window.paint_quad(fill(played, filled).corner_radii(px(2.0)));
                let Some(hitbox) = hitbox else { return };
                pointer::track(&hitbox, window, move |pointer, _, cx| {
                    entity.update(cx, |this, cx| {
                        let Some(slider) = this.active_volume() else { return };
                        let before = slider.level;
                        if let Some(at) = slider.pointer(pointer, bounds, Clock::global(cx)) {
                            cx.emit(PlayerBarEvent::Volume(at));
                            cx.notify();
                        } else if before != slider.level {
                            cx.notify();
                        }
                    });
                });
            },
        )
        .w(px(space - 1.0))
        .h(px(20.0));
        let alpha = (1.0 - 0.6 * self.muted.value(frame.now)) * opacity;
        Some(div().ml(px(1.0)).when(interactive, |track| track.cursor_pointer()).opacity(alpha).child(slider))
    }
}

fn speaker_icon(mute: f32, color: Rgba) -> impl IntoElement {
    // Reveal the slash from the top left. Clip both SVGs at the same edge
    // so the speaker stays visible and the gaps around the stroke follow it.
    let split = px(16.0 * mute);
    div()
        .relative()
        .size(px(16.0))
        .child(div().absolute().top_0().w_full().h(split).overflow_hidden().child(icon(Icon::Muted, 16.0, color)))
        .child(
            div()
                .absolute()
                .top(split)
                .bottom_0()
                .w_full()
                .overflow_hidden()
                .child(icon(Icon::Volume, 16.0, color).absolute().bottom_0()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Bounds<Pixels> {
        Bounds::new(gpui::point(px(100.), px(10.)), gpui::size(px(80.), px(20.)))
    }

    #[test]
    fn a_moving_or_resized_slider_does_not_change_volume_or_unmute_on_release() {
        let clock = Clock::new();
        for pointer in [Pointer::Move { inside: false, at: 0. }, Pointer::Up { inside: true, at: 1. }] {
            for shift in [false, true] {
                let mut slider = VolumeSlider::new();
                let mut bounds = track();
                slider.pointer(Pointer::Down(0.5), bounds, &clock);
                slider.set_muted(true, &clock);
                slider.report(0.37, &clock);
                if shift {
                    bounds.origin.x += px(40.);
                } else {
                    bounds.size.width /= 2.;
                }
                assert_eq!(slider.pointer(pointer, bounds, &clock), None);
                assert!(slider.drag.is_none());
                assert!(slider.muted());
                assert_eq!(slider.level.target(), 0.37);
                assert_eq!(slider.pointer(Pointer::Down(0.8), bounds, &clock), Some(0.8));
            }
        }
    }

    #[test]
    fn muting_during_a_stationary_press_survives_motion_and_release() {
        let clock = Clock::new();
        let mut slider = VolumeSlider::new();
        assert_eq!(slider.pointer(Pointer::Down(0.5), track(), &clock), Some(0.5));
        assert!(slider.set_muted(true, &clock));
        assert_eq!(slider.pointer(Pointer::Move { inside: false, at: 0.5 }, track(), &clock), None);
        assert_eq!(slider.pointer(Pointer::Up { inside: false, at: 0.5 }, track(), &clock), None);
        assert!(slider.muted());
        assert_eq!(slider.pointer(Pointer::Down(0.5), track(), &clock), Some(0.5));
        assert!(!slider.muted());
        assert_eq!(slider.pointer(Pointer::Up { inside: false, at: 0.8 }, track(), &clock), Some(0.8));
    }

    #[test]
    fn a_volume_shortcut_is_visible_after_release_or_escape() {
        let clock = Clock::new();
        for escape in [false, true] {
            let mut slider = VolumeSlider::new();
            slider.pointer(Pointer::Down(0.5), track(), &clock);
            assert!(!slider.report(0.55, &clock));
            assert_eq!(slider.level.target(), 0.5);
            let release = Pointer::Up { inside: true, at: 0.5 };
            if escape {
                assert!(slider.finish(&clock));
            }
            assert_eq!(slider.pointer(release, track(), &clock), None);
            assert_eq!(slider.level.target(), 0.55);
            assert!(slider.drag.is_none());
        }
    }

    #[test]
    fn moving_the_slider_supersedes_an_earlier_volume_report() {
        let clock = Clock::new();
        let mut slider = VolumeSlider::new();
        slider.pointer(Pointer::Down(0.5), track(), &clock);
        slider.report(0.55, &clock);
        slider.set_muted(true, &clock);
        assert_eq!(slider.pointer(Pointer::Move { inside: true, at: 0.7 }, track(), &clock), Some(0.7));
        assert_eq!(slider.pointer(Pointer::Up { inside: true, at: 0.7 }, track(), &clock), None);
        assert_eq!(slider.level, Tween::fixed(0.7));
        assert!(!slider.muted());
    }

    #[test]
    fn cancelling_volume_ignores_later_pointer_events_and_shows_the_last_report() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut slider = VolumeSlider::new();
        slider.pointer(Pointer::Down(0.7), track(), &clock);
        slider.report(0.42, &clock);
        assert!(slider.finish(&clock));
        assert!(!slider.finish(&clock));
        assert_eq!(slider.pointer(Pointer::Move { inside: false, at: 1.0 }, track(), &clock), None);
        assert_eq!(slider.pointer(Pointer::Up { inside: true, at: 0.1 }, track(), &clock), None);
        assert_eq!(slider.level.value(clock.now()), 0.42);
    }

    #[test]
    fn mute_reverses_at_the_current_length_and_respects_reduced_motion() {
        let mut clock = Clock::new();
        let start = clock.now();
        let now = start.after(0.095);
        let halfway = transport::transition(0.0, 1.0, &clock, start).value(now);
        assert!((halfway - 0.5).abs() < 0.001);
        let reverse = transport::transition(halfway, 0.0, &clock, now);
        assert_eq!(reverse.value(now), halfway);
        assert_eq!(reverse.value(now.after(0.1)), 0.0);
        clock.set_reduce_motion(true);
        assert_eq!(transport::transition(0.0, 1.0, &clock, now).value(now), 1.0);
    }
}
