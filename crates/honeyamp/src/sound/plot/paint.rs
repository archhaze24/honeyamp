use gpui::{
    App, Bounds, PathBuilder, Pixels, Point, Rgba, SharedString, TextAlign, Window, fill, linear_color_stop,
    linear_gradient, point, px, size,
};
use honeyamp_core::audio::dsp::{Band, Compressor};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    theme::{tabular, text},
    tint::Palette,
};

use super::{
    band_color, db_label, hz_label,
    input::Handle,
    position,
    response::{Curves, Line, level},
};

fn at(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

pub(super) struct Chart<'a> {
    pub width: f32,
    pub height: f32,
    left: f32,
    top: f32,
    palette: Palette,
    style: &'a gpui::TextStyle,
    window: &'a mut Window,
    cx: &'a mut App,
}

fn band_label_y(y: f32, top: f32, height: f32, was_below: bool) -> Option<f32> {
    // At small sizes use up to 8 px of the 14 px top inset. Keep the
    // 22 px label clear of both the handle and the frequency labels.
    if height < 68. {
        return None;
    }
    let above = if height < 90. { 30. } else { 38. };
    // Crossing a neighbouring peak must not make the caption jump back
    // and forth. Keep its side until the opposite edge needs the space.
    let below = y - top < above || (was_below && y + 38. <= top + height);
    Some(if below { y + 27. } else { y - 27. })
}

impl<'a> Chart<'a> {
    pub fn new(
        bounds: Bounds<Pixels>,
        palette: Palette,
        style: &'a gpui::TextStyle,
        window: &'a mut Window,
        cx: &'a mut App,
    ) -> Self {
        let inset = if bounds.size.width < px(400.) { 33. } else { 39. };
        Self {
            left: f32::from(bounds.left()) + inset,
            top: f32::from(bounds.top()) + 14.,
            width: (f32::from(bounds.size.width) - inset - 21.).max(1.),
            height: (f32::from(bounds.size.height) - 40.).max(1.),
            palette,
            style,
            window,
            cx,
        }
    }

    fn x(&self, fraction: f32) -> f32 {
        self.left + self.width * fraction
    }

    fn y(&self, fraction: f32) -> f32 {
        self.top + self.height * (1. - fraction)
    }

    fn gain(&self, db: f32) -> f32 {
        self.y((db + 12.) / 24.)
    }

    fn label(&mut self, text: impl Into<SharedString>, x: f32, y: f32, align: TextAlign, color: Rgba) {
        let label = text.into();
        let mut run = self.style.to_run(label.len());
        run.font.features = tabular();
        run.color = color.into();
        let line = self.window.text_system().shape_line(label, px(text::TINY.size), &[run], None);
        let offset = match align {
            TextAlign::Right => f32::from(line.width),
            TextAlign::Center => f32::from(line.width) / 2.,
            _ => 0.,
        };
        line.paint(at(x - offset, y - 7.), px(14.), TextAlign::Left, None, self.window, self.cx).ok();
    }

    fn rule(&mut self, a: Point<Pixels>, b: Point<Pixels>, color: Rgba, dotted: bool) {
        if a == b {
            return;
        }
        let mut path = PathBuilder::stroke(px(1.));
        if dotted {
            path = path.dash_array(&[px(3.), px(4.)]);
        }
        path.move_to(a);
        path.line_to(b);
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }

    fn horizontal(&mut self, y: f32, label: String, zero: bool) {
        let p = self.palette;
        self.rule(at(self.left, y), at(self.x(1.), y), if zero { p.white(0.29) } else { p.white(0.075) }, false);
        self.label(label, self.left - 9., y, TextAlign::Right, p.text_2);
    }

    fn vertical(&mut self, x: f32, label: String) {
        self.rule(at(x, self.top), at(x, self.y(0.)), self.palette.white(0.06), false);
        self.label(label, x, self.y(0.) + 15., TextAlign::Center, self.palette.text_2);
    }

    fn dot(&mut self, center: Point<Pixels>, radius: f32, color: Rgba, outline: Rgba, border: f32) {
        let d = px(radius * 2.);
        self.window.paint_quad(
            fill(Bounds::centered_at(center, size(d, d)), color)
                .corner_radii(px(radius))
                .border_widths(px(border))
                .border_color(outline),
        );
    }

    fn trace(&mut self, points: &[Point<Pixels>]) {
        let Some((&start, rest)) = points.split_first() else { return };
        let p = self.palette;
        let mut area = PathBuilder::fill();
        let mut stroke = PathBuilder::stroke(px(2.2));
        let mut glow = PathBuilder::stroke(px(9.));
        for path in [&mut area, &mut stroke, &mut glow] {
            path.move_to(start);
            for &point in rest {
                path.line_to(point);
            }
        }
        area.line_to(point(points[points.len() - 1].x, px(self.y(0.))));
        area.line_to(point(start.x, px(self.y(0.))));
        area.close();
        if let Ok(path) = area.build() {
            let top = linear_color_stop(p.accent_soft.opacity(0.24), 0.);
            let bottom = linear_color_stop(p.accent_wash(0.008), 1.);
            self.window.paint_path(path, linear_gradient(180., top, bottom));
        }
        if let Ok(path) = glow.build() {
            self.window.paint_path(path, p.accent_soft.opacity(0.115));
        }
        if let Ok(path) = stroke.build() {
            self.window.paint_path(path, p.accent_soft);
        }
    }

    fn filter(&mut self, line: &Line, color: Rgba, hot: bool) {
        let Some((&(x, db), rest)) = line.split_first() else { return };
        let mut path = PathBuilder::stroke(px(1.15));
        if !hot {
            path = path.dash_array(&[px(3.), px(3.)]);
        }
        path.move_to(at(self.x(x), self.gain(db)));
        for &(x, db) in rest {
            path.line_to(at(self.x(x), self.gain(db)));
        }
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color.opacity(if hot { 0.68 } else { 0.38 }));
        }
    }

    pub fn equalizer(
        &mut self,
        curves: &Curves,
        bands: &[Band],
        selected: usize,
        parametric: bool,
        rate: u32,
        grabbed: f32,
    ) -> Vec<Handle> {
        let p = self.palette;
        for db in [-12, -6, 0, 6, 12] {
            if self.height > 100. || db % 12 == 0 {
                let label = if db > 0 { format!("+{db}") } else { db.to_string() };
                self.horizontal(self.gain(db as f32), label, db == 0);
            }
        }
        let ticks: &[u32] = if self.width < 380. {
            &[20, 100, 500, 2000, 10000, 20000]
        } else {
            &[20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000]
        };
        for &hz in ticks {
            self.vertical(self.x(position(hz as f32)), hz_label(hz as f32));
        }
        for (i, band) in curves.bands.iter().enumerate() {
            self.filter(band, band_color(i, p), i == selected);
        }
        if parametric && let Some(band) = bands.get(selected) {
            let x = self.x(position(band.frequency_hz));
            self.rule(at(x, self.top), at(x, self.y(0.)), band_color(selected, p).opacity(0.5), true);
        }
        let points: Vec<_> = curves.total.iter().map(|&(u, db)| at(self.x(u), self.gain(db))).collect();
        self.trace(&points);
        let mut handles = Vec::with_capacity(bands.len());
        for (index, &band) in bands.iter().enumerate() {
            let u = position(band.frequency_hz);
            let center = at(self.x(u), self.gain(level(&curves.total, u)));
            // The marker follows the animated curve, while hit testing and the
            // readout use the exact values currently heard.
            let band = if index == selected { curves.selected_target.unwrap_or(band) } else { band };
            handles.push(Handle { index, band, center });
        }
        handles.sort_by_key(|h| h.index == selected);
        for &handle in &handles {
            let hot = handle.index == selected;
            let enabled = handle.band.enabled && handle.band.frequency_hz < rate as f32 * 0.5;
            let tint = if parametric { band_color(handle.index, p) } else { p.accent_soft };
            let color = if enabled { tint } else { p.ground };
            let outline = if enabled { p.ground } else { tint };
            let radius = if hot {
                7.5
            } else if parametric {
                5.8
            } else {
                3.6
            };
            if hot {
                self.dot(
                    handle.center,
                    12. + 2. * grabbed,
                    tint.opacity(0.16 + 0.06 * grabbed),
                    tint.opacity(0.4 + 0.5 * grabbed),
                    1. + 0.5 * grabbed,
                );
            }
            self.dot(handle.center, radius, color, outline, 1.8);
            if hot {
                self.dot(handle.center, 2.2, if enabled { p.ground } else { tint }, p.ground, 0.);
                if parametric && self.width > 270. {
                    self.band_label(handle, grabbed, curves);
                }
            }
        }
        handles
    }

    fn band_label(&mut self, handle: Handle, grabbed: f32, curves: &Curves) {
        let center = f32::from(handle.center.y);
        let below = curves.label_below.get() == Some(handle.index);
        let Some(y) = band_label_y(center, self.top, self.height, below) else { return };
        curves.label_below.set((y > center).then_some(handle.index));
        let color = band_color(handle.index, self.palette);
        let hz = handle.band.frequency_hz;
        let frequency = if hz < 1000. { format!("{hz:.0} Hz") } else { format!("{:.2} kHz", hz / 1000.) };
        let value = if handle.band.kind.uses_gain() {
            format!("{} dB", db_label(handle.band.gain_db))
        } else {
            format!("Q {:.2}", handle.band.q)
        };
        let expand = if handle.band.kind.uses_gain() { grabbed } else { 0. };
        let half = 68. + 31. * expand;
        let x = f32::from(handle.center.x).clamp(self.left + half, self.x(1.) - half);
        let bounds = Bounds::centered_at(at(x, y), size(px(2. * half), px(22.)));
        self.window.paint_quad(
            fill(bounds, honeyamp_ui::tint::mix(gpui::rgb(0x1e1e23), color, 0.026))
                .corner_radii(px(6.))
                .border_color(color.opacity(0.34))
                .border_widths(px(1.)),
        );
        let q = if expand > 0.85 { format!("  ·  Q {:.2}", handle.band.q) } else { String::new() };
        self.label(format!("{frequency}  ·  {value}{q}"), x, y, TextAlign::Center, color);
    }

    pub fn dynamics(&mut self, comp: Compressor, enabled: f32) {
        let p = self.palette;
        let scale = |db: f32| (db + 48.) / 48.;
        for db in [-48, -36, -24, -12, 0] {
            self.horizontal(self.y(scale(db as f32)), db.to_string(), db == 0);
            self.vertical(self.x(scale(db as f32)), db.to_string());
        }
        self.rule(at(self.left, self.y(0.)), at(self.x(1.), self.top), p.white(0.26), true);
        let t = comp.threshold_db;
        let point = |input| at(self.x(scale(input)), self.y(scale(output(comp, input).clamp(-48., 0.))));
        let knee = point(t);
        let mut points: Vec<_> = (0..=96).map(|i| -48. + i as f32 * 0.5).collect();
        points.insert(points.partition_point(|v| *v < t), t);
        let trace: Vec<_> = points.into_iter().map(point).collect();
        self.trace(&trace);
        self.rule(knee, at(f32::from(knee.x), self.y(0.)), p.accent_wash(0.55), true);
        self.dot(knee, 6., p.accent, p.ground, 2.);
        // Swap the caption at zero opacity so the two labels never overlap.
        let output = if enabled >= 0.5 { tr("sound-output") } else { tr("sound-preview") };
        let color = p.accent_soft.opacity((2. * enabled - 1.).abs());
        self.label(format!("{output}  ·  dB"), self.left + 8., self.top + 10., TextAlign::Left, color);
        self.label(
            format!("{}  ·  dB", tr("sound-input")),
            self.x(1.) - 8.,
            self.y(0.) - 12.,
            TextAlign::Right,
            p.text_2,
        );
    }
}

fn output(comp: Compressor, input_db: f32) -> f32 {
    let excess = (input_db - comp.threshold_db).max(0.);
    input_db - excess + excess / comp.ratio + comp.makeup_db
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_band_label_clears_the_handle_and_axis_on_short_plots() {
        let top = 14.;
        for height in [68., 72., 90., 158.] {
            for step in 0..=100 {
                let handle = top + height * step as f32 / 100.;
                for below in [false, true] {
                    let y = band_label_y(handle, top, height, below).unwrap();
                    assert!((handle - y).abs() >= 26.);
                    assert!(y - 11. >= 6. && y + 11. <= top + height);
                }
            }
        }
        assert_eq!(band_label_y(40., top, 40., false), None);
        assert_eq!(band_label_y(top + 37., top, 158., false), Some(top + 64.));
        assert_eq!(band_label_y(top + 39., top, 158., true), Some(top + 66.));
        assert_eq!(band_label_y(top + 128., top, 158., true), Some(top + 101.));
    }

    #[test]
    fn the_compressor_preview_applies_makeup_after_the_ratio() {
        let comp = Compressor { threshold_db: -18., ratio: 3., makeup_db: 2., ..Default::default() };
        assert_eq!(output(comp, -24.), -22.);
        assert_eq!(output(comp, -18.), -16.);
        assert_eq!(output(comp, -6.), -12.);
    }
}
