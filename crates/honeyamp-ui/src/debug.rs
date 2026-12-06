//! Aids for looking at animations, switched on by environment variables so that they
//! never get in the way of normal use:
//!
//! - `HONEYAMP_SLOW_MOTION=<factor>` runs every animation that many times slower
//!   (`10` is a good start), to see what moves where.
//! - `HONEYAMP_HUD=1` prints frame times to standard error: once a second while
//!   frames are drawn, the number of frames, their mean and worst interval and how
//!   many took longer than [`SLOW_FRAME_MS`]; also when a window starts drawing again
//!   after a pause and when it becomes active or inactive. That is how stutters, for
//!   example in the first seconds after returning to the window, can be measured.
//!
//! [`from_env`] reads both. The frame times are taken where the views of this crate
//! begin a frame ([`crate::theme::Frame::begin`]), once per frame and window, of the
//! windows that have the keyboard (the system draws the others at a lower rate on
//! purpose); a window that draws nothing is not woken up for it.

use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::{App, BorrowAppContext, Global, Window, WindowId};

use crate::motion::Clock;

/// A frame interval longer than this, in milliseconds, counts as slow: more than one
/// display refresh at 60 Hz.
pub const SLOW_FRAME_MS: f32 = 20.0;
/// Intervals longer than this are pauses between animations (or the sparse redraws
/// of a clock that ticks), not slow frames.
const PAUSE: Duration = Duration::from_millis(100);
/// How often the statistics are printed while frames are drawn.
const REPORT_EVERY: Duration = Duration::from_secs(1);

/// Reads `HONEYAMP_SLOW_MOTION` and `HONEYAMP_HUD` and applies them; see the
/// [module documentation](self). Call it after [`crate::init`]. Unset or unreadable
/// values change nothing.
pub fn from_env(cx: &mut App) {
    if let Some(scale) = std::env::var("HONEYAMP_SLOW_MOTION").ok().and_then(|text| text.trim().parse::<f32>().ok()) {
        cx.update_global::<Clock, _>(|clock, _| clock.set_time_scale(scale));
    }
    if std::env::var_os("HONEYAMP_HUD").is_some_and(|value| !value.is_empty() && value != "0") {
        cx.set_global(FrameHud::default());
        eprintln!("hud: frame times are printed once a second while frames are drawn");
    }
}

/// The frame statistics of every window, while the HUD is on.
#[derive(Default)]
struct FrameHud {
    windows: RefCell<HashMap<WindowId, WindowFrames>>,
}

impl Global for FrameHud {}

/// What the HUD knows of one window.
struct WindowFrames {
    /// Whether this frame has been counted already.
    counted: bool,
    /// When the last frame began.
    last: Instant,
    /// Whether the window was active at the last frame.
    active: bool,
    /// Frame intervals since the last report, in milliseconds.
    intervals: Vec<f32>,
    /// When the statistics were last printed.
    reported: Instant,
}

/// Counts a frame of `window` if the HUD is on. Called by
/// [`crate::theme::Frame::begin`], that is by every view of this crate that draws.
pub(crate) fn frame_begins(window: &mut Window, cx: &App) {
    let Some(hud) = cx.try_global::<FrameHud>() else { return };
    let id = window.window_handle().window_id();
    let now = Instant::now();
    let active = window.is_window_active();
    let mut windows = hud.windows.borrow_mut();
    let frames = windows.entry(id).or_insert_with(|| WindowFrames {
        counted: false,
        last: now,
        active,
        intervals: Vec::new(),
        reported: now,
    });
    if frames.counted {
        return;
    }
    frames.counted = true;
    // The next frame is counted anew; the callback runs as that frame starts.
    window.on_next_frame(move |_, cx| {
        if let Some(hud) = cx.try_global::<FrameHud>()
            && let Some(frames) = hud.windows.borrow_mut().get_mut(&id)
        {
            frames.counted = false;
        }
    });

    let interval = now.saturating_duration_since(frames.last);
    frames.last = now;
    if active != frames.active {
        frames.active = active;
        eprintln!("hud: {id:?} became {}", if active { "active" } else { "inactive" });
    }
    if interval > PAUSE {
        if interval > REPORT_EVERY {
            eprintln!("hud: {id:?} draws again after {:.1} s", interval.as_secs_f32());
        }
    } else if active {
        // The system draws a window without the keyboard at a lower rate on purpose
        // (GPUI caps it near 30 frames a second): its intervals say nothing of speed.
        frames.intervals.push(interval.as_secs_f32() * 1000.0);
    }
    if now.saturating_duration_since(frames.reported) >= REPORT_EVERY || interval > PAUSE {
        if let Some(line) = summary(&frames.intervals) {
            eprintln!("hud: {id:?} {line}");
        }
        frames.intervals.clear();
        frames.reported = now;
    }
}

/// One line of statistics for frame intervals in milliseconds, or `None` for none.
fn summary(intervals: &[f32]) -> Option<String> {
    if intervals.is_empty() {
        return None;
    }
    let mean = intervals.iter().sum::<f32>() / intervals.len() as f32;
    let worst = intervals.iter().copied().fold(0.0, f32::max);
    let slow = intervals.iter().filter(|interval| **interval > SLOW_FRAME_MS).count();
    Some(format!(
        "{} frames, mean {mean:.1} ms, worst {worst:.1} ms, {slow} over {SLOW_FRAME_MS:.0} ms",
        intervals.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts_slow_frames() {
        assert_eq!(summary(&[]), None);
        let line = summary(&[16.0, 17.0, 45.0]).expect("frames");
        assert_eq!(line, "3 frames, mean 26.0 ms, worst 45.0 ms, 1 over 20 ms");
    }
}
