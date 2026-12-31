//! Building content for a size that is only known after layout.

use std::{cell::Cell, rc::Rc};

use gpui::{AnyElement, App, Bounds, Canvas, ContentMask, IntoElement, Pixels, Styled, Window, canvas, point, size};

/// An animated detail drawn by the parent beside a cached view. Its placeholder
/// supplies the same bounds and clip until the view is laid out again.
#[derive(Clone)]
pub struct LiveSlot<T: Copy>(Rc<Cell<Option<Placement<T>>>>);

#[derive(Clone, Copy)]
struct Placement<T> {
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
    data: T,
}

impl<T: Copy> Default for LiveSlot<T> {
    fn default() -> Self {
        Self(Rc::new(Cell::new(None)))
    }
}

impl<T: Copy + 'static> LiveSlot<T> {
    /// Clear the previous placement when rebuilding the view, even if the
    /// detail has scrolled out or must paint inline under another layer.
    pub fn clear(&self) {
        self.0.set(None);
    }

    /// Whether the last layout reserved a place for the overlay.
    pub fn visible(&self) -> bool {
        self.0.get().is_some()
    }

    /// Reserve the same space the detail would occupy inline.
    pub fn placeholder(&self, data: T) -> Canvas<()> {
        self.reserve(data, false)
    }

    /// Keep a keyboard focus target in the dispatch tree even if layout
    /// leaves no room for it, for example below several rows of links.
    pub(crate) fn focusable_placeholder(&self, data: T) -> Canvas<()> {
        self.reserve(data, true)
    }

    fn reserve(&self, data: T, focusable: bool) -> Canvas<()> {
        let slot = self.clone();
        canvas(
            move |bounds, window, _| {
                let mask = window.content_mask();
                if focusable || bounds.intersects(&mask.bounds) {
                    slot.0.set(Some(Placement { bounds, mask, data }));
                }
            },
            |_, _, _, _| {},
        )
    }

    /// Paint beside a cached sibling. Its placeholder may be laid out later
    /// in this frame, so read the placement only once painting starts.
    pub(crate) fn paint_at(
        &self,
        paint: impl FnOnce(Bounds<Pixels>, T, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let slot = self.clone();
        canvas(|_, _, _| (), move |_, _, window, cx| slot.paint(window, cx, paint))
            .absolute()
            .size_full()
            .into_any_element()
    }

    /// Use the same placement inside an independently animated canvas.
    pub(crate) fn paint(
        &self,
        window: &mut Window,
        cx: &mut App,
        paint: impl FnOnce(Bounds<Pixels>, T, &mut Window, &mut App),
    ) {
        if let Some(Placement { bounds, mask, data }) = self.0.get() {
            window.with_content_mask(Some(mask), |window| paint(bounds, data, window, cx));
        }
    }

    /// Mount after the cached sibling with the placeholder's content mask.
    pub fn overlay(&self, build: impl FnOnce(T, &mut Window, &mut App) -> AnyElement + 'static) -> AnyElement {
        let slot = self.clone();
        canvas(
            move |_, window, cx| {
                let Placement { bounds, mask, data } = slot.0.get()?;
                let mut element = build(data, window, cx);
                window.with_content_mask(Some(mask), |window| {
                    element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                });
                Some((element, mask))
            },
            |_, placed, window, cx| {
                if let Some((mut element, mask)) = placed {
                    window.with_content_mask(Some(mask), |window| element.paint(window, cx));
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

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
    canvas(
        move |bounds, window, cx| {
            let mut element = build(bounds, window, cx);
            window.with_content_mask(Some(rows_mask(bounds)), |window| {
                element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            });
            element
        },
        move |bounds, mut element, window, cx| {
            window.with_content_mask(Some(rows_mask(bounds)), |window| element.paint(window, cx));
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
