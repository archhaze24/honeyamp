use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

use gpui::{
    AnyElement, App, Bounds, Element, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, ScrollHandle,
    Styled, Window, point, px,
};
use honeyamp_ui::motion::{Clock, Spring, Time};

/// Each pane can finish its own motion while focus moves to another pane.
#[derive(Clone, Default)]
pub(in crate::main_window) struct Pane {
    pub handle: ScrollHandle,
    motion: Rc<Cell<Motion>>,
    painted: Rc<Cell<Pixels>>,
    anchor: Rc<Cell<Option<(usize, Pixels)>>>,
    controls: Rc<RefCell<BTreeMap<usize, (Pixels, Pixels)>>>,
}

#[derive(Clone, Copy, Default)]
struct Motion {
    row: Option<usize>,
    repeat: bool,
    include_title: bool,
    spring: Option<Spring>,
}

impl Motion {
    // When Home reveals the first setting, include the page title and Back
    // if both fit. In a short window the control takes precedence.
    fn start(self, top: f32, bottom: f32, height: f32) -> f32 {
        if self.include_title && bottom <= height { 0. } else { top }
    }

    fn hidden(self, index: usize, at: f32, top: f32, bottom: f32, height: f32) -> bool {
        // A quick Enter after End can arrive before the first frame of the jump.
        if self.row == Some(index) || height <= 0. {
            return false;
        }
        let clipped = |at: f32| top < at - 0.5 || bottom.min(top + height) > at + height + 0.5;
        clipped(at) || self.spring.is_some_and(|spring| clipped(spring.target()))
    }

    fn scroll_by(self, delta: f32, painted: f32, max: f32, clock: &Clock) -> Self {
        // Accumulate consecutive wheel steps. Discard queued travel on reversal
        // or when switching from following the selection to manual scrolling.
        let mut spring = self
            .spring
            .filter(|s| self.row.is_none() && (s.target() - painted) * delta >= 0.)
            .unwrap_or_else(|| Spring::rest(painted));
        let target = (spring.target() + delta).clamp(0., max);
        clock.spring_to(&mut spring, target, Spring::SCROLL);
        Self { spring: Some(spring), ..Self::default() }
    }
}

// All coordinates here are positive distances down the unscrolled list.
fn reveal(at: f32, top: f32, bottom: f32, height: f32, max: f32) -> f32 {
    let margin = ((height - (bottom - top)) * 0.5).clamp(0., 8.);
    let first = top - margin;
    let last = bottom + margin - height;
    at.clamp(last.min(first), first).clamp(0., max)
}

const REVEAL_STIFFNESS: f32 = Spring::RING * 1.5;

fn approach(spring: &mut Spring, at: f32, target: f32, height: f32, clock: &Clock, now: Time) {
    if (target - at).abs() > height || clock.reduce_motion() {
        spring.snap(target);
        return;
    }
    // Stop immediately when a reversal puts the cursor back inside the viewport.
    if (target - at) * spring.velocity(now) <= 0. {
        spring.snap(at);
    }
    spring.retarget(now, target, REVEAL_STIFFNESS);
}

// Leave space for the next key repeat. A taller row or a group heading can
// still outrun the spring, so keep the selected row inside the viewport.
fn follow_repeat(spring: &mut Spring, top: f32, bottom: f32, height: f32, max: f32, now: Time) -> f32 {
    let lower = (bottom - height).min(top);
    // Leave the middle fifth of the pane for reversing direction. Keep the
    // row centre at the same margin even when a description wraps.
    let (margin, stiffness) = Spring::list_follow((bottom - top).max(1.), top - lower - 0.2 * height);
    let target = spring.target().max(lower + margin).min(top - margin).clamp(0., max);
    let at = spring.value(now);
    if (target - at).abs() > height {
        spring.snap(target);
        return stiffness;
    }
    if target != spring.target() {
        spring.retarget(now, target, stiffness);
    }
    let bounded = at.clamp(lower, top);
    if bounded != at {
        spring.displace(now, bounded - at, stiffness);
    }
    stiffness
}

// The scroll handle knows the previous frame's rows until the list is
// prepainted. Read this frame's layout before the list applies its offset,
// so changing scale or wrapping text never paints the selection off screen.
#[derive(Default)]
pub(super) struct RowLayout(Rc<Cell<Option<LayoutId>>>);

impl RowLayout {
    pub fn track(&self, child: impl IntoElement) -> AnyElement {
        TrackedRow { id: self.0.clone(), child: child.into_any_element() }.into_any_element()
    }

    pub fn before_list(self, pane: Pane, motion: super::PopupMotion) -> gpui::Canvas<()> {
        gpui::canvas(
            move |view, window, _| {
                let Some(id) = self.0.get() else { return };
                let row = window.layout_bounds(id);
                if let Some((_, top)) = pane.take_anchor() {
                    pane.restore_row(top, row.top() - view.top());
                }
                if pane.handle.bounds().size != view.size {
                    let top = f32::from(row.top() - view.top());
                    let at = -f32::from(pane.handle.offset().y);
                    let bottom = top + f32::from(row.size.height);
                    let height = view.size.height.into();
                    let next = reveal(at, pane.motion.get().start(top, bottom, height), bottom, height, f32::MAX);
                    pane.restore_row(px(-next), px(0.));
                    pane.motion.set(Motion { spring: None, ..pane.motion.get() });
                    motion.align_while_sliding(true);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

struct TrackedRow {
    id: Rc<Cell<Option<LayoutId>>>,
    child: AnyElement,
}

impl Element for TrackedRow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = self.child.request_layout(window, cx);
        self.id.set(Some(id));
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

impl Pane {
    pub fn following(&self) -> Option<usize> {
        self.motion.get().row
    }

    // GPUI can apply native wheel and trackpad input between frames.
    pub fn record_offset(&self) -> Pixels {
        let current = self.handle.offset().y;
        current - self.painted.replace(current)
    }

    pub fn follow(&self, index: usize) {
        self.anchor.set(None);
        if !self.controls.borrow().contains_key(&index) && self.handle.bounds_for_item(index).is_none() {
            // A new menu or page has no measured rows until prepaint.
            self.handle.scroll_to_item(index);
        }
        self.motion.set(Motion { row: Some(index), spring: self.motion.get().spring, ..Motion::default() });
    }

    pub fn follow_page(&self, index: usize, title: bool) {
        self.follow(index + usize::from(title));
        if index == 0 && title {
            self.motion.set(Motion { include_title: true, ..self.motion.get() });
        }
    }

    pub fn repeat(&self) {
        self.motion.set(Motion { repeat: true, ..self.motion.get() });
    }

    // ScrollHandle measures direct children. For sections with an embedded
    // control, follow the control itself in unscrolled pane coordinates.
    pub fn control(&self, index: usize) -> gpui::Canvas<()> {
        let pane = self.clone();
        gpui::canvas(
            move |bounds, window, _| {
                let origin = pane.handle.bounds().top() + pane.handle.offset().y;
                let range = (bounds.top() - origin, bounds.bottom() - origin);
                let old = pane.controls.borrow_mut().insert(index, range);
                if old != Some(range) && pane.following() == Some(index) {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn row_bounds(&self, index: usize) -> Option<(f32, f32, f32)> {
        let view = self.handle.bounds();
        if let Some(&(top, bottom)) = self.controls.borrow().get(&index) {
            return Some((top.into(), bottom.into(), view.size.height.into()));
        }
        let bounds = self.handle.bounds_for_item(index)?;
        Some(((bounds.top() - view.top()).into(), (bounds.bottom() - view.top()).into(), view.size.height.into()))
    }

    pub fn reveal_hidden(&self, index: usize) -> bool {
        let Some((top, bottom, height)) = self.row_bounds(index) else { return false };
        let at = -f32::from(self.handle.offset().y);
        if !self.motion.get().hidden(index, at, top, bottom, height) {
            return false;
        }
        self.follow(index);
        true
    }

    pub fn wheel(&self) -> impl Fn(&gpui::ScrollEvent, &mut Window, &mut gpui::App) + use<> {
        let pane = self.clone();
        let painted = -f32::from(pane.handle.offset().y);
        move |event, window, cx| {
            let gpui::ScrollDelta::Lines(lines) = event.delta else {
                pane.manual();
                return;
            };
            // GPUI applies the native wheel step too. Start from the painted position.
            pane.by(-lines.y * 44.0, painted, Clock::global(cx));
            window.refresh();
            cx.stop_propagation();
        }
    }

    pub fn manual(&self) {
        self.anchor.set(None);
        self.motion.set(Motion::default());
    }

    // A provider can appear or disappear above Installed. The handle still
    // describes the old rows until GPUI prepaints the updated list.
    pub fn preserve_row(&self, old: usize, new: usize) {
        if let Some(bounds) = self.handle.bounds_for_item(old) {
            let top = bounds.top() - self.handle.bounds().top() + self.handle.offset().y;
            self.anchor.set(Some((new, top)));
            self.motion.set(Motion { row: Some(new), ..Motion::default() });
        }
    }

    pub fn take_anchor(&self) -> Option<(usize, Pixels)> {
        self.anchor.take()
    }

    pub fn restore_row(&self, top: Pixels, prefix: Pixels) {
        let offset = (top - prefix).min(px(0.));
        self.handle.set_offset(point(px(0.), offset));
        // The layout shift cancels the scroll. The ring stays in window coordinates.
        self.painted.set(offset);
    }

    pub fn by(&self, delta: f32, painted: f32, clock: &Clock) {
        self.anchor.set(None);
        let max = f32::from(self.handle.max_offset().y);
        self.motion.set(self.motion.get().scroll_by(delta, painted, max, clock));
    }

    pub fn advance(&self, clock: &Clock, now: Time, ring: Option<&super::PopupMotion>) -> bool {
        if self.anchor.get().is_some() {
            return true;
        }
        let mut motion = self.motion.get();
        let at = -f32::from(self.handle.offset().y);
        let max = f32::from(self.handle.max_offset().y);
        if let Some(index) = motion.row
            && let Some((top, bottom, height)) = self.row_bounds(index)
        {
            let top = motion.start(top, bottom, height);
            let mut spring = motion.spring.unwrap_or_else(|| Spring::rest(at));
            let stiffness = if motion.repeat && !clock.reduce_motion() {
                follow_repeat(&mut spring, top, bottom, height, max, now)
            } else {
                let target = reveal(at, top, bottom, height, max);
                if target != spring.target() {
                    approach(&mut spring, at, target, height, clock, now);
                }
                REVEAL_STIFFNESS
            };
            // The ring moves by the row pitch while the pane moves the same
            // distance in reverse. Different springs make it bounce on every key.
            if let Some(ring) = ring.filter(|_| !spring.settled(now)) {
                ring.follow_at(stiffness);
            }
            motion.spring = Some(spring);
        }
        let Some(mut spring) = motion.spring else { return false };
        let moving = spring.settle(now);
        self.handle.set_offset(point(px(0.), px(-spring.value(now).clamp(0., max))));
        motion.spring = moving.then_some(spring);
        self.motion.set(motion);
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_shows_back_when_the_first_control_fits_below_it() {
        let page = Motion { include_title: true, ..Motion::default() };
        assert_eq!(page.start(106., 175., 175.), 0.);
        assert_eq!(page.start(106., 175., 174.), 106.);
        assert_eq!(Motion::default().start(106., 175., 400.), 106.);
    }

    #[test]
    fn manual_scroll_reveals_clipped_rows_but_keyboard_jumps_accept_immediate_activation() {
        let manual = Motion::default();
        assert!(manual.hidden(3, 0., 130., 170., 100.));
        assert!(manual.hidden(3, 69., 130., 170., 100.));
        assert!(!manual.hidden(3, 70., 130., 170., 100.));
        assert!(!manual.hidden(3, 130., 130., 170., 100.));
        assert!(manual.hidden(3, 131., 130., 170., 100.));
        assert!(!manual.hidden(3, 130., 130., 300., 100.));
        let wheel = manual.scroll_by(100., 80., 300., &Clock::new());
        assert!(wheel.hidden(3, 80., 130., 170., 100.));
        let keyboard = Motion { row: Some(3), ..wheel };
        assert!(!keyboard.hidden(3, 0., 130., 170., 100.));
    }

    #[test]
    fn wrapped_descriptions_do_not_change_the_follow_line() {
        for down in [false, true] {
            let mut spring = Spring::rest(if down { 0. } else { 1000. });
            let mut previous = None;
            let mut y = 800.;
            for (i, height) in [67., 81., 67., 99.].into_iter().enumerate() {
                y += if down { 92. } else { -92. };
                follow_repeat(&mut spring, y, y + height, 560., 2000., Time(i as f64 * 0.04));
                let centre = y + height * 0.5 - spring.target();
                if let Some(line) = previous {
                    assert_eq!(centre, line);
                }
                previous = Some(centre);
            }
        }
    }

    #[test]
    fn held_navigation_keeps_rows_visible_across_headings_and_wraps() {
        let mut spring = Spring::rest(0.);
        let mut now = Time(0.);
        let rows = [(0., 67.), (67., 134.), (134., 201.), (201., 310.), (310., 377.), (377., 486.)];
        for &(top, bottom) in rows.iter().chain(rows.iter().rev()).chain(rows.iter().rev()) {
            follow_repeat(&mut spring, top, bottom, 220., 266., now);
            let at = spring.value(now);
            assert!(top >= at - 0.01 && bottom <= at + 220.01);
            now = now.after(0.016);
        }
    }

    #[test]
    fn provider_changes_move_the_scroll_offset_without_moving_the_ring() {
        let pane = Pane::default();
        for prefix in [540., 457., 540.] {
            pane.restore_row(px(20.), px(prefix));
            assert_eq!(pane.handle.offset().y + px(prefix), px(20.));
            assert_eq!(pane.record_offset(), px(0.));
        }
        pane.restore_row(px(100.), px(60.));
        assert_eq!(pane.handle.offset().y, px(0.));
    }

    #[test]
    fn new_input_cancels_pending_restoration_before_the_next_frame() {
        let pane = Pane::default();
        pane.anchor.set(Some((4, px(20.))));
        pane.follow(5);
        assert!(pane.take_anchor().is_none());
        pane.anchor.set(Some((4, px(20.))));
        pane.by(44., 0., &Clock::new());
        assert!(pane.take_anchor().is_none());
    }

    #[test]
    fn offset_delta_includes_input_received_between_frames() {
        let pane = Pane::default();
        assert_eq!(pane.record_offset(), px(0.));
        pane.handle.set_offset(point(px(0.), px(-22.)));
        assert_eq!(pane.record_offset(), px(-22.));
        assert_eq!(pane.record_offset(), px(0.));
        pane.handle.set_offset(point(px(0.), px(-12.)));
        assert_eq!(pane.record_offset(), px(10.));
    }

    #[test]
    fn wheel_accumulates_until_reversal_or_keyboard_handoff() {
        let clock = Clock::new();
        let first = Motion::default().scroll_by(44., 100., 300., &clock);
        let mut next = first.scroll_by(44., 105., 300., &clock);
        assert_eq!(next.spring.unwrap().target(), 188.);
        let reversed = next.scroll_by(-44., 110., 300., &clock);
        assert_eq!(reversed.spring.unwrap().target(), 66.);
        next.row = Some(8);
        let manual = next.scroll_by(44., 110., 300., &clock);
        assert_eq!(manual.spring.unwrap().target(), 154.);
        assert!(manual.row.is_none());
    }

    #[test]
    fn repeat_retargets_in_flight_and_reversing_stops_at_the_visible_row() {
        let clock = Clock::new();
        let mut spring = Spring::rest(0.);
        approach(&mut spring, 0., 68., 300., &clock, Time(0.));
        let at = spring.value(Time(0.025));
        assert!(at > 0. && at < 68.);
        approach(&mut spring, at, 175., 300., &clock, Time(0.025));
        assert!((spring.value(Time(0.025)) - at).abs() < 0.01);
        let here = spring.value(Time(0.05));
        assert!(here > at && here < 175.);
        approach(&mut spring, here, here, 300., &clock, Time(0.05));
        assert!(!spring.settle(Time(0.05)));
        assert_eq!(spring.value(Time(0.2)), here);
    }

    #[test]
    fn long_jumps_and_reduced_motion_settle_without_extra_frames() {
        let mut clock = Clock::new();
        let mut spring = Spring::rest(0.);
        approach(&mut spring, 0., 500., 250., &clock, Time(0.));
        assert_eq!(spring.value(Time(0.)), 500.);
        clock.set_reduce_motion(true);
        approach(&mut spring, 500., 470., 250., &clock, Time(0.1));
        assert_eq!(spring.value(Time(0.1)), 470.);
        assert!(!spring.settle(Time(0.1)));
    }

    #[test]
    fn reveal_preserves_visible_rows_and_handles_headers_and_tall_rows() {
        assert_eq!(reveal(20., 60., 90., 100., 500.), 20.);
        assert_eq!(reveal(0., 90., 133., 100., 500.), 41.);
        assert_eq!(reveal(90., 60., 90., 100., 500.), 52.);
        assert_eq!(reveal(0., 30., 185., 100., 500.), 30.);
        assert_eq!(reveal(60., 0., 30., 100., 500.), 0.);
        assert_eq!(reveal(0., 510., 600., 100., 500.), 500.);
    }
}
