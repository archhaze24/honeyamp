//! `--bench-scroll`: a scripted run over the whole grid with a plain-text report.
//!
//! The script scrolls down in four legs at constant speed, opens and closes an album
//! between the legs, then flings back to the top twice as fast. It runs on the frame
//! clock: every frame the view asks the script where it should be now.

use std::{
    collections::VecDeque,
    fmt::Write as _,
    time::{Duration, Instant},
};

use gpui::{Context, Window};

use crate::{
    grid::GridView,
    metrics::{self, FrameStats, Summary},
};

/// Length of the script below at scale 1, in seconds.
const SCRIPT_SECONDS: f32 = 10.0;
/// The run starts once the first screen of thumbnails is there, or after this long.
const WARMUP_LIMIT: Duration = Duration::from_secs(5);
const WARMUP_MINIMUM: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
enum Step {
    Wait(f32),
    /// Scroll at constant speed to this fraction of the scrollable height.
    Scroll {
        fraction: f32,
        seconds: f32,
    },
    Open,
    Close,
}

fn script() -> Vec<Step> {
    let mut steps = vec![Step::Wait(0.3)];
    for fraction in [0.25, 0.5, 0.75] {
        steps.extend([
            Step::Scroll { fraction, seconds: 1.1 },
            Step::Open,
            Step::Wait(0.55),
            Step::Close,
            Step::Wait(0.4),
        ]);
    }
    steps.extend([
        Step::Scroll { fraction: 1.0, seconds: 1.1 },
        Step::Wait(0.25),
        Step::Scroll { fraction: 0.0, seconds: 2.2 },
        Step::Wait(0.3),
    ]);
    steps
}

struct Running {
    step: Step,
    since: Instant,
    from: f32,
    to: f32,
}

pub struct Bench {
    time_scale: f32,
    steps: VecDeque<Step>,
    running: Option<Running>,
    created: Instant,
    started: Option<Instant>,
    albums_opened: usize,
    memory_start: Option<f32>,
    memory_peak: f32,
    #[cfg(feature = "profiler")]
    baseline: Option<gpui::FrameDurationSnapshot>,
}

impl Bench {
    pub fn new(seconds: f32) -> Self {
        Self {
            time_scale: seconds / SCRIPT_SECONDS,
            steps: script().into(),
            running: None,
            created: Instant::now(),
            started: None,
            albums_opened: 0,
            memory_start: None,
            memory_peak: 0.0,
            #[cfg(feature = "profiler")]
            baseline: None,
        }
    }

    /// Called at the start of every frame. Prints the report and quits at the end.
    pub fn tick(view: &mut GridView, now: Instant, window: &mut Window, cx: &mut Context<GridView>) {
        let Some(mut bench) = view.bench.take() else {
            return;
        };
        if bench.advance(view, now, window, cx) {
            print!("{}", bench.report(view, now, window, cx));
            cx.quit();
        } else {
            view.bench = Some(bench);
        }
    }

    /// Returns true when the script has finished.
    fn advance(&mut self, view: &mut GridView, now: Instant, window: &mut Window, cx: &mut Context<GridView>) -> bool {
        if self.started.is_none() {
            let waited = now.duration_since(self.created);
            let ready = waited >= WARMUP_MINIMUM && (view.thumbnails_settled() || waited >= WARMUP_LIMIT);
            if !ready {
                return false;
            }
            self.started = Some(now);
            self.memory_start = metrics::resident_megabytes();
            view.stats.start_recording();
            #[cfg(feature = "profiler")]
            {
                self.baseline = Some(window.frame_duration_snapshot());
            }
        }
        let _ = &window;

        if view.frame.is_multiple_of(15)
            && let Some(memory) = metrics::resident_megabytes()
        {
            self.memory_peak = self.memory_peak.max(memory);
        }

        loop {
            let Some(running) = &self.running else {
                let Some(step) = self.steps.pop_front() else {
                    return true;
                };
                match step {
                    Step::Open => {
                        let album = view.album_at_viewport_center();
                        view.selected = album;
                        view.open_album(album, cx);
                        self.albums_opened += 1;
                    }
                    Step::Close => view.close_panels(cx),
                    Step::Wait(_) => {
                        self.running = Some(Running { step, since: now, from: 0.0, to: 0.0 });
                    }
                    Step::Scroll { fraction, .. } => {
                        self.running = Some(Running {
                            step,
                            since: now,
                            from: view.scroll,
                            to: fraction * view.layout(now).max_scroll(true),
                        });
                    }
                }
                continue;
            };

            let elapsed = now.duration_since(running.since).as_secs_f32();
            match running.step {
                Step::Wait(seconds) => {
                    if elapsed < seconds * self.time_scale {
                        return false;
                    }
                }
                Step::Scroll { seconds, .. } => {
                    let progress = (elapsed / (seconds * self.time_scale)).min(1.0);
                    view.set_scroll(running.from + (running.to - running.from) * progress);
                    if progress < 1.0 {
                        return false;
                    }
                }
                Step::Open | Step::Close => {}
            }
            self.running = None;
        }
    }

    fn report(&self, view: &mut GridView, now: Instant, window: &mut Window, cx: &mut Context<GridView>) -> String {
        let recording = view.stats.finish_recording();
        let seconds = self.started.map_or(0.0, |started| now.duration_since(started).as_secs_f32());
        let intervals = Summary::of(recording.intervals.iter().copied());
        let work = Summary::of(recording.work.iter().copied());

        let reported = window.refresh_interval(cx).map(metrics::millis);
        let refresh_ms = reported.unwrap_or_else(|| FrameStats::estimated_refresh_ms(&recording.intervals));
        let dropped = metrics::dropped_frames(recording.intervals.iter().copied(), refresh_ms);
        let slots = intervals.count + dropped;

        let layout = view.layout(now);
        let counters = &view.counters;
        let average = |total: f32, count: usize| if count > 0 { total / count as f32 } else { 0.0 };
        let megabytes =
            |value: Option<f32>| value.map_or_else(|| "n/a".to_string(), |megabytes| format!("{megabytes:.0} MB"));

        // `write!` to a String cannot fail.
        let mut out = String::new();
        let _ = writeln!(out, "ui-grid-spike --bench-scroll");
        let _ =
            writeln!(out, "  albums            {} ({} columns x {} rows)", view.albums.len(), layout.cols, layout.rows);
        let _ = writeln!(
            out,
            "  window            {:.0} x {:.0} at scale {:.2}",
            layout.width,
            layout.height,
            window.scale_factor()
        );
        if let Some(gpu) = window.gpu_specs() {
            let _ = writeln!(
                out,
                "  renderer          {}{}",
                gpu.device_name,
                if gpu.is_software_emulated { " (software)" } else { "" }
            );
        }
        let _ = writeln!(out, "  run               {seconds:.2} s, {} albums opened and closed", self.albums_opened);
        let _ = writeln!(
            out,
            "  frames            {} ({:.1} per second)",
            intervals.count + 1,
            if seconds > 0.0 { (intervals.count + 1) as f32 / seconds } else { 0.0 }
        );
        let _ = writeln!(
            out,
            "  refresh interval  {refresh_ms:.2} ms ({})",
            if reported.is_some() { "reported by the display" } else { "estimated: median frame interval" }
        );
        let _ = writeln!(
            out,
            "  frame time        avg {:.2} ms, p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms",
            intervals.avg, intervals.p50, intervals.p99, intervals.max
        );
        let _ = writeln!(
            out,
            "  dropped frames    {dropped} of {slots} refreshes ({:.1}%)",
            if slots > 0 { dropped as f32 * 100.0 / slots as f32 } else { 0.0 }
        );
        let _ = writeln!(
            out,
            "  main thread work  avg {:.2} ms, p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms (build, layout, paint)",
            work.avg, work.p50, work.p99, work.max
        );
        #[cfg(feature = "profiler")]
        self.write_gpui_frames(&mut out, window);
        let _ = writeln!(
            out,
            "  memory            {} at start, {} peak, {} at end (resident)",
            megabytes(self.memory_start),
            megabytes((self.memory_peak > 0.0).then_some(self.memory_peak)),
            megabytes(metrics::resident_megabytes())
        );
        let _ = writeln!(
            out,
            "  thumbnails        {} loaded: {} from disk cache (avg {:.1} ms), {} generated (avg {:.1} ms), {} failed",
            counters.from_cache + counters.generated,
            counters.from_cache,
            average(counters.cache_millis, counters.from_cache),
            counters.generated,
            average(counters.generated_millis, counters.generated),
            counters.failed
        );
        let _ = writeln!(
            out,
            "  thumbnails kept   {} in memory at the end (limit {}), {} evicted",
            view.thumbnails_in_memory(),
            view.options.mem_thumbs,
            counters.evicted
        );
        if counters.generated > 0 {
            let _ = writeln!(
                out,
                "  note              thumbnails were generated during this run: run it again for warm cache numbers"
            );
        }
        out
    }

    /// GPUI's own view of the same frames: time inside `Window::draw`, and how many
    /// frames it judged late against the display's refresh interval.
    #[cfg(feature = "profiler")]
    fn write_gpui_frames(&self, out: &mut String, window: &Window) {
        let snapshot = window.frame_duration_snapshot();
        let milliseconds = |nanos: f64| nanos / 1_000_000.0;
        for frames in &snapshot.by_refresh_interval {
            let earlier = self.baseline.as_ref().and_then(|baseline| {
                baseline.by_refresh_interval.iter().find(|earlier| earlier.refresh_interval == frames.refresh_interval)
            });
            let frames = match earlier {
                Some(earlier) => frames.since(earlier),
                None => frames.clone(),
            };
            if frames.frames_drawn == 0 {
                continue;
            }
            let _ = writeln!(
                out,
                "  gpui draw         avg {:.2} ms, p99 {:.2} ms, max {:.2} ms over {} frames",
                milliseconds(frames.draw_duration.mean()),
                milliseconds(frames.draw_duration.value_at_quantile(0.99) as f64),
                milliseconds(frames.draw_duration.max() as f64),
                frames.frames_drawn
            );
            let _ = writeln!(
                out,
                "  gpui frame pacing {} on time, {} late, {} missed refreshes, {} unmeasured",
                frames.frames_on_time, frames.frames_late, frames.missed_refreshes, frames.frames_unmeasured
            );
        }
    }
}
