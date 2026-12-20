//! Building content for a size that is only known after layout.

use std::{cell::Cell, rc::Rc};

use gpui::{AnyElement, App, Bounds, Canvas, ContentMask, Pixels, Styled, Window, canvas, point, size};

/// How much wider a view will be once its container has finished animating.
///
/// A grid decides its column count from its width. While a side panel slides, the
/// width changes every frame, and the columns would reflow several times on the way.
/// The container writes the difference between its final and its current width here
/// each frame. The grid uses the final width to choose the column count once and
/// the current width to size the cells throughout the transition.
#[derive(Clone, Debug, Default)]
pub struct WidthHint(Rc<Cell<f32>>);

impl WidthHint {
    /// A hint of zero: the container is at rest.
    pub fn new() -> Self {
        Self::default()
    }

    /// The final width, using the actual layout and its device-pixel scale.
    pub fn target_width(&self, width: f32, scale: f32) -> Option<f32> {
        let pending = self.0.get();
        (pending != 0.0).then(|| ((width * scale).round() + pending).max(0.0) / scale)
    }

    /// Sets the width still to be gained (negative: lost) in device pixels.
    pub fn set(&self, pending: f32) {
        self.0.set(pending);
    }
}

/// An element that fills its parent and builds its content once its bounds are known.
///
/// Virtualized views need their size to decide what to build: how many columns fit,
/// which rows are visible. GPUI knows the size only after layout, so `build` runs
/// in the prepaint phase with the final bounds and its result is laid out inside them.
pub fn sized(build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> AnyElement + 'static) -> Canvas<AnyElement> {
    canvas(
        move |bounds, window, cx| {
            let mut element = build(bounds, window, cx);
            element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            element
        },
        |_, mut element, window, cx| element.paint(window, cx),
    )
    .size_full()
}

/// Like [`sized`], and the content is cut off above and below the bounds but not
/// beside them: shadows and glows that reach past the left and right edges stay
/// whole, so that no edge of the element shows where they would be cut.
///
/// For a list that scrolls vertically inside a region with open space beside it,
/// such as the grid between the side panels. The parent must not clip either.
pub fn sized_rows(
    build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> AnyElement + 'static,
) -> Canvas<AnyElement> {
    sized_rows_with_shadow(Pixels::default(), build)
}

/// Extends the top of the row clip for a shadow above the first item.
pub fn sized_rows_with_shadow(
    above: Pixels,
    build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> AnyElement + 'static,
) -> Canvas<AnyElement> {
    let mask = move |mut bounds: Bounds<Pixels>| {
        bounds.origin.y -= above;
        bounds.size.height += above;
        rows_mask(bounds)
    };
    canvas(
        move |bounds, window, cx| {
            let mut element = build(bounds, window, cx);
            window.with_content_mask(Some(mask(bounds)), |window| {
                element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            });
            element
        },
        move |bounds, mut element, window, cx| {
            window.with_content_mask(Some(mask(bounds)), |window| element.paint(window, cx));
        },
    )
    .size_full()
}

/// A mask as high as `bounds` and as wide as anything can be: GPUI intersects it with
/// the window's own.
fn rows_mask(bounds: Bounds<Pixels>) -> ContentMask<Pixels> {
    let reach = Pixels::from(100_000.0);
    ContentMask {
        bounds: Bounds {
            origin: point(bounds.origin.x - reach, bounds.origin.y),
            size: size(bounds.size.width + reach * 2.0, bounds.size.height),
        },
    }
}
