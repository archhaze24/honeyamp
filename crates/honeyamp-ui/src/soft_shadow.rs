//! Sample a wide, soft shadow once. Moving or scaling the shadow then costs a
//! single texture lookup per pixel. The parent supplies the changing opacity.

use std::{cell::RefCell, f32::consts::SQRT_2, rc::Rc, sync::Arc};

use gpui::{App, Bounds, ContentMask, Corners, Pixels, RenderImage, Rgba, Window, canvas, div, point, prelude::*, px};

use crate::images::{ImageStore, render_image};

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

struct Tile {
    profile: Profile,
    image: Arc<RenderImage>,
}

pub(crate) struct ShadowSample {
    pub(crate) area: Bounds<Pixels>,
    pub(crate) image: Arc<RenderImage>,
    clip: ContentMask<Pixels>,
}

/// A reusable shadow for one shape. Clones share its most recent profile.
#[derive(Clone, Default)]
pub struct SoftShadow(Rc<RefCell<Option<Tile>>>);

impl SoftShadow {
    /// Paint behind the next child, which fills the same bounds. The opacity
    /// stays on the layer so the image can be reused throughout a fade.
    pub fn drop_layer(&self, corner: f32, y: f32, blur: f32, spread: f32, alpha: f32) -> gpui::Div {
        let shadow = self.clone();
        let image = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let shape = (bounds + point(px(0.), px(y))).dilate(px(spread));
                let black = Rgba { r: 0., g: 0., b: 0., a: 1. };
                if !shadow.paint(shape, corner, blur, black, window, cx) {
                    let native = crate::theme::drop_shadow(y, blur, spread, 1.);
                    window.paint_drop_shadows(bounds, Corners::all(px(corner)), &native);
                }
            },
        );
        div().absolute().inset_0().opacity(alpha).child(image.size_full())
    }

    // The full tile includes one texel beyond the visible tail so that
    // both the GPU and Aurora can sample it with linear filtering.
    pub(crate) fn sample(
        &self,
        bounds: Bounds<Pixels>,
        corner: f32,
        blur: f32,
        color: Rgba,
        scale: f32,
        cx: &App,
    ) -> Option<ShadowSample> {
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        let profile = Profile::new(w, h, corner, blur, color)?;
        let mut tile = self.0.borrow_mut();
        if tile.as_ref().is_none_or(|t| t.profile != profile) {
            let image = profile.rasterize()?;
            ImageStore::track(cx, &image);
            *tile = Some(Tile { profile, image });
        }
        let image = tile.as_ref().unwrap().image.clone();
        let start = |x: Pixels| px((f32::from(x) * scale).floor() / scale);
        let end = |x: Pixels| px((f32::from(x) * scale).ceil() / scale);
        let shape = Bounds::from_corners(
            point(start(bounds.left()), start(bounds.top())),
            point(end(bounds.right()), end(bounds.bottom())),
        );
        let area = shape.dilate(px(blur * MARGIN));
        let clip = ContentMask { bounds: shape.dilate(px(blur * TAIL)) };
        Some(ShadowSample { area, clip, image })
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
        let Some(ShadowSample { area, clip, image }) =
            self.sample(bounds, corner, blur, color, window.scale_factor(), cx)
        else {
            return false;
        };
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
    fn rasterize(self) -> Option<Arc<RenderImage>> {
        let Self { width, height, corner, rgba: [r, g, b, a] } = self;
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
        let mut pixels = vec![0; rows * columns * 4];
        for y in 0..rows.div_ceil(2) {
            let v = down(y);
            for x in 0..columns.div_ceil(2) {
                let u = across(x);
                let d = if u <= 0.0 || v <= 0.0 {
                    u.max(v)
                } else if power == 2.0 {
                    (u * u + v * v).sqrt()
                } else {
                    (u.powf(power) + v.powf(power)).powf(power.recip())
                } - outer;
                let alpha = peak * (erf((edge + d) / SQRT_2) - erf(d / SQRT_2));
                let pixel = [r, g, b, (f32::from(a) * alpha).round() as u8];
                for j in [y, rows - y - 1] {
                    for i in [x, columns - x - 1] {
                        let offset = 4 * (j * columns + i);
                        pixels[offset..offset + 4].copy_from_slice(&pixel);
                    }
                }
            }
        }
        render_image(columns as u32, rows as u32, pixels)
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
