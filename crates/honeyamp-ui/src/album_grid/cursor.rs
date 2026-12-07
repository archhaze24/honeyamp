//! The keyboard cursor on its way from one kind of element to another: from a tile's
//! ring to the outline of a track in the open album, to a link under its title, and
//! back.
//!
//! Each of these draws its own cursor, and only one is on screen. When the cursor
//! moves to an element of another kind, a stand-in glides and changes shape from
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

use crate::motion::{Motion, Time, Tween, lerp};

/// How the stand-in travels: as the cells glide when the columns change.
pub(super) const MORPH: Motion = Motion::REFLOW;

/// What a cursor looks like where it is drawn, in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shape {
    pub bounds: Bounds<Pixels>,
    pub radius: f32,
    /// The width of its white border and the border's opacity.
    pub border: f32,
    pub border_alpha: f32,
    /// The opacity of its white fill.
    pub fill_alpha: f32,
    /// The opacity of its white glow.
    pub glow_alpha: f32,
}

impl Shape {
    /// A ring: a border of `width` and opacity `alpha` with a glow.
    pub fn ring(bounds: Bounds<Pixels>, radius: f32, width: f32, alpha: f32, glow_alpha: f32) -> Shape {
        Shape { bounds, radius, border: width, border_alpha: alpha, fill_alpha: 0.0, glow_alpha }
    }

    /// A pill filled at `alpha`, without a border.
    pub fn pill(bounds: Bounds<Pixels>, radius: f32, alpha: f32) -> Shape {
        Shape { bounds, radius, border: 0.0, border_alpha: 0.0, fill_alpha: alpha, glow_alpha: 0.0 }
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
            border_alpha: lerp(self.border_alpha, to.border_alpha, t),
            fill_alpha: lerp(self.fill_alpha, to.fill_alpha, t),
            glow_alpha: lerp(self.glow_alpha, to.glow_alpha, t),
        }
    }

    /// Paints the shape in white.
    pub fn paint(&self, window: &mut Window) {
        let white = |alpha: f32| Rgba { r: 1.0, g: 1.0, b: 1.0, a: alpha.clamp(0.0, 1.0) };
        let radius = Corners::all(px(self.radius.max(0.0)));
        if self.glow_alpha > 0.004 {
            let glow = BoxShadow {
                color: white(self.glow_alpha).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(30.0),
                spread_radius: px(0.0),
                inset: false,
            };
            window.paint_drop_shadows(self.bounds, radius, &[glow]);
        }
        window.paint_quad(quad(
            self.bounds,
            radius,
            white(self.fill_alpha),
            Edges::all(px(self.border.max(0.0))),
            white(self.border_alpha),
            BorderStyle::Solid,
        ));
    }
}

/// Where the cursor was drawn, noted while each frame is prepared.
pub(super) type Mark = Rc<Cell<Option<Shape>>>;

/// An element to put inside a cursor element, filling it: it notes the cursor's
/// `shape` at the element's place in `mark`. It paints nothing.
pub(super) fn marker(mark: &Mark, shape: Shape) -> Canvas<()> {
    let mark = mark.clone();
    canvas(move |bounds, _, _| mark.set(Some(shape.at(bounds))), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// The stand-in on its way.
#[derive(Clone, Copy, Debug)]
pub(super) struct Morph {
    pub from: Shape,
    pub progress: Tween,
}

impl Morph {
    /// Whether it is still on its way at `now`.
    pub fn moving(&self, now: Time) -> bool {
        !self.progress.done(now)
    }

    /// The stand-in at `now`, on its way to `to`.
    pub fn at(&self, to: &Shape, now: Time) -> Shape {
        self.from.towards(to, self.progress.value(now))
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
}
