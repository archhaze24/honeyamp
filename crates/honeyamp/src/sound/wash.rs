//! Dither the two faint accent gradients once per window size and cover.
//! The live layers stay on the GPU while the window or the theme changes.

use std::{sync::Arc, time::Duration};

use gpui::{
    Context, Corners, Pixels, RenderImage, Rgba, Size, Task, Window, canvas, fill, linear_color_stop, linear_gradient,
    prelude::*, px, rgb,
};
use honeyamp_ui::{
    backdrop::ground_bounds,
    images::{ImageStore, render_image},
    theme::radius,
    tint::{gradient_position, mix},
};

use super::{SoundWindow, view::card_size};

pub(super) const BASE: u32 = 0x19191d;
const LIGHTS: [(f32, f32, f32); 2] = [(150., 0.092, 0.44), (325., 0.037, 0.33)];

#[derive(Default)]
pub(super) struct Wash {
    requested: Option<Spec>,
    image: Option<Arc<RenderImage>>,
    worker: Option<Task<()>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Spec {
    accent: Rgba,
    size: Size<Pixels>,
    texels: (u32, u32),
}

impl Spec {
    fn new(accent: Rgba, size: Size<Pixels>, scale: f32) -> Self {
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        // Keep the grain at display resolution where possible. Bound texture
        // memory on large displays and leave a guard texel at each atlas edge.
        let scale = scale.min(1534. / w.max(h).max(1.));
        let side = |n: f32| (n * scale).round().max(1.) as u32 + 2;
        Self { accent, size, texels: (side(w), side(h)) }
    }

    fn rasterize(self) -> Option<Arc<RenderImage>> {
        let (w, h) = (f32::from(self.size.width), f32::from(self.size.height));
        let (width, height) = self.texels;
        let lamps = LIGHTS.map(|(angle, alpha, end)| (gradient_position(angle, w, h), alpha, end));
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        let at = |i: u32, side: u32| (i as f32 - 0.5) / (side - 2) as f32 - 0.5;
        let base = rgb(BASE);
        for row in 0..height {
            let y = h * at(row, height);
            for col in 0..width {
                let x = w * at(col, width);
                let mut color = base;
                for (position, alpha, end) in &lamps {
                    let t = position(x, y);
                    color = mix(color, self.accent, alpha * (1. - t / end).max(0.));
                }
                let bias = threshold(col, row);
                let byte = |v: f32| (v * 255. + bias) as u8;
                rgba.extend([byte(color.r), byte(color.g), byte(color.b), 255]);
            }
        }
        render_image(width, height, rgba)
    }
}

// Use each quarter of the rounding interval once in a 2×2 block. Vary the
// order between blocks, never between frames or between colour channels.
fn threshold(x: u32, y: u32) -> f32 {
    let block = (x >> 1) | ((y >> 1) << 16);
    let hash = block.wrapping_mul(0x9e37_79b9);
    let hash = (hash ^ (hash >> 16)).wrapping_mul(0x85eb_ca6b);
    let index = ((x ^ y) & 1) * 2 + (y & 1);
    let quarter = index ^ (hash >> 30);
    let fraction = (hash >> 16) & 255;
    ((quarter * 256 + fraction) as f32 + 0.5) / 1024.
}

impl Wash {
    fn prepare(&mut self, spec: Spec, cx: &mut Context<SoundWindow>) {
        if self.requested == Some(spec) {
            return;
        }
        self.requested = Some(spec);
        self.image = None;
        self.worker = Some(cx.spawn(async move |view, cx| {
            // A new resize cancels this wait before allocating another texture.
            cx.background_executor().timer(Duration::from_millis(64)).await;
            let image = cx.background_executor().spawn(async move { spec.rasterize() }).await;
            let _ = view.update(cx, |view, cx| {
                if view.wash.requested == Some(spec)
                    && let Some(image) = image
                {
                    ImageStore::track(cx, &image);
                    view.wash.image = Some(image);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn element(
        &mut self,
        accent: Rgba,
        settled: bool,
        window: &Window,
        cx: &mut Context<SoundWindow>,
    ) -> impl IntoElement + use<> {
        let texture = if settled {
            let spec = Spec::new(accent, card_size(window), window.scale_factor());
            self.prepare(spec, cx);
            self.image.clone().map(|image| (image, spec.texels))
        } else {
            None
        };
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if let Some((image, texels)) = texture {
                    let whole = ground_bounds(bounds.size, texels) + bounds.origin;
                    let corners = Corners::all(px(radius::CARD - 1.));
                    if window.paint_image(bounds, whole, corners, image, 0, false).is_ok() {
                        return;
                    }
                }
                for (angle, alpha, stop) in LIGHTS {
                    let light = linear_gradient(
                        angle,
                        linear_color_stop(Rgba { a: alpha, ..accent }, 0.),
                        linear_color_stop(Rgba { a: 0., ..accent }, stop),
                    );
                    window.paint_quad(fill(bounds, light).corner_radii(px(radius::CARD - 1.)));
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_corners_follow_the_accent_and_the_centre_keeps_the_base() {
        let size = gpui::size(px(96.), px(68.));
        let spec = Spec::new(rgb(0xff0000), size, 1.);
        let r = spec.rasterize().unwrap();
        let b = Spec::new(rgb(0x0000ff), size, 1.).rasterize().unwrap();
        let bytes = |image: &RenderImage, x: usize, y: usize| {
            let i = 4 * (y * spec.texels.0 as usize + x);
            let buf = image.as_bytes(0).unwrap();
            [buf[i + 2], buf[i + 1], buf[i], buf[i + 3]]
        };
        for (x, y) in [(1, 1), (96, 68)] {
            assert!(bytes(&r, x, y)[0] > bytes(&b, x, y)[0]);
            assert!(bytes(&b, x, y)[2] > bytes(&r, x, y)[2]);
        }
        assert_eq!(bytes(&r, 49, 35), [25, 25, 29, 255]);
    }

    #[test]
    fn rounding_is_locally_balanced_and_retains_fractional_shades() {
        for x in (0..256).step_by(2) {
            let mut quarters = [false; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                quarters[(threshold(x + dx, 48 + dy) * 4.) as usize] = true;
            }
            assert!(quarters.into_iter().all(|q| q));
        }
        let spec = Spec::new(rgb(0xaaaaaa), gpui::size(px(800.), px(600.)), 1.);
        let texture = spec.rasterize().unwrap();
        let data = texture.as_bytes(0).unwrap();
        let samples = data.as_chunks::<4>().0.iter().skip(161 * spec.texels.0 as usize + 1).take(550);
        let mut previous = 0;
        let mut changes = 0;
        for px in samples {
            assert_eq!(px[1], px[2]);
            changes += usize::from(px[2] != previous);
            previous = px[2];
        }
        assert!(changes > 75, "{changes}");
    }
}
