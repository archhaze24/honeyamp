//! One keyboard highlight shared by the title, credits and wrapped web buttons.

use gpui::{App, Bounds, Canvas, Window, canvas, prelude::*};

use crate::{
    album_grid::cursor::{Mark, Shape, marker},
    motion::{Clock, Motion, Time, Tween},
};

#[derive(Default)]
struct Cursor {
    index: Option<usize>,
    destination: Mark,
    flight: Option<(Shape, Tween)>,
}

impl Cursor {
    fn advance(&mut self, index: Option<usize>, clock: &Clock, now: Time) -> Option<(Shape, f32)> {
        let previous = self.destination.take();
        if index.is_none() || previous.is_none() || clock.reduce_motion() {
            self.flight = None;
        } else if index != self.index {
            self.flight = previous.map(|target| {
                let from = self.flight.map_or(target, |(start, t)| start.towards(&target, t.value(now)));
                let motion = Motion { seconds: 0.16, ..Motion::REFLOW };
                (from, clock.tween_at(now, 0.0, 1.0, motion))
            });
        }
        self.index = index;
        self.flight = self.flight.filter(|(_, t)| !t.done(now));
        self.flight.map(|(from, t)| (from, t.value(now)))
    }
}

#[derive(Clone, Default)]
pub(crate) struct LinkFocus {
    pub index: Option<usize>,
    destination: Option<Mark>,
    flight: Option<(Shape, f32)>,
}

impl LinkFocus {
    pub fn still(index: Option<usize>) -> Self {
        Self { index, ..Self::default() }
    }

    pub fn frame(id: &'static str, index: Option<usize>, now: Time, window: &mut Window, cx: &mut App) -> Self {
        let index = index.filter(|_| crate::keyboard_cursor::visible(window, cx));
        let state = window.use_keyed_state(id, cx, |_, _| Cursor::default());
        state.update(cx, |cursor, cx| {
            let flight = cursor.advance(index, Clock::global(cx), now);
            if flight.is_some() {
                crate::debug::animate(window, cx, "playing links");
            }
            Self { index, destination: Some(cursor.destination.clone()), flight }
        })
    }

    pub fn after(&self, count: usize) -> Self {
        Self { index: self.index.and_then(|i| i.checked_sub(count)), ..self.clone() }
    }

    pub fn moving(&self) -> bool {
        self.flight.is_some()
    }

    pub fn marker(&self, web: bool) -> Option<Canvas<()>> {
        let mut shape = Shape::pill(Bounds::default(), 5.0, 0.2);
        if web {
            // The moving pill is painted over the button's existing 6% fill.
            shape.fill_alpha = (shape.fill_alpha - 0.06) / (1.0 - 0.06);
            shape.radius = 11.0;
            shape.border = 1.0;
            shape.border_alpha = 0.32;
        }
        Some(marker(self.destination.as_ref()?, shape))
    }

    /// The destination is measured during prepaint. Paint outside the clipped
    /// text rows so the highlight stays visible when it crosses between them.
    pub fn overlay(&self) -> Option<Canvas<()>> {
        let (from, progress) = self.flight?;
        let mark = self.destination.clone()?;
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    if let Some(target) = mark.get() {
                        from.towards(&target, progress).paint(window);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn reversing_a_link_move_starts_at_the_visible_highlight_and_blur_clears_it() {
        let clock = Clock::new();
        let start = Time(1.0);
        let mut cursor = Cursor::default();
        let pill = |y| Shape::pill(Bounds::new(point(px(0.), px(y)), size(px(80.), px(22.))), 5., 0.2);
        let (a, b) = (pill(0.), pill(40.));
        assert!(cursor.advance(Some(0), &clock, start).is_none());
        cursor.destination.set(Some(a));
        assert_eq!(cursor.advance(Some(1), &clock, start), Some((a, 0.0)));
        cursor.destination.set(Some(b));
        let now = start.after(0.08);
        let (from, t) = cursor.advance(Some(1), &clock, now).unwrap();
        assert!(t > 0.0 && t < 1.0);
        cursor.destination.set(Some(b));
        assert_eq!(cursor.advance(Some(0), &clock, now), Some((from.towards(&b, t), 0.0)));
        cursor.destination.set(Some(a));
        assert!(cursor.advance(None, &clock, now).is_none());
        assert!(cursor.advance(Some(1), &clock, now).is_none());
    }

    #[test]
    fn reduced_motion_cancels_an_active_move() {
        let mut clock = Clock::new();
        let mut cursor = Cursor::default();
        let now = Time(0.0);
        let pill = Shape::pill(Bounds::default(), 5., 0.2);
        assert!(cursor.advance(Some(0), &clock, now).is_none());
        cursor.destination.set(Some(pill));
        assert!(cursor.advance(Some(1), &clock, now).is_some());
        cursor.destination.set(Some(pill));
        clock.set_reduce_motion(true);
        assert!(cursor.advance(Some(1), &clock, now).is_none());
        cursor.destination.set(Some(pill));
        assert!(cursor.advance(Some(2), &clock, now).is_none());
    }
}
