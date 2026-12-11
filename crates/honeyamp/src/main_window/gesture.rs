//! Zooming the grid with a pinch, or with Control-scroll on Windows and Linux.
//!
//! Both turn into the same `zoom in` and `zoom out` steps the keys give, so the limits,
//! the kept level and the toast are the keys' own. A pinch takes a step each time the
//! fingers have spread or closed by another [`PINCH_STEP`] since it began, so the grid
//! follows the fingers while they move and turns back at once when they do; the grid
//! glides to its new columns as on every zoom.

#[cfg(any(not(target_os = "macos"), test))]
use gpui::ScrollDelta;
use gpui::TouchPhase;

/// How much a pinch magnifies per zoom step: the 10 % of a step at 100 %.
pub(crate) const PINCH_STEP: f32 = 1.1;
/// How far a modified trackpad scroll moves per zoom step, in pixels.
#[cfg(any(not(target_os = "macos"), test))]
const SCROLL_STEP_PX: f32 = 40.0;

/// The zoom steps a pinch or a modified scroll asks for so far.
#[derive(Debug, Default)]
pub(crate) struct ZoomGesture {
    /// How much the pinch under way has magnified since it began; `None` between pinches.
    scale: Option<f32>,
    /// The steps taken during this pinch: positive in, negative out.
    taken: i32,
    /// What a modified scroll moved since its last step: lines of a wheel, or pixels.
    #[cfg(any(not(target_os = "macos"), test))]
    scrolled: f32,
}

impl ZoomGesture {
    /// A pinch event: returns the steps to take now, positive to zoom in.
    pub(crate) fn pinch(&mut self, delta: f32, phase: TouchPhase) -> i32 {
        if phase == TouchPhase::Started || self.scale.is_none() {
            self.scale = Some(1.0);
            self.taken = 0;
        }
        let Some(scale) = self.scale.as_mut() else { return 0 };
        // GPUI's Wayland and X11 backends subtract consecutive absolute scales.
        // Windows and macOS report magnification relative to the previous event.
        let magnification = if cfg!(target_os = "linux") {
            *scale += delta;
            // Bound the logarithm without losing travel when the fingers reverse.
            scale.max(0.1)
        } else {
            *scale *= 1.0 + delta.max(-0.9);
            *scale
        };
        let wanted = (magnification.ln() / PINCH_STEP.ln()).round() as i32;
        let steps = wanted - self.taken;
        self.taken = wanted;
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.scale = None;
        }
        steps
    }

    /// A scroll with the zoom modifier held: returns the steps to take now. Scrolling up
    /// (away from you) zooms in, as in browsers.
    #[cfg(any(not(target_os = "macos"), test))]
    pub(crate) fn scroll(&mut self, delta: ScrollDelta, phase: TouchPhase) -> i32 {
        let (moved, per_step) = match delta {
            ScrollDelta::Lines(lines) => (lines.y, 1.0),
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.y), SCROLL_STEP_PX),
        };
        if phase == TouchPhase::Started || moved * self.scrolled < 0.0 {
            // A new gesture, or a turn: what was left over the other way is dropped.
            self.scrolled = 0.0;
        }
        self.scrolled += moved / per_step;
        let steps = self.scrolled.trunc();
        self.scrolled -= steps;
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.scrolled = 0.0;
        }
        steps as i32
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};

    use super::*;

    #[test]
    fn reversing_a_spread_returns_to_the_initial_zoom() {
        // Scale goes 1 -> 1.5 -> 2.25 -> 1.5 -> 1 in each backend's units.
        let deltas =
            if cfg!(target_os = "linux") { [0.5, 0.75, -0.75, -0.5] } else { [0.5, 0.5, -1.0 / 3.0, -1.0 / 3.0] };
        let mut gesture = ZoomGesture::default();
        assert_eq!(gesture.pinch(0.0, TouchPhase::Started), 0);
        assert_eq!(deltas.map(|delta| gesture.pinch(delta, TouchPhase::Moved)), [4, 5, -5, -4]);
        assert_eq!(gesture.pinch(0.0, TouchPhase::Ended), 0);
    }

    #[test]
    fn a_pinch_steps_as_the_fingers_move_and_turns_back_at_once() {
        let mut gesture = ZoomGesture::default();
        assert_eq!(gesture.pinch(0.0, TouchPhase::Started), 0);
        assert_eq!(gesture.pinch(0.04, TouchPhase::Moved), 0, "less than half a step");
        assert_eq!(gesture.pinch(0.04, TouchPhase::Moved), 1);
        // Spreading fast: several steps at once.
        assert_eq!(gesture.pinch(0.5, TouchPhase::Moved), 4);
        // Closing again: the very first step back is taken.
        assert_eq!(gesture.pinch(-0.08, TouchPhase::Moved), -1);
        assert_eq!(gesture.pinch(0.0, TouchPhase::Ended), 0);
        // The next pinch counts from its own start.
        assert_eq!(gesture.pinch(-0.1, TouchPhase::Started), -1);
        let total: i32 = (0..20).map(|_| gesture.pinch(-0.02, TouchPhase::Moved)).sum();
        assert!(total < -2, "{total}");
    }

    #[test]
    fn a_pinch_without_a_start_still_counts_from_where_it_was_seen() {
        let mut gesture = ZoomGesture::default();
        assert_eq!(gesture.pinch(0.12, TouchPhase::Moved), 1);
        assert!(gesture.pinch(-5.0, TouchPhase::Moved) < 0, "a wild delta is bounded");
    }

    #[test]
    fn a_wheel_steps_per_notch_and_a_trackpad_per_distance() {
        let mut gesture = ZoomGesture::default();
        let lines = |y: f32| ScrollDelta::Lines(point(0.0, y));
        let pixels = |y: f32| ScrollDelta::Pixels(point(px(0.0), px(y)));
        assert_eq!(gesture.scroll(lines(1.0), TouchPhase::Moved), 1);
        assert_eq!(gesture.scroll(lines(-3.0), TouchPhase::Moved), -3);
        assert_eq!(gesture.scroll(pixels(25.0), TouchPhase::Started), 0);
        assert_eq!(gesture.scroll(pixels(25.0), TouchPhase::Moved), 1);
        // A turn drops what was left over the other way.
        assert_eq!(gesture.scroll(pixels(-30.0), TouchPhase::Moved), 0);
        assert_eq!(gesture.scroll(pixels(-10.0), TouchPhase::Moved), -1);
        assert_eq!(gesture.scroll(pixels(30.0), TouchPhase::Ended), 0);
        assert_eq!(gesture.scroll(pixels(30.0), TouchPhase::Started), 0, "nothing carried over");
    }
}
