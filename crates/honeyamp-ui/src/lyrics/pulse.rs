//! A compact spectrum beside or above the Instrumental label.

use std::f32::consts::PI;

use gpui::{Bounds, Context, Rgba, Window, fill, point, prelude::*, px, size};

use crate::{
    motion::{Time, lerp},
    spectrum,
    theme::Frame,
};

const BARS: usize = 15;

#[derive(Default)]
pub(super) struct Pulse {
    tick: crate::power::PlayingTick,
    signal: Option<gpui::Entity<()>>,
    live: f32,
    last: Time,
    energy: [f32; BARS],
}

impl Pulse {
    fn advance(&mut self, now: Time, levels: spectrum::Levels) {
        let dt = now.since(self.last).min(0.06);
        self.last = now;
        self.live = levels.live;
        if self.live == 0.0 {
            self.energy.fill(0.0);
            return;
        }
        // Interpolate the twelve bands so adjacent bars never have to share a peak.
        let response = 1.0 - (-dt / 0.028).exp();
        for (i, energy) in self.energy.iter_mut().enumerate() {
            let band = i as f32 * (spectrum::BANDS - 1) as f32 / (BARS - 1) as f32;
            let left = band as usize;
            let right = (left + 1).min(spectrum::BANDS - 1);
            let target = lerp(levels.bands[left], levels.bands[right], band.fract());
            *energy = lerp(*energy, target, response);
        }
    }

    fn amplitudes(&self) -> [f32; BARS] {
        const REST: [f32; BARS] =
            [0.25, 0.36, 0.27, 0.57, 0.36, 0.72, 0.48, 0.84, 0.48, 0.72, 0.36, 0.57, 0.27, 0.36, 0.25];
        std::array::from_fn(|i| {
            let taper = (PI * (i + 1) as f32 / (BARS + 1) as f32).sin();
            let level = lerp(REST[i], self.energy[i], self.live);
            spectrum::meter_target(taper * level, 0.09)
        })
    }
}

impl Pulse {
    fn sample(&mut self, window: &mut Window, cx: &mut gpui::App) -> ([f32; BARS], Rgba) {
        let frame = Frame::sample(window, cx);
        if let Some(levels) = super::instrumental::levels(window, cx, "instrumental pulse", &self.tick) {
            self.advance(frame.now, levels);
        }
        (self.amplitudes(), frame.palette.accent_soft)
    }
}

impl Render for Pulse {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::instrumental::illustration(self, window, cx, |state| &mut state.signal, Self::sample, paint_pulse)
    }
}

fn paint_pulse(window: &mut Window, bounds: Bounds<gpui::Pixels>, (amplitudes, ink): ([f32; BARS], Rgba)) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let step = width * 7.0 / 108.0;
    let bar = width * 4.3 / 108.0;
    for (i, amp) in amplitudes.into_iter().enumerate() {
        let x = (width - bar) * 0.5 + (i as f32 - (BARS / 2) as f32) * step;
        let h = height * amp;
        let origin = bounds.origin + point(px(x), px((height - h) * 0.5));
        let rect = Bounds::new(origin, size(px(bar), px(h)));
        let color = Rgba { a: ink.a * (0.48 + 0.52 * amp), ..ink };
        window.paint_quad(fill(rect, color).corner_radii(px(bar * 0.5)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bass_rises_smoothly_on_the_left_and_falls_in_silence() {
        let mut pulse = Pulse::default();
        let mut levels = spectrum::Levels { live: 1.0, ..spectrum::Levels::REST };
        levels.bands[0] = 1.0;
        pulse.advance(Time(0.016), levels);
        let first = pulse.amplitudes();
        assert!(first[0] > first[1] && first[1] > first[BARS - 1]);
        pulse.advance(Time(0.032), levels);
        assert!(pulse.amplitudes()[0] > first[0]);
        levels.bands[0] = 0.0;
        pulse.advance(Time(0.048), levels);
        assert!(pulse.amplitudes()[0] < first[0]);
    }

    #[test]
    fn pause_eases_back_to_the_same_static_shape_as_reduced_motion() {
        let mut pulse = Pulse::default();
        let rest = pulse.amplitudes();
        let mut levels = spectrum::Levels { live: 1.0, bands: [1.0; spectrum::BANDS] };
        pulse.advance(Time(0.06), levels);
        let full = pulse.amplitudes();
        assert!(full[0] < full[BARS / 2] && full[BARS - 1] < full[BARS / 2]);
        levels.live = 0.5;
        pulse.advance(Time(0.12), levels);
        assert!(rest[0] < pulse.amplitudes()[0] && pulse.amplitudes()[0] < full[0]);
        pulse.advance(Time(0.18), spectrum::Levels::REST);
        assert_eq!(pulse.amplitudes(), rest);
    }
}
