//! Measure redraw planning while a developer trace is running.
use std::{cell::RefCell, collections::BTreeMap, time::Instant};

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
            totals.plans.push(Plan { start, end: end.min(*until), reason, limit_at, regions, pixels });
        } else {
            totals.dropped_plans += 1;
        }
    });
}
