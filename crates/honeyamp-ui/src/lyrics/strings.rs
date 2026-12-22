//! The three strings beside the instrumental label follow bass, mids and treble.

use std::f32::consts::{PI, TAU};

use gpui::{
    App, Context, Div, FontWeight, PathBuilder, Rgba, SharedString, Window, canvas, div, point, prelude::*, px,
};

use crate::{motion::Time, power::PlayingTick, spectrum, theme::Frame};

pub(crate) fn panel(label: SharedString, color: Rgba) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .px(px(12.0))
        .gap(px(6.0))
        .text_center()
        .text_color(color)
        .text_size(px(16.0))
        .line_height(px(20.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().w(px(104.0)).h(px(48.0)).min_h_0().child(Mark))
        .child(label)
}

pub(crate) fn inline(label: SharedString, color: Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .pt(px(6.0))
        .gap(px(7.0))
        .text_center()
        .text_color(color)
        .text_size(px(13.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().w(px(48.0)).h(px(22.0)).flex_none().child(Mark))
        .child(label)
}

#[derive(IntoElement)]
struct Mark;

impl RenderOnce for Mark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        window.use_keyed_state("instrumental-strings", cx, |_, cx| {
            spectrum::observe(cx);
            Strings::default()
        })
    }
}

#[derive(Default)]
struct Strings {
    tick: PlayingTick,
    last: Time,
    phase: f32,
    energy: [f32; 3],
}

impl Render for Strings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::sample(window, cx);
        if let Some(levels) = spectrum::playing_levels(window, cx, "instrumental strings", &self.tick) {
            // Integrate speed so a pause never snaps the strings back to their starting phase.
            let dt = frame.now.since(self.last).min(0.08);
            self.last = frame.now;
            self.energy = levels.bars([0.0; 3], 0.0);
            self.phase = (self.phase + dt * (1.6 * levels.live + self.energy[0])).rem_euclid(TAU);
        }
        let phase = self.phase;
        let energy = self.energy;
        let ink = frame.palette.accent_soft;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                let half = if width < 60.0 { 0.65 } else { 0.9 };
                for (i, alpha) in [1.0, 0.66, 0.42].into_iter().enumerate().rev() {
                    let amplitude = height * (0.25 + 0.2 * energy[i]);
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
