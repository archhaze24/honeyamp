//! All covers in a row cast the same soft shadow. Sample its profile once
//! and let the sprite atlas serve every tile, including on high DPI displays.

use std::sync::Arc;

use gpui::{App, Bounds, ContentMask, Corners, Pixels, RenderImage, Window, point, px};

use super::{COVER_SHADOW_BLUR as BLUR, COVER_SHADOW_Y, radius};
use crate::images::{ImageStore, render_image};
use crate::soft_shadow::erf;

pub(super) const INSET: f32 = 12.;
pub(super) const ALPHA: f32 = 0.75;
// Keep a transparent texel outside the mask so linear filtering never
// samples a neighbouring cover in the atlas.
const GUTTER: f32 = 3.;
// The outer 12 px of the sampled shadow have at most 1/255 opacity.
// Keep the full texture for filtering, but don't shade those pixels.
const CLIP: f32 = GUTTER + 12.;
const TAIL: f32 = 3. * BLUR + GUTTER;

#[derive(Default)]
pub(super) struct Shadow {
    side: u32,
    portrait: bool,
    image: Option<Arc<RenderImage>>,
}

impl Shadow {
    pub(super) fn prepare(&mut self, side: f32, portrait: bool, cx: &App) {
        let side = side.round() as u32;
        if self.side != side || self.portrait != portrait {
            self.side = side;
            self.portrait = portrait;
            self.image = rasterize(side, portrait);
            ImageStore::track_option(cx, self.image.as_ref());
        }
    }

    pub(super) fn image(&self, side: f32) -> Option<Arc<RenderImage>> {
        if self.side == side.round() as u32 { self.image.clone() } else { None }
    }
}

// As in GPUI's drop shadows, snap the inset shape outwards before applying
// the blur. Scrolling by a fraction of a pixel must not move the shadow alone.
pub(super) fn paint(window: &mut Window, bounds: Bounds<Pixels>, image: &Arc<RenderImage>) -> bool {
    let scale = window.scale_factor();
    let shape = (bounds + point(px(0.), px(COVER_SHADOW_Y))).dilate(px(-INSET));
    let start = |p: Pixels| px((f32::from(p) * scale).floor() / scale - TAIL);
    let end = |p: Pixels| px((f32::from(p) * scale).ceil() / scale + TAIL);
    let area = Bounds::from_corners(
        point(start(shape.left()), start(shape.top())),
        point(end(shape.right()), end(shape.bottom())),
    );
    let clip = ContentMask { bounds: area.dilate(px(-CLIP)) };
    window.with_content_mask(Some(clip), |window| {
        window.paint_image(area, area, Corners::default(), image.clone(), 0, false).is_ok()
    })
}

// Raph Levien's blurred rounded rectangle, specialized to a square with
// four equal corners. This is the same profile GPUI draws during a reflow.
fn rasterize(side: u32, portrait: bool) -> Option<Arc<RenderImage>> {
    if !(64..=512).contains(&side) {
        return None;
    }
    let half = side as f32 * 0.5 - INSET;
    let sigma = BLUR * std::f32::consts::SQRT_2;
    // GPUI keeps the original corner radius when it insets the shadow.
    let corner = if portrait { side as f32 * 0.5 } else { radius::COVER };
    let outer = corner.hypot(2. * sigma).min(half);
    let inner = corner.hypot(1.15 * sigma).min(half);
    let exponent = 2. * outer / inner;
    let peak = 0.5 * ALPHA * erf((half - corner * 0.25) / sigma);

    // One texel per two logical pixels is enough for a 26 px blur.
    let width = (half + TAIL).ceil() as usize;
    let stride = (half + TAIL) * 2. / width as f32;
    let axis = |i: usize| outer + TAIL - (i as f32 + 0.5) * stride;
    let mut rgba = vec![0; width * width * 4];
    for y in 0..width.div_ceil(2) {
        let v = axis(y);
        for x in 0..=y {
            let u = axis(x);
            let d = if v <= 0. {
                u
            } else if exponent == 2. {
                (u * u + v * v).sqrt()
            } else {
                (u.powf(exponent) + v.powf(exponent)).powf(exponent.recip())
            } - outer;
            let alpha = peak * (erf((2. * half + d) / sigma) - erf(d / sigma));
            let byte = (255. * alpha).round() as u8;
            for i in [x, width - x - 1] {
                for j in [y, width - y - 1] {
                    rgba[4 * (i * width + j) + 3] = byte;
                    rgba[4 * (j * width + i) + 3] = byte;
                }
            }
        }
    }
    render_image(width as u32, width as u32, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_has_a_transparent_border_and_equal_corners() {
        for side in [64, 103, 144, 185, 301, 512] {
            for portrait in [false, true] {
                let image = rasterize(side, portrait).unwrap();
                let width = image.size(0).width.0 as usize;
                let rgba = image.as_bytes(0).unwrap();
                let alpha = |x: usize, y: usize| rgba[(y * width + x) * 4 + 3];
                for i in 0..width {
                    assert_eq!(alpha(0, i), 0);
                    assert_eq!(alpha(i, 0), 0);
                    for j in 0..width.div_ceil(2) {
                        assert_eq!(alpha(i, j), alpha(j, i));
                        assert_eq!(alpha(i, j), alpha(i, width - 1 - j));
                    }
                }
            }
        }
        assert!(rasterize(1, false).is_none());
        assert!(rasterize(u32::MAX, false).is_none());
    }

    #[test]
    fn clipped_texels_are_within_one_alpha_level_of_transparent() {
        for side in [64, 65, 103, 134, 144, 185, 301, 511, 512] {
            for portrait in [false, true] {
                let image = rasterize(side, portrait).unwrap();
                let width = image.size(0).width.0 as usize;
                let rgba = image.as_bytes(0).unwrap();
                let stride = (side as f32 - 2. * INSET + 2. * TAIL) / width as f32;
                // Include the adjacent texel used by the bilinear filter.
                let rows = (CLIP / stride + 0.5).ceil() as usize;
                for pixel in &rgba.as_chunks::<4>().0[..width * rows] {
                    assert!(pixel[3] <= 1, "side {side}, alpha {}", pixel[3]);
                }
            }
        }
    }

    #[test]
    fn a_portrait_keeps_a_circular_shadow_at_the_same_inset() {
        let cover = rasterize(144, false).unwrap();
        let portrait = rasterize(144, true).unwrap();
        assert_eq!(cover.size(0), portrait.size(0));
        let width = portrait.size(0).width.0 as usize;
        let center = width / 2;
        let alpha = |image: &RenderImage, x: usize, y: usize| {
            image.as_bytes(0).unwrap()[4 * ((center + y) * width + center + x) + 3]
        };
        // At the same distance from the centre a portrait looks the same
        // on the diagonal as on the horizontal axis.
        for (x, y) in [(18, 24), (24, 18)] {
            assert!(alpha(&portrait, x, y).abs_diff(alpha(&portrait, 30, 0)) <= 2);
            assert!(alpha(&portrait, x, y) < alpha(&cover, x, y));
        }
    }

    #[test]
    fn a_cover_fades_along_the_gaussian_profile() {
        let image = rasterize(144, false).unwrap();
        let width = image.size(0).width.0 as usize;
        let rgba = image.as_bytes(0).unwrap();
        let center = width / 2;
        // The inset square ends 60 px from the centre. Sample along a
        // horizontal radius, allowing a level for the erf approximation.
        for (offset, expected) in [(0, 182), (30, 163), (60, 93), (78, 45), (100, 12), (120, 2)] {
            let value = rgba[(center * width + center + offset / 2) * 4 + 3];
            assert!(value.abs_diff(expected) <= 1, "offset {offset}: {value}");
        }
    }
}
