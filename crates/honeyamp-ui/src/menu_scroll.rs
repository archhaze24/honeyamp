//! Keep a short list's highlight and rows together during key repeat.

use std::{cell::Cell, rc::Rc};

use gpui::{ScrollHandle, point, px};

use crate::motion::{Clock, Spring, Time};

#[derive(Clone, Copy)]
struct Slide {
    /// Position in the viewport. It stays fixed when both the selected row and
    /// the scroll target advance a full step, including the last settling frame.
    y: Spring,
    offset: Spring,
}

impl Slide {
    fn rest(top: f32, offset: f32) -> Self {
        Self { y: Spring::rest(top - offset), offset: Spring::rest(offset) }
    }

    fn top(&self) -> f32 {
        self.y.target() + self.offset.target()
    }

    fn follow(&mut self, top: f32, offset: f32, clock: &Clock, now: Time) {
        // Wrap, Home, End and a distant click should not sweep unrelated rows.
        if (top - self.top()).abs() > 64.0 || (offset - self.offset.target()).abs() > 64.0 {
            *self = Self::rest(top, offset);
            return;
        }
        // Both springs start on the same frame and retain velocity between steps.
        clock.spring_to_at(now, &mut self.y, top - offset, 48.0);
        clock.spring_to_at(now, &mut self.offset, offset, 48.0);
    }
}

/// A scroll handle shared by a menu's input handlers and its rendered rows.
#[derive(Clone, Default)]
pub struct MenuScroll {
    /// Attach this to the list and read its actual position for hit testing.
    pub handle: ScrollHandle,
    reveal: Rc<Cell<Option<usize>>>,
    slide: Rc<Cell<Option<Slide>>>,
}

impl MenuScroll {
    /// A wheel or drag takes over where the last frame left the rows.
    pub fn stop(&self) {
        self.slide.set(None);
        self.reveal.set(None);
    }

    /// The intended position, including keyboard steps not yet on screen.
    pub fn target(&self) -> f32 {
        self.slide.get().map_or_else(|| -f32::from(self.handle.offset().y), |s| s.offset.target())
    }

    /// Reveal this child on the next frame. Pointer movement never requests a scroll.
    pub fn reveal(&self, index: usize) {
        self.reveal.set(Some(index));
    }

    /// Require a second activation if the user has scrolled the selection away.
    pub fn reveal_hidden(&self, index: usize) -> bool {
        let Some(row) = self.handle.bounds_for_item(index) else { return false };
        let area = self.handle.bounds();
        let offset = self.handle.offset().y;
        if row.top() + offset < area.top() - px(0.5) || row.bottom() + offset > area.bottom() + px(0.5) {
            self.stop();
            self.reveal(index);
            return true;
        }
        false
    }

    /// Animate a list whose rows are direct children of the scroll view.
    pub(crate) fn advance(&self, index: Option<usize>, clock: &Clock, now: Time, scale: f32) -> Option<f32> {
        let Some(index) = index else {
            self.stop();
            return None;
        };
        let reveal = self.reveal.take() == Some(index);
        let Some(row) = self.handle.bounds_for_item(index) else {
            if reveal {
                self.handle.scroll_to_item(index);
            }
            return None;
        };
        let area = self.handle.bounds();
        let top = f32::from(row.top() - area.top());
        let current = -f32::from(self.handle.offset().y);
        let mut slide = self.slide.get().unwrap_or_else(|| Slide::rest(top, current));
        if reveal {
            // Match the padding above the first item at both edges of the menu.
            let inset = self.handle.bounds_for_item(0).map_or(0., |r| f32::from(r.top() - area.top()));
            let lower = f32::from(row.bottom() - area.bottom()) + inset;
            let goal =
                slide.offset.target().max(lower).min(top - inset).clamp(0., f32::from(self.handle.max_offset().y));
            slide.follow(top, goal, clock, now);
        } else if slide.top() != top {
            // Moving the mouse over another row interrupts keyboard scrolling.
            slide.offset.snap(current);
            slide.follow(top, current, clock, now);
        }
        self.slide.set(Some(slide));
        self.sample(clock, now, scale)
    }

    /// Select a row in a virtual list, where offscreen children have no bounds.
    pub fn follow(&self, from: f32, top: f32, offset: f32, clock: &Clock, now: Time) {
        let mut slide = self.slide.get().unwrap_or_else(|| Slide::rest(from, self.target()));
        slide.follow(top, offset, clock, now);
        self.slide.set(Some(slide));
    }

    /// Apply the scroll and return the highlight's displacement while moving.
    pub fn sample(&self, clock: &Clock, now: Time, scale: f32) -> Option<f32> {
        let mut slide = self.slide.get()?;
        if clock.reduce_motion() {
            slide = Slide::rest(slide.top(), slide.offset.target());
        }
        let scrolling = slide.offset.settle(now);
        let moving = slide.y.settle(now);
        // Layout snaps the child independently of the scroll offset. Use the same
        // rounded distance for both so rounding cannot move the fill by one pixel.
        let remaining = ((slide.offset.value(now) - slide.offset.target()) * scale).round() / scale;
        let offset = slide.offset.target() + remaining;
        if -f32::from(self.handle.offset().y) != offset {
            self.handle.set_offset(point(px(0.), px(-offset)));
        }
        self.slide.set(Some(slide));
        (scrolling || moving).then(|| slide.y.value(now) - slide.y.target() + remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_scroll_rows_without_pulling_the_highlight_back_from_either_edge() {
        let clock = Clock::new();
        for interval in [0.016, 0.037, 0.051] {
            for (pitch, travel) in [(32.0_f32, 128.0_f32), (29., 376.), (29., 0.)] {
                let mut slide = Slide::rest(0., 0.);
                let mut prev = 0.;
                for step in 1..=48 {
                    let now = Time::default().after(step as f32 * interval);
                    let top = step as f32 * pitch;
                    slide.follow(top, top - travel.min(top), &clock, now);
                    for i in 0..5 {
                        let time = now.after(interval * i as f32 / 5.);
                        let y = slide.y.value(time);
                        assert!(y + 0.001 >= prev && y <= travel + 0.001, "step {step}: {prev} to {y}");
                        prev = y;
                    }
                }
                let mut slide = Slide::rest(48. * pitch, 48. * pitch - travel);
                let mut prev = travel;
                for step in 1..=48 {
                    let now = Time::default().after(step as f32 * interval);
                    let top = (48 - step) as f32 * pitch;
                    slide.follow(top, top.min(48. * pitch - travel), &clock, now);
                    let y = slide.y.value(now);
                    assert!(y <= prev + 0.001 && y >= -0.001);
                    prev = y;
                }
            }
        }
    }

    #[test]
    fn scrolling_another_row_under_the_highlight_keeps_it_at_the_same_pixel() {
        let clock = Clock::new();
        for scale in [1., 1.25, 1.5, 2.] {
            let scroll = MenuScroll::default();
            let mut at = Time(0.);
            for i in 0..15 {
                let top = 128. + i as f32 * 32.;
                scroll.follow(top, top + 32., top - 96., &clock, at);
                for _ in 0..5 {
                    let shift = scroll.sample(&clock, at, scale).unwrap_or_default();
                    let offset = f32::from(scroll.handle.offset().y);
                    assert!((top + 32. + shift + offset - 128.).abs() < 0.001);
                    assert!((offset * scale - (offset * scale).round()).abs() < 0.001);
                    at = at.after(0.007);
                }
            }
            assert!(scroll.sample(&clock, at.after(1.), scale).is_none());
            assert_eq!(scroll.handle.offset().y, px(-480.));
        }
    }

    #[test]
    fn a_wheel_or_a_drag_claims_the_list_immediately() {
        let clock = Clock::new();
        let scroll = MenuScroll::default();
        scroll.follow(128., 160., 32., &clock, Time(0.));
        assert!(scroll.sample(&clock, Time(0.02), 1.).is_some());
        assert_eq!(scroll.target(), 32.);
        scroll.stop();
        scroll.handle.set_offset(point(px(0.), px(-13.5)));
        assert_eq!(scroll.target(), 13.5);
        assert!(scroll.sample(&clock, Time(0.07), 1.).is_none());
        assert_eq!(scroll.handle.offset().y, px(-13.5));
    }

    #[test]
    fn reverse_from_the_painted_position_and_snap_on_wrap_or_reduced_motion() {
        let mut clock = Clock::new();
        let mut slide = Slide::rest(0., 0.);
        slide.follow(38., 12., &clock, Time(0.0));
        let turn = Time(0.04);
        let mid = slide.y.value(turn);
        let offset = slide.offset.value(turn);
        assert!(mid > 0.0 && mid < 26.0);
        slide.follow(0., 0., &clock, turn);
        assert_eq!(slide.y.value(turn), mid);
        assert_eq!(slide.offset.value(turn), offset);
        assert!(slide.y.settled(Time(1.0)));
        slide.follow(160., 128., &clock, turn);
        assert_eq!(slide.y.value(turn), 32.);
        assert_eq!(slide.offset.value(turn), 128.);
        clock.set_reduce_motion(true);
        slide.follow(128., 96., &clock, turn);
        assert_eq!(slide.y.value(turn), 32.);
        assert_eq!(slide.offset.value(turn), 96.);
    }
}
