//! The small spectrum of the player bar: a handful of bars that follow the music.
//!
//! The view draws what it is given. Whoever analyses the audio calls
//! [`Spectrum::set_levels`] once per frame while music plays; nothing is drawn, and
//! no frame is requested, between calls.

use gpui::{
    Bounds, Context, Pixels, Window, canvas, fill, linear_color_stop, linear_gradient, point, prelude::*, px, size,
};

use crate::{
    theme::{Frame, Theme},
    tint::mix,
};

/// Space between bars, as a share of a bar's width.
const GAP_SHARE: f32 = 0.7;
/// The shortest bar, as a share of the height.
const FLOOR: f32 = 0.08;

/// The spectrum view.
pub struct Spectrum {
    levels: Vec<f32>,
}

impl Spectrum {
    /// A spectrum of `bars` bars at rest.
    pub fn new(bars: usize, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self { levels: vec![0.0; bars] }
    }

    /// Number of bars.
    pub fn bars(&self) -> usize {
        self.levels.len()
    }

    /// Sets the level of each bar, from 0 to 1, low frequencies first. Missing
    /// values count as silence; extra ones are ignored.
    pub fn set_levels(&mut self, levels: &[f32], cx: &mut Context<Self>) {
        let mut changed = false;
        for (index, slot) in self.levels.iter_mut().enumerate() {
            let level = levels.get(index).copied().filter(|level| level.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0);
            // A change of less than half a pixel on a 34 px bar is not worth a frame.
            changed |= (*slot - level).abs() > 0.012;
            *slot = level;
        }
        if changed {
            cx.notify();
        }
    }
}

impl Render for Spectrum {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Frame::begin(window, cx).palette;
        let levels = self.levels.clone();
        let (low, high) = (palette.accent, mix(palette.accent_soft, palette.white(1.0), 0.35));
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let count = levels.len().max(1) as f32;
                let bar = width / (count + (count - 1.0) * GAP_SHARE);
                for (index, level) in levels.iter().enumerate() {
                    let bar_height = level.max(FLOOR) * height;
                    let origin = point(
                        bounds.origin.x + px(index as f32 * bar * (1.0 + GAP_SHARE)),
                        bounds.origin.y + px(height - bar_height),
                    );
                    let gradient = linear_gradient(0.0, linear_color_stop(low, 0.0), linear_color_stop(high, 1.0));
                    window.paint_quad(
                        fill(Bounds::new(origin, size(px(bar), px(bar_height))), gradient).corner_radii(px(bar / 2.0)),
                    );
                }
            },
        )
        .size_full()
    }
}
