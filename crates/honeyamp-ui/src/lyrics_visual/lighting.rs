//! Blend soft lights into the opaque backdrop before stretching it across the
//! window. The bars around the cover keep the full screen resolution.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{App, Bounds, Div, Pixels, RenderImage, Size, Window, canvas, div, prelude::*};
use smallvec::{SmallVec, smallvec};

use super::{CLOUDS, Cloud, Light, LyricsVisual, Scene, glow, halo, halo_bars, with_alpha};
use crate::{
    backdrop::{ReadingGround, ground_bounds, paint_ground},
    images::{ImageStore, render_bgra},
    soft_shadow::{Mask, SoftShadow},
};

#[derive(Clone, Copy)]
pub(super) enum Effect {
    Glow,
    Aurora,
    Halo(Bounds<Pixels>),
}

type Lights = SmallVec<[Light; 3]>;

impl Effect {
    pub(super) fn for_visual(visual: LyricsVisual, cover: Option<Bounds<Pixels>>) -> Option<Self> {
        match visual {
            LyricsVisual::Glow => Some(Self::Glow),
            LyricsVisual::Aurora => Some(Self::Aurora),
            LyricsVisual::Halo => Some(cover.map_or(Self::Glow, Self::Halo)),
            LyricsVisual::Drift | LyricsVisual::None => None,
        }
    }

    fn lights(self, scene: &Scene, bounds: Bounds<Pixels>) -> Lights {
        match self {
            Self::Glow => smallvec![glow(scene, bounds)],
            Self::Halo(cover) => Lights::from_slice(&halo(scene, cover + bounds.origin)),
            Self::Aurora => {
                let colors = scene.aurora_colors();
                CLOUDS
                    .iter()
                    .enumerate()
                    .map(|(i, cloud)| {
                        let level = scene.clouds[i];
                        let (shape, radius, blur) = cloud.shape(bounds, scene.flow, level);
                        Light { shape, radius, blur, color: with_alpha(colors[i], Cloud::opacity(level)) }
                    })
                    .collect()
            }
        }
    }

    // During a transition several effects may overlap. Only reuse the three
    // tiles when one effect has the whole layer to itself.
    pub(super) fn paint(
        self,
        scene: &Scene,
        bounds: Bounds<Pixels>,
        alpha: f32,
        tiles: Option<&[SoftShadow; 3]>,
        window: &mut Window,
        cx: &App,
    ) {
        for (i, light) in self.lights(scene, bounds).iter().enumerate() {
            if !tiles
                .is_some_and(|tiles| tiles[i].paint(light.shape, light.radius, light.blur, light.color, window, cx))
            {
                light.paint(window, alpha);
            }
        }
        if let Self::Halo(cover) = self {
            halo_bars(scene, alpha, cover + bounds.origin, window);
        }
    }

    // Only combine lights if one blur radius covers at least four background
    // texels. Test Aurora at rest, so a change of level can't flip the decision.
    pub(super) fn can_combine(self, viewport: Size<Pixels>, (cols, rows): (i32, i32)) -> bool {
        if !(3..=128).contains(&cols) || !(3..=128).contains(&rows) {
            return false;
        }
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);
        let step = (width / (cols - 2) as f32).max(height / (rows - 2) as f32);
        if width <= 0. || height <= 0. {
            return false;
        }
        match self {
            Self::Glow => 4.0 * step <= super::GLOW_BLUR,
            Self::Halo(cover) => 4.0 * step <= super::HALO_BLUR[0] * super::halo_scale(f32::from(cover.size.width)),
            Self::Aurora => {
                let usable = (height - crate::lyrics_screen::ROW_HEIGHT).max(1.0);
                CLOUDS.iter().all(|cloud| {
                    let diameter = (width * cloud.size.0).min(usable * cloud.size.1);
                    diameter >= 1.0 && 4.0 * step <= Cloud::blur(diameter) * 0.995
                })
            }
        }
    }
}

#[derive(Clone, PartialEq)]
struct Frame {
    ground: gpui::ImageId,
    scale: f32,
    viewport: Size<Pixels>,
    lights: Lights,
}

struct Last {
    frame: Frame,
    image: Arc<RenderImage>,
}

#[derive(Default, Clone)]
pub(super) struct Cache(Rc<RefCell<Option<Last>>>);

impl Cache {
    pub(super) fn clear(&self) {
        self.0.borrow_mut().take();
    }

    pub(super) fn layer(&self, ground: ReadingGround, tiles: [SoftShadow; 3], scene: Scene, effect: Effect) -> Div {
        let last = self.0.clone();
        let layer = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                if let Some(base) = ground.image(bounds, window, cx) {
                    let frame = Frame {
                        ground: base.id,
                        scale: window.scale_factor(),
                        viewport: window.viewport_size(),
                        lights: effect.lights(&scene, bounds),
                    };
                    let mut saved = last.borrow_mut();
                    if saved.as_ref().is_none_or(|old| old.frame != frame) {
                        *saved = frame.compose(&tiles, &base).map(|image| {
                            ImageStore::track(cx, &image);
                            Last { frame, image }
                        });
                    }
                    if saved.as_ref().is_some_and(|paint| paint_ground(&paint.image, bounds, window)) {
                        if let Effect::Halo(cover) = effect {
                            halo_bars(&scene, 1., cover + bounds.origin, window);
                        }
                        return;
                    }
                }
                // A failed atlas upload must still leave a readable background.
                ground.paint(bounds, window, cx);
                effect.paint(&scene, bounds, 1., None, window, cx);
            },
        );
        div().absolute().inset_0().child(layer.size_full())
    }
}

impl Frame {
    fn compose(&self, tiles: &[SoftShadow; 3], base: &RenderImage) -> Option<Arc<RenderImage>> {
        let map = base.size(0);
        let (width, height) = (map.width.0 as usize, map.height.0 as usize);
        let area = ground_bounds(self.viewport, (width as u32, height as u32));
        // Keep the ground in BGRA order and round only after the last light.
        let mut pixels: Vec<_> = base.as_bytes(0)?.iter().copied().map(f32::from).collect();
        for (i, light) in self.lights.iter().enumerate() {
            let (tile, mask) =
                tiles[i].sample(light.shape, light.radius, light.blur, with_alpha(light.color, 1.), self.scale)?;
            overlay(pixels.as_chunks_mut::<4>().0, width, area, self.scale, tile, &mask, light.color.a);
        }
        let bgra = pixels.iter().map(|&v| (v + 0.5) as u8).collect();
        render_bgra(width as u32, height as u32, bgra)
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
    mask: &Mask,
    opacity: f32,
) {
    let columns = mask.columns;
    let rows = mask.alpha.len() / columns;
    let x = coordinates((area.left(), area.right(), width), (tile.left(), tile.right(), columns), scale);
    let y = coordinates((area.top(), area.bottom(), pixels.len() / width), (tile.top(), tile.bottom(), rows), scale);
    let Some(left) = (0..width).position(|j| x(j).is_some()) else { return };
    let cols: Vec<_> = (left..width).map_while(x).collect();
    // Interpolate the two source rows once. Each destination pixel then
    // needs just two adjacent samples, even where the shadow stretches.
    let mut alpha = vec![0.; columns];
    for (row, line) in pixels.chunks_exact_mut(width).enumerate() {
        let Some((v, d)) = y(row) else { continue };
        let start = v * columns;
        let (above, below) = mask.alpha[start..start + 2 * columns].split_at(columns);
        for ((a, &top), &bottom) in alpha.iter_mut().zip(above).zip(below) {
            *a = (top + (bottom - top) * d) * opacity;
        }
        for (pixel, &(u, t)) in line[left..].iter_mut().zip(&cols) {
            let weight = alpha[u] + (alpha[u + 1] - alpha[u]) * t;
            for (dst, src) in pixel.iter_mut().zip(mask.bgra) {
                *dst += (src - *dst) * weight;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    #[test]
    fn use_the_backdrop_only_while_it_can_resolve_all_three_clouds() {
        let fits = |w, h| Effect::Aurora.can_combine(size(px(w), px(h)), (96, 96));
        for (w, h) in [(1100., 640.), (1240., 780.), (820., 940.), (2560., 1440.), (3840., 2160.)] {
            assert!(fits(w, h));
        }
        for (w, h) in [(7680., 480.), (10000., 320.), (480., 4200.), (0., 800.), (600., 82.)] {
            assert!(!fits(w, h));
        }
        for map in [(12, 96), (96, 10), (2, 96), (129, 129)] {
            assert!(!Effect::Aurora.can_combine(size(px(1240.), px(780.)), map));
        }
    }

    #[test]
    fn the_halo_tracks_the_size_of_the_cover_while_glow_spans_the_window() {
        let map = (96, 96);
        let wide = size(px(1240.), px(780.));
        let halo = |width| Effect::Halo(Bounds::new(point(px(10.), px(10.)), size(px(width), px(width))));
        assert!(halo(380.).can_combine(wide, map));
        assert!(!halo(100.).can_combine(wide, map));
        assert!(!halo(380.).can_combine(size(px(3840.), px(2160.)), map));
        assert!(Effect::Glow.can_combine(size(px(3840.), px(2160.)), map));
        assert!(!Effect::Glow.can_combine(size(px(7680.), px(4320.)), map));
        assert!(matches!(Effect::for_visual(LyricsVisual::Halo, None), Some(Effect::Glow)));
        assert!(Effect::for_visual(LyricsVisual::Drift, None).is_none());
    }

    #[test]
    fn sample_at_texel_centres_after_snapping_half_pixels_towards_zero() {
        let map = coordinates((px(-1.25), px(1.25), 2), (px(-2.), px(2.), 4), 2.);
        assert_eq!(map(0), Some((1, 0.0)));
        assert_eq!(map(1), Some((2, 0.0)));
    }

    #[test]
    fn a_fractional_footprint_keeps_both_weights_and_the_opaque_alpha() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(4.), px(4.)));
        let mask = Mask { columns: 2, alpha: vec![0., 0., 0., 1.], bgra: [64., 128., 192., 255.] };
        let ground = [0., 0., 0., 255.];
        let mut pixels = [ground; 16];
        overlay(&mut pixels, 4, area, 1., area, &mask, 0.5);
        // Pixel centres inside the four source texels are 1/4 and 3/4 of
        // the way across each axis. Only the bottom right source is lit.
        assert_eq!(pixels[5], [2., 4., 6., 255.]);
        assert_eq!(pixels[6], [6., 12., 18., 255.]);
        assert_eq!(pixels[9], pixels[6]);
        assert_eq!(pixels[10], [18., 36., 54., 255.]);
        assert_eq!(pixels.iter().filter(|&&p| p == ground).count(), 12);
    }

    #[test]
    fn blend_four_alpha_samples_and_leave_pixels_outside_the_cloud_untouched() {
        let area = Bounds::new(point(px(-4.), px(0.)), size(px(12.), px(4.)));
        let tile = Bounds::new(point(px(0.), px(0.)), size(px(4.), px(4.)));
        let mask =
            Mask { columns: 2, alpha: [0., 64., 128., 192.].map(|v| v / 255.).to_vec(), bgra: [0., 170., 255., 255.] };
        let ground = [85., 0., 85., 255.];
        let mut pixels = [ground; 3];
        overlay(&mut pixels, 3, area, 1., tile, &mask, 0.5);
        assert_eq!(pixels[0], ground);
        assert_eq!(pixels[2], ground);
        // The middle texel samples the centre of the tile at half opacity.
        // BGRA, with 48/255 of the cloud and the rest from the ground.
        assert_eq!(pixels[1].map(f32::round), [69., 32., 117., 255.]);
    }
}
