//! Composite Aurora on the shaded backdrop before the GPU stretches it across
//! the window. All three clouds keep their own motion and opacity.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{App, Bounds, Div, Pixels, RenderImage, Rgba, Size, canvas, div, prelude::*};

use super::{CLOUDS, Cloud, Scene, light, with_alpha};
use crate::{
    backdrop::{ReadingGround, ground_bounds, paint_ground},
    images::{ImageStore, render_image},
    soft_shadow::SoftShadow,
};

// Choose once for the viewport. An ultrawide or portrait window can stretch
// one texel past a cloud's edge. Keep separate layers if even the smallest
// resting cloud would have fewer than four samples per blur radius.
pub(super) fn can_combine(viewport: Size<Pixels>, (cols, rows): (i32, i32)) -> bool {
    if !(3..=128).contains(&cols) || !(3..=128).contains(&rows) {
        return false;
    }
    let width = f32::from(viewport.width);
    let height = f32::from(viewport.height);
    let step = (width / (cols - 2) as f32).max(height / (rows - 2) as f32);
    let usable = (height - crate::lyrics_screen::ROW_HEIGHT).max(1.0);
    width > 0.
        && height > 0.
        && CLOUDS.iter().all(|cloud| {
            let diameter = (width * cloud.size.0).min(usable * cloud.size.1);
            diameter >= 1.0 && 4.0 * step <= Cloud::blur(diameter) * 0.995
        })
}

#[derive(Clone, Copy, PartialEq)]
struct Frame {
    ground: gpui::ImageId,
    scale: f32,
    flow: f32,
    colors: [Rgba; 3],
    levels: [f32; 3],
}

struct Last {
    frame: Frame,
    image: Arc<RenderImage>,
}

#[derive(Default, Clone)]
pub(super) struct Aurora(Rc<RefCell<Option<Last>>>);

impl Aurora {
    pub(super) fn clear(&self) {
        self.0.borrow_mut().take();
    }

    pub(super) fn layer(&self, ground: ReadingGround, lights: [SoftShadow; 3], scene: Scene) -> Div {
        let last = self.0.clone();
        let layer = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let colors = scene.aurora_colors();
                if let Some(base) = ground.image(bounds, window, cx) {
                    let frame = Frame {
                        ground: base.id,
                        scale: window.scale_factor(),
                        flow: scene.flow,
                        colors,
                        levels: scene.clouds,
                    };
                    let mut saved = last.borrow_mut();
                    if saved.as_ref().is_none_or(|old| old.frame != frame) {
                        *saved = frame.compose(bounds, &lights, &base, window.viewport_size(), cx).map(|image| {
                            ImageStore::track(cx, &image);
                            Last { frame, image }
                        });
                    }
                    if saved.as_ref().is_some_and(|paint| paint_ground(&paint.image, bounds, window)) {
                        return;
                    }
                }
                // A failed atlas upload must still leave a readable background.
                ground.paint(bounds, window, cx);
                for (i, color) in colors.into_iter().enumerate() {
                    let level = scene.clouds[i];
                    let (shape, radius, blur) = CLOUDS[i].shape(bounds, scene.flow, level);
                    light(window, shape, radius, with_alpha(color, Cloud::opacity(level)), blur, 0.);
                }
            },
        );
        div().absolute().inset_0().child(layer.size_full())
    }
}

impl Frame {
    fn compose(
        self,
        bounds: Bounds<Pixels>,
        lights: &[SoftShadow; 3],
        base: &RenderImage,
        viewport: Size<Pixels>,
        cx: &App,
    ) -> Option<Arc<RenderImage>> {
        let map = base.size(0);
        let (width, height) = (map.width.0 as usize, map.height.0 as usize);
        let area = ground_bounds(viewport, (width as u32, height as u32));
        // Keep the opaque alpha and the original channel order through all
        // three blends. Round once, when converting BGRA back to RGBA.
        let mut pixels: Vec<_> =
            base.as_bytes(0)?.as_chunks::<4>().0.iter().map(|pixel| pixel.map(f32::from)).collect();
        for (i, cloud) in CLOUDS.iter().enumerate() {
            let level = self.levels[i];
            let (shape, radius, blur) = cloud.shape(bounds, self.flow, level);
            let tile = lights[i].sample(shape, radius, blur, with_alpha(self.colors[i], 1.0), self.scale, cx)?;
            overlay(&mut pixels, width, area, self.scale, tile.area, &tile.image, Cloud::opacity(level))?;
        }
        let mut rgba = Vec::with_capacity(width * height * 4);
        for [b, g, r, _] in pixels {
            rgba.extend([r, g, b, 255.].map(|v| (v + 0.5) as u8));
        }
        render_image(width as u32, height as u32, rgba)
    }
}

// Map texel centres between two images after GPUI snaps their edges to
// device pixels. Leave the gutter outside the linear sampler's footprint.
fn coordinates(
    dest: (Pixels, Pixels, usize),
    src: (Pixels, Pixels, usize),
    scale: f32,
) -> impl Fn(usize) -> Option<(usize, f32)> {
    let snap = |v: Pixels| {
        let d = f32::from(v) * scale;
        (d.abs() - 0.5).ceil().copysign(d)
    };
    let (start, end, n) = dest;
    let (low, high, count) = src;
    let ratio = count as f32 / (snap(high) - snap(low));
    let stride = (snap(end) - snap(start)) / n as f32 * ratio;
    let origin = (snap(start) - snap(low)) * ratio + 0.5 * stride - 0.5;
    move |i| {
        let pos = origin + i as f32 * stride;
        (pos >= 0.0 && pos < (count - 1) as f32).then(|| (pos as usize, pos.fract()))
    }
}

fn overlay(
    pixels: &mut [[f32; 4]],
    width: usize,
    area: Bounds<Pixels>,
    scale: f32,
    tile: Bounds<Pixels>,
    image: &RenderImage,
    opacity: f32,
) -> Option<()> {
    let size = image.size(0);
    let (columns, rows) = (size.width.0 as usize, size.height.0 as usize);
    let bytes = image.as_bytes(0)?;
    let x = coordinates((area.left(), area.right(), width), (tile.left(), tile.right(), columns), scale);
    let y = coordinates((area.top(), area.bottom(), pixels.len() / width), (tile.top(), tile.bottom(), rows), scale);
    let cols: Vec<_> = (0..width).filter_map(|j| x(j).map(|(u, t)| (j, 4 * u + 3, t))).collect();
    // Only the alpha channel varies across a shadow.
    let color = [bytes[0], bytes[1], bytes[2], 255].map(f32::from);
    for (row, line) in pixels.chunks_exact_mut(width).enumerate() {
        let Some((v, d)) = y(row) else { continue };
        let start = v * columns * 4;
        for &(j, index, t) in &cols {
            let pair = |k: usize| {
                let p = f32::from(bytes[k]);
                p + (f32::from(bytes[k + 4]) - p) * t
            };
            let upper = pair(start + index);
            let lower = pair(start + index + columns * 4);
            let alpha = (upper + (lower - upper) * d) * (opacity / 255.);
            let pixel = &mut line[j];
            for channel in 0..4 {
                pixel[channel] += (color[channel] - pixel[channel]) * alpha;
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    #[test]
    fn use_the_backdrop_only_while_it_can_resolve_all_three_clouds() {
        let fits = |w, h| can_combine(size(px(w), px(h)), (96, 96));
        for (w, h) in [(1100., 640.), (1240., 780.), (820., 940.), (2560., 1440.), (3840., 2160.)] {
            assert!(fits(w, h));
        }
        for (w, h) in [(7680., 480.), (10000., 320.), (480., 4200.), (0., 800.), (600., 82.)] {
            assert!(!fits(w, h));
        }
        for map in [(12, 96), (96, 10), (2, 96), (129, 129)] {
            assert!(!can_combine(size(px(1240.), px(780.)), map));
        }
    }

    #[test]
    fn sample_at_texel_centres_after_snapping_half_pixels_towards_zero() {
        let map = coordinates((px(-1.25), px(1.25), 2), (px(-2.), px(2.), 4), 2.);
        assert_eq!(map(0), Some((1, 0.0)));
        assert_eq!(map(1), Some((2, 0.0)));
    }

    #[test]
    fn blend_four_alpha_samples_and_leave_pixels_outside_the_cloud_untouched() {
        let area = Bounds::new(point(px(-4.), px(0.)), size(px(12.), px(4.)));
        let tile = Bounds::new(point(px(0.), px(0.)), size(px(4.), px(4.)));
        let rgba = [0, 64, 128, 192].into_iter().flat_map(|alpha| [255, 170, 0, alpha]).collect();
        let image = render_image(2, 2, rgba).unwrap();
        let ground = [85., 0., 85., 255.];
        let mut pixels = [ground; 3];
        overlay(&mut pixels, 3, area, 1., tile, &image, 0.5).unwrap();
        assert_eq!(pixels[0], ground);
        assert_eq!(pixels[2], ground);
        // The middle texel samples the centre of the tile at half opacity.
        // BGRA, with 48/255 of the cloud and the rest from the ground.
        assert_eq!(pixels[1].map(f32::round), [69., 32., 117., 255.]);
    }
}
