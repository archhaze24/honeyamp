//! The three strings beside the instrumental label grow wider as they speed up.

use std::{
    f32::consts::{PI, TAU},
    sync::LazyLock,
};

use gpui::{Context, Pixels, Point, Rgba, Window, point, prelude::*, px};

use crate::{motion::Time, spectrum, theme::Frame};

#[derive(Default)]
pub(super) struct Strings {
    tick: crate::power::PlayingTick,
    signal: Option<gpui::Entity<()>>,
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

/// The two fixed ends give all three strings the same envelope at every phase.
static ENVELOPE: LazyLock<[f32; 65]> =
    LazyLock::new(|| std::array::from_fn(|step| (PI * (step as f32 / 64.0)).sin().max(0.0).powf(1.4)));

impl Strings {
    fn sample(&mut self, window: &mut Window, cx: &mut gpui::App) -> (f32, f32, Rgba) {
        let frame = Frame::sample(window, cx);
        if let Some(levels) = super::instrumental::levels(window, cx, "instrumental strings", &self.tick) {
            self.advance(frame.now, levels);
        }
        (self.phase, self.amplitude(), frame.palette.accent_soft)
    }
}

impl Render for Strings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::instrumental::illustration(self, window, cx, |state| &mut state.signal, Self::sample, paint_strings)
    }
}

fn edges(points: &[Point<Pixels>], half: f32) -> impl Iterator<Item = Point<Pixels>> {
    let edge = point(px(0.0), px(half));
    let top = points.iter().map(move |p| *p - edge);
    let bottom = points.iter().rev().map(move |p| *p + edge);
    top.chain(bottom)
}

fn paint_strings(window: &mut Window, bounds: gpui::Bounds<Pixels>, (phase, amplitude, ink): (f32, f32, Rgba)) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let half = if width < 60.0 { 0.65 } else { 0.95 };
    let amplitude = height * amplitude;
    let envelope = &*ENVELOPE;
    for (i, alpha) in [1.0, 0.66, 0.42].into_iter().enumerate().rev() {
        let offset = phase + i as f32 * 1.15;
        let points: [_; 65] = std::array::from_fn(|step| {
            let t = step as f32 / 64.0;
            let y = amplitude * envelope[step] * (8.5 * t + offset).sin();
            bounds.origin + point(px(t * width), px(height * 0.5 + y))
        });
        let _ = window.paint_polygon(edges(&points, half), Rgba { a: ink.a * alpha, ..ink });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_edges_match_the_closed_fill_at_each_scale() {
        use gpui::{Bounds, ContentMask, PaintedPath, PathBuilder, rgb, size};
        for width in [48., 136.] {
            let half = if width < 60. { 0.65 } else { 0.95 };
            let edge = point(px(0.), px(half));
            let mask = ContentMask { bounds: Bounds::new(point(px(3.), px(1.)), size(px(width), px(29.))) };
            for phase in [0., 0.8, 2.4, 4.1] {
                let points: [_; 65] = std::array::from_fn(|i| {
                    let t = i as f32 / 64.;
                    point(px(1.25 + t * width), px(15. + 16. * ENVELOPE[i] * (8.5 * t + phase).sin()))
                });
                let mut fill = PathBuilder::fill();
                fill.move_to(points[0] - edge);
                for p in &points[1..] {
                    fill.line_to(*p - edge);
                }
                for p in points.iter().rev() {
                    fill.line_to(*p + edge);
                }
                fill.close();
                let reference = fill.build().unwrap();
                for scale in [1., 1.25, 1.5, 2.] {
                    let color = rgb(0x99ccff).into();
                    let paint = PaintedPath::new(reference.clone(), scale, mask, color);
                    let polygon = PaintedPath::polygon(edges(&points, half), scale, mask, color).unwrap();
                    assert!(paint.same_paint(&polygon));
                }
            }
        }
    }

    #[test]
    fn another_polygon_cannot_change_a_retained_string() {
        use gpui::{Bounds, ContentMask, PaintedPath, rgb, size};

        let mask = ContentMask { bounds: Bounds::new(point(px(0.), px(0.)), size(px(120.), px(32.))) };
        let draw = |y: f32| {
            let points = [point(px(1.), px(10.)), point(px(60.), px(y)), point(px(120.), px(9.))];
            PaintedPath::polygon(edges(&points, 0.95), 1.25, mask, rgb(0x99ccff).into())
        };
        let first = draw(12.).unwrap();
        let saved = first.clone();
        drop(first);
        for y in 14..28 {
            assert!(!saved.same_paint(&draw(y as f32).unwrap()));
        }
        assert!(draw(f32::NAN).is_err());
        assert!(saved.same_paint(&draw(12.).unwrap()));
    }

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
