//! One keyboard outline shared by controls of different sizes.

use std::{cell::Cell, rc::Rc};

use gpui::{Bounds, Canvas, ContentMask, Pixels, Rgba, canvas, prelude::*, px};

use crate::{
    album_grid::cursor::Shape,
    motion::{Clock, Motion, Time, Tween},
};

struct Flight<K> {
    key: K,
    start: Shape,
    visible: Shape,
    progress: Tween,
}

impl<K: PartialEq> Flight<K> {
    fn sample(previous: Option<Self>, key: K, target: Shape, clock: &Clock, now: Time) -> Self {
        let Some(last) = previous.filter(|_| !clock.reduce_motion()) else {
            return Self { key, start: target, visible: target, progress: Tween::fixed(1.) };
        };
        // Follow a stationary control through a scroll or resize. Only a
        // change of keyboard destination should start a new flight.
        let (start, progress) = if last.key == key {
            (last.start, last.progress)
        } else if last.visible.bounds == target.bounds {
            (target, Tween::fixed(1.))
        } else {
            let same_row = (last.visible.bounds.center().y - target.bounds.center().y).abs() <= px(2.);
            let motion = Motion { seconds: if same_row { 0.16 } else { 0.21 }, ..Motion::REFLOW };
            (last.visible, clock.tween_at(now, 0., 1., motion))
        };
        let visible = if progress.done(now) { target } else { start.towards(&target, progress.value(now)) };
        Self { key, start, visible, progress }
    }
}

type Destination = (Bounds<Pixels>, ContentMask<Pixels>);

/// A group of controls with one moving keyboard cursor. The marker on the
/// focused control reports its actual position after layout, before paint.
pub struct Outline<K> {
    target: Rc<Cell<Option<Destination>>>,
    flight: Rc<Cell<Option<Flight<K>>>>,
}

impl<K> Default for Outline<K> {
    fn default() -> Self {
        Self { target: Rc::default(), flight: Rc::default() }
    }
}

impl<K: PartialEq + 'static> Outline<K> {
    /// A pointer click places the cursor directly under the pointer.
    pub fn reset(&self) {
        self.flight.take();
    }

    /// Place inside the focused control, which already reserves its border.
    pub fn marker(&self) -> Canvas<()> {
        let target = self.target.clone();
        canvas(move |bounds, window, _| target.set(Some((bounds, window.content_mask()))), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// Draw last in the group. A narrow strip should clip the cursor when
    /// scrolling inside it, but never cut a flight from another row in half.
    pub fn overlay(&self, key: K, radius: f32, width: f32, color: Rgba) -> Canvas<()> {
        self.target.set(None);
        let target = self.target.clone();
        let state = self.flight.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                let previous = state.take();
                let Some((bounds, mask)) = target.take() else { return };
                let mut shape = Shape::ring(bounds.dilate(px(width)), radius, width, color.a, 0.);
                shape.border_color = color;
                let clock = Clock::global(cx);
                let now = clock.now();
                let flight = Flight::sample(previous, key, shape, clock, now);
                let moving = !flight.progress.done(now);
                if moving {
                    crate::debug::animate(window, cx, "keyboard cursor");
                }
                window.with_content_mask((!moving).then_some(mask), |window| flight.visible.paint(window));
                state.set(Some(flight));
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    fn button(x: f32, y: f32, width: f32) -> Shape {
        Shape::ring(Bounds::new(point(px(x), px(y)), size(px(width), px(30.))), 8., 1., 0.7, 0.)
    }

    #[test]
    fn a_reversal_starts_at_the_last_visible_rectangle() {
        let clock = Clock::new();
        let now = clock.now();
        let a = button(10., 40., 100.);
        let b = button(210., 120., 40.);
        let at_a = Flight::sample(None, 'a', a, &clock, now);
        let start = Flight::sample(Some(at_a), 'b', b, &clock, now);
        assert_eq!(start.visible, a);
        let mid = Flight::sample(Some(start), 'b', b, &clock, now.after(0.06));
        let seen = mid.visible;
        assert!(seen.bounds.left() > a.bounds.left() && seen.bounds.left() < b.bounds.left());
        assert!(seen.bounds.size.width < a.bounds.size.width && seen.bounds.size.width > b.bounds.size.width);
        let back = Flight::sample(Some(mid), 'a', a, &clock, now.after(0.07));
        assert_eq!(back.visible, seen);
        let end = Flight::sample(Some(back), 'a', a, &clock, now.after(0.4));
        assert_eq!(end.visible, a);
        assert!(end.progress.done(now.after(0.4)));
    }

    #[test]
    fn scroll_and_reduced_motion_never_leave_the_cursor_behind() {
        let mut clock = Clock::new();
        let now = clock.now();
        let a = button(10., 20., 60.);
        let b = button(10., 30., 60.);
        let initial = Flight::sample(None, 0, a, &clock, now);
        let scroll = Flight::sample(Some(initial), 0, b, &clock, now);
        assert_eq!(scroll.visible, b);
        let step = Flight::sample(Some(scroll), 1, a, &clock, now);
        clock.set_reduce_motion(true);
        let reduced = Flight::sample(Some(step), 1, a, &clock, now);
        assert_eq!(reduced.visible, a);
        assert!(reduced.progress.done(now));
    }
}
