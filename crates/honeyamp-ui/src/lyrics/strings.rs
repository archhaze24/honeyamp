//! The three strings beside the instrumental label grow wider as they speed up.

use std::f32::consts::{PI, TAU};

use gpui::{Context, PathBuilder, Rgba, Window, canvas, point, prelude::*, px};

use crate::{motion::Time, spectrum, theme::Frame};

#[derive(Default)]
pub(super) struct Strings {
    tick: crate::power::PlayingTick,
    live: f32,
    last: Time,
    speed: f32,
    phase: f32,
}

impl Strings {
    fn advance(&mut self, now: Time, levels: spectrum::Levels) {
        let elapsed = now.since(self.last);
        self.last = now;
        self.live = levels.live;
        if levels.live == 0.0 {
            self.speed = 0.0;
            return;
        }
        let dt = elapsed.min(0.06);
        let power = levels.bands.iter().map(|x| x * x).sum::<f32>() / spectrum::BANDS as f32;
        let target = 1.0 + 5.0 * power.sqrt();
        let old = self.speed;
        self.speed += (target - self.speed) * (1.0 - (-dt / 0.34).exp());
        self.phase = (self.phase + dt * (old + self.speed) * 0.5 * levels.live).rem_euclid(TAU);
    }

    fn amplitude(&self) -> f32 {
        // Use travelling speed for both motion and size, including the pause fade.
        0.21 + 0.26 * (self.speed * self.live / 6.0).clamp(0.0, 1.0)
    }
}

impl Render for Strings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::sample(window, cx);
        if let Some(levels) = super::instrumental::levels(window, cx, "instrumental strings", &self.tick) {
            self.advance(frame.now, levels);
        }
        let phase = self.phase;
        let amplitude = self.amplitude();
        let ink = frame.palette.accent_soft;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                let half = if width < 60.0 { 0.65 } else { 0.95 };
                let amplitude = height * amplitude;
                for (i, alpha) in [1.0, 0.66, 0.42].into_iter().enumerate().rev() {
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
    fn amplitude_follows_speed_through_attacks_and_pause() {
        let mut strings = Strings::default();
        let rest = strings.amplitude();
        let loud = spectrum::Levels { live: 1.0, bands: [1.0; spectrum::BANDS] };
        let quiet = spectrum::Levels { live: 1.0, ..spectrum::Levels::REST };
        strings.advance(Time(0.016), loud);
        let first = strings.amplitude();
        assert!(strings.phase > 0.0 && strings.phase < 0.1);
        assert!(first > rest && first - rest < 0.015);
        for i in 2..100 {
            strings.advance(Time(i as f64 * 0.016), loud);
        }
        let peak = strings.amplitude();
        assert!(peak > 0.46 && peak <= 0.47);
        strings.advance(Time(1.6), quiet);
        assert!(strings.amplitude() < peak && peak - strings.amplitude() < 0.015);
        let phase = strings.phase;
        strings.advance(Time(2.0), spectrum::Levels::REST);
        assert_eq!(strings.phase, phase);
        assert_eq!(strings.amplitude(), rest);
    }
}
