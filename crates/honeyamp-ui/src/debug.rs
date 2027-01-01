//! Aids for seeing what the app does with its time.
//!
//! Environment variables, which never get in the way of normal use:
//!
//! - `HONEYAMP_SLOW_MOTION=<factor>` runs every animation that many times slower
//!   (`10` is a good start), to see what moves where.
//! - `HONEYAMP_HUD=1` prints frame times to standard error: once a second while
//!   frames are drawn, the number of frames, their mean and worst interval and how
//!   many took longer than [`SLOW_FRAME_MS`]; also when a window starts drawing again
//!   after a pause and when it becomes active or inactive.
//!
//! In the app, the [`Profiler`] keeps the same frame times for an overlay
//! ([`set_overlay`], [`snapshot`]) and records traces ([`start_trace`]). It only
//! collects while one of those is on: otherwise a frame costs it one lookup.
//!
//! What it knows:
//!
//! - Frames: taken where the views of this crate begin a frame
//!   ([`crate::theme::Frame::begin`]), once per frame and window; a window whose root
//!   calls [`frame_painted`] at the end of its paint also gets the time the frame took
//!   to lay out and paint.
//! - What keeps a window drawing: every animation asks for its next frame through
//!   [`animate`] with a name, and the frame that follows counts for that name. Frames
//!   that no animation asked for (a view that changed, a timer, input) count as
//!   `other`.
//! - [`measure`]: how long something took (a search, a scan), the last of each name.
//! - In a trace, [`counter`] values (CPU, memory) as they are sampled.
//!
//! [`from_env`] reads the variables and installs the profiler.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, VecDeque},
    fmt::Write as _,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gpui::{App, BorrowAppContext, Global, Window, WindowId};

use crate::motion::Clock;

mod intervals;

/// A frame interval longer than this, in milliseconds, counts as slow: more than one
/// display refresh at 60 Hz.
pub const SLOW_FRAME_MS: f32 = 20.0;
/// Intervals longer than this are pauses between animations (or the sparse redraws
/// of a clock that ticks), not slow frames.
const PAUSE: Duration = Duration::from_millis(100);
/// How often the HUD prints while frames are drawn, and the span the overlay's
/// numbers are taken over.
const REPORT_EVERY: Duration = Duration::from_secs(1);
/// How long frames are kept, for the overlay's graph.
const KEPT: Duration = Duration::from_secs(3);
/// The most frames the graph shows.
pub const GRAPH_FRAMES: usize = 150;
/// What a frame no animation asked for counts as.
pub const OTHER: &str = "other";

/// Reads `HONEYAMP_SLOW_MOTION` and `HONEYAMP_HUD` and applies them, and installs the
/// [`Profiler`]; see the [module documentation](self). Call it after [`crate::init`].
/// Unset or unreadable values change nothing.
pub fn from_env(cx: &mut App) {
    if let Some(scale) = std::env::var("HONEYAMP_SLOW_MOTION").ok().and_then(|text| text.trim().parse::<f32>().ok()) {
        cx.update_global::<Clock, _>(|clock, _| clock.set_time_scale(scale));
    }
    let hud = std::env::var_os("HONEYAMP_HUD").is_some_and(|value| !value.is_empty() && value != "0");
    cx.default_global::<Profiler>().state.get_mut().hud = hud;
    if hud {
        eprintln!("hud: frame times are printed once a second while frames are drawn");
    }
}

/// The frame times of every window and what the app measured, while something wants
/// them: the HUD, the overlay or a trace.
#[derive(Default)]
pub struct Profiler {
    state: RefCell<State>,
}

impl Global for Profiler {}

#[derive(Default)]
struct State {
    hud: bool,
    overlay: bool,
    trace: Option<Trace>,
    windows: HashMap<WindowId, WindowFrames>,
    /// The names windows were given ([`name_window`]); kept while nothing collects too.
    names: HashMap<WindowId, &'static str>,
    measures: Vec<Measure>,
}

impl State {
    fn collecting(&self) -> bool {
        self.hud || self.overlay || self.trace.is_some()
    }
}

/// One frame of a window.
#[derive(Clone, Copy, Debug)]
struct FrameRecord {
    at: Instant,
    /// Since the frame before, in milliseconds; `None` after a pause.
    interval_ms: Option<f32>,
    /// From its start to the end of its paint, where the window reports it.
    work_ms: Option<f32>,
    /// When its prepaint and its paint began, where the window marks them
    /// ([`frame_phase`]); kept only while a trace records.
    prepaint: Option<Instant>,
    paint: Option<Instant>,
}

/// A phase of a frame that a window marks for the trace ([`frame_phase`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramePhase {
    /// The views are laid out; the elements place their children and hitboxes.
    Prepaint,
    /// The elements draw into the scene.
    Paint,
}

/// What the profiler knows of one window.
struct WindowFrames {
    /// The last draw seen by any view in this window.
    counted_draw: Option<u64>,
    /// When the last frame began.
    last: Instant,
    /// Whether the window was active at the last frame.
    active: bool,
    frames: VecDeque<FrameRecord>,
    /// The animations that asked for the next frame while this one was drawn.
    asked: Vec<&'static str>,
    /// Whether one of them asked for the display's next refresh, not a held rate.
    asked_unheld: bool,
    /// The shortest wait among those that asked at a held rate ([`crate::power::rate`]).
    asked_held: Option<Duration>,
    /// What each recent frame was drawn for.
    causes: VecDeque<(Instant, &'static str)>,
    /// For the HUD: intervals since its last line, in milliseconds, and when that was.
    hud_intervals: Vec<f32>,
    reported: Instant,
}

impl WindowFrames {
    fn new(now: Instant, active: bool) -> Self {
        Self {
            counted_draw: None,
            last: now,
            active,
            frames: VecDeque::new(),
            asked: Vec::new(),
            asked_unheld: false,
            asked_held: None,
            causes: VecDeque::new(),
            hud_intervals: Vec::new(),
            reported: now,
        }
    }
}

/// How long something took, as last measured.
#[derive(Clone, Debug)]
pub struct Measure {
    /// What was measured: `search`, `library scan`.
    pub what: &'static str,
    /// How long it took.
    pub took: Duration,
    /// When it ended.
    pub at: Instant,
}

/// The recording of a trace.
struct Trace {
    start: Instant,
    until: Instant,
    events: Vec<TraceEvent>,
    ui_work: Arc<Mutex<intervals::WorkLog>>,
    dropped_events: usize,
}

/// The most events a trace keeps, so that a trace of a busy app cannot eat memory.
const TRACE_EVENTS: usize = 400_000;

enum TraceEvent {
    /// Something that took a while, on the app's track (`window: None`) or a window's.
    Span {
        name: Cow<'static, str>,
        window: Option<WindowId>,
        start: Instant,
        took: Duration,
    },
    /// A moment: an animation asking for a frame.
    Moment {
        name: &'static str,
        window: Option<WindowId>,
        at: Instant,
    },
    /// Values sampled together, such as the CPU use of each thread.
    Counter {
        name: &'static str,
        at: Instant,
        values: Vec<(String, f64)>,
    },
    FrameStart {
        window: WindowId,
        at: Instant,
        callback_at: Option<Instant>,
        refresh: Option<Duration>,
        /// The wait the frame was asked for when every request held it to a frame rate
        /// (the spectrum's 60 a second); `None` when it is due on the display's refresh.
        paced: Option<Duration>,
    },
    Frame {
        window: WindowId,
        start: Instant,
        end: Instant,
        phases: Option<(Instant, Instant)>,
    },
}

impl TraceEvent {
    // The final sampler tick can run later than the trace deadline.
    fn clip(&mut self, from: Instant, until: Instant) -> bool {
        match self {
            Self::Moment { at, .. } | Self::Counter { at, .. } | Self::FrameStart { at, .. } => {
                (from..until).contains(at)
            }
            Self::Span { start, took, .. } => {
                let end = (*start + *took).min(until);
                *start = (*start).max(from);
                *took = end.saturating_duration_since(*start);
                end > *start
            }
            Self::Frame { start, end, phases, .. } => {
                *start = (*start).max(from);
                *end = (*end).min(until);
                if *end <= *start {
                    return false;
                }
                if let Some((prepaint, paint)) = phases {
                    *prepaint = (*prepaint).clamp(*start, *end);
                    *paint = (*paint).clamp(*prepaint, *end);
                }
                true
            }
        }
    }
}

fn with_state<R>(cx: &App, f: impl FnOnce(&mut State) -> R) -> Option<R> {
    cx.try_global::<Profiler>().map(|profiler| f(&mut profiler.state.borrow_mut()))
}

/// Asks for the next frame of `window` for the animation `what` (`grid`, `toast`),
/// so that the profiler can tell what keeps the window drawing. Call it where
/// `window.request_animation_frame()` would be called; it costs nothing more while
/// the profiler is off.
pub fn animate(window: &Window, cx: &App, what: &'static str) {
    animate_at(window, cx, what, crate::power::Pace::Motion);
}

/// [`animate`] for something of `pace`, which the power tier may hold to fewer
/// frames a second ([`crate::power::request_frame`]).
pub fn animate_at(window: &Window, cx: &App, what: &'static str, pace: crate::power::Pace) {
    crate::power::request_frame(window, cx, pace);
    with_state(cx, |state| {
        if !state.collecting() {
            return;
        }
        let id = window.window_handle().window_id();
        let held = crate::power::rate(window, cx, pace).map(crate::power::interval);
        if let Some(frames) = state.windows.get_mut(&id) {
            if !frames.asked.contains(&what) {
                frames.asked.push(what);
            }
            note_wait(frames, held);
        }
    });
}

/// Says that the next frame of the window `window` is for `what`, when something other
/// than an animation will make it draw: a timer that feeds a view new values.
pub fn frame_for(window: WindowId, cx: &App, what: &'static str) {
    with_state(cx, |state| {
        if state.collecting()
            && let Some(frames) = state.windows.get_mut(&window)
            && !frames.asked.contains(&what)
        {
            frames.asked.push(what);
        }
    });
}

/// [`frame_for`] for a timer that comes every `wait` and no sooner: the frame is due
/// after `wait`, not on the display's next refresh, as a trace judges it
/// ([`TraceEvent::FrameStart`]'s `paced`).
pub fn frame_for_paced(window: WindowId, cx: &App, what: &'static str, wait: Duration) {
    frame_for(window, cx, what);
    with_state(cx, |state| {
        if state.collecting()
            && let Some(frames) = state.windows.get_mut(&window)
        {
            note_wait(frames, Some(wait));
        }
    });
}

impl WindowFrames {
    /// How long the frame that begins was due after the one before, from what asked for
    /// it: the shortest wait, if every request was held to a rate, else `None`, the
    /// display's refresh. Starts the count for the next frame.
    fn take_paced(&mut self) -> Option<Duration> {
        let held = self.asked_held.take();
        if std::mem::take(&mut self.asked_unheld) { None } else { held }
    }
}

/// Notes the wait a request for the next frame was held to; `None` is a request for the
/// display's next refresh.
fn note_wait(frames: &mut WindowFrames, wait: Option<Duration>) {
    match wait {
        Some(wait) => frames.asked_held = Some(frames.asked_held.map_or(wait, |kept| kept.min(wait))),
        None => frames.asked_unheld = true,
    }
}

/// Names `window` in the overlay and in traces: `main`, `popup`.
pub fn name_window(window: &Window, cx: &mut App, name: &'static str) {
    let id = window.window_handle().window_id();
    cx.default_global::<Profiler>().state.get_mut().names.insert(id, name);
}

/// Shows (or stops) the frame times for an overlay: the profiler collects them only
/// while something wants them.
pub fn set_overlay(cx: &mut App, on: bool) {
    let state = cx.default_global::<Profiler>().state.get_mut();
    state.overlay = on;
    if !state.collecting() {
        state.windows.clear();
    }
}

/// Replaces any active trace and returns the interval to use for its counters.
pub fn start_trace(cx: &mut App, length: Duration) -> std::ops::Range<Instant> {
    let start = Instant::now();
    let until = start + length;
    honeyamp_damage::measure::start_trace(until);
    cx.default_global::<Profiler>().state.get_mut().trace =
        Some(Trace { start, until, events: Vec::new(), ui_work: Arc::default(), dropped_events: 0 });
    start..until
}

/// When the trace under way ends, if one is.
pub fn trace_until(cx: &App) -> Option<Instant> {
    with_state(cx, |state| state.trace.as_ref().map(|trace| trace.until)).flatten()
}

/// Energy measured during a trace. Use `None` for readings the platform cannot supply.
#[derive(Default)]
pub struct TraceEnergy {
    /// What consumed the energy, for example the process or the system's CPU packages.
    pub scope: &'static str,
    /// Start of the energy sample in microseconds from the beginning of the trace.
    pub sample_start_us: u64,
    /// Actual time between the first and last energy readings.
    pub seconds: f64,
    /// Average power over the sample, in milliwatts.
    pub average_mw: Option<f64>,
    /// Fraction of energy attributed to P-cores, from zero to one.
    pub p_core_energy_share: Option<f64>,
    /// CPU cycles, with the total and the P-core portion if available.
    pub cycles: Option<(u64, Option<u64>)>,
    /// Retired CPU instructions, with the total and the P-core portion if available.
    pub instructions: Option<(u64, Option<u64>)>,
    /// Process clock sample boundaries in microseconds from the beginning of the trace.
    pub process_interval_us: Option<[u64; 2]>,
    /// CPU time across all threads of the player, independent of the power source.
    pub process_cpu_time_ns: Option<u64>,
    /// GPU execution time attributed to this process during the trace.
    pub gpu_time_ns: Option<u64>,
    /// GPU time across the macOS resource coalition, which can include other processes.
    pub coalition_gpu_time_ns: Option<u64>,
    /// Interrupt wakeups attributed to this process.
    pub interrupt_wakeups: Option<u64>,
    /// Wakeups of an idle platform attributed to this process.
    pub platform_idle_wakeups: Option<u64>,
}

/// A completed recording ready to serialize outside the UI thread.
pub struct CompletedTrace {
    redraw: Option<honeyamp_damage::measure::Redraw>,
    trace: Trace,
    names: HashMap<WindowId, &'static str>,
}

impl CompletedTrace {
    /// Serializes the recording in Chrome trace format, with summary and energy metadata.
    pub fn to_json(self, version: &str, energy: Option<TraceEnergy>) -> String {
        chrome_json(&self.trace, &self.names, version, energy, self.redraw)
    }
}

/// Ends the trace under way. Returns `None` without one.
pub fn finish_trace(cx: &mut App) -> Option<CompletedTrace> {
    let state = cx.default_global::<Profiler>().state.get_mut();
    let trace = state.trace.take()?;
    if !state.collecting() {
        state.windows.clear();
    }
    Some(CompletedTrace { trace, names: state.names.clone(), redraw: honeyamp_damage::measure::finish_trace() })
}

/// Keeps how long `what` took, ending now: the overlay shows the last of each, a trace
/// records each as a span.
pub fn measure(cx: &App, what: &'static str, took: Duration) {
    let now = Instant::now();
    with_state(cx, |state| {
        match state.measures.iter_mut().find(|measure| measure.what == what) {
            Some(measure) => {
                measure.took = took;
                measure.at = now;
            }
            None => state.measures.push(Measure { what, took, at: now }),
        }
        let start = now.checked_sub(took).unwrap_or(now);
        record(state, TraceEvent::Span { name: Cow::Borrowed(what), window: None, start, took });
    });
}

/// Records sampled values in the trace under way, such as the CPU use of each thread.
pub fn counter(cx: &App, name: &'static str, values: Vec<(String, f64)>) {
    with_state(cx, |state| record(state, TraceEvent::Counter { name, at: Instant::now(), values }));
}

fn record(state: &mut State, mut event: TraceEvent) {
    if let Some(trace) = &mut state.trace
        && event.clip(trace.start, trace.until)
    {
        if trace.events.len() < TRACE_EVENTS {
            trace.events.push(event);
        } else {
            trace.dropped_events += 1;
        }
    }
}

/// Records synchronous work on the UI thread until the returned guard is dropped.
/// Place it after any await. The guard stays tied to the recording it started in.
pub fn ui_work(cx: &App, source: &'static str) -> Option<UiWork> {
    with_state(cx, |state| {
        state.trace.as_ref().map(|trace| UiWork {
            log: trace.ui_work.clone(),
            start: Instant::now(),
            until: trace.until,
            source,
        })
    })
    .flatten()
}

/// Scope of a synchronous UI handler or foreground task.
#[must_use]
pub struct UiWork {
    log: Arc<Mutex<intervals::WorkLog>>,
    start: Instant,
    until: Instant,
    source: &'static str,
}

impl Drop for UiWork {
    fn drop(&mut self) {
        let end = Instant::now().min(self.until);
        if end > self.start {
            let mut log = self.log.lock().expect("only the UI thread records work");
            if log.spans.len() < TRACE_EVENTS {
                log.spans.push(intervals::Work { source: self.source, start: self.start, end });
            } else {
                log.dropped += 1;
            }
        }
    }
}

/// Counts a frame of `window` while the profiler collects. Called by
/// [`crate::theme::Frame::begin`], that is by every view of this crate that draws.
pub(crate) fn frame_begins(window: &mut Window, cx: &App) {
    let Some(profiler) = cx.try_global::<Profiler>() else { return };
    let mut state = profiler.state.borrow_mut();
    if !state.collecting() {
        return;
    }
    let id = window.window_handle().window_id();
    let now = Instant::now();
    let active = window.is_window_active();
    let hud = state.hud;
    let trace_start = state.trace.as_ref().map(|trace| trace.start);
    let frames = state.windows.entry(id).or_insert_with(|| WindowFrames::new(now, active));
    // Asking for another frame here changes the cadence being measured.
    let (draw, callback_at) = window.draw_info();
    if frames.counted_draw.replace(draw) == Some(draw) {
        return;
    }
    let callback_at = callback_at.filter(|at| trace_start.is_some_and(|start| *at >= start));
    let interval = now.saturating_duration_since(frames.last);
    frames.last = now;
    let interval_ms = (interval <= PAUSE).then_some(interval.as_secs_f32() * 1000.0);
    frames.frames.push_back(FrameRecord { at: now, interval_ms, work_ms: None, prepaint: None, paint: None });
    while frames.frames.front().is_some_and(|frame| now.saturating_duration_since(frame.at) > KEPT) {
        frames.frames.pop_front();
    }
    // What asked for this frame.
    let causes: Vec<&'static str> =
        if frames.asked.is_empty() { vec![OTHER] } else { std::mem::take(&mut frames.asked) };
    let paced = frames.take_paced();
    for cause in &causes {
        frames.causes.push_back((now, cause));
    }
    while frames.causes.front().is_some_and(|(at, _)| now.saturating_duration_since(*at) > REPORT_EVERY) {
        frames.causes.pop_front();
    }

    if hud {
        if active != frames.active {
            eprintln!("hud: {id:?} became {}", if active { "active" } else { "inactive" });
        }
        if interval > PAUSE {
            if interval > REPORT_EVERY {
                eprintln!("hud: {id:?} draws again after {:.1} s", interval.as_secs_f32());
            }
        } else if active {
            // The system draws a window without the keyboard at a lower rate on purpose
            // (GPUI caps it near 30 frames a second): its intervals say nothing of speed.
            frames.hud_intervals.push(interval.as_secs_f32() * 1000.0);
        }
        if now.saturating_duration_since(frames.reported) >= REPORT_EVERY || interval > PAUSE {
            if let Some(line) = summary(&frames.hud_intervals) {
                eprintln!("hud: {id:?} {line}");
            }
            frames.hud_intervals.clear();
            frames.reported = now;
        }
    }
    frames.active = active;
    if let Some(trace) = &state.trace
        && now <= trace.until
    {
        record(
            &mut state,
            TraceEvent::FrameStart { window: id, at: now, callback_at, refresh: window.refresh_interval(cx), paced },
        );
        for name in causes {
            record(&mut state, TraceEvent::Moment { name, window: Some(id), at: now });
        }
    }
}

/// The end of a frame's paint in `window`: the frame's work is the time since it
/// began. Call it from a canvas painted last in the window's root.
pub fn frame_painted(window: &Window, cx: &App) {
    let Some(profiler) = cx.try_global::<Profiler>() else { return };
    let mut state = profiler.state.borrow_mut();
    if !state.collecting() {
        return;
    }
    let id = window.window_handle().window_id();
    let now = Instant::now();
    let Some(frame) = state.windows.get_mut(&id).and_then(|frames| frames.frames.back_mut()) else { return };
    if frame.work_ms.is_some() {
        return;
    }
    let took = now.saturating_duration_since(frame.at);
    frame.work_ms = Some(took.as_secs_f32() * 1000.0);
    let start = frame.at;
    let (prepaint, paint) = (frame.prepaint, frame.paint);
    // The phases of the frame, where the window marked them: the views rendered into
    // elements; laid out (GPUI computes the layout as the prepaint starts) and placed;
    // drawn into the scene.
    record(&mut state, TraceEvent::Frame { window: id, start, end: now, phases: prepaint.zip(paint) });
    let Some(trace_start) = state.trace.as_ref().map(|trace| trace.start) else { return };
    drop(state);
    // The next task gives an upper bound on the time GPUI spent after paint. A
    // delayed task can run after another frame has already started.
    cx.spawn(async move |cx| {
        let ended = Instant::now();
        cx.update(|cx| {
            with_state(cx, |state| {
                if state.trace.as_ref().is_none_or(|trace| trace.start != trace_start) {
                    return;
                }
                let end = state
                    .windows
                    .get(&id)
                    .and_then(|frames| frames.frames.iter().find(|frame| frame.at > now))
                    .map_or(ended, |next| ended.min(next.at));
                let took = end.saturating_duration_since(now);
                record(
                    state,
                    TraceEvent::Span { name: Cow::Borrowed("after paint"), window: Some(id), start: now, took },
                );
            });
        });
    })
    .detach();
}

/// Marks where a frame of `window` is, for the trace: call it with
/// [`FramePhase::Prepaint`] and [`FramePhase::Paint`] from the prepaint and the paint of
/// a canvas placed first in the window's root. Costs nothing while no trace records.
pub fn frame_phase(window: &Window, cx: &App, phase: FramePhase) {
    let Some(profiler) = cx.try_global::<Profiler>() else { return };
    let mut state = profiler.state.borrow_mut();
    if state.trace.is_none() {
        return;
    }
    let id = window.window_handle().window_id();
    let now = Instant::now();
    let Some(frame) = state.windows.get_mut(&id).and_then(|frames| frames.frames.back_mut()) else { return };
    let mark = match phase {
        FramePhase::Prepaint => &mut frame.prepaint,
        FramePhase::Paint => &mut frame.paint,
    };
    mark.get_or_insert(now);
}

/// What the overlay shows of one window.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowReport {
    /// The window's name, or its number.
    pub name: String,
    /// Whether it had the keyboard at its last frame.
    pub active: bool,
    /// Frames in the last second.
    pub frames: usize,
    /// The mean interval between them, in milliseconds.
    pub mean_ms: f32,
    /// The longest interval.
    pub worst_ms: f32,
    /// How many intervals were longer than [`SLOW_FRAME_MS`].
    pub slow: usize,
    /// Mean and worst time a frame took to lay out and paint, where the window says.
    pub work_ms: Option<(f32, f32)>,
    /// The recent intervals, oldest first, for a graph; 0 for a frame after a pause.
    pub graph: Vec<f32>,
    /// What the frames of the last second were drawn for, the most first.
    pub causes: Vec<(&'static str, usize)>,
    /// How long ago the window last drew.
    pub idle: Duration,
}

/// What the overlay shows.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The windows that drew since the profiler began to collect, by name.
    pub windows: Vec<WindowReport>,
    /// The last of each measure.
    pub measures: Vec<Measure>,
    /// How long the trace under way still records.
    pub tracing: Option<Duration>,
}

/// The frame times and measures as they are now.
pub fn snapshot(cx: &App) -> Snapshot {
    let now = Instant::now();
    with_state(cx, |state| {
        let mut windows: Vec<WindowReport> = state
            .windows
            .iter()
            .filter(|(id, _)| cx.windows().iter().any(|handle| handle.window_id() == **id))
            .map(|(id, frames)| report(state.names.get(id).copied(), *id, frames, now))
            .collect();
        windows.sort_by(|a, b| a.name.cmp(&b.name));
        Snapshot {
            windows,
            measures: state.measures.clone(),
            tracing: state.trace.as_ref().map(|trace| trace.until.saturating_duration_since(now)),
        }
    })
    .unwrap_or_default()
}

fn report(name: Option<&'static str>, id: WindowId, frames: &WindowFrames, now: Instant) -> WindowReport {
    let recent: Vec<&FrameRecord> =
        frames.frames.iter().filter(|frame| now.saturating_duration_since(frame.at) <= REPORT_EVERY).collect();
    let intervals: Vec<f32> = recent.iter().filter_map(|frame| frame.interval_ms).collect();
    let mean_ms = if intervals.is_empty() { 0.0 } else { intervals.iter().sum::<f32>() / intervals.len() as f32 };
    let worst_ms = intervals.iter().copied().fold(0.0, f32::max);
    let slow = intervals.iter().filter(|interval| **interval > SLOW_FRAME_MS).count();
    let work: Vec<f32> = recent.iter().filter_map(|frame| frame.work_ms).collect();
    let work_ms = (!work.is_empty())
        .then(|| (work.iter().sum::<f32>() / work.len() as f32, work.iter().copied().fold(0.0, f32::max)));
    let skip = frames.frames.len().saturating_sub(GRAPH_FRAMES);
    let graph = frames.frames.iter().skip(skip).map(|frame| frame.interval_ms.unwrap_or(0.0)).collect();
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for (_, cause) in &frames.causes {
        match counts.iter_mut().find(|(name, _)| name == cause) {
            Some((_, count)) => *count += 1,
            None => counts.push((cause, 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    WindowReport {
        name: name.map_or_else(|| format!("window {}", id.as_u64()), str::to_string),
        active: frames.active,
        frames: recent.len(),
        mean_ms,
        worst_ms,
        slow,
        work_ms,
        graph,
        causes: counts,
        idle: now.saturating_duration_since(frames.last),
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

/// A JSON string literal.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn complete_event(name: &str, category: &str, tid: usize, start: u128, end: u128) -> String {
    format!(
        r#"{{"name":{},"ph":"X","pid":1,"tid":{tid},"ts":{start},"dur":{},"cat":{}}}"#,
        json_string(name),
        end - start,
        json_string(category),
    )
}

/// The trace in the Trace Event Format, with times in microseconds from the start.
fn chrome_json(
    trace: &Trace,
    names: &HashMap<WindowId, &'static str>,
    version: &str,
    energy: Option<TraceEnergy>,
    redraw: Option<honeyamp_damage::measure::Redraw>,
) -> String {
    let micros = |at: Instant| at.saturating_duration_since(trace.start).as_secs_f64() * 1e6;
    // Quantize both endpoints before deriving the duration. Whole microseconds
    // also let the importer convert both fields to nanoseconds exactly.
    let boundary = |at: Instant| (at.saturating_duration_since(trace.start).as_nanos() + 500) / 1000;
    let mut tracks: Vec<WindowId> = Vec::new();
    let mut track = |window: Option<WindowId>| -> usize {
        match window {
            None => 1,
            Some(id) => {
                let index = tracks.iter().position(|known| *known == id).unwrap_or_else(|| {
                    tracks.push(id);
                    tracks.len() - 1
                });
                index * 2 + 2
            }
        }
    };
    let mut events: Vec<String> = Vec::with_capacity(trace.events.len() + 8);
    for event in &trace.events {
        let encoded = match event {
            TraceEvent::Span { name, window, start, took } => {
                complete_event(name, "", track(*window), boundary(*start), boundary(*start + *took))
            }
            TraceEvent::Frame { window, start, end, phases } => {
                let tid = track(Some(*window));
                let (start, end) = (boundary(*start), boundary(*end));
                events.push(complete_event("frame", "", tid, start, end));
                if let Some((prepaint, paint)) = phases {
                    let prepaint = boundary(*prepaint).clamp(start, end);
                    let paint = boundary(*paint).clamp(prepaint, end);
                    for (name, from, to) in
                        [("render", start, prepaint), ("layout + prepaint", prepaint, paint), ("paint", paint, end)]
                    {
                        events.push(complete_event(name, "", tid, from, to));
                    }
                }
                continue;
            }
            TraceEvent::Moment { name, window, at } => format!(
                r#"{{"name":{},"ph":"i","s":"t","pid":1,"tid":{},"ts":{:.1}}}"#,
                json_string(name),
                track(*window),
                micros(*at)
            ),
            TraceEvent::Counter { name, at, values } => {
                let args: Vec<String> =
                    values.iter().map(|(key, value)| format!("{}:{value:.2}", json_string(key))).collect();
                format!(
                    r#"{{"name":{},"ph":"C","pid":1,"ts":{:.1},"args":{{{}}}}}"#,
                    json_string(name),
                    micros(*at),
                    args.join(",")
                )
            }
            TraceEvent::FrameStart { window, at, callback_at: Some(callback), .. } => complete_event(
                "next-frame callback to render",
                "scheduling",
                track(Some(*window)) + 1,
                boundary((*callback).min(*at)),
                boundary(*at),
            ),
            TraceEvent::FrameStart { .. } => continue,
        };
        events.push(encoded);
    }
    let work = trace.ui_work.lock().expect("only the UI thread records work");
    for span in &work.spans {
        events.push(complete_event(span.source, "ui work", 0, boundary(span.start), boundary(span.end)));
    }
    let mut metadata = vec![
        r#"{"name":"process_name","ph":"M","pid":1,"args":{"name":"honeyamp"}}"#.to_string(),
        r#"{"name":"thread_name","ph":"M","pid":1,"tid":0,"args":{"name":"UI thread work"}}"#.to_string(),
        r#"{"name":"thread_name","ph":"M","pid":1,"tid":1,"args":{"name":"app"}}"#.to_string(),
    ];
    for (index, id) in tracks.iter().enumerate() {
        let name = names.get(id).map_or_else(|| format!("window {}", id.as_u64()), |name| format!("{name} window"));
        for (tid, name) in [(index * 2 + 2, name.clone()), (index * 2 + 3, format!("{name} scheduling"))] {
            metadata.push(format!(
                r#"{{"name":"thread_name","ph":"M","pid":1,"tid":{tid},"args":{{"name":{}}}}}"#,
                json_string(&name)
            ));
        }
    }
    if let Some(redraw) = &redraw
        && !redraw.plans.is_empty()
    {
        let tid = tracks.len() * 2 + 2;
        metadata.push(format!(
            r#"{{"name":"thread_name","ph":"M","pid":1,"tid":{tid},"args":{{"name":"Main window redraw"}}}}"#,
        ));
        for plan in &redraw.plans {
            let start = boundary(plan.start);
            let duration = boundary(plan.end).saturating_sub(start);
            let reason = json_string(plan.reason);
            let limit_at = plan.limit_at.map_or_else(|| "null".to_owned(), json_string);
            let (regions, pixels) = (plan.regions, plan.pixels);
            let timing = plan.submission.as_ref().map_or_else(String::new, |s| {
                let acquire = s.acquire.map_or_else(|| "null".to_owned(), |d| d.as_micros().to_string());
                let gpu = s
                    .gpu
                    .as_ref()
                    .and_then(|sample| sample.elapsed())
                    .map_or_else(|| "null".to_owned(), |d| d.as_nanos().to_string());
                format!(
                    r#","acquire_us":{acquire},"encode_us":{},"present_us":{},"metal_gpu_ns":{gpu}"#,
                    s.encode.as_micros(),
                    s.present.as_micros()
                )
            });
            events.push(format!(
                r#"{{"name":"redraw plan","ph":"X","pid":1,"tid":{tid},"ts":{start},"dur":{duration},"args":{{"reason":{reason},"limit_at":{limit_at},"regions":{regions},"pixels":{pixels}{timing}}}}}"#,
            ));
        }
    }
    metadata.extend(events);
    let intervals = intervals::json(trace, names, &work.spans, work.dropped);
    let energy = energy_json(energy);
    let redraw = redraw.map_or(serde_json::Value::Null, |r| {
        serde_json::json!({
            "full_frames": r.full_frames,
            "full_reasons": r.full_reasons,
            "dropped_plans": r.dropped_plans,
            "partial_frames": r.partial_frames,
            "copied_frames": r.copied_frames,
            "window_pixels": r.window_pixels,
            "redrawn_pixels": r.redrawn_pixels,
        })
    });
    let build = serde_json::json!({
        "version": version,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    });
    format!(
        "{{\"traceEvents\":[\n{}\n],\"displayTimeUnit\":\"ms\",\"frame_intervals\":{intervals},\"main_redraw\":{redraw},\"energy\":{energy},\"build\":{build}}}\n",
        metadata.join(",\n")
    )
}

fn energy_json(energy: Option<TraceEnergy>) -> String {
    let Some(energy) = energy else { return r#"{"status":"unavailable"}"#.into() };
    let counts = |(total, p): (u64, Option<u64>)| {
        let p = p.filter(|p| *p <= total);
        serde_json::json!({"total": total, "p_cores": p, "e_cores": p.map(|p| total - p)})
    };
    serde_json::json!({
        "status": if energy.average_mw.is_some() { "available" } else { "unavailable" },
        "scope": energy.scope,
        "sample_start_us": energy.sample_start_us,
        "sample_seconds": energy.seconds,
        "process_interval_us": energy.process_interval_us,
        "average_mw": energy.average_mw,
        "p_core_energy_share": energy.p_core_energy_share,
        "cycles": energy.cycles.map(counts),
        "instructions": energy.instructions.map(counts),
        "process_cpu_time_ns": energy.process_cpu_time_ns,
        "gpu_time_ns": energy.gpu_time_ns,
        "coalition_gpu_time_ns": energy.coalition_gpu_time_ns,
        "interrupt_wakeups": energy.interrupt_wakeups,
        "platform_idle_wakeups": energy.platform_idle_wakeups,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_time_and_wakeups_are_independent_of_cpu_power() {
        let json = energy_json(Some(TraceEnergy {
            scope: "process CPU power",
            seconds: 2.,
            process_cpu_time_ns: Some(3_100_000_000),
            process_interval_us: Some([1, 3_000_140]),
            coalition_gpu_time_ns: Some(120_000_000),
            gpu_time_ns: Some(0),
            interrupt_wakeups: Some(14),
            ..Default::default()
        }));
        let data: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(data["status"], "unavailable");
        assert!(data["average_mw"].is_null());
        assert_eq!(data["process_cpu_time_ns"], 3_100_000_000u64);
        assert_eq!(data["gpu_time_ns"], 0);
        assert_eq!(data["coalition_gpu_time_ns"], 120_000_000);
        assert_eq!(data["process_interval_us"], serde_json::json!([1, 3_000_140]));
        assert_eq!(data["interrupt_wakeups"], 14);
        assert!(data.get("platform_idle_wakeups").unwrap().is_null());
    }

    #[test]
    fn mac_power_and_core_counts_survive_a_missing_gpu_reading() {
        let data: serde_json::Value = serde_json::from_str(&energy_json(Some(TraceEnergy {
            scope: "process CPU power",
            seconds: 12.5,
            average_mw: Some(16.125),
            cycles: Some((101, Some(77))),
            instructions: Some((50, Some(51))),
            ..Default::default()
        })))
        .unwrap();
        assert_eq!(data["status"], "available");
        assert_eq!(data["average_mw"], 16.125);
        assert_eq!(data["sample_seconds"], 12.5);
        assert_eq!(data["cycles"], serde_json::json!({"total":101,"p_cores":77,"e_cores":24}));
        assert_eq!(data["instructions"], serde_json::json!({"total":50,"p_cores":null,"e_cores":null}));
        assert!(data.get("gpu_time_ns").unwrap().is_null());
    }

    #[test]
    fn summary_counts_slow_frames() {
        assert_eq!(summary(&[]), None);
        let line = summary(&[16.0, 17.0, 45.0]).expect("frames");
        assert_eq!(line, "3 frames, mean 26.0 ms, worst 45.0 ms, 1 over 20 ms");
    }

    #[test]
    fn a_window_report_says_what_kept_it_drawing() {
        let now = Instant::now();
        let mut frames = WindowFrames::new(now, true);
        for step in 0..30u64 {
            let at = now - Duration::from_millis(16 * (30 - step));
            frames.frames.push_back(FrameRecord {
                at,
                interval_ms: Some(16.0),
                work_ms: Some(2.0),
                prepaint: None,
                paint: None,
            });
            frames.causes.push_back((at, if step % 3 == 0 { "toast" } else { "grid" }));
        }
        frames.frames.push_back(FrameRecord {
            at: now,
            interval_ms: Some(40.0),
            work_ms: Some(9.0),
            prepaint: None,
            paint: None,
        });
        let report = report(Some("main"), WindowId::from(1), &frames, now);
        assert_eq!(report.name, "main");
        assert_eq!(report.frames, 31);
        assert_eq!(report.slow, 1);
        assert_eq!(report.worst_ms, 40.0);
        assert_eq!(report.work_ms.map(|(_, worst)| worst), Some(9.0));
        assert_eq!(report.causes, vec![("grid", 20), ("toast", 10)]);
        assert_eq!(report.graph.len(), 31);
    }

    #[test]
    fn a_frame_is_paced_only_when_every_request_for_it_was() {
        let ms = Duration::from_millis;
        let mut frames = WindowFrames::new(Instant::now(), true);
        assert_eq!(frames.take_paced(), None, "nothing asked: the refresh");
        // A feed every 66 ms and a spectrum every 17: the frame is due with the nearer.
        note_wait(&mut frames, Some(ms(66)));
        note_wait(&mut frames, Some(ms(17)));
        assert_eq!(frames.take_paced(), Some(ms(17)));
        assert_eq!(frames.take_paced(), None, "taking starts the count anew");
        // One asked for the refresh: the frame is due on it, whatever else was held.
        note_wait(&mut frames, Some(ms(66)));
        note_wait(&mut frames, None);
        assert_eq!(frames.take_paced(), None);
        assert_eq!(frames.take_paced(), None);
    }

    #[test]
    fn trace_excludes_late_samples_and_clips_work_crossing_either_boundary() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut event = TraceEvent::Counter { name: "cpu", at: at(11), values: Vec::new() };
        assert!(!event.clip(at(1), at(10)));
        let mut span =
            TraceEvent::Span { name: Cow::Borrowed("scan"), window: None, start, took: Duration::from_millis(12) };
        assert!(span.clip(at(1), at(10)));
        assert!(matches!(span, TraceEvent::Span { start, took, .. }
            if start == at(1) && took == Duration::from_millis(9)));
        let mut frame =
            TraceEvent::Frame { window: WindowId::from(1), start: at(9), end: at(13), phases: Some((at(11), at(12))) };
        assert!(frame.clip(at(1), at(10)));
        assert!(matches!(frame, TraceEvent::Frame { end, phases: Some((a, b)), .. }
            if end == at(10) && a == end && b == end));
        assert!(!frame.clip(at(10), at(20)));
    }

    #[test]
    fn a_trace_is_chrome_json() {
        let start = Instant::now();
        let window = WindowId::from(7);
        let trace = Trace {
            start,
            until: start + Duration::from_secs(1),
            events: vec![
                TraceEvent::Frame { window, start, end: start + Duration::from_millis(3), phases: None },
                TraceEvent::Moment { name: "grid", window: Some(window), at: start },
                TraceEvent::Span {
                    name: Cow::Borrowed("search \"x\""),
                    window: None,
                    start,
                    took: Duration::from_millis(12),
                },
                TraceEvent::Counter { name: "cpu %", at: start, values: vec![("UI".into(), 12.5)] },
            ],
            ui_work: Arc::default(),
            dropped_events: 0,
        };
        let version = "1.2.3-dev+1234567";
        let gpu = honeyamp_damage::measure::GpuTime::default();
        gpu.complete(1., 1.003);
        let redraw = honeyamp_damage::measure::Redraw {
            full_frames: 1,
            partial_frames: 4,
            copied_frames: 2,
            window_pixels: 7000,
            redrawn_pixels: 1400,
            full_reasons: [("atlas", 1)].into(),
            plans: vec![honeyamp_damage::measure::Plan {
                start: start + Duration::from_micros(3001),
                end: start + Duration::from_micros(3051),
                pixels: 1000,
                regions: 1,
                reason: "atlas",
                limit_at: None,
                submission: Some(honeyamp_damage::measure::Submission {
                    acquire: None,
                    encode: Duration::from_micros(110),
                    present: Duration::from_micros(23),
                    gpu: Some(gpu),
                }),
            }],
            dropped_plans: 0,
        };
        let json = chrome_json(&trace, &HashMap::from([(window, "main")]), version, None, Some(redraw));
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["build"]["version"], version);
        assert_eq!(parsed["main_redraw"]["partial_frames"], 4);
        assert_eq!(parsed["main_redraw"]["redrawn_pixels"], 1400);
        assert_eq!(parsed["main_redraw"]["full_reasons"]["atlas"], 1);
        let events = parsed["traceEvents"].as_array().unwrap();
        let plan = events.iter().find(|e| e["name"] == "redraw plan").unwrap();
        assert_eq!(plan["ts"], 3001);
        assert_eq!(plan["dur"], 50);
        assert_eq!(plan["args"]["reason"], "atlas");
        assert_eq!(plan["args"]["pixels"], 1000);
        assert!(plan["args"]["acquire_us"].is_null());
        assert_eq!(plan["args"]["encode_us"], 110);
        assert_eq!(plan["args"]["present_us"], 23);
        assert_eq!(plan["args"]["metal_gpu_ns"], 3_000_000);
        assert!(events.iter().any(|e| e["args"]["name"] == "Main window redraw" && e["tid"] == plan["tid"]));
        assert_eq!(parsed["build"]["os"], std::env::consts::OS);
        assert_eq!(parsed["build"]["arch"], std::env::consts::ARCH);
        assert!(json.starts_with("{\"traceEvents\":["), "{json}");
        assert!(json.contains(r#""name":"frame","ph":"X","pid":1,"tid":2,"ts":0,"dur":3000"#), "{json}");
        assert!(json.contains(r#""args":{"name":"main window"}"#), "{json}");
        assert!(json.contains(r#""name":"search \"x\"""#), "{json}");
        assert!(json.contains(r#""args":{"UI":12.50}"#), "{json}");
        assert_eq!(json.matches('{').count(), json.matches('}').count());
    }

    #[test]
    fn complete_events_are_nested_or_disjoint_on_every_track() {
        let start = Instant::now();
        let at = |ns| start + Duration::from_nanos(ns);
        let window = WindowId::from(7);
        let trace = Trace {
            start,
            until: at(1_000_000),
            events: vec![
                TraceEvent::FrameStart { window, at: at(490), callback_at: None, refresh: None, paced: None },
                TraceEvent::Frame { window, start: at(490), end: at(7_510), phases: Some((at(2_510), at(4_490))) },
                TraceEvent::FrameStart {
                    window,
                    at: at(9_490),
                    callback_at: Some(at(4_510)),
                    refresh: None,
                    paced: None,
                },
                TraceEvent::Frame { window, start: at(9_490), end: at(16_490), phases: Some((at(17_600), at(13_490))) },
            ],
            ui_work: Arc::new(Mutex::new(intervals::WorkLog {
                spans: vec![
                    intervals::Work { source: "inner", start: at(1_510), end: at(5_490) },
                    intervals::Work { source: "outer", start: at(490), end: at(5_510) },
                    intervals::Work { source: "next", start: at(5_510), end: at(8_490) },
                ],
                dropped: 0,
            })),
            dropped_events: 0,
        };
        let json =
            CompletedTrace { redraw: None, trace, names: HashMap::from([(window, "main")]) }.to_json("1.2.3", None);
        assert!(json.contains(r#""tid":3,"args":{"name":"main window scheduling"}"#));
        let slices: Vec<_> = json
            .lines()
            .filter(|line| line.contains(r#""ph":"X""#))
            .map(|line| {
                let number = |field: &str| -> u64 {
                    line.split_once(field).unwrap().1.split(',').next().unwrap().parse().unwrap()
                };
                let start = number(r#""ts":"#);
                (number(r#""tid":"#), start, start + number(r#""dur":"#))
            })
            .collect();
        assert_eq!(
            &slices[..9],
            &[(2, 0, 8), (2, 0, 3), (2, 3, 4), (2, 4, 8), (3, 5, 9), (2, 9, 16), (2, 9, 16), (2, 16, 16), (2, 16, 16)]
        );
        for (index, &(tid, a_start, a_end)) in slices.iter().enumerate() {
            for &(other_tid, b_start, b_end) in &slices[index + 1..] {
                assert!(
                    tid != other_tid
                        || a_end <= b_start
                        || b_end <= a_start
                        || (a_start <= b_start && b_end <= a_end)
                        || (b_start <= a_start && a_end <= b_end),
                    "partially overlapping slices on tid {tid}: [{a_start}, {a_end}) and [{b_start}, {b_end})"
                );
            }
        }
    }
}
