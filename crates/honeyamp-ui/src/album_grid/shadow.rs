//! All covers in a row cast the same soft shadow. Sample its profile once
//! and let the sprite atlas serve every tile, including on high DPI displays.

use std::sync::Arc;

use gpui::{App, Bounds, ContentMask, Corners, Pixels, RenderImage, Window, point, px};

use super::{COVER_SHADOW_BLUR as BLUR, COVER_SHADOW_Y, radius};
use crate::images::{ImageStore, render_image};
use crate::marquee::LiveTitles;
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

fn sprite(window: &mut Window, area: Bounds<Pixels>, image: &Arc<RenderImage>, clip: ContentMask<Pixels>) -> bool {
    window.with_content_mask(Some(clip), |window| {
        window.paint_image(area, area, Corners::default(), image.clone(), 0, false).is_ok()
    })
}

// The renderer rounds each mask outwards. Split in whole device pixels,
// then keep a quarter pixel inside each edge to make the round trip exact.
fn partition(bounds: Bounds<Pixels>, title: Bounds<Pixels>, scale: f32) -> [Bounds<Pixels>; 5] {
    let start = |p: Pixels| (f32::from(p) * scale).floor();
    let end = |p: Pixels| (f32::from(p) * scale).ceil();
    let (x, y, w, h) = (start(bounds.left()), start(bounds.top()), end(bounds.right()), end(bounds.bottom()));
    let cut = bounds.intersect(&title);
    let (l, t, r, b) = (start(cut.left()), start(cut.top()), end(cut.right()), end(cut.bottom()));
    let low = |v| px((v + 0.25) / scale);
    let high = |v| px((v - 0.25) / scale);
    [(l, t, r, b), (x, y, w, t), (x, b, w, h), (x, t, l, b), (r, t, w, b)]
        .map(|(x, y, r, b)| Bounds::from_corners(point(low(x), low(y)), point(high(r), high(b))))
}

// A neighbour's shadow can fall across a title drawn earlier in the row.
// Keep those pixels above the scrolling glyphs. Each piece still samples
// the full texture. The masks meet on device pixel boundaries.
fn split(
    window: &mut Window,
    area: Bounds<Pixels>,
    image: &Arc<RenderImage>,
    clip: ContentMask<Pixels>,
    titles: &[Bounds<Pixels>],
    overlays: &LiveTitles,
) -> bool {
    let Some((cut, remaining)) = titles.split_first() else {
        return sprite(window, area, image, clip);
    };
    let bounds = clip.bounds;
    if !bounds.intersects(cut) {
        return split(window, area, image, clip, remaining, overlays);
    }
    let [inside, outside @ ..] = partition(bounds, *cut, window.scale_factor());
    let mask = ContentMask { bounds: inside };
    let shadow = image.clone();
    overlays.above(move |window, _| {
        sprite(window, area, &shadow, mask);
    });
    outside
        .into_iter()
        .filter(|b| b.size.width > px(0.) && b.size.height > px(0.))
        .all(|bounds| split(window, area, image, ContentMask { bounds }, remaining, overlays))
}

// As in GPUI's drop shadows, snap the inset shape outwards before applying
// the blur. Scrolling by a fraction of a pixel must not move the shadow alone.
pub(super) fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    image: &Arc<RenderImage>,
    titles: &[Bounds<Pixels>],
    overlays: &LiveTitles,
) -> bool {
    let scale = window.scale_factor();
    let shape = (bounds + point(px(0.), px(COVER_SHADOW_Y))).dilate(px(-INSET));
    let start = |p: Pixels| px((f32::from(p) * scale).floor() / scale - TAIL);
    let end = |p: Pixels| px((f32::from(p) * scale).ceil() / scale + TAIL);
    let area = Bounds::from_corners(
        point(start(shape.left()), start(shape.top())),
        point(end(shape.right()), end(shape.bottom())),
    );
    let clip = ContentMask { bounds: area.dilate(px(-CLIP)) };
    if titles.is_empty() {
        return sprite(window, area, image, clip);
    }
    let clip = clip.intersect(&window.content_mask());
    if clip.bounds.size.width <= px(0.) || clip.bounds.size.height <= px(0.) {
        return true;
    }
    split(window, area, image, clip, titles, overlays)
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
    fn shadow_pieces_cover_each_device_pixel_once() {
        let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
        let bounds = rect(8.9, 15.1, 41.3, 32.8);
        for scale in [1.0_f32, 1.1, 1.25, 1.5, 1.75, 2.] {
            let pixels = |b: Bounds<Pixels>| {
                let start = |p: Pixels| (f32::from(p) * scale).floor() as i32;
                let end = |p: Pixels| (f32::from(p) * scale).ceil() as i32;
                (start(b.left())..end(b.right()), start(b.top())..end(b.bottom()))
            };
            for title in [
                rect(11.25, 20.25, 33.25, 14.5),
                rect(0., 0., 64., 24.9),
                rect(39.1, 32.9, 47., 24.),
                rect(9.05, 16., 40., 31.),
                rect(0., 0., 72., 64.),
            ] {
                let [front, rest @ ..] = partition(bounds, title, scale);
                assert_eq!(pixels(front), pixels(bounds.intersect(&title)));
                let (x, y) = pixels(bounds);
                let mut covered = std::collections::BTreeSet::new();
                for b in [front].into_iter().chain(rest) {
                    if b.size.width > px(0.) && b.size.height > px(0.) {
                        let (cols, rows) = pixels(b);
                        for row in rows {
                            for col in cols.clone() {
                                assert!(x.contains(&col) && y.contains(&row));
                                assert!(covered.insert((col, row)));
                            }
                        }
                    }
                }
                assert_eq!(covered.len(), x.len() * y.len());
            }
        }
    }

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
