//! The window's ground: a blurred cover that cross-fades when the cover changes.
//!
//! GPUI cannot blur what lies behind an element, so the atmosphere is an image
//! prepared ahead ([`crate::images::backdrop`]) and stretched over the window. Glass
//! panels are translucent fills over it. Where content has to dissolve into the
//! ground (the last row of the grid) the same image is painted again over the
//! content in thin strips of rising opacity, aligned with the ground below.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ContentMask, Corners, Div, ObjectFit, Pixels, RenderImage, Rgba, Window, canvas, div,
    fill, img, point, prelude::*, relative,
};

use crate::motion::{Clock, Motion, Time, Tween};

/// Strips a fade is made of. More are not visible; fewer show as steps.
const FADE_STEPS: usize = 20;

#[derive(Clone)]
struct Layer {
    /// The image, or `None` for the plain ground colour.
    image: Option<Arc<RenderImage>>,
    opacity: Tween,
}

/// The stack of ground images of a window: the current one and, during a change,
/// the ones it is fading in over.
#[derive(Clone, Default)]
pub struct Backdrop {
    layers: Vec<Layer>,
}

impl Backdrop {
    /// A backdrop that shows only the ground colour.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fades to a new image, or to the plain ground colour with `None`.
    pub fn set(&mut self, image: Option<Arc<RenderImage>>, cx: &App) {
        let clock = Clock::global(cx);
        let opacity = if self.layers.is_empty() && image.is_none() {
            Tween::fixed(1.0)
        } else {
            clock.tween(0.0, 1.0, Motion::TINT)
        };
        self.layers.push(Layer { image, opacity });
    }

    /// Whether a cross-fade is running.
    pub fn is_animating(&self, now: Time) -> bool {
        self.layers.iter().any(|layer| !layer.opacity.done(now))
    }

    /// Forgets the layers that are fully covered and frees their textures. Call it
    /// once per frame from the view that owns the backdrop.
    pub fn prune(&mut self, now: Time, window: &mut Window) {
        let Some(top_opaque) = self.layers.iter().rposition(|layer| layer.opacity.done(now)) else { return };
        let covered: Vec<Layer> = self.layers.drain(..top_opaque).collect();
        for layer in covered {
            let still_shown = self.layers.iter().any(|kept| match (&kept.image, &layer.image) {
                (Some(kept), Some(dropped)) => Arc::ptr_eq(kept, dropped),
                _ => false,
            });
            if let (Some(image), false) = (layer.image, still_shown) {
                let _ = window.drop_image(image);
            }
        }
    }

    /// The ground itself: an element that fills its parent, which should be the
    /// whole window.
    pub fn ground(&self, now: Time, ground: Rgba) -> Div {
        let mut stack = div().absolute().inset_0().bg(ground);
        for layer in &self.layers {
            let opacity = layer.opacity.value(now);
            stack = stack.child(match &layer.image {
                Some(image) => img(image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill)
                    .opacity(opacity)
                    .into_any_element(),
                None => div().absolute().inset_0().bg(ground).opacity(opacity).into_any_element(),
            });
        }
        stack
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

/// One strip of a fade: the part of the window's ground that lies behind it.
fn strip(layers: Vec<(Option<Arc<RenderImage>>, f32)>, ground: Rgba) -> AnyElement {
    let mut stack = div().size_full().relative().child(
        canvas(|_, _, _| (), move |bounds, _, window, _| window.paint_quad(fill(bounds, ground)))
            .absolute()
            .size_full(),
    );
    for (image, opacity) in layers {
        let layer = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| match image {
                Some(image) => {
                    // The image covers the window; the mask cuts this strip out of it.
                    let whole = Bounds { origin: point(Pixels::ZERO, Pixels::ZERO), size: window.viewport_size() };
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        let _ = window.paint_image(whole, whole, Corners::default(), image, 0, false);
                    });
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
