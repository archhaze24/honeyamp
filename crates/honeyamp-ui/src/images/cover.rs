//! Large, still covers share the same clipping at fractional scales.

use std::sync::Arc;

use gpui::{Bounds, Canvas, ObjectFit, Pixels, RenderImage, Window, canvas, point, prelude::*, px};

pub(crate) fn cover_canvas(image: Arc<RenderImage>, side: f32, radius: Pixels) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if let Err(error) = paint_cover(window, bounds, radius, &image) {
                eprintln!("Could not paint cover: {error:#}");
            }
        },
    )
    .size(px(side))
}

// GPUI rounds masks outwards. Keep each side just inside the shared device
// pixel boundary so floating point error cannot make two strips overlap.
pub(crate) fn strip_boundary(y: Pixels, scale: f32) -> (Pixels, Pixels) {
    let edge = (f32::from(y) * scale).round();
    (px((edge - 0.25) / scale), px((edge + 0.25) / scale))
}

// Sample the same image throughout the cover. Only the two edges need
// the rounded-corner shader. Cropping the image itself would round the
// texture coordinates at each cut and introduce seams on fractional scales.
fn paint_cover(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    radius: Pixels,
    image: &Arc<RenderImage>,
) -> gpui::Result<()> {
    let fit = ObjectFit::Cover.get_bounds(bounds, image.size(0));
    let paint = |window: &mut Window, radius| {
        window.paint_image(bounds, fit, gpui::Corners::all(radius), image.clone(), 0, false)
    };
    let visible = window.content_mask().bounds;
    let Some(strips) = cover_strips(bounds, visible, radius, window.scale_factor()) else {
        return paint(window, radius);
    };
    window.paint_layer(|window| {
        for (y, limit, corner) in strips {
            let strip = Bounds::from_corners(point(bounds.left(), y), point(bounds.right(), limit));
            if strip.intersects(&visible) {
                window.with_content_mask(Some(gpui::ContentMask { bounds: strip }), |window| paint(window, corner))?;
            }
        }
        Ok(())
    })
}

fn cover_strips(
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    radius: Pixels,
    scale: f32,
) -> Option<[(Pixels, Pixels, Pixels); 3]> {
    if bounds.size.height <= radius * 4. {
        return None;
    }
    let (top, start) = strip_boundary(bounds.top() + radius + px(1.), scale);
    let (end, bottom) = strip_boundary(bounds.bottom() - radius - px(1.), scale);
    // GPUI intersects masks before rounding. A viewport edge between
    // adjacent strips could otherwise erase the last visible pixel row.
    for edge in [visible.top(), visible.bottom()] {
        if (top..=start).contains(&edge) || (end..=bottom).contains(&edge) {
            return None;
        }
    }
    Some([(bounds.top(), top, radius), (start, end, px(0.)), (bottom, bounds.bottom(), radius)])
}

#[cfg(test)]
mod tests {
    #[test]
    fn clipped_cover_strips_leave_no_gap_at_fractional_scales() {
        use gpui::{Bounds, point, px, size};
        let rect = |top: f32, bottom: f32| Bounds::from_corners(point(px(0.), px(top)), point(px(144.), px(bottom)));
        let radius = px(12.);
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let bounds = Bounds::new(point(px(0.), px(186.)), size(px(144.), px(144.)));
            let strips = super::cover_strips(bounds, bounds, radius, scale).unwrap();
            let device = |y: gpui::Pixels| f32::from(y) * scale;
            for pair in strips.windows(2) {
                let edge = device(pair[0].1).ceil();
                assert_eq!(edge, device(pair[1].0).floor());
                let clipped = rect(0., (edge + 0.125) / scale);
                assert!(super::cover_strips(bounds, clipped, radius, scale).is_none());
                let clipped = rect((edge - 0.125) / scale, 501.);
                assert!(super::cover_strips(bounds, clipped, radius, scale).is_none());
            }
        }
    }
}
