use gpui::{Bounds, Rgba, canvas, fill, point, size};
use honeyamp_ui::format::track_duration;

use super::*;
use SoundCommand::{Daycore, Link, Nightcore, Remember, ResetSpeed};

impl Page<'_, '_> {
    pub(super) fn speed(&mut self) -> Div {
        let settings = &self.view.settings;
        let p = self.palette;
        let linked = settings.linked;
        let narrow = self.narrow();
        let modes = self
            .segment()
            .child(
                self.button("speed-free", Command(Link(false)), !linked)
                    .h(px(27.))
                    .px(px(if narrow { 7. } else { 11. }))
                    .child(tr("sound-independent")),
            )
            .child(
                self.button("speed-linked", Command(Link(true)), linked)
                    .h(px(27.))
                    .px(px(if narrow { 7. } else { 11. }))
                    .when(!narrow, |d| d.child(Glyph::Link.draw(if linked { p.accent_soft } else { p.text_2 })))
                    .child(tr("sound-linked"))
                    .child(Kbd::new("x")),
            );
        let mut effects = row(6.).flex_none();
        for (id, command, rate, glyph, title, key) in [
            ("speed-nightcore", Nightcore, 1.25, Glyph::Moon, "Nightcore", "n"),
            ("speed-daycore", Daycore, 0.8, Glyph::Sun, "Daycore", "D"),
        ] {
            let active = linked && settings.speed.tempo == rate;
            effects = effects.child(
                self.button(id, Command(command), active)
                    .px(px(if narrow { 7. } else { 10. }))
                    .child(glyph.draw(if active { p.accent_soft } else { p.text_2 }))
                    .child(title)
                    .child(Kbd::new(key))
                    .when(!self.view.has_sheet(), |d| d.tooltip(move |_, cx| Tooltip::view(format!("{rate}×"), cx))),
            );
        }
        let reset = self.icon_button("speed-reset", Command(ResetSpeed), Glyph::Reset, tr("platform-reset"), false);
        let effects = effects.child(reset);
        let toolbar = if super::super::view::page_width(self.window) < 560. {
            column(8.).items_start().child(modes).child(effects)
        } else {
            row(8.).h(px(34.)).child(modes).child(div().flex_1()).child(effects)
        };
        let preview = self.duration();
        let sliders = row(15.).child(self.speed_box(tempo(settings))).child(self.speed_box(Parameter::Pitch));
        let remember = settings.remember_speed;
        let toggle = self.toggle("speed-remember", Command(Remember(!remember)), tr("sound-remember"), remember);
        let hint = if linked { tr("sound-linked-info") } else { tr("sound-independent-info") };
        let bottom = if narrow { column(5.).items_start() } else { row(11.).justify_between() };
        let bottom = bottom.child(self.note(hint)).child(toggle);
        self.body(16.).child(toolbar).child(preview).child(sliders).child(bottom)
    }

    fn speed_box(&mut self, parameter: Parameter) -> Div {
        let p = self.palette;
        let value = self.button(parameter.key(), Field(parameter), false).px(px(8.)).child(self.number(parameter));
        let slider = plot::slider(&self.view.settings, self.selected, parameter, self.window, self.cx);
        let (low, high) = parameter.range();
        let end = |v| {
            let value = if parameter == Parameter::Pitch { format!("{v:+.0} st") } else { format!("{v:.2}×") };
            div().text_size(px(11.5)).text_color(p.text_2).child(value)
        };
        let header = if self.narrow() { column(5.).items_start() } else { row(8.).justify_between() };
        column(10.)
            .flex_1()
            .bg(p.white(0.045))
            .border_1()
            .border_color(p.white(0.04))
            .rounded(px(11.))
            .p(px(15.))
            .child(header.text_size(px(13.)).child(label(parameter)).child(value))
            .child(row(0.).child(slider))
            .child(row(5.).justify_between().child(end(low)).child(end(high)))
    }

    fn duration(&mut self) -> Div {
        let p = self.palette;
        let settings = &self.view.settings;
        let seconds = self.view.duration.as_secs_f32();
        let speed = settings.speed.tempo;
        let [shown] = plot::follow("speed-duration", [speed], self.window, self.cx);
        let adjusted = if settings.linked { tr("sound-linked") } else { tr("sound-adjusted") };
        let peaks = crate::platform::media::now_showing(self.cx)
            .filter(|m| m.waveform_shown)
            .and_then(|m| m.peaks)
            .filter(|peaks| !peaks.is_empty());
        let line = |name, duration, fraction, color| {
            row(12.)
                .w_full()
                .h(px(45.))
                .text_color(color)
                .child(div().w(px(100.)).flex_none().truncate().child(name))
                .child(timeline(fraction, color, peaks.clone()))
                .child(
                    div()
                        .w(px(77.))
                        .flex_none()
                        .text_right()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.))
                        .child(track_duration(duration)),
                )
        };
        // Use the longer duration as the common scale, also for playback below 1×.
        column(10.)
            .h(px((super::super::view::page_height(self.window) - 245.).max(144.)))
            .justify_center()
            .rounded(px(radius::COVER))
            .bg(p.black(0.26))
            .border_1()
            .border_color(p.white(0.05))
            .px(px(16.))
            .child(line(tr("sound-original"), seconds, shown.min(1.), p.text_2))
            .child(line(adjusted, seconds / speed, shown.recip().min(1.), p.accent_soft))
    }
}

// Both rows show the same track. Without a waveform, compare plain duration bars.
fn timeline(fraction: f32, color: Rgba, peaks: Option<std::sync::Arc<[f32]>>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let count = (width / 4.).floor() as usize;
            for i in 0..count {
                let part = (i as f32 + 0.5) / count as f32;
                let u = part / fraction;
                let height = match &peaks {
                    Some(bars) if u <= 1. => {
                        let index = ((u * bars.len() as f32) as usize).min(bars.len() - 1);
                        4. + 30. * bars[index].clamp(0., 1.)
                    }
                    _ => 5.,
                };
                let alpha = if u > 1. { 0.15 } else { 0.86 };
                let center = point(bounds.left() + px(width * part), bounds.center().y);
                let tick = Bounds::centered_at(center, size(px(2.5), px(height)));
                window.paint_quad(fill(tick, Rgba { a: color.a * alpha, ..color }).corner_radii(px(1.25)));
            }
        },
    )
    .flex_1()
    .h_full()
}
