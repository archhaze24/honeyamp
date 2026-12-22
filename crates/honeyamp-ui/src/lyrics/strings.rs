//! The three strings beside the instrumental label grow wider as they speed up.

use std::f32::consts::{PI, TAU};

use gpui::{App, Context, PathBuilder, Rgba, Window, canvas, point, prelude::*, px};

use crate::{motion::Time, spectrum, theme::Frame};

#[derive(Default)]
pub(super) struct Strings {
    tick: crate::power::PlayingTick,
    live: f32,
    last: Time,
    drive: f32,
    velocity: f32,
    phase: f32,
}

impl Strings {
    fn advance(&mut self, now: Time, levels: spectrum::Levels) {
        let elapsed = now.since(self.last);
        self.last = now;
        self.live = levels.live;
        if levels.live == 0.0 {
            self.drive = 0.0;
            self.velocity = 0.0;
            return;
        }
        let dt = elapsed.min(0.06);
        // Use the same normalized bars as the player spectrum. Most of the
        // motion follows their mean square, with some weight on the tallest
        // bar so a single kick can still stand out against a chord.
        let power = levels.bands.map(|level| level * level);
        let mean = power.iter().sum::<f32>() / spectrum::BANDS as f32;
        let peak = power.into_iter().fold(0.0_f32, f32::max);
        let target = 0.70 * mean + 0.30 * peak;

        // Ease into a rise quickly and coast on the way down. Brake a rise
        // before switching to the slower fall so a short hit cannot overshoot.
        let old = self.speed();
        let fall = 12.0 - 6.0 * super::smoothstep(0.15, 0.38, self.drive);
        let rate = if target > self.drive || self.velocity > 0.01 { 21.0 } else { fall };
        let decay = (-rate * dt).exp();
        let offset = self.drive - target;
        let step = (self.velocity + rate * offset) * dt;
        self.drive = target + (offset + step) * decay;
        self.velocity = (self.velocity - rate * step) * decay;
        self.phase = (self.phase + dt * (old + self.speed()) * 0.5 * self.live).rem_euclid(TAU);
    }

    fn speed(&self) -> f32 {
        // A fast attack need not send the wave through a full cycle per second.
        0.45 + 5.5 * self.drive.clamp(0.0, 1.0)
    }

    fn amplitude(&self) -> f32 {
        0.21 + self.live * (0.28 * self.drive - 0.09)
    }
}

impl Render for Strings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::sample(window, cx);
        self.sample(frame.now, window, cx).draw(frame.palette.accent_soft, None)
    }
}

impl Strings {
    pub(super) fn sample(&mut self, now: Time, window: &Window, cx: &App) -> Wave {
        if let Some(levels) = super::instrumental::levels(window, cx, "instrumental strings", &self.tick) {
            self.advance(now, levels);
        }
        self.wave()
    }

    pub(super) fn wave(&self) -> Wave {
        Wave { phase: self.phase, amplitude: self.amplitude(), emphasis: 1.0 }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Wave {
    phase: f32,
    amplitude: f32,
    emphasis: f32,
}

impl Wave {
    pub(super) fn emphasized(self, emphasis: f32) -> Self {
        Self { emphasis, ..self }
    }

    pub(super) fn draw(self, ink: Rgba, fill: Option<(f32, Rgba)>) -> impl IntoElement {
        let Self { phase, amplitude, emphasis } = self;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                let half = if width < 60.0 { 0.65 } else { 0.95 };
                let half = if fill.is_some() { half * (width / 120.0).clamp(1.0, 1.65) } else { half };
                let amplitude = height * amplitude;
                for (i, alpha) in [1.0, 0.66, 0.42].into_iter().enumerate().rev() {
                    let offset = i as f32 * 1.15;
                    let points: [_; 65] = std::array::from_fn(|step| {
                        let t = step as f32 / 64.0;
                        let envelope = (PI * t).sin().max(0.0).powf(1.4);
                        let angle = 8.5 * t + offset;
                        let mut y = amplitude * envelope * (angle + phase).sin();
                        if emphasis < 1.0 {
                            let rest = height * 0.21 * envelope * angle.sin();
                            y = rest + (y - rest) * emphasis;
                        }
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
                        if let Some((progress, bright)) = fill
                            && progress > 0.0
                        {
                            let mut clip = bounds;
                            clip.size.width *= progress;
                            window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                                window.paint_path(path.clone(), Rgba { a: bright.a * alpha, ..bright });
                            });
                            clip.origin.x += clip.size.width;
                            clip.size.width = bounds.size.width - clip.size.width;
                            window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                                window.paint_path(path, Rgba { a: ink.a * alpha, ..ink });
                            });
                        } else {
                            window.paint_path(path, Rgba { a: ink.a * alpha, ..ink });
                        }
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
    fn moderate_bars_leave_room_for_loud_music() {
        let mut strings = Strings::default();
        let mut frame = 0;
        for level in [0.25, 0.5, 0.75, 1.0] {
            let bars = spectrum::Levels { live: 1.0, bands: [level; spectrum::BANDS] };
            for _ in 0..90 {
                frame += 1;
                strings.advance(Time(f64::from(frame) / 60.0), bars);
            }
            assert!((strings.drive - level * level).abs() < 0.001);
            if level == 0.5 {
                assert!(strings.speed() < 3.0 && strings.amplitude() < 0.21);
            }
        }
    }

    #[test]
    fn opening_on_a_loud_chord_does_not_invent_an_attack() {
        let mut strings = Strings::default();
        let loud = spectrum::Levels { live: 1.0, bands: [1.0; spectrum::BANDS] };
        for i in 1..=60 {
            strings.advance(Time(i as f64 / 60.0), loud);
            assert!(strings.drive <= 1.0);
            assert!(strings.speed() < TAU);
            if i == 1 {
                assert!(strings.drive < 0.06);
            }
        }
    }
}
