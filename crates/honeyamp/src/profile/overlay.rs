//! The debug overlay as drawn: a dark card of small monospaced lines in the top right
//! corner of the main window, with a graph of the main window's frame intervals.

use std::time::Duration;

use gpui::{Bounds, Div, Rgba, SharedString, Window, canvas, div, fill, point, prelude::*, px, size};
use honeyamp_ui::debug::{SLOW_FRAME_MS, WindowReport};
use honeyamp_ui::theme::{radius, size as sizes};
use honeyamp_ui::tint::Palette;

use super::Readout;

/// The width of the card.
const WIDTH: f32 = 400.0;
/// The height of the frame graph, and the interval at its top, in milliseconds.
const GRAPH_HEIGHT: f32 = 34.0;
const GRAPH_TOP_MS: f32 = 50.0;
/// A display refresh at 60 Hz, marked on the graph.
const REFRESH_MS: f32 = 1000.0 / 60.0;
/// The colour of numbers that say something is wrong.
const WARN: Rgba = Rgba { r: 1.0, g: 0.62, b: 0.4, a: 1.0 };

/// A monospaced family the system has, so that numbers that change four times a second
/// do not make the lines shift.
fn mono() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

/// The overlay, `shown` from 0 (hidden) to 1, for its fade.
pub(crate) fn overlay(readout: &Readout, shown: f32, palette: Palette, window: &Window) -> Div {
    let line = |text: String, color: Rgba| div().truncate().text_color(color).child(SharedString::from(text));
    let mut lines: Vec<gpui::AnyElement> = Vec::new();
    // Which build is measured: a development build names its commit.
    lines.push(line(format!("honeyamp {}", crate::build_info::VERSION), palette.text_3).into_any_element());
    let main = readout.frames.windows.iter().find(|report| report.name == "main");
    for report in &readout.frames.windows {
        lines.extend(window_lines(report, palette).into_iter().map(IntoElement::into_any_element));
    }
    if let Some(main) = main {
        lines.push(graph(main, palette, window.scale_factor()).into_any_element());
    }
    if readout.frames.windows.is_empty() {
        lines.push(line("no frames drawn since the overlay opened".into(), palette.text_3).into_any_element());
    }

    // The process.
    if let Some(cpu) = &readout.cpu {
        let memory = cpu.resident.map_or_else(String::new, |bytes| format!(" · resident memory {}", megabytes(bytes)));
        lines.push(
            line(format!("CPU {:.0}% · 100% = one core{memory}", cpu.total), palette.text)
                .mt(px(6.0))
                .into_any_element(),
        );
        let busy: Vec<String> = cpu
            .groups
            .iter()
            .filter(|load| load.percent >= 0.05)
            .map(|load| {
                let count = if load.threads > 1 { format!(" ({} threads)", load.threads) } else { String::new() };
                format!("{} {:.1}%{count}", load.group, load.percent)
            })
            .collect();
        let mut groups = busy.iter().peekable();
        while let Some(group) = groups.next() {
            let mut row = format!("  {group}");
            if let Some(next) = groups.next_if(|next| row.len() + next.len() + 3 <= 56) {
                row.push_str(" · ");
                row.push_str(next);
            }
            lines.push(line(row, palette.text_2).into_any_element());
        }
    } else {
        lines.push(line("CPU: measuring…".into(), palette.text_3).mt(px(6.0)).into_any_element());
    }
    let (count, bytes) = readout.images;
    lines.push(line(format!("images {count} · {}", megabytes(bytes as u64)), palette.text_2).into_any_element());
    for (index, text) in readout.power.lines().enumerate() {
        let text = if index == 0 { format!("power {text}") } else { format!("      {text}") };
        lines.push(line(text, palette.text_2).into_any_element());
    }

    // The audio engine.
    if let Some(engine) = &readout.engine {
        let buffer = if engine.buffer_capacity.is_zero() {
            "buffer –".to_string()
        } else {
            format!("buffer {}/{} ms", engine.buffered.as_millis(), engine.buffer_capacity.as_millis())
        };
        let latency = engine.output_latency.map_or_else(|| "–".to_string(), ms);
        let color = if engine.underruns > 0 { WARN } else { palette.text_2 };
        lines.push(line(format!("audio {buffer} · {} underruns", engine.underruns), color).into_any_element());
        lines.push(
            line(format!("      output latency {latency} · delay {}", ms(engine.presentation_delay)), palette.text_2)
                .into_any_element(),
        );
    }

    // What was measured.
    if !readout.frames.measures.is_empty() {
        let measures: Vec<String> =
            readout.frames.measures.iter().map(|measure| format!("{} {}", measure.what, ms(measure.took))).collect();
        lines.push(line(measures.join(" · "), palette.text_2).into_any_element());
    }
    if let Some(left) = readout.frames.tracing {
        lines.push(line(format!("● recording a trace, {} s left", left.as_secs() + 1), WARN).into_any_element());
    }

    div()
        .absolute()
        .top(px(sizes::TITLE_BAR + sizes::GAP))
        .right(px(sizes::GAP + 4.0))
        .w(px(WIDTH))
        .opacity(shown)
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .rounded(px(radius::ROW + 4.0))
        .bg(Rgba { a: 0.86, ..palette.black(1.0) })
        .border_1()
        .border_color(palette.white(0.1))
        .font_family(mono())
        .text_size(px(10.5))
        .line_height(px(14.0))
        .children(lines)
}

/// The lines of one window: its frames, their work and what made it draw.
fn window_lines(report: &WindowReport, palette: Palette) -> Vec<Div> {
    let line = |text: String, color: Rgba| div().truncate().text_color(color).child(SharedString::from(text));
    let mut lines = Vec::new();
    if report.frames == 0 {
        lines.push(line(format!("{:<6} idle {}", report.name, idle(report.idle)), palette.text_3));
        return lines;
    }
    let color = if report.slow > 0 { WARN } else { palette.text };
    let mark = if report.active { "●" } else { "○" };
    lines.push(line(
        format!(
            "{:<6} {mark} {:>3} fps · mean {:.1} · worst {:.1} ms · {} slow",
            report.name, report.frames, report.mean_ms, report.worst_ms, report.slow
        ),
        color,
    ));
    if let Some((mean, worst)) = report.work_ms {
        lines.push(line(format!("       frame work {mean:.1} · worst {worst:.1} ms"), palette.text_2));
    }
    if !report.causes.is_empty() {
        let causes: Vec<String> = report.causes.iter().map(|(cause, count)| format!("{cause} {count}")).collect();
        for (index, chunk) in causes.chunks(2).enumerate() {
            let lead = if index == 0 { "       drew for " } else { "                " };
            lines.push(line(format!("{lead}{}", chunk.join(" · ")), palette.text_2));
        }
    }
    lines
}

/// The intervals of the window's recent frames as bars, the latest at the right; the
/// line marks one refresh at 60 Hz, and slow frames stand out.
fn graph(report: &WindowReport, palette: Palette, scale: f32) -> impl IntoElement {
    let intervals = report.graph.clone();
    let accent = palette.accent;
    let guide = palette.white(0.18);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let count = honeyamp_ui::debug::GRAPH_FRAMES as f32;
            let step = width / count;
            let bar = (step - 1.0 / scale).max(1.0 / scale);
            let left = f32::from(bounds.origin.x) + width - intervals.len() as f32 * step;
            let bottom = f32::from(bounds.origin.y) + GRAPH_HEIGHT;
            for (index, interval) in intervals.iter().enumerate() {
                let height = (interval / GRAPH_TOP_MS).min(1.0) * GRAPH_HEIGHT;
                let color = if *interval > SLOW_FRAME_MS { WARN } else { Rgba { a: 0.8, ..accent } };
                let x = left + index as f32 * step;
                window.paint_quad(fill(
                    Bounds::new(point(px(x), px(bottom - height.max(1.0))), size(px(bar), px(height.max(1.0)))),
                    color,
                ));
            }
            let y = bottom - REFRESH_MS / GRAPH_TOP_MS * GRAPH_HEIGHT;
            window
                .paint_quad(fill(Bounds::new(point(bounds.origin.x, px(y)), size(bounds.size.width, px(1.0))), guide));
        },
    )
    .w_full()
    .h(px(GRAPH_HEIGHT))
    .mt(px(4.0))
}

fn ms(time: Duration) -> String {
    if time >= Duration::from_secs(10) {
        format!("{:.0} s", time.as_secs_f32())
    } else if time >= Duration::from_secs(1) {
        format!("{:.1} s", time.as_secs_f32())
    } else {
        format!("{} ms", time.as_millis())
    }
}

fn idle(time: Duration) -> String {
    if time >= Duration::from_secs(60) { format!("{} min", time.as_secs() / 60) } else { ms(time) }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_sizes_read_short() {
        assert_eq!(ms(Duration::from_millis(12)), "12 ms");
        assert_eq!(ms(Duration::from_millis(1400)), "1.4 s");
        assert_eq!(ms(Duration::from_secs(75)), "75 s");
        assert_eq!(idle(Duration::from_secs(130)), "2 min");
        assert_eq!(megabytes(182_400_000), "182 MB");
    }
}
