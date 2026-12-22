//! The three strings beside the instrumental label follow bass, mids and treble.

use std::f32::consts::{PI, TAU};

use gpui::{Context, PathBuilder, Rgba, Window, canvas, point, prelude::*, px};

use crate::{motion::Time, spectrum, theme::Frame};

#[derive(Default)]
pub(super) struct Strings {
    tick: crate::power::PlayingTick,
    live: f32,
    last: Time,
    previous: spectrum::Analysis,
    impulse: [f32; 3],
    speed: f32,
    phase: f32,
    energy: [f32; 3],
}

impl Strings {
    fn advance(&mut self, now: Time, levels: spectrum::Levels) {
        let elapsed = now.since(self.last);
        self.last = now;
        if levels.live == 0.0 {
            self.previous = levels.bands;
            self.impulse = [0.0; 3];
            self.energy = [0.0; 3];
            self.speed = 0.0;
            return;
        }
        let dt = elapsed.min(0.06);
        // A sustained peak can hide a kick in the neighbouring band. Detect
        // attacks before grouping, then let each pluck ring between samples.
        let mut attack = [0.0_f32; 3];
        let mut body = [0.0_f32; 3];
        for (i, (&level, previous)) in levels.bands.iter().zip(&mut self.previous).enumerate() {
            let group = i * 3 / spectrum::BANDS;
            let rise = (level - *previous).max(0.0);
            attack[group] = attack[group].max(rise * level);
            body[group] += level * level / (spectrum::BANDS / 3) as f32;
            *previous = level;
        }
        for (pluck, rise) in self.impulse.iter_mut().zip(attack) {
            *pluck = (*pluck * (-dt / 0.135).exp()).max(1.0 - (-7.0 * rise).exp());
        }
        let [bass, mids, highs] = self.impulse;
        let beat = bass.max(mids * 0.78).max(highs * 0.45);
        // Attacks affect amplitude only. The wave travels at a smoothed speed.
        let target = 1.0 + 5.0 * ((body[0] + body[1] + body[2]) / 3.0).sqrt();
        let old = self.speed;
        self.speed += (target - self.speed) * (1.0 - (-dt / 0.34).exp());
        self.phase = (self.phase + dt * (old + self.speed) * 0.5 * levels.live).rem_euclid(TAU);
        for (i, energy) in self.energy.iter_mut().enumerate() {
            let target = (0.65 * body[i] + self.impulse[i] + 0.35 * beat).min(1.0);
            let response = if target > *energy { 0.048 } else { 0.14 };
            *energy += (target - *energy) * (1.0 - (-dt / response).exp());
        }
    }
}

impl Render for Strings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::sample(window, cx);
        if let Some(levels) = super::instrumental::levels(window, cx, "instrumental strings", &self.tick) {
            self.live = levels.live;
            self.advance(frame.now, levels);
        }
        let live = self.live;
        let phase = self.phase;
        let energy = self.energy.map(|value| value * live);
        let ink = frame.palette.accent_soft;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                let half = if width < 60.0 { 0.65 } else { 0.95 };
                for (i, alpha) in [1.0, 0.66, 0.42].into_iter().enumerate().rev() {
                    let amplitude = height * (0.21 - 0.095 * live + 0.365 * energy[i]);
                    let offset = phase + i as f32 * 1.15;
                    let points: [_; 65] = std::array::from_fn(|step| {
                        let t = step as f32 / 64.0;
                        let envelope = (PI * t).sin().max(0.0).powf(1.4);
                        let y = amplitude * envelope * (8.5 * t + offset).sin();
                        bounds.origin + point(px(t * width), px(height * 0.5 + y))
                    });
                    let mut path = PathBuilder::fill();
                    let edge = point(px(0.0), px(half));
                    path.move_to(points[0] - edge);
                    for p in &points[1..] {
                        path.line_to(*p - edge);
                    }
                    for p in points.iter().rev() {
                        path.line_to(*p + edge);
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, Rgba { a: ink.a * alpha, ..ink });
                    }
                }
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attack_changes_amplitude_without_kicking_the_wave() {
        let mut strings = Strings::default();
        let mut levels = spectrum::Levels { live: 1.0, ..spectrum::Levels::REST };
        levels.bands[0] = 1.0;
        strings.advance(Time(0.016), levels);
        assert!(strings.phase > 0.0 && strings.phase < 0.1);
        assert!(strings.energy[0] > strings.energy[2]);
        let first = strings.speed;
        strings.advance(Time(0.032), levels);
        assert!(strings.speed > first);
        levels.bands[0] = 0.0;
        for i in 3..100 {
            strings.advance(Time(i as f64 * 0.016), levels);
        }
        assert!((strings.speed - 1.0).abs() < 0.02 && strings.energy[0] < 0.001);
        let phase = strings.phase;
        strings.advance(Time(2.0), spectrum::Levels::REST);
        assert_eq!(strings.phase, phase);
        assert_eq!(strings.energy, [0.0; 3]);
    }
}
