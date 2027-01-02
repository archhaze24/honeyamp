//! The keyboard cursor moving between tiles, grouped albums, links and track rows.
//!
//! Each of these draws its own cursor, and only one is on screen. When the cursor
//! moves between these targets, a stand-in glides and changes shape from
//! where the old cursor was to where the new one is: its rectangle, its corners, its
//! border and its fill. The new cursor stays hidden meanwhile and shows when the
//! stand-in arrives, looking just like it.
//!
//! Where each cursor is drawn is only known once the grid is laid out, so every
//! cursor element carries a [`marker`] that notes its [`Shape`] while the frame is
//! prepared; the stand-in, painted after everything, reads it in the same frame.

use std::{cell::Cell, rc::Rc};

use gpui::{
    BorderStyle, Bounds, BoxShadow, Canvas, Corners, Edges, Pixels, Rgba, Window, canvas, point, prelude::*, px, quad,
};

use super::AlbumKey;
use crate::motion::{Clock, Easing, Motion, Spring, Time, Tween, lerp};

/// The destinations that use a shape transition. Tile and strip moves within their
/// own grids are driven by their existing springs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Tiles,
    Strip,
    Meta,
    Track(AlbumKey, usize),
}

impl Target {
    fn motion_to(self, other: Self) -> Option<Motion> {
        if self == other {
            return None;
        }
        match (self, other) {
            (Self::Track(old, _), Self::Track(new, _)) => {
                (old == new).then_some(Motion { seconds: 0.16, easing: Easing::OutCubic, moves: true })
            }
            _ => Some(Motion::REFLOW),
        }
    }
}

/// What a cursor looks like where it is drawn, in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Outer rectangle in window coordinates.
    pub bounds: Bounds<Pixels>,
    /// Corner radius in logical pixels.
    pub radius: f32,
    /// Width of the border.
    pub border: f32,
    /// Border tint, independent of the animated opacity.
    pub border_color: Rgba,
    /// Opacity of the border.
    pub border_alpha: f32,
    /// The opacity of its white fill.
    pub fill_alpha: f32,
    /// The opacity of its white glow.
    pub glow_alpha: f32,
}

impl Shape {
    /// A ring: a border of `width` and opacity `alpha` with a glow.
    pub fn ring(bounds: Bounds<Pixels>, radius: f32, width: f32, alpha: f32, glow_alpha: f32) -> Shape {
        Shape {
            bounds,
            radius,
            border: width,
            border_color: gpui::white().into(),
            border_alpha: alpha,
            fill_alpha: 0.0,
            glow_alpha,
        }
    }

    /// A pill filled at `alpha`, without a border.
    pub fn pill(bounds: Bounds<Pixels>, radius: f32, alpha: f32) -> Shape {
        Shape { fill_alpha: alpha, ..Self::ring(bounds, radius, 0.0, 0.0, 0.0) }
    }

    /// This shape with its rectangle taken from `bounds`.
    pub fn at(self, bounds: Bounds<Pixels>) -> Shape {
        Shape { bounds, ..self }
    }

    /// The shape `t` of the way from this one to `to`.
    pub fn towards(&self, to: &Shape, t: f32) -> Shape {
        let (a, b) = (self.bounds, to.bounds);
        let mix = |from: Pixels, to: Pixels| px(lerp(f32::from(from), f32::from(to), t));
        Shape {
            bounds: Bounds::new(
                point(mix(a.origin.x, b.origin.x), mix(a.origin.y, b.origin.y)),
                gpui::size(mix(a.size.width, b.size.width), mix(a.size.height, b.size.height)),
            ),
            radius: lerp(self.radius, to.radius, t),
            border: lerp(self.border, to.border, t),
            border_color: crate::tint::mix(self.border_color, to.border_color, t),
            border_alpha: lerp(self.border_alpha, to.border_alpha, t),
            fill_alpha: lerp(self.fill_alpha, to.fill_alpha, t),
            glow_alpha: lerp(self.glow_alpha, to.glow_alpha, t),
        }
    }

    // Fade only the glow in the first few pixels of the viewport. The ring
    // and cover scroll under the fixed edge without changing opacity.
    fn paint_glow(&self, blur: f32, window: &mut Window, cached: Option<(&crate::theme::SoftShadow, &gpui::App)>) {
        let radius = Corners::all(px(self.radius.max(0.0)));
        let paint = |window: &mut Window, alpha: f32| {
            let color = Rgba { r: 1., g: 1., b: 1., a: self.glow_alpha * alpha };
            if alpha == 1.
                && let Some((shadow, cx)) = cached
                && shadow.paint(self.bounds, self.radius, blur, color, window, cx)
            {
                return;
            }
            let glow = BoxShadow {
                color: color.into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(blur),
                spread_radius: px(0.0),
                inset: false,
            };
            window.paint_drop_shadows(self.bounds, radius, &[glow]);
        };
        super::fade_shadow(window, self.bounds.top() - px(3. * blur), paint);
    }

    /// Paints the shape using the interpolated border tint.
    pub fn paint(&self, window: &mut Window) {
        self.paint_with_border(window, Rgba { a: self.border_alpha, ..self.border_color }, super::RING_BLUR, None);
    }

    pub(super) fn paint_with_border(
        &self,
        window: &mut Window,
        border: Rgba,
        blur: f32,
        cached: Option<(&crate::theme::SoftShadow, &gpui::App)>,
    ) {
        let white = |alpha: f32| Rgba { r: 1.0, g: 1.0, b: 1.0, a: alpha.clamp(0.0, 1.0) };
        let radius = Corners::all(px(self.radius.max(0.0)));
        if self.glow_alpha > 0.004 {
            self.paint_glow(blur, window, cached);
        }
        window.paint_quad(quad(
            self.bounds,
            radius,
            white(self.fill_alpha),
            Edges::all(px(self.border.max(0.0))),
            border,
            BorderStyle::Solid,
        ));
    }
}

/// Where the cursor was drawn, noted while each frame is prepared.
pub type Mark = Rc<Cell<Option<Shape>>>;

/// An element to put inside a cursor element, filling it: it notes the cursor's
/// `shape` at the element's place in `mark`. It paints nothing.
pub fn marker(mark: &Mark, shape: Shape) -> Canvas<()> {
    let mark = mark.clone();
    canvas(move |bounds, _, _| mark.set(Some(shape.at(bounds))), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// Measure and paint the same outer rectangle. A marker inside a bordered
/// element would give the moving cursor only the space inside the border.
pub(super) fn cover_outline(mark: Option<Mark>, shape: Shape, shown: f32) -> Canvas<Shape> {
    canvas(
        move |bounds, _, _| {
            let shape = shape.at(bounds);
            if let Some(mark) = &mark {
                mark.set(Some(shape));
            }
            shape
        },
        move |_, mut shape, window, _| {
            if shown > 0.0 {
                shape.border_alpha *= shown;
                shape.glow_alpha *= shown;
                shape.paint(window);
            }
        },
    )
}

/// The stand-in on its way.
#[derive(Clone, Copy, Debug)]
pub(super) struct Morph {
    pub from: Shape,
    pub progress: Tween,
    /// Rows moving with the scroll use its spring for the vertical position.
    pub track_ring: Option<Spring>,
}

impl Morph {
    /// Starts from the previous cursor, using its current shape if it was in flight.
    pub fn retarget(
        previous: Option<Self>,
        from: Target,
        to: Target,
        shape: Shape,
        clock: &Clock,
        now: Time,
    ) -> Option<Self> {
        let motion = from.motion_to(to)?;
        let from = previous.map_or(shape, |morph| morph.at(&shape, now));
        Some(Self { from, progress: clock.tween_at(now, 0.0, 1.0, motion), track_ring: None })
    }

    /// A step while the outline is still leaving a cover changes where it
    /// lands. Keep the original flight and move its destination with the rows.
    pub fn along_rows(previous: Option<Self>, row: Shape, ring: Spring, now: Time) -> Self {
        let mut next = previous.filter(|m| m.moving(now)).unwrap_or(Self {
            from: row,
            progress: Tween::fixed(1.0),
            track_ring: None,
        });
        next.track_ring = Some(ring);
        next
    }

    /// Whether it is still on its way at `now`.
    pub fn moving(&self, now: Time) -> bool {
        !self.progress.done(now) || self.track_ring.is_some_and(|ring| !ring.settled(now))
    }

    /// The stand-in at `now`, on its way to `to`.
    pub fn at(&self, to: &Shape, now: Time) -> Shape {
        let mut destination = *to;
        if let Some(ring) = self.track_ring {
            destination.bounds.origin.y += px(ring.value(now));
        }
        self.from.towards(&destination, self.progress.value(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn a_ring_becomes_a_row_outline() {
        let ring = Shape::ring(Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(100.0))), 12.0, 2.0, 1.0, 0.3);
        let row = Shape::ring(Bounds::new(point(px(200.0), px(50.0)), size(px(300.0), px(28.0))), 6.0, 1.0, 0.72, 0.0);
        assert_eq!(ring.towards(&row, 0.0), ring);
        assert_eq!(ring.towards(&row, 1.0), row);
        let half = ring.towards(&row, 0.5);
        assert_eq!(half.bounds.origin.x, px(100.0));
        assert_eq!(half.bounds.size.height, px(64.0));
        assert!((half.radius - 9.0).abs() < 1e-6 && (half.border - 1.5).abs() < 1e-6);
        let pill = Shape::pill(row.bounds, 5.0, 0.22);
        assert!((row.towards(&pill, 0.5).fill_alpha - 0.11).abs() < 1e-6);
    }

    #[test]
    fn a_group_ring_returns_directly_to_the_tile() {
        let clock = Clock::new();
        let start = Time(1.0);
        let cover =
            |x, y, side| Shape::ring(Bounds::new(point(px(x), px(y)), size(px(side), px(side))), 12.0, 2.0, 1.0, 0.0);
        let album = cover(32.0, 320.0, 128.0);
        let tile = cover(208.0, 68.0, 170.0);
        let moving = Morph::retarget(None, Target::Strip, Target::Tiles, album, &clock, start).unwrap();
        assert_eq!(moving.at(&tile, start), album);
        let mut previous = album.bounds.origin;
        for frame in 1..=20 {
            let point = moving.at(&tile, start.after(frame as f32 * 0.016)).bounds.origin;
            assert!(point.x >= previous.x && point.x <= tile.bounds.origin.x);
            assert!(point.y <= previous.y && point.y >= tile.bounds.origin.y);
            previous = point;
        }
        assert_eq!(moving.at(&tile, start.after(1.0)), tile);
    }

    #[test]
    fn leaving_a_tile_keeps_its_tint_and_glow_continuous() {
        let clock = Clock::new();
        let start = Time(1.0);
        let mut tile = Shape::ring(Bounds::default(), 12., 2., 1., 0.3);
        tile.border_color = gpui::rgb(0xfbf7f4);
        let row = Shape::ring(Bounds::default(), 6., 1., 0.72, 0.);
        let track = Target::Track(AlbumKey(1), 2);
        let up = Morph::retarget(None, Target::Tiles, track, tile, &clock, start).unwrap();
        assert_eq!(up.at(&row, start), tile);
        let early = start.after(1. / 30.);
        let frame = up.at(&row, early);
        assert_eq!(frame, tile.towards(&row, clock.tween_at(start, 0., 1., Motion::REFLOW).value(early)));
        let down = Morph::retarget(Some(up), track, Target::Tiles, row, &clock, early).unwrap();
        assert_eq!(down.at(&tile, early), frame);
        assert_eq!(down.at(&tile, early.after(1.)), tile);
    }

    #[test]
    fn a_second_step_during_entry_moves_the_destination_without_skipping_the_flight() {
        let clock = Clock::new();
        let start = Time(0.);
        let tile = Shape::ring(Bounds::new(point(px(800.), px(20.)), size(px(160.), px(160.))), 14., 2., 1., 0.3);
        let row = |y| Shape::ring(Bounds::new(point(px(300.), px(y)), size(px(540.), px(28.))), 6., 1., 0.72, 0.);
        let track = Target::Track(AlbumKey(9), 0);
        let enter = Morph::retarget(None, Target::Tiles, track, tile, &clock, start).unwrap();
        for delay in [0.0, 0.016, 0.055, 0.105, 0.2, 0.4] {
            let now = start.after(delay);
            let mut ring = Spring::rest(0.);
            ring.displace(now, -28., Spring::RING);
            let down = Morph::along_rows(Some(enter), row(340.), ring, now);
            assert_eq!(down.at(&row(368.), now), enter.at(&row(340.), now));
            let next = now.after(0.03);
            ring.displace(next, 28., Spring::RING);
            let up = Morph::along_rows(Some(down), row(368.), ring, next);
            let before = down.at(&row(368.), next);
            let after = up.at(&row(340.), next);
            assert!((before.bounds.top() - after.bounds.top()).abs() < px(0.001));
            assert_eq!(before.bounds.size, after.bounds.size);
            assert_eq!(up.at(&row(340.), now.after(1.0)), row(340.));
        }
    }

    #[test]
    fn track_moves_and_reversals_start_at_the_current_outline() {
        let clock = Clock::new();
        let start = Time(1.0);
        let row = |y| Shape::ring(Bounds::new(point(px(0.0), px(y)), size(px(300.0), px(28.0))), 6.0, 1.0, 0.72, 0.0);
        let (first, next) = (row(50.0), row(78.0));
        let (a, b) = (Target::Track(AlbumKey(1), 0), Target::Track(AlbumKey(1), 1));
        let down = Morph::retarget(None, a, b, first, &clock, start).unwrap();
        let midway = start.after(0.05);
        let current = down.at(&next, midway);
        assert!(first.bounds.origin.y < current.bounds.origin.y && current.bounds.origin.y < next.bounds.origin.y);
        let reverse = Morph::retarget(Some(down), b, a, next, &clock, midway).unwrap();
        assert_eq!(reverse.at(&first, midway), current);
        assert_eq!(reverse.at(&first, midway.after(0.17)), first);
        assert!(Morph::retarget(None, Target::Strip, a, first, &clock, start).is_some());
        assert!(Morph::retarget(None, a, Target::Strip, first, &clock, start).is_some());
    }
}
