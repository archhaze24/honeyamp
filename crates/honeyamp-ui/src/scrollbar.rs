//! A thin scrollbar for views that scroll by their own arithmetic.
//!
//! It only shows where the view is; scrolling is done with the wheel, the trackpad
//! and the keyboard.

use gpui::{Div, Hsla, div, prelude::*, px};

/// The shortest the thumb gets.
const MIN_THUMB: f32 = 28.0;
/// Space between the thumb and the edges of the view.
const INSET: f32 = 3.0;

/// The thumb of a scrollbar, from the top of the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    /// Top edge.
    pub top: f32,
    /// Height.
    pub height: f32,
}

/// Where the thumb is for a viewport over content of a given height, or `None` when
/// everything fits and no scrollbar is needed.
pub fn thumb(viewport: f32, content: f32, scroll: f32) -> Option<Thumb> {
    thumb_with_minimum(viewport, content, scroll, MIN_THUMB)
}

fn thumb_with_minimum(viewport: f32, content: f32, scroll: f32, minimum: f32) -> Option<Thumb> {
    let max_scroll = content - viewport;
    if max_scroll <= 0.5 || viewport <= 2.0 * INSET + minimum {
        return None;
    }
    let track = viewport - 2.0 * INSET;
    let height = (track * viewport / content).clamp(minimum, track);
    let top = INSET + (scroll / max_scroll).clamp(0.0, 1.0) * (track - height);
    Some(Thumb { top, height })
}

/// A wrapped button list can be just one button tall. Its scroll range
/// and the new offset are both available after the rows have been laid out.
pub(crate) fn compact(handle: &gpui::ScrollHandle, color: gpui::Rgba) -> gpui::Canvas<()> {
    let handle = handle.clone();
    gpui::canvas(
        |_, _, _| (),
        move |area, _, window, _| {
            let h = f32::from(area.size.height);
            let content = h + f32::from(handle.max_offset().y);
            if let Some(thumb) = thumb_with_minimum(h, content, -f32::from(handle.offset().y), 7.) {
                let position = gpui::point(area.right() - px(3.), area.top() + px(thumb.top));
                let bounds = gpui::Bounds::new(position, gpui::size(px(3.), px(thumb.height)));
                window.paint_quad(gpui::fill(bounds, color).corner_radii(px(1.5)));
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The scrollbar element: place it in a relatively positioned view.
pub fn bar(thumb: Thumb, color: impl Into<Hsla>) -> Div {
    div()
        .absolute()
        .right(px(INSET))
        .top(px(thumb.top))
        .w(px(4.0))
        .h(px(thumb.height))
        .rounded(px(2.0))
        .bg(color.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_visible_row_still_shows_its_scroll_position() {
        assert_eq!(thumb_with_minimum(22., 22., 0., 7.), None);
        let start = thumb_with_minimum(22., 500., 0., 7.).unwrap();
        let end = thumb_with_minimum(22., 500., 478., 7.).unwrap();
        assert_eq!(start.top, INSET);
        assert!(end.top > start.top);
        assert_eq!(end.top + end.height, 22. - INSET);
    }

    #[test]
    fn no_scrollbar_when_everything_fits() {
        assert_eq!(thumb(600.0, 600.0, 0.0), None);
        assert_eq!(thumb(600.0, 200.0, 0.0), None);
        assert_eq!(thumb(20.0, 2000.0, 0.0), None);
    }

    #[test]
    fn thumb_travels_the_whole_track() {
        let top = thumb(600.0, 2400.0, 0.0).expect("content is taller");
        assert_eq!(top.top, INSET);
        assert!((top.height - 594.0 / 4.0).abs() < 1e-3);
        let bottom = thumb(600.0, 2400.0, 1800.0).expect("content is taller");
        assert!((bottom.top + bottom.height - (600.0 - INSET)).abs() < 1e-3);
        let beyond = thumb(600.0, 2400.0, 9999.0).expect("content is taller");
        assert_eq!(beyond, bottom);
    }

    #[test]
    fn thumb_never_gets_too_short_to_see() {
        let thumb = thumb(600.0, 1.0e6, 5.0e5).expect("content is taller");
        assert_eq!(thumb.height, MIN_THUMB);
    }
}
