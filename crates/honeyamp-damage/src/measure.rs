//! Aggregate the main window's draw areas for an active developer trace.
use std::{cell::RefCell, time::Instant};

use super::{Damage, Rect};

/// Counts describe scene painting. Clearing and copying a texture are separate work.
#[derive(Clone, Copy, Default)]
pub struct Redraw {
    pub full_frames: u64,
    pub partial_frames: u64,
    pub copied_frames: u64,
    pub window_pixels: u64,
    pub redrawn_pixels: u64,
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

pub(super) fn record(screen: Rect, damage: Option<&Damage>) {
    TRACE.with_borrow_mut(|current| {
        let Some((until, totals)) = current else { return };
        if Instant::now() >= *until {
            return;
        }
        totals.window_pixels += screen.area();
        match damage {
            None => {
                totals.full_frames += 1;
                totals.redrawn_pixels += screen.area();
            }
            Some(damage) if damage.changed.is_empty() => totals.copied_frames += 1,
            Some(damage) => {
                totals.partial_frames += 1;
                totals.redrawn_pixels += damage.changed.iter().map(|rect| rect.area()).sum::<u64>();
            }
        }
    });
}
