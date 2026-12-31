//! Sample a wide, soft shadow once. Moving or scaling the shadow then costs a
//! single texture lookup per pixel. The parent supplies the changing opacity.

use std::{cell::RefCell, f32::consts::SQRT_2, rc::Rc, sync::Arc};

use gpui::{App, Bounds, ContentMask, Corners, Pixels, RenderImage, Rgba, Window, canvas, div, point, prelude::*, px};

use crate::images::{ImageStore, render_bgra};

// In units of the blur radius, the profile is independent of window scale.
const SAMPLES: f32 = 12.0;
const TAIL: f32 = 3.0;
const GUTTER: f32 = 1.0 / SAMPLES;
const MARGIN: f32 = TAIL + GUTTER;

#[derive(Clone, Copy, PartialEq)]
struct Profile {
    width: f32,
    height: f32,
    corner: f32,
    rgba: [u8; 4],
}

enum Tile {
    Image(Profile, Arc<RenderImage>),
    Mask(Profile, Rc<Mask>),
}

// The lyrics compositor samples a single channel. Only a separate shadow
// layer needs a full texture in the image store.
pub(crate) struct Mask {
    pub(crate) columns: usize,
    pub(crate) alpha: Vec<f32>,
    pub(crate) bgra: [f32; 4],
}

fn snapped(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let start = |x: Pixels| px((f32::from(x) * scale).floor() / scale);
    let end = |x: Pixels| px((f32::from(x) * scale).ceil() / scale);
    Bounds::from_corners(
        point(start(bounds.left()), start(bounds.top())),
        point(end(bounds.right()), end(bounds.bottom())),
    )
}

/// A reusable shadow for one shape. Clones share its most recent profile.
#[derive(Clone, Default)]
pub struct SoftShadow(Rc<RefCell<Option<Tile>>>);

impl SoftShadow {
    /// Paint behind the next child, which fills the same bounds. The opacity
    /// stays on the layer so the image can be reused throughout a fade.
    pub fn drop_layer(&self, corner: f32, y: f32, blur: f32, spread: f32, alpha: f32) -> gpui::Div {
        self.layer(corner, y, blur, spread, Rgba { r: 0., g: 0., b: 0., a: alpha })
    }

    pub(crate) fn glow_layer(&self, corner: f32, blur: f32, color: Rgba) -> gpui::Div {
        self.layer(corner, 0., blur, 0., color)
    }

    fn layer(&self, corner: f32, y: f32, blur: f32, spread: f32, color: Rgba) -> gpui::Div {
        let shadow = self.clone();
        let image = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let shape = (bounds + point(px(0.), px(y))).dilate(px(spread));
                let tint = Rgba { a: 1., ..color };
                if !shadow.paint(shape, corner, blur, tint, window, cx) {
                    let mut native = crate::theme::drop_shadow(y, blur, spread, 1.);
                    native[0].color = tint.into();
                    window.paint_drop_shadows(bounds, Corners::all(px(corner)), &native);
                }
            },
        );
        div().absolute().inset_0().opacity(color.a).child(image.size_full())
    }

    pub(crate) fn sample(
        &self,
        bounds: Bounds<Pixels>,
        corner: f32,
        blur: f32,
        color: Rgba,
        scale: f32,
    ) -> Option<(Bounds<Pixels>, Rc<Mask>)> {
        let profile = Profile::new(bounds.size.width.into(), bounds.size.height.into(), corner, blur, color)?;
        let mut tile = self.0.borrow_mut();
        let mask = match tile.as_ref() {
            Some(Tile::Mask(old, mask)) if *old == profile => mask.clone(),
            _ => {
                let mask = Rc::new(profile.mask());
                *tile = Some(Tile::Mask(profile, mask.clone()));
                mask
            }
        };
        Some((snapped(bounds, scale).dilate(px(blur * MARGIN)), mask))
    }

    // Bounds include spread and offset. A false result leaves the caller's
    // ordinary shadow as a fallback for unusual sizes or atlas exhaustion.
    pub(crate) fn paint(
        &self,
        bounds: Bounds<Pixels>,
        corner: f32,
        blur: f32,
        color: Rgba,
        window: &mut Window,
        cx: &App,
    ) -> bool {
        let Some(profile) = Profile::new(bounds.size.width.into(), bounds.size.height.into(), corner, blur, color)
        else {
            return false;
        };
        let mut tile = self.0.borrow_mut();
        let image = match tile.as_ref() {
            Some(Tile::Image(old, image)) if *old == profile => image.clone(),
            _ => {
                let Some(image) = profile.rasterize() else { return false };
                ImageStore::track(cx, &image);
                *tile = Some(Tile::Image(profile, image.clone()));
                image
            }
        };
        drop(tile);
        let shape = snapped(bounds, window.scale_factor());
        let area = shape.dilate(px(blur * MARGIN));
        let clip = ContentMask { bounds: shape.dilate(px(blur * TAIL)) };
        window.with_content_mask(Some(clip), |window| {
            window.paint_image(area, area, Corners::default(), image, 0, false).is_ok()
        })
    }
}

impl Profile {
    fn new(w: f32, h: f32, corner: f32, blur: f32, color: Rgba) -> Option<Self> {
        // A wide, short panel is cheap to sample. Bound both the longer
        // dimension and the total tile area, including the blur on each side.
        if blur < 12.
            || w.min(h) < 1.
            || w.max(h) > 96. * blur
            || (w / blur + 2. * MARGIN) * (h / blur + 2. * MARGIN) > 2048.
        {
            return None;
        }
        // Ignore rounding noise when the width, height and blur swell together.
        let units = |v: f32| (v / blur * 256.0).round() / 256.0;
        Some(Self {
            width: units(w),
            height: units(h),
            corner: units(corner),
            rgba: [color.r, color.g, color.b, color.a].map(|v| (v * 255.0).round() as u8),
        })
    }

    // Raph Levien's blurred rounded rectangle, with the same aspect correction
    // and Gaussian tail as GPUI. Only one quadrant needs to be sampled.
    fn mask(self) -> Mask {
        let Self { width, height, corner, rgba: [r, g, b, _] } = self;
        let edge = width.min(height);
        let outer = corner.hypot(2.0 * SQRT_2).min(edge * 0.5);
        let inner = corner.hypot(1.15 * SQRT_2).min(edge * 0.5);
        let power = 2.0 * outer / inner;
        let falloff = |side: f32| (-side * side / 8.0).exp();
        let delta = 1.25 * SQRT_2 * (falloff(width) - falloff(height));
        let (w, h) = (width + delta.min(0.0), height - delta.max(0.0));
        let peak = 0.5 * erf((w.max(h) * 0.5 - corner * 0.25) / SQRT_2);
        let axis = |side: f32, adjusted: f32| {
            let span = side + 2.0 * MARGIN;
            let count = (span * SAMPLES).ceil() as usize;
            let start = (span - adjusted) * 0.5 + outer;
            (count, move |i: usize| start - (i as f32 + 0.5) * (span / count as f32))
        };
        let (columns, across) = axis(width, w);
        let (rows, down) = axis(height, h);
        let mut pixels = vec![0.; rows * columns];
        // Each projection is shared by an entire row or column.
        let project = |u: f32| {
            if u <= 0. {
                0.
            } else if power == 2. {
                u * u
            } else {
                u.powf(power)
            }
        };
        let xs: Vec<_> = (0..columns.div_ceil(2)).map(across).map(|u| (u, project(u))).collect();
        for y in 0..rows.div_ceil(2) {
            let v = down(y);
            let vv = project(v);
            for (x, &(u, uu)) in xs.iter().enumerate() {
                let d = if u <= 0.0 || v <= 0.0 {
                    u.max(v)
                } else if power == 2.0 {
                    (uu + vv).sqrt()
                } else {
                    (uu + vv).powf(power.recip())
                } - outer;
                let alpha = peak * (erf((edge + d) / SQRT_2) - erf(d / SQRT_2));
                let i = y * columns;
                pixels[i + x] = alpha;
                pixels[i + columns - x - 1] = alpha;
            }
            pixels.copy_within(y * columns..(y + 1) * columns, (rows - y - 1) * columns);
        }
        Mask { columns, alpha: pixels, bgra: [b, g, r, 255].map(f32::from) }
    }

    fn rasterize(self) -> Option<Arc<RenderImage>> {
        let [r, g, b, a] = self.rgba;
        let Mask { columns, alpha, .. } = self.mask();
        let rows = alpha.len() / columns;
        let pixels =
            alpha.into_iter().map(|opacity| [b, g, r, (f32::from(a) * opacity).round() as u8]).collect::<Vec<_>>();
        render_bgra(columns as u32, rows as u32, pixels.into_flattened())
    }
}

pub(crate) fn erf(x: f32) -> f32 {
    let x = x * std::f32::consts::FRAC_2_SQRT_PI;
    let t = x * x;
    let p = x * (1. + t * (0.24295 + t * (0.03395 + t * 0.0104)));
    p / (1. + p * p).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: Rgba = Rgba { r: 0.1, g: 0.2, b: 0.8, a: 1.0 };

    #[test]
    fn a_cloud_reuses_its_tile_as_it_swells_but_follows_a_new_tint() {
        let profile =
            |scale: f32, color| Profile::new(630. * scale, 267. * scale, 133.5 * scale, 120.15 * scale, color).unwrap();
        let first = profile(1., BLUE);
        for i in 1..=30 {
            assert!(profile(1. + i as f32 * 0.01, BLUE) == first);
        }
        assert!(profile(1., Rgba { b: 0.1, ..BLUE }) != first);
        assert!(Profile::new(3600., 300., 12., 50., BLUE).is_some());
        assert!(Profile::new(2400., 2400., 12., 50., BLUE).is_none());
        assert!(Profile::new(6000., 100., 12., 50., BLUE).is_none());
    }

    #[test]
    fn scaling_a_light_reuses_the_mask_and_keeps_its_subpixel_placement() {
        let shadow = SoftShadow::default();
        let sample = |scale: f32, color| {
            let shape = Bounds::new(point(px(0.25), px(-0.25)), gpui::size(px(240. * scale), px(96. * scale)));
            shadow.sample(shape, 12. * scale, 48. * scale, color, 2.).unwrap()
        };
        let (small, mask) = sample(1., BLUE);
        let (large, next) = sample(2., BLUE);
        assert!(Rc::ptr_eq(&mask, &next));
        assert_eq!(small.left(), px(-48. * MARGIN));
        assert_eq!(small.top(), px(-0.5 - 48. * MARGIN));
        assert_eq!(large.right(), px(480.5 + 96. * MARGIN));
        let (_, other) = sample(2., Rgba { r: 0.3, ..BLUE });
        assert_ne!(other.bgra, mask.bgra);
        assert_eq!(other.alpha, mask.alpha);
    }

    #[test]
    fn mask_matches_the_texture_for_a_rounded_shadow() {
        let profile = Profile::new(340., 300., 18., 70., BLUE).unwrap();
        let mask = profile.mask();
        let image = profile.rasterize().unwrap();
        assert_eq!(mask.columns, image.size(0).width.0 as usize);
        let pixels = image.as_bytes(0).unwrap().as_chunks::<4>().0;
        assert_eq!(mask.alpha.len(), pixels.len());
        let [b, g, r, _] = mask.bgra.map(|v| v as u8);
        for (&alpha, &pixel) in mask.alpha.iter().zip(pixels) {
            assert_eq!(pixel, [b, g, r, (255. * alpha).round() as u8]);
        }
    }

    #[test]
    fn a_settled_glow_keeps_the_tint_alpha() {
        let glow = |alpha| Profile::new(136., 136., 18., 24., Rgba { a: alpha, ..BLUE }).unwrap();
        let bright = glow(1.).rasterize().unwrap();
        let dim = glow(0.3).rasterize().unwrap();
        assert!(glow(0.3) != glow(1.));
        let bright = bright.as_bytes(0).unwrap();
        let dim = dim.as_bytes(0).unwrap();
        assert_eq!(bright.len(), dim.len());
        for (src, dst) in bright.as_chunks::<4>().0.iter().zip(dim.as_chunks::<4>().0) {
            assert_eq!(src[..3], dst[..3]);
            assert!(dst[3].abs_diff((f32::from(src[3]) * 0.3).round() as u8) <= 1);
        }
    }

    #[test]
    fn the_long_and_short_axes_follow_the_rounded_shadow() {
        let image = Profile::new(630., 267., 133.5, 120.15, BLUE).unwrap().rasterize().unwrap();
        let size = image.size(0);
        let (w, h) = (size.width.0 as usize, size.height.0 as usize);
        let bytes = image.as_bytes(0).unwrap();
        let alpha = |x: usize, y: usize| bytes[(y * w + x) * 4 + 3];
        let (x, y) = (w / 2, h / 2);
        // Offsets are in thirds of two blur radii. The outer texel stays
        // clear of neighbouring atlas images even on the long axis.
        for (i, (across, down)) in
            [(176, 176), (176, 152), (172, 98), (132, 45), (74, 15), (30, 3)].into_iter().enumerate()
        {
            assert!(alpha(x - i * 8, y).abs_diff(across) <= 1);
            assert!(alpha(x, y - i * 8).abs_diff(down) <= 1);
        }
        assert_eq!(alpha(0, y), 0);
        assert_eq!(alpha(x, 0), 0);
        for i in 0..w {
            for j in 0..h {
                assert_eq!(alpha(i, j), alpha(w - 1 - i, h - 1 - j));
            }
        }
    }
}
