use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    App, Context, CursorStyle, DispatchPhase, Entity, Hitbox, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, Window, px,
};
use honeyamp_core::{
    audio::dsp::{Band, FilterKind},
    command::sound::Parameter,
};

use super::{SoundWindow, frequency, position};
use crate::sound::{Sound, pages::Control};

#[derive(Clone, Copy)]
pub(super) struct Handle {
    pub index: usize,
    pub band: Band,
    pub center: Point<Pixels>,
}

#[derive(Clone, Copy)]
pub(super) enum Surface {
    Graph { width: f32, height: f32, parametric: bool },
    Fader { top: f32, height: f32 },
}

#[derive(Clone, Copy)]
struct Drag {
    handle: Handle,
    surface: Surface,
    start: Point<Pixels>,
    last: Band,
}

fn clamp(parameter: Parameter, value: f32) -> f32 {
    let (low, high) = parameter.range();
    value.clamp(low, high)
}

impl Drag {
    fn changes(&mut self, at: Point<Pixels>) -> Vec<(Parameter, f32)> {
        let mut changes = Vec::new();
        let band = self.handle.band;
        let dx = f32::from(at.x - self.start.x);
        let dy = f32::from(at.y - self.start.y);
        let gain = match self.surface {
            Surface::Graph { width, height, parametric } => {
                if parametric {
                    // Keep the grab offset, and preserve exact imported values on an untouched axis.
                    let hz = if dx == 0. {
                        band.frequency_hz
                    } else {
                        frequency(position(band.frequency_hz) + dx / width).round()
                    };
                    if hz != self.last.frequency_hz {
                        changes.push((Parameter::Frequency, hz));
                        self.last.frequency_hz = hz;
                    }
                }
                if !band.kind.uses_gain() {
                    return changes;
                }
                // At the corner frequency a shelf reaches half the requested gain.
                let span = if band.kind == FilterKind::Peak { 24. } else { 48. };
                band.gain_db - dy * span / height
            }
            Surface::Fader { top, height } => {
                let y = f32::from(at.y) - top;
                if (self.start.y - self.handle.center.y).abs() <= px(5.) {
                    band.gain_db - dy * 24. / height
                } else {
                    12. - y * 24. / height
                }
            }
        };
        let gain = if gain == band.gain_db { gain } else { clamp(Parameter::Gain, (gain * 10.).round() / 10.) };
        if gain != self.last.gain_db {
            changes.push((Parameter::Gain, gain));
            self.last.gain_db = gain;
        }
        changes
    }
}

#[derive(Clone, Copy)]
pub(super) struct Slider {
    pub parameter: Parameter,
    pub linked: bool,
    pub left: f32,
    pub width: f32,
    pub value: f32,
}

impl Slider {
    pub fn thumb(&self) -> f32 {
        let (low, high) = self.parameter.range();
        self.left + self.width * (self.value - low) / (high - low)
    }

    fn changes(&mut self, x: f32) -> Vec<(Parameter, f32)> {
        // A linked pitch comes from log2(rate) and can have more digits than the field shows.
        // Picking up the thumb without moving it must leave the rate unchanged.
        if (x - self.thumb()).abs() < 0.001 {
            return Vec::new();
        }
        let (low, high) = self.parameter.range();
        let scale = if self.parameter == Parameter::Preamp { 10. } else { 100. };
        let value = low + (high - low) * ((x - self.left) / self.width).clamp(0., 1.);
        let value = (value * scale).round() / scale;
        if self.value == value {
            return Vec::new();
        }
        self.value = value;
        if self.linked && self.parameter == Parameter::Pitch {
            vec![(Parameter::Rate, (value / 12.).exp2())]
        } else {
            vec![(self.parameter, value)]
        }
    }
}

#[derive(Clone, Copy)]
enum Gesture {
    Band(Drag),
    Slider(Slider),
}

/// Keep a drag alive when the pointer leaves the handle, even across a redraw.
#[derive(Clone)]
pub(super) struct Input {
    view: Entity<SoundWindow>,
    drag: Rc<Cell<Option<(u64, Gesture)>>>,
    epoch: u64,
}

impl Input {
    pub fn new(key: &'static str, window: &mut Window, cx: &mut Context<SoundWindow>) -> Self {
        let drag = window.use_keyed_state(key, cx, |_, _| Rc::new(Cell::new(None)));
        let epoch = cx.global::<Sound>().session.drag_epoch;
        Self { view: cx.entity(), drag: drag.read(cx).clone(), epoch }
    }

    pub fn dragging(&self) -> bool {
        self.drag.get().is_some_and(|(epoch, _)| epoch == self.epoch)
    }

    fn send(&self, target: Control, changes: &[(Parameter, f32)], finished: bool, cx: &mut App) {
        if self.epoch == cx.global::<Sound>().session.drag_epoch {
            self.view.update(cx, |view, cx| view.plot_edit(target, changes, finished, cx));
        }
    }

    pub fn press(&self, handle: Handle, surface: Surface, event: &MouseDownEvent, cx: &mut App) {
        if event.click_count == 2 {
            self.drag.set(None);
            let reset = if handle.band.kind.uses_gain() { (Parameter::Gain, 0.) } else { (Parameter::Q, 1.) };
            self.send(Control::Band(handle.index), &[reset], true, cx);
        } else {
            let mut drag = Drag { handle, surface, start: event.position, last: handle.band };
            let changes = drag.changes(event.position);
            self.drag.set(Some((self.epoch, Gesture::Band(drag))));
            self.send(Control::Band(handle.index), &changes, false, cx);
        }
        cx.stop_propagation();
    }

    fn update(&self, position: Option<Point<Pixels>>, finished: bool, cx: &mut App) {
        let Some((epoch, mut drag)) = self.drag.take() else { return };
        if epoch != self.epoch {
            return;
        }
        let (target, changes) = match &mut drag {
            Gesture::Band(band) => {
                (Control::Band(band.handle.index), position.map_or_else(Vec::new, |p| band.changes(p)))
            }
            Gesture::Slider(slider) => {
                (Control::Field(slider.parameter), position.map_or_else(Vec::new, |p| slider.changes(p.x.into())))
            }
        };
        if !finished {
            self.drag.set(Some((epoch, drag)));
        }
        if finished || !changes.is_empty() {
            self.send(target, &changes, finished, cx);
        }
    }

    pub fn track(self, window: &mut Window) {
        let moving = self.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                moving.update(event.dragging().then_some(event.position), !event.dragging(), cx);
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                self.update(Some(event.position), true, cx);
            }
        });
    }

    pub fn slider(self, hitbox: Hitbox, slider: Slider, window: &mut Window) {
        let down = self.clone();
        window.set_cursor_style(CursorStyle::ResizeLeftRight, &hitbox);
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hitbox.is_hovered_at(event.position, window)
            {
                let mut slider = slider;
                let offset = f32::from(event.position.x) - slider.thumb();
                if offset.abs() <= 7. {
                    slider.left += offset;
                }
                down.drag.set(Some((down.epoch, Gesture::Slider(slider))));
                down.update(Some(event.position), false, cx);
                cx.stop_propagation();
            }
        });
        self.track(window);
    }

    pub fn graph(
        self,
        hitbox: Hitbox,
        signal: Option<Entity<()>>,
        window: &mut Window,
        cx: &mut App,
        paint: impl Fn(&mut Window, &mut App) -> (Vec<Handle>, Surface) + Clone + 'static,
    ) {
        let handles = Rc::<Handles>::default();
        let first = |window: &mut Window, cx: &mut App| {
            let (points, surface) = paint(window, cx);
            handles.0.replace(points);
            self.bind_graph(hitbox, handles.clone(), surface, window);
        };
        let Some(signal) = signal else { return first(window, cx) };

        // During a keyboard glide the chart moves between keystrokes. Keep
        // clicks and wheels on the visible handles. GPUI needs a new cursor
        // registration only if a handle moves under or away from the mouse.
        let points = handles.clone();
        let redraw = paint.clone();
        window.paint_moving_layout(&signal, cx, first, move |window, cx| {
            let (next, _) = redraw(window, cx);
            points.reposition(next, window.mouse_position())
        });
    }

    fn bind_graph(self, hitbox: Hitbox, handles: Rc<Handles>, surface: Surface, window: &mut Window) {
        let hovering = handles.nearest(window.mouse_position()).is_some();
        if self.dragging() {
            window.set_cursor_style(CursorStyle::ClosedHand, &hitbox);
        } else {
            if hovering {
                window.set_cursor_style(CursorStyle::OpenHand, &hitbox);
            }
            let view = self.view.entity_id();
            let handles = handles.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && handles.nearest(event.position).is_some() != hovering {
                    cx.notify(view);
                }
            });
        }
        if let Surface::Graph { parametric: true, .. } = surface {
            let scroll = self.clone();
            let hitbox = hitbox.clone();
            let handles = handles.clone();
            let mut last = None;
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && hitbox.should_handle_scroll(window)
                    && scroll.view.read(cx).page == honeyamp_core::command::sound::SoundPage::Equalizer
                    && !scroll.dragging()
                    && let Some(handle) = handles.nearest(event.position)
                {
                    let delta = (f32::from(event.delta.pixel_delta(px(20.)).y) / 200.).clamp(-0.1, 0.1);
                    if delta != 0. {
                        // Multiple wheel events can arrive before the next paint.
                        let before = match last {
                            Some((index, q)) if index == handle.index => q,
                            _ => handle.band.q,
                        };
                        let q = clamp(Parameter::Q, ((before + delta) * 100.).round() / 100.);
                        if q != before {
                            last = Some((handle.index, q));
                            scroll.send(Control::Band(handle.index), &[(Parameter::Q, q)], true, cx);
                        }
                        cx.stop_propagation();
                    }
                }
            });
        }
        let down = self.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hitbox.is_hovered_at(event.position, window)
                && let Some(handle) = handles.nearest(event.position)
            {
                down.press(handle, surface, event, cx);
            }
        });
        self.track(window);
    }
}

#[derive(Default)]
struct Handles(RefCell<Vec<Handle>>);

impl Handles {
    fn reposition(&self, next: Vec<Handle>, pointer: Point<Pixels>) -> bool {
        let was_over = self.nearest(pointer).is_some();
        self.0.replace(next);
        was_over == self.nearest(pointer).is_some()
    }

    fn nearest(&self, at: Point<Pixels>) -> Option<Handle> {
        // The selected handle paints last and wins a tie for overlapping bands.
        let distance = |h: &Handle| f32::from(h.center.x - at.x).powi(2) + f32::from(h.center.y - at.y).powi(2);
        self.0
            .borrow()
            .iter()
            .rev()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .filter(|handle| distance(handle) <= 14. * 14.)
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Parameter::{Frequency, Gain};
    use gpui::point;

    fn drag(band: Band, parametric: bool) -> Drag {
        let start = point(px(105.), px(76.));
        Drag {
            handle: Handle { index: 0, band, center: point(px(100.), px(80.)) },
            surface: Surface::Graph { width: 600., height: 120., parametric },
            start,
            last: band,
        }
    }

    #[test]
    fn a_keyboard_glide_updates_pointer_targets_and_flags_cursor_changes() {
        let handles = Handles::default();
        let pointer = point(px(100.), px(80.));
        let dot = |index, x| Handle { index, center: point(px(x), pointer.y), band: Band::default() };
        assert!(handles.reposition(vec![dot(1, 50.)], pointer));
        assert!(!handles.reposition(vec![dot(1, 100.)], pointer));
        assert!(handles.nearest(point(px(50.), pointer.y)).is_none());
        assert_eq!(handles.nearest(pointer).unwrap().index, 1);
        assert!(handles.reposition(vec![dot(1, 104.), dot(2, 104.)], pointer));
        assert_eq!(handles.nearest(pointer).unwrap().index, 2);
        assert!(!handles.reposition(vec![dot(2, 127.)], pointer));
    }

    #[test]
    fn parametric_drag_preserves_the_grab_offset_and_exact_untouched_values() {
        let band = Band { frequency_hz: 123.4, gain_db: -1.25, ..Default::default() };
        let mut drag = drag(band, true);
        assert!(drag.changes(drag.start).is_empty());
        assert_eq!(drag.changes(point(px(305.), px(76.))), [(Frequency, 1234.)]);
        assert_eq!(drag.changes(point(px(305.), px(-20.))), [(Gain, 12.)]);
        assert_eq!(drag.changes(drag.start), [(Frequency, 123.4), (Gain, -1.25)]);
    }

    #[test]
    fn graphic_drag_never_retunes_a_band_and_cuts_ignore_vertical_motion() {
        let mut slider = drag(Band::default(), false);
        assert_eq!(slider.changes(point(px(500.), px(106.))), [(Gain, -6.)]);
        let mut cut = drag(Band { kind: FilterKind::LowCut, ..Default::default() }, true);
        assert_eq!(cut.changes(point(px(-500.), px(106.))), [(Frequency, 20.)]);
        assert_eq!(cut.changes(point(px(900.), px(106.))), [(Frequency, 20000.)]);
    }

    #[test]
    fn fader_clicks_set_gain_and_an_offset_grab_keeps_the_existing_value() {
        let mut slider = drag(Band::default(), false);
        slider.surface = Surface::Fader { top: 20., height: 120. };
        assert!(slider.changes(slider.start).is_empty());
        slider.start.y = px(35.);
        assert_eq!(slider.changes(slider.start), [(Gain, 9.)]);
        assert_eq!(slider.changes(point(px(40.), px(200.))), [(Gain, -12.)]);
    }

    #[test]
    fn linked_pitch_drags_send_a_rate_and_manual_pitch_stays_independent() {
        let mut slider = Slider { parameter: Parameter::Pitch, linked: true, left: 10., width: 200., value: 0. };
        assert_eq!(slider.thumb(), 110.);
        slider.value = honeyamp_core::audio::PlaybackSpeed::linked(1.25).pitch_semitones;
        assert!(slider.changes(slider.thumb()).is_empty());
        assert_eq!(slider.changes(250.), [(Parameter::Rate, 2.)]);
        assert_eq!(slider.changes(0.), [(Parameter::Rate, 0.5)]);
        slider.linked = false;
        assert_eq!(slider.changes(135.), [(Parameter::Pitch, 3.)]);
    }
}
