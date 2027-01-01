//! Measure redraw planning while a developer trace is running.
use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use super::{Damage, Rect};

// Keep the totals even if the display outruns the trace buffer.
const PLAN_LIMIT: usize = 65_536;

/// Counts describe scene painting. Clearing and copying a texture are separate work.
#[derive(Default)]
pub struct Redraw {
    pub full_frames: u64,
    pub partial_frames: u64,
    pub copied_frames: u64,
    pub window_pixels: u64,
    pub redrawn_pixels: u64,
    pub full_reasons: BTreeMap<&'static str, u64>,
    pub plans: Vec<Plan>,
    pub dropped_plans: usize,
}

/// One planning interval on the UI thread, before encoding GPU commands.
pub struct Plan {
    pub start: Instant,
    pub end: Instant,
    pub reason: &'static str,
    pub limit_at: Option<&'static str>,
    pub regions: usize,
    pub pixels: u64,
    pub submission: Option<Submission>,
}

/// Times on the UI thread, plus the GPU interval when Metal reports it.
pub struct Submission {
    pub acquire: Option<Duration>,
    pub encode: Duration,
    pub present: Duration,
    pub gpu: Option<GpuTime>,
}

/// The completion handler can outlive the recording or run on another thread.
/// A late result belongs only to its own plan.
#[derive(Clone, Default)]
pub struct GpuTime(Arc<OnceLock<Duration>>);

impl GpuTime {
    pub fn complete(&self, start: f64, end: f64) {
        if start > 0.
            && let Ok(duration) = Duration::try_from_secs_f64(end - start)
        {
            let _ = self.0.set(duration);
        }
    }

    pub fn elapsed(&self) -> Option<Duration> {
        self.0.get().copied()
    }
}

/// A renderer can block on obtaining the next texture or on presenting it.
/// Time those calls separately from the redraw plan. Never wait for the GPU.
pub struct Frame {
    start: Option<(Instant, usize)>,
    acquire: Option<Duration>,
    gpu: Option<GpuTime>,
}

impl Frame {
    pub fn begin() -> Self {
        let start = TRACE.with_borrow(|trace| {
            let (until, totals) = trace.as_ref()?;
            let now = Instant::now();
            (now < *until && totals.plans.len() < PLAN_LIMIT).then_some((now, totals.plans.len()))
        });
        Self { start, acquire: None, gpu: None }
    }

    pub fn acquired(&mut self) {
        self.acquire = self.start.map(|(start, _)| start.elapsed());
    }

    // Only the main window creates plans. Other windows can draw during
    // a trace too, and the trace may end before we present this frame.
    fn plan(&self) -> Option<(usize, Instant)> {
        let (start, index) = self.start?;
        TRACE.with_borrow(|trace| {
            let (until, totals) = trace.as_ref()?;
            let plan = totals.plans.get(index)?;
            (plan.start >= start && plan.end < *until && plan.submission.is_none()).then_some((index, plan.end))
        })
    }

    pub fn gpu_sample(&mut self) -> Option<GpuTime> {
        self.plan()?;
        Some(self.gpu.get_or_insert_default().clone())
    }

    pub fn present<T>(self, present: impl FnOnce() -> T) -> T {
        let Some((index, end)) = self.plan() else { return present() };
        let before = Instant::now();
        let result = present();
        let took = before.elapsed();
        TRACE.with_borrow_mut(|current| {
            let Some(plan) = current.as_mut().and_then(|(_, totals)| totals.plans.get_mut(index)) else { return };
            // Presentation may run a nested event loop or replace the trace.
            if plan.end == end && plan.submission.is_none() {
                plan.submission = Some(Submission {
                    acquire: self.acquire,
                    encode: before.duration_since(end),
                    present: took,
                    gpu: self.gpu,
                });
            }
        });
        result
    }
}

thread_local! {
    static TRACE: RefCell<Option<(Instant, Redraw)>> = const { RefCell::new(None) };
}

/// GPUI draws and records traces on the UI thread.
pub fn start_trace(until: Instant) {
    TRACE.set(Some((until, Redraw::default())));
}

pub fn finish_trace() -> Option<Redraw> {
    TRACE.take().map(|(_, totals)| totals).filter(|totals| totals.window_pixels > 0)
}

pub(super) struct Probe {
    start: Instant,
    limit_at: Option<&'static str>,
}

impl Probe {
    /// Record the first group that took this frame over either limit.
    /// No text or coordinates from the window go into the trace.
    pub(super) fn observe(&mut self, damage: &Damage, group: &'static str) {
        if self.limit_at.is_none() && damage.limit().is_some() {
            self.limit_at = Some(group);
        }
    }
}

pub(super) fn begin() -> Option<Probe> {
    TRACE.with_borrow(|trace| trace.as_ref().map(|_| Probe { start: Instant::now(), limit_at: None }))
}

pub(super) fn record(probe: Option<Probe>, screen: Rect, damage: Result<&Damage, &'static str>) {
    let Some(Probe { start, limit_at }) = probe else { return };
    let end = Instant::now();
    TRACE.with_borrow_mut(|current| {
        let Some((until, totals)) = current else { return };
        if start >= *until {
            return;
        }
        let (reason, regions, pixels) = match damage {
            Err(why) => {
                totals.full_frames += 1;
                *totals.full_reasons.entry(why).or_default() += 1;
                (why, 1, screen.area())
            }
            Ok(d) if d.changed.is_empty() => {
                totals.copied_frames += 1;
                ("copy", 0, 0)
            }
            Ok(d) => {
                totals.partial_frames += 1;
                ("partial", d.changed.len(), d.changed.iter().map(|r| r.area()).sum())
            }
        };
        totals.window_pixels += screen.area();
        totals.redrawn_pixels += pixels;
        if totals.plans.len() < PLAN_LIMIT {
            totals.plans.push(Plan {
                start,
                end: end.min(*until),
                reason,
                limit_at,
                regions,
                pixels,
                submission: None,
            });
        } else {
            totals.dropped_plans += 1;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw() {
        let start = begin();
        record(start, Rect::screen(120, 80), Err("new_frame"));
    }

    #[test]
    fn only_a_presented_main_window_gets_timings() {
        assert!(Frame::begin().gpu_sample().is_none());
        start_trace(Instant::now() + Duration::from_secs(5));
        let mut frame = Frame::begin();
        frame.acquired();
        draw();
        let gpu = frame.gpu_sample().unwrap();
        assert_eq!(frame.present(|| 17), 17);
        let mut other = Frame::begin();
        assert!(other.gpu_sample().is_none());
        other.present(|| {});
        let first = finish_trace().unwrap();
        let timing = first.plans[0].submission.as_ref().unwrap();
        assert!(timing.acquire.is_some());
        assert_eq!(timing.gpu.as_ref().unwrap().elapsed(), None);

        start_trace(Instant::now() + Duration::from_secs(5));
        let new_frame = Frame::begin();
        draw();
        new_frame.present(|| {});
        std::thread::spawn(move || gpu.complete(1., 1.002)).join().unwrap();
        assert_eq!(timing.gpu.as_ref().unwrap().elapsed(), Some(Duration::from_millis(2)));
        let next = finish_trace().unwrap();
        let timing = next.plans[0].submission.as_ref().unwrap();
        assert!(timing.gpu.is_none());
        assert!(timing.acquire.is_none());
    }

    #[test]
    fn a_replaced_recording_cannot_take_a_pending_frame() {
        start_trace(Instant::now() + Duration::from_secs(5));
        let old = Frame::begin();
        draw();
        old.present(|| {
            start_trace(Instant::now() + Duration::from_secs(5));
            draw();
        });
        assert!(finish_trace().unwrap().plans[0].submission.is_none());
    }

    #[test]
    fn drawing_another_window_during_presentation_does_not_replace_the_plan() {
        start_trace(Instant::now() + Duration::from_secs(5));
        let outer = Frame::begin();
        draw();
        outer.present(|| {
            let mut aux = Frame::begin();
            aux.acquired();
            assert!(aux.gpu_sample().is_none());
            aux.present(|| {});
        });
        let result = finish_trace().unwrap();
        assert_eq!(result.plans.len(), 1);
        assert!(result.plans[0].submission.as_ref().unwrap().acquire.is_none());
    }

    #[test]
    fn unavailable_or_invalid_metal_times_stay_missing() {
        let gpu = GpuTime::default();
        for (start, end) in [(0., 0.), (0., 2.), (1., 0.), (2., 1.), (1., f64::INFINITY), (1., f64::NAN)] {
            gpu.complete(start, end);
            assert!(gpu.elapsed().is_none());
        }
    }
}
