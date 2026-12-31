//! The window's ground: a blurred cover that cross-fades when the cover changes.
//!
//! GPUI cannot blur what lies behind an element, so the atmosphere is an image
//! prepared ahead ([`crate::images::backdrop`]) and stretched over the window. Glass
//! panels are translucent fills over it. Where content has to dissolve into the
//! ground (the last row of the grid) the same image is painted again over the
//! content in thin strips of rising opacity, aligned with the ground below.
//!
//! The image is small and stretched far, so every texel covers many pixels, and the
//! GPU filters between texels. At the image's edges that filter would reach into
//! whatever lies next to it in GPUI's texture atlas and draw a dark or light seam
//! along the window's edges. The image is therefore drawn one texel larger on every
//! side than the window ([`ground_bounds`]): the outermost texels lie outside the
//! window and only the clean inside is seen.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Bounds, ContentMask, Corners, Div, Pixels, RenderImage, Rgba, Size, Window, canvas, div, fill, point,
    prelude::*, relative, size,
};

use crate::{
    fades,
    images::ImageStore,
    motion::{Clock, Motion, Time, Tween},
};

/// Strips a fade is made of. More are not visible; fewer show as steps.
const FADE_STEPS: usize = 20;

/// Darken the reading side of the lyrics screen. On a settled cover, apply
/// this to the small opaque backdrop once instead of blending a second
/// full-window layer on every frame.
const READING_ANGLE: f32 = 100.0;
const DARKEN: f32 = 0.3;

pub(crate) fn reading_veil() -> gpui::Background {
    let black = |a| Rgba { r: 0.0, g: 0.0, b: 0.0, a };
    gpui::linear_gradient(
        READING_ANGLE,
        gpui::linear_color_stop(black(0.0), 0.0),
        gpui::linear_color_stop(black(DARKEN), 1.0),
    )
}

struct ReadingImage {
    viewport: Size<Pixels>,
    clip: Bounds<Pixels>,
    ground: Rgba,
    image: Arc<RenderImage>,
}

fn reading_texels(source: Option<&RenderImage>) -> (i32, i32) {
    source.map_or((96, 96), |image| {
        let map = image.size(0);
        (map.width.0, map.height.0)
    })
}

fn shade_image(
    source: Option<&RenderImage>,
    ground: Rgba,
    viewport: Size<Pixels>,
    clip: Bounds<Pixels>,
) -> Option<Arc<RenderImage>> {
    let (w, h) = (f32::from(clip.size.width), f32::from(clip.size.height));
    let (cols, rows) = reading_texels(source);
    if w <= 0.0 || h <= 0.0 || !(3..=128).contains(&cols) || !(3..=128).contains(&rows) {
        return None;
    }
    let area = ground_bounds(viewport, (cols as u32, rows as u32));
    let origin = area.origin - clip.center();
    let t = crate::tint::gradient_position(READING_ANGLE, w, h);
    let cell_x = f32::from(area.size.width) / cols as f32;
    let cell_y = f32::from(area.size.height) / rows as f32;
    let mut rgba = match source {
        Some(image) => image.as_bytes(0)?.to_vec(),
        None => [ground.b, ground.g, ground.r, 1.].map(|v| (v * 255.).round() as u8).repeat((cols * rows) as usize),
    };
    for (row, line) in rgba.chunks_exact_mut(4 * cols as usize).enumerate() {
        let y = f32::from(origin.y) + cell_y * (row as f32 + 0.5);
        for (col, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = f32::from(origin.x) + cell_x * (col as f32 + 0.5);
            let keep = 1.0 - DARKEN * t(x, y);
            pixel.swap(0, 2); // RenderImage stores BGRA.
            for channel in &mut pixel[..3] {
                *channel = (f32::from(*channel) * keep).round() as u8;
            }
        }
    }
    crate::images::render_image(cols as u32, rows as u32, rgba)
}

#[derive(Clone)]
struct Layer {
    opaque: bool,
    /// The image, or `None` for the plain ground colour.
    image: Option<Arc<RenderImage>>,
    opacity: Tween,
}

/// The stack of ground images of a window: the current one and, during a change,
/// the ones it is fading in over.
#[derive(Clone, Default)]
pub struct Backdrop {
    layers: Vec<Layer>,
    reading: Rc<RefCell<Option<ReadingImage>>>,
}

/// Where a ground image of `texels` (width and height in texels) is drawn for a
/// window of `window` logical pixels: stretched so that its outermost row and column
/// of texels on every side lie just outside the window. Images of fewer than three
/// texels a side are simply stretched over the window.
///
/// ```
/// use gpui::{px, size};
/// use honeyamp_ui::backdrop::ground_bounds;
///
/// // 98 texels, of which the 96 inner ones span the 960 pixels of the window.
/// let bounds = ground_bounds(size(px(960.0), px(480.0)), (98, 98));
/// assert_eq!(bounds.origin.x, px(-10.0));
/// assert_eq!(bounds.size.width, px(980.0));
/// assert_eq!(bounds.origin.y, px(-5.0));
/// ```
pub fn ground_bounds(window: Size<Pixels>, texels: (u32, u32)) -> Bounds<Pixels> {
    let margin = |extent: Pixels, texels: u32| {
        if texels < 3 { Pixels::ZERO } else { extent / (texels - 2) as f32 }
    };
    let (margin_x, margin_y) = (margin(window.width, texels.0), margin(window.height, texels.1));
    Bounds {
        origin: point(-margin_x, -margin_y),
        size: size(window.width + margin_x * 2.0, window.height + margin_y * 2.0),
    }
}

/// Paints a ground image as [`ground_bounds`] places it, clipped to `clip`.
pub(crate) fn paint_ground(image: &Arc<RenderImage>, clip: Bounds<Pixels>, window: &mut Window) -> bool {
    let texels = image.size(0);
    let texels = (u32::try_from(texels.width.0).unwrap_or(0), u32::try_from(texels.height.0).unwrap_or(0));
    let whole = ground_bounds(window.viewport_size(), texels);
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        // The image bounds and the painted bounds are the same, so GPUI draws the whole
        // texture and the mask alone cuts it; a sub-rectangle would be snapped to
        // whole texels and no longer line up with the rest of the ground.
        window.paint_image(whole, whole, Corners::default(), image.clone(), 0, false).is_ok()
    })
}

// An opaque, settled backdrop can be painted together with the lyrics visual.
#[derive(Clone)]
pub(crate) struct ReadingGround {
    source: Option<Arc<RenderImage>>,
    ground: Rgba,
    cache: Rc<RefCell<Option<ReadingImage>>>,
}

impl ReadingGround {
    pub(crate) fn texels(&self) -> (i32, i32) {
        reading_texels(self.source.as_deref())
    }

    pub(crate) fn image(&self, clip: Bounds<Pixels>, window: &Window, cx: &gpui::App) -> Option<Arc<RenderImage>> {
        let viewport = window.viewport_size();
        let ground = self.ground;
        let mut saved = self.cache.borrow_mut();
        if saved.as_ref().is_none_or(|old| old.viewport != viewport || old.clip != clip || old.ground != ground) {
            *saved = shade_image(self.source.as_deref(), ground, viewport, clip).map(|image| {
                ImageStore::track(cx, &image);
                ReadingImage { viewport, clip, ground, image }
            });
        }
        saved.as_ref().map(|bg| bg.image.clone())
    }

    pub(crate) fn paint(&self, clip: Bounds<Pixels>, window: &mut Window, cx: &gpui::App) {
        if self.image(clip, window, cx).is_some_and(|image| paint_ground(&image, clip, window)) {
            return;
        }
        if !self.source.as_ref().is_some_and(|image| paint_ground(image, clip, window)) {
            window.paint_quad(fill(clip, self.ground));
        }
        window.paint_quad(fill(clip, reading_veil()));
    }

    pub(crate) fn layer(self) -> Div {
        div()
            .absolute()
            .inset_0()
            .child(canvas(|_, _, _| (), move |clip, _, window, cx| self.paint(clip, window, cx)).size_full())
    }
}

impl Backdrop {
    /// A backdrop that shows only the ground colour.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fades to a new image, or to the plain ground colour with `None`. The image
    /// shown already (the album's cover for its next track) changes nothing. The plain
    /// ground waits a moment ([`fades::COVER_GRACE`]) before it fades in over an
    /// image: the next cover usually arrives meanwhile and takes its place, so the
    /// window goes from one cover to the next in one fade.
    pub fn set(&mut self, image: Option<Arc<RenderImage>>, cx: &gpui::App) {
        ImageStore::track_option(cx, image.as_ref());
        let clock = Clock::global(cx);
        let now = clock.now();
        // Playback continues even when the window never gets a frame.
        self.prune(now);
        if let Some(top) = self.layers.last() {
            let same = match (&top.image, &image) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.id == b.id,
                (None, None) => true,
                _ => false,
            };
            if same {
                return;
            }
            if top.opacity.value(now) <= 0.0 && top.opacity.target() > 0.0 {
                // It has not begun to show: the new image takes its turn.
                self.layers.pop();
            }
        }
        let start = match self.layers.last() {
            Some(top) if image.is_none() && top.image.is_some() => now.after(fades::COVER_GRACE),
            _ => now,
        };
        let opacity = if self.layers.is_empty() && image.is_none() {
            Tween::fixed(1.0)
        } else {
            clock.tween_at(start, 0.0, 1.0, Motion::TINT)
        };
        let opaque = image.as_deref().is_some_and(crate::images::opaque_frame);
        self.layers.push(Layer { image, opacity, opaque });
        // Other views may still be displaying a clone of the previous backdrop.
        self.reading = Default::default();
    }

    /// Whether a cross-fade is running.
    pub fn is_animating(&self, now: Time) -> bool {
        self.layers.iter().any(|layer| !layer.opacity.done(now))
    }

    /// Forgets the layers that are fully covered; the [`ImageStore`] frees their
    /// textures once nothing else holds them. Call it once per frame from the view
    /// that owns the backdrop.
    pub fn prune(&mut self, now: Time) {
        if let Some(top_opaque) = self.layers.iter().rposition(|layer| layer.opacity.done(now)) {
            self.layers.drain(..top_opaque);
        }
    }

    // The lyrics veil and the backdrop touch only once the transition ends.
    // Keep both draws during the fade or when the image lets light through.
    pub(crate) fn reading_ground(&self, now: Time, ground: Rgba) -> Option<ReadingGround> {
        if ground.a < 1. {
            return None;
        }
        let source = match self.layers.as_slice() {
            [] => None,
            [layer] if layer.opacity.done(now) && (layer.image.is_none() || layer.opaque) => layer.image.clone(),
            _ => return None,
        };
        Some(ReadingGround { source, ground, cache: self.reading.clone() })
    }

    // Only the window root has no translucent ancestors. A settled opaque
    // texture covers every pixel of the base fill, including on resize.
    pub(crate) fn root_ground(&self, now: Time, ground: Rgba) -> Div {
        let [layer] = self.layers.as_slice() else { return self.ground(now, ground) };
        if !layer.opacity.done(now) || (layer.image.is_some() && !layer.opaque) || ground.a < 1.0 {
            return self.ground(now, ground);
        }
        let image = layer.image.clone();
        div().absolute().inset_0().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    if !image.as_ref().is_some_and(|image| paint_ground(image, bounds, window)) {
                        window.paint_quad(fill(bounds, ground));
                    }
                },
            )
            .size_full(),
        )
    }

    /// The ground itself: an element that fills its parent, which should be the
    /// whole window.
    pub fn ground(&self, now: Time, ground: Rgba) -> Div {
        let layers: Vec<(Option<Arc<RenderImage>>, f32)> =
            self.layers.iter().map(|layer| (layer.image.clone(), layer.opacity.value(now))).collect();
        div().absolute().inset_0().child(strip(layers, ground))
    }

    /// A veil that fills its parent and hides what is under it more and more
    /// towards the bottom, showing the ground instead: content under it appears to
    /// dissolve. The veil does not take pointer events.
    pub fn fade(&self, now: Time, ground: Rgba) -> Div {
        let mut veil = div().size_full().flex().flex_col();
        for step in 0..FADE_STEPS {
            // Ease in, so the fade starts without a visible edge.
            let t = (step + 1) as f32 / FADE_STEPS as f32;
            let layers: Vec<(Option<Arc<RenderImage>>, f32)> =
                self.layers.iter().map(|layer| (layer.image.clone(), layer.opacity.value(now))).collect();
            veil = veil
                .child(div().w_full().h(relative(1.0 / FADE_STEPS as f32)).opacity(t * t).child(strip(layers, ground)));
        }
        veil
    }
}

/// The part of the window's ground that lies behind the element: the ground colour
/// and the image layers over it, each at its opacity.
fn strip(layers: Vec<(Option<Arc<RenderImage>>, f32)>, ground: Rgba) -> AnyElement {
    let mut stack = div().size_full().relative().child(
        canvas(|_, _, _| (), move |bounds, _, window, _| window.paint_quad(fill(bounds, ground)))
            .absolute()
            .size_full(),
    );
    for (image, opacity) in layers {
        if opacity <= 0.0 {
            continue;
        }
        let layer = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| match &image {
                Some(image) => {
                    paint_ground(image, bounds, window);
                }
                None => window.paint_quad(fill(bounds, ground)),
            },
        )
        .absolute()
        .size_full();
        stack = stack.child(div().absolute().inset_0().opacity(opacity).child(layer));
    }
    stack.into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn reading_shade_keeps_channel_order_and_matches_a_solid_cover() {
        let viewport = size(px(1200.), px(700.));
        let clip = Bounds::new(point(px(0.), px(0.)), viewport);
        let solid = gpui::rgb(0xd48440);
        let source = crate::images::render_image(96, 96, [212, 132, 64, 255].repeat(96 * 96)).unwrap();
        let image = shade_image(Some(&source), solid, viewport, clip).unwrap();
        let flat = shade_image(None, solid, viewport, clip).unwrap();
        let pixels = image.as_bytes(0).unwrap();
        assert_eq!(flat.as_bytes(0).unwrap(), pixels);
        assert_eq!(&pixels[..4], &[64, 132, 212, 255]);
        assert_eq!(&pixels[pixels.len() - 4..], &[45, 92, 148, 255]);
        let bad = crate::images::render_image(2, 2, vec![255; 16]).unwrap();
        assert!(shade_image(Some(&bad), solid, viewport, clip).is_none());
        assert!(shade_image(None, solid, viewport, Bounds::default()).is_none());
    }

    #[test]
    fn the_outer_texels_lie_outside_the_window() {
        let window = size(px(1440.0), px(900.0));
        let bounds = ground_bounds(window, (96, 96));
        let texel = bounds.size.width / 96.0;
        assert!((f32::from(bounds.origin.x + texel)).abs() < 1e-3, "the second texel starts at the left edge");
        assert!((f32::from(bounds.origin.x + bounds.size.width - texel) - 1440.0).abs() < 1e-3);
        let texel_y = bounds.size.height / 96.0;
        assert!((f32::from(bounds.origin.y + texel_y)).abs() < 1e-3);
        // Degenerate images are stretched as they are.
        assert_eq!(ground_bounds(window, (2, 0)), Bounds { origin: point(px(0.0), px(0.0)), size: window });
    }
}
