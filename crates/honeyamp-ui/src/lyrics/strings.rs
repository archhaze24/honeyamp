//! The three strings beside the instrumental label grow wider as they speed up.

use std::f32::consts::{PI, TAU};

use gpui::{Context, PathBuilder, Rgba, Window, canvas, point, prelude::*, px};

use crate::{motion::Time, spectrum, theme::Frame};

#[derive(Default)]
pub(super) struct Strings {
    tick: crate::power::PlayingTick,
    live: f32,
    last: Time,
    average: spectrum::Analysis,
    body_average: f32,
    variation: f32,
    envelope: f32,
    drive: f32,
    velocity: f32,
    phase: f32,
}

impl Strings {
    fn advance(&mut self, now: Time, levels: spectrum::Levels) {
        let elapsed = now.since(self.last);
        self.last = now;
        let starting = self.live == 0.0 || elapsed > 0.5 || levels.live < 0.7;
        self.live = levels.live;
        if levels.live == 0.0 {
            self.envelope = 0.0;
            self.drive = 0.0;
            self.velocity = 0.0;
            return;
        }
        let dt = elapsed.min(0.06);
        // Compare each band to its own recent level so a sustained chord
        // cannot hide a drum hit. Give less weight to high frequency chatter.
        if starting {
            self.average = levels.bands;
        }
        let follow = 1.0 - (-dt / 0.45).exp();
        let mut accent = 0.0_f32;
        let mut power = 0.0;
        for (i, (&level, average)) in levels.bands.iter().zip(&mut self.average).enumerate() {
            let weight = 1.0 - 0.4 * i as f32 / (spectrum::BANDS - 1) as f32;
            accent = accent.max(weight * level * (level - *average));
            *average += (level - *average) * follow;
            power += level * level;
        }
        let body = (power / spectrum::BANDS as f32).sqrt();
        // In a dense passage even a small change across the whole spectrum
        // can mark the beat. Scale it by recent variation, with a noise floor.
        if starting {
            self.body_average = body;
            self.variation = 0.05;
        }
        let change = body - self.body_average;
        self.body_average += change * follow;
        self.variation += (change.abs() - self.variation) * (1.0 - (-dt / 1.2).exp());
        let contrast = (change / self.variation.max(0.035)).clamp(0.0, 1.35);
        // The spectrum already uses the track's RMS reference. Keep that
        // level as the floor when a loud section stops being a new accent.
        let sustained = (0.85 * body + 0.26 * super::smoothstep(0.24, 0.62, body)).min(0.86);
        let push = (0.52 * accent + 0.29 * contrast).min(1.0);
        let peak = sustained + (1.0 - sustained) * push;
        // Let quiet hits separate, but carry a loud passage through brief dips.
        let release = 0.06 + 0.26 * super::smoothstep(0.20, 0.65, self.body_average);
        self.envelope = peak + (self.envelope - peak).max(0.0) * (-dt / release).exp();
        let target = self.envelope;

        // A critically damped response keeps both speed and width continuous.
        // Integrate the phase rather than shifting it when an accent arrives.
        let old = self.speed();
        let rate = 21.0;
        let decay = (-rate * dt).exp();
        let offset = self.drive - target;
        let step = (self.velocity + rate * offset) * dt;
        self.drive = target + (offset + step) * decay;
        self.velocity = (self.velocity - rate * step) * decay;
        self.phase = (self.phase + dt * (old + self.speed()) * 0.5 * self.live).rem_euclid(TAU);
    }

    fn speed(&self) -> f32 {
        0.6 + 10.5 * self.drive
    }

    fn amplitude(&self) -> f32 {
        0.21 + self.live * (0.35 * self.drive - 0.09)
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
    fn a_beat_over_a_chord_accelerates_and_widens_without_a_jump() {
        let mut strings = Strings::default();
        let chord = spectrum::Levels { live: 1.0, bands: [0.55; spectrum::BANDS] };
        let mut hit = chord;
        hit.bands[0] = 1.0;
        for i in 1..=60 {
            strings.advance(Time(i as f64 / 60.0), chord);
        }
        let before = strings.amplitude();
        let speed = strings.speed();
        strings.advance(Time(61.0 / 60.0), hit);
        assert!(strings.amplitude() > before && strings.amplitude() - before < 0.015);
        for i in 62..=66 {
            strings.advance(Time(i as f64 / 60.0), hit);
        }
        assert!(strings.amplitude() > before + 0.025 && strings.speed() > speed + 0.75);
        for i in 67..=120 {
            strings.advance(Time(i as f64 / 60.0), chord);
        }
        assert!((strings.amplitude() - before).abs() < 0.005);
        let phase = strings.phase;
        strings.advance(Time(2.1), spectrum::Levels::REST);
        assert_eq!(strings.phase, phase);
        assert_eq!(strings.amplitude(), 0.21);
    }

    #[test]
    fn a_small_swell_in_dense_music_tracks_time_at_different_frame_rates() {
        let response = |fps| {
            let mut strings = Strings::default();
            let chord = spectrum::Levels { live: 1.0, bands: [0.72; spectrum::BANDS] };
            let swell = spectrum::Levels { live: 1.0, bands: [0.77; spectrum::BANDS] };
            for i in 1..=fps {
                strings.advance(Time(f64::from(i) / f64::from(fps)), chord);
            }
            let before = strings.amplitude();
            for i in 1..=fps / 10 {
                strings.advance(Time(1.0 + f64::from(i) / f64::from(fps)), swell);
            }
            strings.amplitude() - before
        };
        let rise = response(60);
        assert!((0.008..0.03).contains(&rise));
        for fps in [30, 90, 120] {
            assert!((response(fps) - rise).abs() < 0.005);
        }
    }

    #[test]
    fn a_drop_keeps_moving_after_the_accent_and_coasts_through_dips() {
        let mut strings = Strings::default();
        let quiet = spectrum::Levels { live: 1.0, bands: [0.15; spectrum::BANDS] };
        let loud = spectrum::Levels { live: 1.0, bands: [0.65; spectrum::BANDS] };
        for i in 1..=60 {
            strings.advance(Time(i as f64 / 60.0), quiet);
        }
        let mut peak = 0.0_f32;
        for i in 61..=420 {
            strings.advance(Time(i as f64 / 60.0), loud);
            peak = peak.max(strings.speed());
        }
        assert!(strings.speed() > 0.88 * peak);
        let before = strings.speed();
        for i in 421..=427 {
            strings.advance(Time(i as f64 / 60.0), quiet);
        }
        assert!(strings.speed() > before * 0.85);
        for i in 428..=480 {
            strings.advance(Time(i as f64 / 60.0), quiet);
        }
        assert!(strings.speed() < before * 0.25);
    }

    #[test]
    fn opening_on_a_loud_chord_does_not_invent_an_attack() {
        let mut strings = Strings::default();
        let loud = spectrum::Levels { live: 1.0, bands: [1.0; spectrum::BANDS] };
        for i in 1..=60 {
            strings.advance(Time(i as f64 / 60.0), loud);
            assert!(strings.drive <= 0.861);
        }
    }
}
