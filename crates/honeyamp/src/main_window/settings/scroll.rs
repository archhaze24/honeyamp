use std::{cell::Cell, rc::Rc};

use gpui::{Pixels, ScrollHandle, point, px};
use honeyamp_ui::motion::{Clock, Spring, Time};

/// Each pane can finish its own motion while focus moves to another pane.
#[derive(Clone, Default)]
pub(super) struct Pane {
    pub handle: ScrollHandle,
    motion: Rc<Cell<Motion>>,
    painted: Rc<Cell<Pixels>>,
    anchor: Rc<Cell<Option<(usize, Pixels)>>>,
}

#[derive(Clone, Copy, Default)]
struct Motion {
    row: Option<usize>,
    spring: Option<Spring>,
}

impl Motion {
    fn scroll_by(self, delta: f32, painted: f32, max: f32, clock: &Clock) -> Self {
        // Accumulate consecutive wheel steps. Discard queued travel on reversal
        // or when switching from following the selection to manual scrolling.
        let mut spring = self
            .spring
            .filter(|s| self.row.is_none() && (s.target() - painted) * delta >= 0.)
            .unwrap_or_else(|| Spring::rest(painted));
        let target = (spring.target() + delta).clamp(0., max);
        clock.spring_to(&mut spring, target, Spring::SCROLL);
        Self { row: None, spring: Some(spring) }
    }
}

// All coordinates here are positive distances down the unscrolled list.
fn reveal(at: f32, top: f32, bottom: f32, height: f32, max: f32) -> f32 {
    let margin = ((height - (bottom - top)) * 0.5).clamp(0., 8.);
    let first = top - margin;
    let last = bottom + margin - height;
    at.clamp(last.min(first), first).clamp(0., max)
}

fn approach(spring: &mut Spring, at: f32, target: f32, height: f32, clock: &Clock, now: Time) {
    if (target - at).abs() > height || clock.reduce_motion() {
        spring.snap(target);
        return;
    }
    // Stop immediately when a reversal puts the cursor back inside the viewport.
    if (target - at) * spring.velocity(now) <= 0. {
        spring.snap(at);
    }
    spring.retarget(now, target, Spring::RING * 1.5);
}

impl Pane {
    // GPUI can apply native wheel and trackpad input between frames.
    pub fn record_offset(&self) -> Pixels {
        let current = self.handle.offset().y;
        current - self.painted.replace(current)
    }

    pub fn follow(&self, index: usize) {
        self.anchor.set(None);
        if self.handle.bounds_for_item(index).is_none() {
            // A new menu or page has no measured rows until prepaint.
            self.handle.scroll_to_item(index);
        }
        self.motion.set(Motion { row: Some(index), ..self.motion.get() });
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
            self.motion.set(Motion { row: Some(new), spring: None });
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

    pub fn advance(&self, clock: &Clock, now: Time) -> bool {
        if self.anchor.get().is_some() {
            return true;
        }
        let mut motion = self.motion.get();
        let at = -f32::from(self.handle.offset().y);
        let max = f32::from(self.handle.max_offset().y);
        if let Some(index) = motion.row
            && let Some(bounds) = self.handle.bounds_for_item(index)
        {
            let view = self.handle.bounds();
            let height = f32::from(view.size.height);
            let top = f32::from(bounds.top() - view.top());
            let bottom = f32::from(bounds.bottom() - view.top());
            let target = reveal(at, top, bottom, height, max);
            let mut spring = motion.spring.unwrap_or_else(|| Spring::rest(at));
            if target != spring.target() {
                approach(&mut spring, at, target, height, clock, now);
                motion.spring = Some(spring);
            }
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
