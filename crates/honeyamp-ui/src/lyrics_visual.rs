//! What moves behind the full-screen lyrics: nothing, or a soft glow that breathes
//! with the music.
//!
//! The view draws what it is told: the spectrum levels while they are wanted
//! ([`LyricsVisual::wants_spectrum`]). With [`LyricsVisual::None`] it draws nothing and
//! asks for nothing.

use gpui::{Context, Rgba, Window, div, prelude::*, px};

use crate::theme::{self, Frame, Theme};

/// The variants of the visual behind the full-screen lyrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LyricsVisual {
    /// Nothing.
    None,
    /// A soft glow behind everything that swells with the music's energy.
    #[default]
    Glow,
}

impl LyricsVisual {
    /// Whether the variant moves with the spectrum, which then has to be analysed.
    pub fn wants_spectrum(self) -> bool {
        self == LyricsVisual::Glow
    }
}

/// How quickly the glow follows the energy: the share of the way it goes per feed,
/// rising and falling.
const GLOW_ATTACK: f32 = 0.35;
const GLOW_RELEASE: f32 = 0.08;

/// The visual behind the full-screen lyrics.
pub struct LyricsVisualView {
    visual: LyricsVisual,
    /// The music's energy from 0 to 1, smoothed.
    energy: f32,
}

impl LyricsVisualView {
    /// A visual at rest.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self { visual: LyricsVisual::default(), energy: 0.0 }
    }

    /// The variant shown.
    pub fn visual(&self) -> LyricsVisual {
        self.visual
    }

    /// Shows another variant.
    pub fn set_visual(&mut self, visual: LyricsVisual, cx: &mut Context<Self>) {
        if self.visual != visual {
            self.visual = visual;
            cx.notify();
        }
    }

    /// Feeds the spectrum: one level per band from 0 to 1, low frequencies first.
    /// Ignored by the variants that do not move with it.
    pub fn set_levels(&mut self, bands: &[f32], cx: &mut Context<Self>) {
        if !self.visual.wants_spectrum() {
            return;
        }
        let clean = bands.iter().map(|level| if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 });
        let energy = if bands.is_empty() { 0.0 } else { clean.sum::<f32>() / bands.len() as f32 };
        let rate = if energy > self.energy { GLOW_ATTACK } else { GLOW_RELEASE };
        let energy = self.energy + (energy - self.energy) * rate;
        if (energy - self.energy).abs() > 0.004 {
            self.energy = energy;
            cx.notify();
        }
    }
}

impl Render for LyricsVisualView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Frame::begin(window, cx).palette;
        let root = div().absolute().inset_0();
        match self.visual {
            LyricsVisual::None => root,
            LyricsVisual::Glow => {
                // A wide light in the middle, brighter and larger with the energy of
                // the music. Only the blurred shadow of the shape shows: a light
                // without an edge.
                let energy = self.energy.clamp(0.0, 1.0);
                // The cover's own light: white for a cover without colour.
                let color = palette.light;
                let alpha = 0.06 + 0.24 * energy;
                let spread = 30.0 + 110.0 * energy;
                root.child(div().absolute().inset_0().flex().items_center().justify_center().child(
                    div().w(px(640.0)).h(px(200.0)).rounded_full().shadow(theme::glow(
                        Rgba { a: alpha, ..color },
                        240.0,
                        spread,
                    )),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_glow_wants_the_spectrum() {
        assert!(!LyricsVisual::None.wants_spectrum());
        assert!(LyricsVisual::Glow.wants_spectrum());
        assert_eq!(LyricsVisual::default(), LyricsVisual::Glow);
    }
}
