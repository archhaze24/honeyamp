//! Recognizes direct trackpad swipes in the main window.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use gpui::Window;
use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventPhase, NSEventType, NSView};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PanelSwipeSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PanelSwipeZone {
    pub width: f64,
    /// The panel's committed visibility.
    pub open: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PanelSwipeZones {
    pub left: Option<PanelSwipeZone>,
    pub right: Option<PanelSwipeZone>,
    pub skip_top: f64,
    pub skip_bottom: f64,
    pub views: bool,
    pub player_track: bool,
    pub fullscreen_track: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SwipeSurface {
    Views,
    PlayerTrack,
    FullscreenTrack,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SwipeDirection {
    Next,
    Previous,
}

/// Bounds in top-down logical content coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SwipeRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl SwipeRect {
    fn contains(self, x: f64, y: f64) -> bool {
        [self.left, self.top, self.right, self.bottom].into_iter().all(f64::is_finite)
            && (self.left..self.right).contains(&x)
            && (self.top..self.bottom).contains(&y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SwipeSurfaces {
    pub views: Option<SwipeRect>,
    pub player_track: Option<SwipeRect>,
    pub fullscreen_track: Option<SwipeRect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PanelSwipeAction {
    /// Progress from the committed state toward the requested visibility.
    Progress {
        side: PanelSwipeSide,
        open: bool,
        progress: f32,
    },
    Finish {
        side: PanelSwipeSide,
        open: bool,
        commit: bool,
    },
    /// Physical horizontal progress from -1 (left) to 1 (right).
    NavigationProgress {
        surface: SwipeSurface,
        progress: f32,
    },
    NavigationFinish {
        surface: SwipeSurface,
        direction: Option<SwipeDirection>,
    },
}

pub(crate) struct PanelSwipe {
    monitor: Retained<AnyObject>,
    state: Rc<MonitorState>,
    _main_thread: MainThreadMarker,
}

struct MonitorState {
    recognizer: RefCell<Recognizer>,
    blocks_content: Cell<bool>,
    on_action: RefCell<Box<dyn FnMut(PanelSwipeAction)>>,
}

impl MonitorState {
    fn emit(&self, actions: impl IntoIterator<Item = PanelSwipeAction>) {
        if let Ok(mut callback) = self.on_action.try_borrow_mut() {
            for action in actions {
                callback(action);
            }
        }
    }
}

impl PanelSwipe {
    /// Reads the last painted `surfaces` and calls `on_action` on the main thread.
    /// Defer GPUI updates from the callbacks and keep the handle while swipes are enabled.
    pub(crate) fn install(
        window: &Window,
        surfaces: impl Fn() -> SwipeSurfaces + 'static,
        on_action: impl FnMut(PanelSwipeAction) + 'static,
    ) -> Option<Self> {
        let main_thread = MainThreadMarker::new()?;
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
        // SAFETY: GPUI holds the content NSView while its window handle is borrowed.
        // Convert it to a weak reference before the borrow ends.
        let view = Weak::new(unsafe { handle.ns_view.cast::<NSView>().as_ref() });
        let state = Rc::new(MonitorState {
            recognizer: RefCell::default(),
            blocks_content: Cell::default(),
            on_action: RefCell::new(Box::new(on_action)),
        });
        let monitor_state = state.clone();
        let trace = std::env::var("HONEYAMP_TRACE_PANEL_SWIPE").is_ok_and(|value| value == "1");
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit keeps this event alive for the duration of the callback.
            let event_ref = unsafe { event.as_ref() };
            let bounds = surfaces();
            let (outcome, was_tracking) = {
                let mut recognizer = monitor_state.recognizer.borrow_mut();
                let was_tracking = recognizer.gesture.is_some();
                let sample = native_sample(event_ref, &view, main_thread, recognizer.zones, bounds);
                (recognizer.advance(sample, bounds), was_tracking)
            };
            monitor_state.blocks_content.set(outcome.blocks_content);
            if trace {
                if event_ref.r#type() == NSEventType::ScrollWheel {
                    trace_scroll(event_ref, main_thread, &outcome);
                } else if was_tracking {
                    crate::log::info("panel swipe trace: interrupted by other input");
                }
            }
            monitor_state.emit([outcome.cancelled, outcome.progress, outcome.finish].into_iter().flatten());
            event.as_ptr()
        });
        let mask = NSEventMask::ScrollWheel
            | NSEventMask::KeyDown
            | NSEventMask::FlagsChanged
            | NSEventMask::LeftMouseDown
            | NSEventMask::RightMouseDown
            | NSEventMask::OtherMouseDown
            | NSEventMask::Magnify
            | NSEventMask::Rotate
            | NSEventMask::Swipe;
        // SAFETY: The block returns the event pointer supplied by AppKit. A local
        // monitor runs on the main thread before sendEvent dispatches to GPUI.
        let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) }?;
        if trace {
            crate::log::info("panel swipe trace: monitor installed");
        }
        Some(Self { monitor, state, _main_thread: main_thread })
    }

    /// Returns whether the layout changed and discards recognition under the old zones.
    pub(crate) fn set_zones(&self, zones: PanelSwipeZones) -> bool {
        let mut recognizer = self.state.recognizer.borrow_mut();
        if recognizer.zones == zones {
            return false;
        }
        let _ = recognizer.set_zones(zones);
        self.state.blocks_content.set(false);
        true
    }

    /// Read during the owning window's GPUI scroll dispatch. The AppKit monitor
    /// always forwards the event, including its begin and end packets.
    pub(crate) fn blocks_content_scroll(&self) -> bool {
        self.state.blocks_content.get()
    }
}

impl Drop for PanelSwipe {
    fn drop(&mut self) {
        // SAFETY: This handle is main-thread-bound and owns the registered token.
        unsafe { NSEvent::removeMonitor(&self.monitor) };
    }
}

fn native_sample(
    event: &NSEvent,
    view: &Weak<NSView>,
    main_thread: MainThreadMarker,
    zones: PanelSwipeZones,
    surfaces: SwipeSurfaces,
) -> Result<Sample, Rejection> {
    if event.r#type() != NSEventType::ScrollWheel {
        return Err(Rejection::Interrupted);
    }
    let modified = event.modifierFlags().intersects(
        NSEventModifierFlags::Shift
            | NSEventModifierFlags::Control
            | NSEventModifierFlags::Option
            | NSEventModifierFlags::Command
            | NSEventModifierFlags::Function,
    );

    let view = view.load().ok_or(Rejection::WindowUnavailable)?;
    let window = view.window().ok_or(Rejection::WindowUnavailable)?;
    if !window.isKeyWindow() {
        return Err(Rejection::InactiveWindow);
    }
    let target = event.window(main_thread);
    if target.as_deref().is_some_and(|target| !std::ptr::eq(target, &*window))
        || (target.is_none() && event.windowNumber() > 0 && event.windowNumber() != window.windowNumber())
    {
        return Err(Rejection::OtherWindow);
    }

    let momentum = event.momentumPhase();
    let phase = if momentum != NSEventPhase::None {
        Phase::Momentum(momentum)
    } else {
        Phase::from_native(event.phase(), || {
            let bounds = view.bounds();
            let location = event.locationInWindow();
            // AppKit uses screen coordinates when the event has no window.
            let location = if target.is_some() { location } else { window.convertPointFromScreen(location) };
            let position = view.convertPoint_fromView(location, None);
            zones.target_at(
                position.x - bounds.origin.x,
                position.y - bounds.origin.y,
                bounds.size.width,
                bounds.size.height,
                view.isFlipped(),
                surfaces,
            )
        })?
    };
    // The local stream can omit its window on individual packets. Once a
    // gesture starts in its zone, count precise direct motion in that stream.
    let motion = Motion::from_scroll(
        event.scrollingDeltaX(),
        event.scrollingDeltaY(),
        event.isDirectionInvertedFromDevice(),
        event.hasPreciseScrollingDeltas(),
    )?;
    Ok(Sample { time: event.timestamp(), phase, motion, modified })
}

fn trace_scroll(event: &NSEvent, main_thread: MainThreadMarker, outcome: &Outcome) {
    let phase = event.phase();
    let momentum = event.momentumPhase();
    let window = event.window(main_thread).is_some();
    let precise = event.hasPreciseScrollingDeltas();
    let (dx, dy) = (event.scrollingDeltaX(), event.scrollingDeltaY());
    let natural = event.isDirectionInvertedFromDevice();
    crate::log::info(format_args!(
        "panel swipe trace: phase={phase:?} momentum={momentum:?} window={window} precise={precise} \
         dx={dx:.2} dy={dy:.2} natural={natural} outcome={outcome:?}"
    ));
}

const LOCK_TRAVEL: f64 = 8.0;
const HORIZONTAL_TO_VERTICAL_RATIO: f64 = 1.4;
const VERTICAL_TO_HORIZONTAL_RATIO: f64 = 1.15;
const RELEASE_TRAVEL: f64 = 52.0;
const FULL_TRAVEL: f64 = 100.0;
const NAVIGATION_RELEASE_TRAVEL: f64 = 48.0;
// The bar's original 0.22 point of feedback per point of travel, up to 16.
const NAVIGATION_FULL_TRAVEL: f64 = 16.0 / 0.22;
// Momentum starts as the physical scroll ends. Limit matching to the next
// stream near release so an abandoned tail cannot claim an unrelated scroll.
const MOMENTUM_START_WINDOW: f64 = 0.15;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PanelTarget {
    side: PanelSwipeSide,
    open: bool,
}

impl PanelTarget {
    fn direction(self) -> f64 {
        if (self.side == PanelSwipeSide::Left) == self.open { 1.0 } else { -1.0 }
    }

    fn progress(self, progress: f32) -> PanelSwipeAction {
        PanelSwipeAction::Progress { side: self.side, open: self.open, progress }
    }

    fn finish(self, commit: bool) -> PanelSwipeAction {
        PanelSwipeAction::Finish { side: self.side, open: self.open, commit }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Panel(PanelTarget),
    Navigation { surface: SwipeSurface, bounds: SwipeRect },
}

impl SwipeSurfaces {
    fn enabled_bounds(self, zones: PanelSwipeZones, surface: SwipeSurface) -> Option<SwipeRect> {
        match surface {
            SwipeSurface::Views if zones.views => self.views,
            SwipeSurface::PlayerTrack if zones.player_track => self.player_track,
            SwipeSurface::FullscreenTrack if zones.fullscreen_track => self.fullscreen_track,
            _ => None,
        }
    }
}

impl PanelSwipeZones {
    fn target_at(
        self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        flipped: bool,
        surfaces: SwipeSurfaces,
    ) -> Option<Target> {
        if !width.is_finite() || !height.is_finite() || !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
            return None;
        }
        let from_top = if flipped { y } else { height - y };
        if let Some(panel) = self.panel_at(x, from_top, width, height) {
            return Some(Target::Panel(panel));
        }
        [SwipeSurface::FullscreenTrack, SwipeSurface::PlayerTrack, SwipeSurface::Views].into_iter().find_map(
            |surface| {
                let bounds = surfaces.enabled_bounds(self, surface)?;
                bounds.contains(x, from_top).then_some(Target::Navigation { surface, bounds })
            },
        )
    }

    fn panel_at(self, x: f64, from_top: f64, width: f64, height: f64) -> Option<PanelTarget> {
        if !self.skip_top.is_finite()
            || !self.skip_bottom.is_finite()
            || self.skip_top < 0.0
            || self.skip_bottom < 0.0
            || !(self.skip_top..height - self.skip_bottom).contains(&from_top)
        {
            return None;
        }
        let left = self
            .left
            .filter(|zone| zone.width.is_finite() && x < zone.width)
            .map(|zone| PanelTarget { side: PanelSwipeSide::Left, open: !zone.open });
        let right = self
            .right
            .filter(|zone| zone.width.is_finite() && x >= width - zone.width)
            .map(|zone| PanelTarget { side: PanelSwipeSide::Right, open: !zone.open });
        match (left, right) {
            (Some(left), Some(right)) => Some(if x <= width / 2.0 { left } else { right }),
            (left, right) => left.or(right),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rejection {
    Interrupted,
    Modified,
    WindowUnavailable,
    InactiveWindow,
    OtherWindow,
    OutsideZone,
    Cancelled,
    Unphased,
    ConflictingPhase,
    ImpreciseMotion,
    InvalidMotion,
    MissingBegin,
    ShortTravel,
    VerticalTravel,
    OppositeDirection,
    SurfaceChanged,
}

#[derive(Clone, Copy)]
enum Phase {
    MayBegin,
    Began(Target),
    Changed,
    Ended,
    Cancelled,
    Momentum(NSEventPhase),
}

impl Phase {
    fn from_native(phase: NSEventPhase, target: impl FnOnce() -> Option<Target>) -> Result<Self, Rejection> {
        if phase.contains(NSEventPhase::Cancelled) {
            return Ok(Self::Cancelled);
        }
        let begins = phase.intersects(NSEventPhase::MayBegin | NSEventPhase::Began);
        if !NSEventPhase::all().contains(phase) || (begins && phase.contains(NSEventPhase::Ended)) {
            return Err(Rejection::ConflictingPhase);
        }
        // MayBegin is a touch-down hint. Some trackpad streams start at
        // Began, which also anchors the scroll to the view under the pointer.
        if phase.contains(NSEventPhase::Began) {
            Ok(Self::Began(target().ok_or(Rejection::OutsideZone)?))
        } else if phase.contains(NSEventPhase::Ended) {
            Ok(Self::Ended)
        } else if phase.contains(NSEventPhase::MayBegin) {
            Ok(Self::MayBegin)
        } else if phase.intersects(NSEventPhase::Changed | NSEventPhase::Stationary) {
            Ok(Self::Changed)
        } else {
            Err(Rejection::Unphased)
        }
    }
}

struct Sample {
    time: f64,
    phase: Phase,
    motion: Motion,
    modified: bool,
}

#[derive(Default)]
struct Motion {
    x: f64,
    y: f64,
}

impl Motion {
    fn from_scroll(x: f64, y: f64, natural: bool, precise: bool) -> Result<Self, Rejection> {
        if x == 0.0 && y == 0.0 {
            return Ok(Self::default());
        }
        if !precise {
            return Err(Rejection::ImpreciseMotion);
        }
        if !(x.is_finite() && y.is_finite()) {
            return Err(Rejection::InvalidMotion);
        }
        // With natural scrolling the content follows the fingers. The delta is
        // positive when the content moves right. Conventional scrolling reverses it.
        let direction = if natural { 1.0 } else { -1.0 };
        Ok(Self { x: x * direction, y: y * direction })
    }

    fn moved(&self) -> bool {
        self.x != 0.0 || self.y != 0.0
    }
}

struct Gesture {
    target: Target,
    travel: f64,
    vertical: f64,
    direction: Option<f64>,
}

impl Gesture {
    fn new(target: Target) -> Self {
        Self { target, travel: 0.0, vertical: 0.0, direction: None }
    }

    fn advance(&mut self, motion: &Motion) -> Result<(), Rejection> {
        self.travel += motion.x;
        self.vertical += motion.y;
        if !(self.travel.is_finite() && self.vertical.is_finite()) {
            return Err(Rejection::InvalidMotion);
        }
        if self.direction.is_none() {
            let vertical = self.vertical.abs();
            let horizontal = self.travel.abs();
            if vertical >= LOCK_TRAVEL && vertical > VERTICAL_TO_HORIZONTAL_RATIO * horizontal {
                return Err(Rejection::VerticalTravel);
            }
            if let Target::Panel(panel) = self.target
                && self.travel * panel.direction() <= -LOCK_TRAVEL
            {
                return Err(Rejection::OppositeDirection);
            }
            if horizontal >= LOCK_TRAVEL && horizontal >= HORIZONTAL_TO_VERTICAL_RATIO * vertical {
                self.direction = Some(self.travel.signum());
            }
        }
        Ok(())
    }

    fn progress(&self) -> Option<PanelSwipeAction> {
        let direction = self.direction?;
        let travel = self.travel * direction;
        Some(match self.target {
            Target::Panel(panel) => {
                panel.progress(((travel - LOCK_TRAVEL) / (FULL_TRAVEL - LOCK_TRAVEL)).clamp(0.0, 1.0) as f32)
            }
            Target::Navigation { surface, .. } => {
                // Start the wider motion from zero once the horizontal intent is clear.
                let start = if surface == SwipeSurface::PlayerTrack { 0.0 } else { LOCK_TRAVEL };
                let progress = (travel - start) / (NAVIGATION_FULL_TRAVEL - start);
                PanelSwipeAction::NavigationProgress {
                    surface,
                    progress: (direction * progress.clamp(0.0, 1.0)) as f32,
                }
            }
        })
    }

    fn finish(&self, released: bool) -> Option<PanelSwipeAction> {
        let direction = self.direction?;
        let travel = self.travel * direction;
        Some(match self.target {
            Target::Panel(panel) => panel.finish(released && travel >= RELEASE_TRAVEL),
            Target::Navigation { surface, .. } => PanelSwipeAction::NavigationFinish {
                surface,
                direction: (released && travel >= NAVIGATION_RELEASE_TRAVEL).then_some(if direction < 0.0 {
                    SwipeDirection::Next
                } else {
                    SwipeDirection::Previous
                }),
            },
        })
    }
}

#[derive(Default)]
enum Momentum {
    #[default]
    None,
    Awaiting(f64),
    Following,
}

impl Momentum {
    fn advance(&mut self, phase: NSEventPhase, time: f64) -> bool {
        let previous = std::mem::take(self);
        if !NSEventPhase::all().contains(phase) || phase.contains(NSEventPhase::Cancelled) {
            return false;
        }
        if phase.contains(NSEventPhase::Ended) {
            return matches!(previous, Self::Following);
        }
        let follows = if phase.contains(NSEventPhase::Began) {
            matches!(previous, Self::Awaiting(released) if (0.0..=MOMENTUM_START_WINDOW).contains(&(time - released)))
        } else {
            phase.intersects(NSEventPhase::Changed | NSEventPhase::Stationary) && matches!(previous, Self::Following)
        };
        if follows {
            *self = Self::Following;
        }
        follows
    }
}

#[derive(Debug, Default)]
struct Outcome {
    cancelled: Option<PanelSwipeAction>,
    progress: Option<PanelSwipeAction>,
    finish: Option<PanelSwipeAction>,
    blocks_content: bool,
    rejection: Option<Rejection>,
}

#[derive(Default)]
struct Recognizer {
    zones: PanelSwipeZones,
    gesture: Option<Gesture>,
    momentum: Momentum,
    // The last packet of a claimed navigation scroll, even after its preview is cancelled.
    navigation_capture: Option<f64>,
}

impl Recognizer {
    fn set_zones(&mut self, zones: PanelSwipeZones) -> Option<PanelSwipeAction> {
        if self.zones == zones {
            return None;
        }
        self.zones = zones;
        // A layout change can follow a release. Keep its momentum attached to that scroll.
        self.cancel()
    }

    fn cancel(&mut self) -> Option<PanelSwipeAction> {
        self.gesture.take().and_then(|gesture| gesture.finish(false))
    }

    fn advance(&mut self, sample: Result<Sample, Rejection>, surfaces: SwipeSurfaces) -> Outcome {
        let sample = match sample {
            Ok(sample) => sample,
            Err(reason) => {
                self.momentum = Momentum::None;
                if matches!(
                    reason,
                    Rejection::WindowUnavailable
                        | Rejection::InactiveWindow
                        | Rejection::OtherWindow
                        | Rejection::OutsideZone
                        | Rejection::Unphased
                        | Rejection::ConflictingPhase
                ) {
                    self.navigation_capture = None;
                }
                return Outcome { cancelled: self.cancel(), rejection: Some(reason), ..Outcome::default() };
            }
        };
        let Sample { time, phase, ref motion, modified } = sample;
        if let Phase::Momentum(phase) = phase {
            if let Some(last_direct) = self.navigation_capture.take() {
                self.momentum = Momentum::Awaiting(last_direct);
            }
            return Outcome {
                cancelled: self.cancel(),
                blocks_content: self.momentum.advance(phase, time) && motion.moved(),
                rejection: modified.then_some(Rejection::Modified),
                ..Outcome::default()
            };
        }
        self.momentum = Momentum::None;
        if matches!(phase, Phase::MayBegin | Phase::Began(_)) {
            self.navigation_capture = None;
        }
        let moved = motion.moved();
        let mut outcome = self.advance_direct(sample, surfaces);
        if let Some(last_direct) = &mut self.navigation_capture {
            outcome.blocks_content = moved;
            *last_direct = time;
            if matches!(phase, Phase::Ended | Phase::Cancelled) {
                self.navigation_capture = None;
                self.momentum = Momentum::Awaiting(time);
            }
        }
        outcome
    }

    fn advance_direct(&mut self, sample: Sample, surfaces: SwipeSurfaces) -> Outcome {
        let Sample { time, phase, motion, modified } = sample;
        let mut outcome = Outcome::default();
        if modified || matches!(phase, Phase::Cancelled) {
            outcome.cancelled = self.cancel();
            outcome.rejection = Some(if modified { Rejection::Modified } else { Rejection::Cancelled });
            return outcome;
        }
        match phase {
            Phase::MayBegin => {
                outcome.cancelled = self.cancel();
                return outcome;
            }
            Phase::Began(target) => {
                outcome.cancelled = self.cancel();
                self.gesture = Some(Gesture::new(target));
            }
            _ => {}
        }
        let Some(mut gesture) = self.gesture.take() else {
            outcome.rejection = Some(Rejection::MissingBegin);
            return outcome;
        };
        if let Target::Navigation { surface, bounds } = gesture.target
            && surfaces.enabled_bounds(self.zones, surface) != Some(bounds)
        {
            outcome.cancelled = outcome.cancelled.or_else(|| gesture.finish(false));
            outcome.rejection = Some(Rejection::SurfaceChanged);
            return outcome;
        }
        let previous_progress = gesture.progress();
        if let Err(reason) = gesture.advance(&motion) {
            outcome.cancelled = outcome.cancelled.or_else(|| gesture.finish(false));
            outcome.rejection = Some(reason);
            return outcome;
        }
        let progress = gesture.progress();
        if progress != previous_progress {
            outcome.progress = progress;
        }
        if gesture.direction.is_some() && matches!(gesture.target, Target::Navigation { .. }) {
            self.navigation_capture = Some(time);
        }
        outcome.blocks_content = gesture.direction.is_some() && motion.moved();
        if matches!(phase, Phase::Ended) {
            outcome.finish = gesture.finish(true);
            if outcome.finish.is_none() {
                outcome.rejection = Some(Rejection::ShortTravel);
            } else if matches!(gesture.target, Target::Panel(_)) {
                self.momentum = Momentum::Awaiting(time);
            }
        } else {
            self.gesture = Some(gesture);
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT_OPEN: PanelTarget = PanelTarget { side: PanelSwipeSide::Left, open: true };
    const LEFT_CLOSED_ZONE: PanelSwipeZone = PanelSwipeZone { width: 64.0, open: false };
    const VIEW_BOUNDS: SwipeRect = SwipeRect { left: 100.0, top: 24.0, right: 400.0, bottom: 280.0 };
    const VIEW_SURFACES: SwipeSurfaces =
        SwipeSurfaces { views: Some(VIEW_BOUNDS), player_track: None, fullscreen_track: None };

    fn send(recognizer: &mut Recognizer, time: f64, phase: Phase, x: f64, y: f64) -> Outcome {
        recognizer.advance(
            Ok(Sample { time, phase, motion: Motion::from_scroll(x, y, true, true).unwrap(), modified: false }),
            VIEW_SURFACES,
        )
    }

    fn start(recognizer: &mut Recognizer, target: PanelTarget) {
        let began = send(recognizer, 0.1, Phase::Began(Target::Panel(target)), 0.0, 0.0);
        assert_eq!(began.progress, None);
        assert_eq!(began.rejection, None);
        assert!(!began.blocks_content);
    }

    #[test]
    fn zones_use_committed_visibility_and_exclude_chrome() {
        let right = PanelTarget { side: PanelSwipeSide::Right, open: false };
        let zones = PanelSwipeZones {
            left: Some(LEFT_CLOSED_ZONE),
            right: Some(PanelSwipeZone { width: 210.0, open: true }),
            skip_top: 24.0,
            skip_bottom: 80.0,
            ..PanelSwipeZones::default()
        };
        for flipped in [true, false] {
            let at = |x, top| {
                zones.target_at(x, if flipped { top } else { 360.0 - top }, 500.0, 360.0, flipped, VIEW_SURFACES)
            };
            assert_eq!(at(0.0, 24.0), Some(Target::Panel(LEFT_OPEN)));
            assert_eq!(at(63.0, 45.0), Some(Target::Panel(LEFT_OPEN)));
            assert_eq!(at(64.0, 45.0), None);
            assert_eq!(at(289.0, 45.0), None);
            assert_eq!(at(290.0, 279.0), Some(Target::Panel(right)));
            assert_eq!(at(500.0, 45.0), None);
            assert_eq!(at(20.0, 23.0), None);
            assert_eq!(at(499.0, 280.0), None);
        }
        assert_eq!(PanelSwipeZones::default().target_at(0.0, 50.0, 500.0, 360.0, true, VIEW_SURFACES), None);
    }

    #[test]
    fn overlapping_zones_select_the_nearer_edge() {
        let zones = PanelSwipeZones {
            left: Some(LEFT_CLOSED_ZONE),
            right: Some(LEFT_CLOSED_ZONE),
            ..PanelSwipeZones::default()
        };
        assert_eq!(zones.target_at(49.0, 50.0, 100.0, 360.0, true, VIEW_SURFACES), Some(Target::Panel(LEFT_OPEN)));
        assert_eq!(
            zones.target_at(51.0, 50.0, 100.0, 360.0, true, VIEW_SURFACES),
            Some(Target::Panel(PanelTarget { side: PanelSwipeSide::Right, open: true }))
        );
    }

    #[test]
    fn moves_inward_to_open_and_outward_to_close_once_on_release() {
        use PanelSwipeSide::{Left, Right};

        for (side, open, direction) in
            [(Left, true, 1.0), (Left, false, -1.0), (Right, true, -1.0), (Right, false, 1.0)]
        {
            let target = PanelTarget { side, open };
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, target);
            let claimed = send(&mut recognizer, 0.2, Phase::Changed, 8.0 * direction, 0.0);
            assert_eq!(claimed.progress, Some(target.progress(0.0)));
            assert!(claimed.blocks_content);
            let moved = send(&mut recognizer, 0.3, Phase::Changed, 44.0 * direction, 40.0);
            assert_eq!(moved.progress, Some(target.progress(44.0 / 92.0)));
            assert_eq!(moved.finish, None);
            assert!(moved.blocks_content);
            let released = send(&mut recognizer, 0.4, Phase::Ended, 0.0, 0.0);
            assert_eq!(released.finish, Some(target.finish(true)));
            assert!(!released.blocks_content);
            let duplicate = send(&mut recognizer, 0.5, Phase::Ended, 80.0, 0.0);
            assert_eq!(duplicate.finish, None);
            assert_eq!(duplicate.rejection, Some(Rejection::MissingBegin));
        }
    }

    #[test]
    fn natural_and_conventional_motion_agree_on_physical_direction() {
        for (x, y, natural) in [(50.0, 2.0, true), (-50.0, -2.0, false)] {
            let motion = Motion::from_scroll(x, y, natural, true).unwrap();
            assert_eq!((motion.x, motion.y), (50.0, 2.0));
        }
    }

    #[test]
    fn horizontal_claim_allows_reversal_and_keeps_signed_overshoot() {
        let mut recognizer = Recognizer::default();
        start(&mut recognizer, LEFT_OPEN);
        for (x, y, progress) in [
            (60.0, 10.0, 52.0 / 92.0),
            (55.0, -100.0, 1.0),
            (-10.0, 140.0, 1.0),
            (-110.0, 0.0, 0.0),
            (50.0, 0.0, 37.0 / 92.0),
        ] {
            let moved = send(&mut recognizer, 0.5, Phase::Changed, x, y);
            if x == -10.0 {
                assert_eq!(moved.progress, None);
            } else {
                assert_eq!(moved.progress, Some(LEFT_OPEN.progress(progress)));
            }
            assert!(moved.blocks_content);
        }
        let released = send(&mut recognizer, 8.0, Phase::Ended, 0.0, 0.0);
        assert_eq!(released.finish, Some(LEFT_OPEN.finish(false)));
    }

    #[test]
    fn vertical_and_opposite_intent_cannot_claim_later() {
        for (x, y, rejection) in [(3.0, 8.0, Rejection::VerticalTravel), (-8.0, 1.0, Rejection::OppositeDirection)] {
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, LEFT_OPEN);
            let yielded = send(&mut recognizer, 0.2, Phase::Changed, x, y);
            assert_eq!(yielded.rejection, Some(rejection));
            assert!(!yielded.blocks_content);
            let late = send(&mut recognizer, 0.3, Phase::Changed, 100.0, 0.0);
            assert_eq!(late.rejection, Some(Rejection::MissingBegin));
            assert!(!late.blocks_content);
        }
    }

    #[test]
    fn ambiguous_gestures_keep_scrolling_until_horizontal_lock() {
        let mut recognizer = Recognizer::default();
        start(&mut recognizer, LEFT_OPEN);
        for (x, y) in [(3.0, 1.0), (6.0, 7.0), (30.0, 24.0)] {
            let ambiguous = send(&mut recognizer, 0.2, Phase::Changed, x, y);
            assert_eq!(ambiguous.progress, None);
            assert!(!ambiguous.blocks_content);
        }
        let claim = send(&mut recognizer, 0.3, Phase::Changed, 13.0, 0.0);
        assert_eq!(claim.progress, Some(LEFT_OPEN.progress(44.0 / 92.0)));
        assert!(claim.blocks_content);
    }

    #[test]
    fn release_can_emit_the_first_progress_and_consumes_its_motion() {
        let mut recognizer = Recognizer::default();
        start(&mut recognizer, LEFT_OPEN);
        let outcome = send(&mut recognizer, 0.3, Phase::Ended, 52.0, 0.0);
        assert_eq!(outcome.progress, Some(LEFT_OPEN.progress(44.0 / 92.0)));
        assert_eq!(outcome.finish, Some(LEFT_OPEN.finish(true)));
        assert!(outcome.blocks_content);
    }

    #[test]
    fn optional_preamble_and_coalesced_phases_preserve_begin_and_end() {
        use NSEventPhase as Native;

        for preamble in [false, true] {
            let mut recognizer = Recognizer::default();
            if preamble {
                let phase = Phase::from_native(Native::MayBegin, || panic!("MayBegin must not anchor")).unwrap();
                let outcome = send(&mut recognizer, 0.0, phase, 0.0, 0.0);
                assert_eq!(outcome.rejection, None);
                assert!(!outcome.blocks_content);
            }
            let began = Phase::from_native(Native::MayBegin | Native::Began | Native::Changed, || {
                Some(Target::Panel(LEFT_OPEN))
            })
            .unwrap();
            let outcome = send(&mut recognizer, 2.0, began, 12.0, 0.0);
            assert_eq!(outcome.progress, Some(LEFT_OPEN.progress(4.0 / 92.0)));
            assert!(outcome.blocks_content);
            let stationary = Phase::from_native(Native::Stationary, || panic!("Stationary must not anchor")).unwrap();
            let outcome = recognizer.advance(
                Ok(Sample {
                    time: 2.1,
                    phase: stationary,
                    motion: Motion::from_scroll(0.0, 0.0, false, false).unwrap(),
                    modified: false,
                }),
                VIEW_SURFACES,
            );
            assert_eq!(outcome.rejection, None);
            assert!(!outcome.blocks_content);
            let ended =
                Phase::from_native(Native::Ended | Native::Changed, || panic!("Ended must not anchor")).unwrap();
            let outcome = send(&mut recognizer, 2.2, ended, 40.0, 0.0);
            assert_eq!(outcome.finish, Some(LEFT_OPEN.finish(true)));
            assert!(outcome.blocks_content);
        }
    }

    #[test]
    fn no_begin_or_short_unclaimed_release_yields_no_finish() {
        let no_edge = Phase::from_native(NSEventPhase::Began, || None);
        assert!(matches!(no_edge, Err(Rejection::OutsideZone)));
        let mut recognizer = Recognizer::default();
        let missing = send(&mut recognizer, 0.1, Phase::Changed, 80.0, 0.0);
        assert_eq!(missing.rejection, Some(Rejection::MissingBegin));
        start(&mut recognizer, LEFT_OPEN);
        let short = send(&mut recognizer, 0.2, Phase::Ended, 7.9, 0.0);
        assert_eq!(short.rejection, Some(Rejection::ShortTravel));
        assert_eq!(short.finish, None);
    }

    #[test]
    fn rejected_packets_cancel_a_claimed_gesture() {
        use NSEventPhase as Native;

        assert!(matches!(
            Phase::from_native(Native::Cancelled | Native::Ended, || panic!(
                "a cancelled phase must not sample the edge"
            )),
            Ok(Phase::Cancelled)
        ));
        for (native, reason) in
            [(Native::Began | Native::Ended, Rejection::ConflictingPhase), (Native::None, Rejection::Unphased)]
        {
            let phase = Phase::from_native(native, || panic!("a rejected phase must not sample the edge"));
            assert!(matches!(phase, Err(rejection) if rejection == reason));
        }
        assert!(matches!(Motion::from_scroll(64.0, 0.0, true, false), Err(Rejection::ImpreciseMotion)));
        assert!(matches!(Motion::from_scroll(f64::NAN, 0.0, true, true), Err(Rejection::InvalidMotion)));

        for reason in [
            Rejection::Cancelled,
            Rejection::Interrupted,
            Rejection::Modified,
            Rejection::InactiveWindow,
            Rejection::OtherWindow,
            Rejection::ImpreciseMotion,
        ] {
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, LEFT_OPEN);
            assert!(send(&mut recognizer, 0.2, Phase::Changed, 60.0, 1.0).blocks_content);
            let interrupted = recognizer.advance(Err(reason), VIEW_SURFACES);
            assert_eq!(interrupted.cancelled, Some(LEFT_OPEN.finish(false)));
            assert_eq!(interrupted.rejection, Some(reason));
            assert!(!interrupted.blocks_content);
            let ended = send(&mut recognizer, 0.3, Phase::Ended, 52.0, 0.0);
            assert_eq!(ended.finish, None);
        }
    }

    #[test]
    fn reconfigured_zones_cancel_once_and_unchanged_zones_keep_tracking() {
        let zones = PanelSwipeZones { left: Some(LEFT_CLOSED_ZONE), ..PanelSwipeZones::default() };
        let mut recognizer = Recognizer { zones, ..Recognizer::default() };
        start(&mut recognizer, LEFT_OPEN);
        assert!(send(&mut recognizer, 0.2, Phase::Changed, 50.0, 0.0).blocks_content);
        assert_eq!(recognizer.set_zones(zones), None);
        assert!(send(&mut recognizer, 0.3, Phase::Changed, 10.0, 0.0).blocks_content);
        assert_eq!(recognizer.set_zones(PanelSwipeZones::default()), Some(LEFT_OPEN.finish(false)));
        assert_eq!(recognizer.set_zones(zones), None);
        let ended = send(&mut recognizer, 0.4, Phase::Ended, 52.0, 0.0);
        assert_eq!(ended.finish, None);
    }

    #[test]
    fn only_momentum_immediately_after_a_claimed_release_blocks_motion() {
        use NSEventPhase as Native;

        for (travel, delay, blocks) in [(7.0, 0.01, false), (50.0, 0.01, true), (70.0, 0.01, true), (70.0, 1.0, false)]
        {
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, LEFT_OPEN);
            send(&mut recognizer, 0.2, Phase::Changed, travel, 0.0);
            send(&mut recognizer, 0.3, Phase::Ended, 0.0, 0.0);
            // Committing a swipe can refresh the zones before momentum starts.
            recognizer.set_zones(PanelSwipeZones { left: Some(LEFT_CLOSED_ZONE), ..PanelSwipeZones::default() });
            let began = send(&mut recognizer, 0.3 + delay, Phase::Momentum(Native::Began), 0.0, 0.0);
            assert!(!began.blocks_content);
            let moved = send(&mut recognizer, 0.4 + delay, Phase::Momentum(Native::Changed), 12.0, 8.0);
            assert_eq!(moved.blocks_content, blocks);
            assert_eq!(moved.finish, None);
            let ended = send(&mut recognizer, 0.5 + delay, Phase::Momentum(Native::Ended), 1.0, 1.0);
            assert_eq!(ended.blocks_content, blocks);
            let later = send(&mut recognizer, 0.7 + delay, Phase::Momentum(Native::Changed), 12.0, 8.0);
            assert!(!later.blocks_content);
        }
    }

    #[test]
    fn momentum_cannot_release_an_unfinished_gesture_or_cross_windows() {
        use NSEventPhase as Native;

        let mut recognizer = Recognizer::default();
        start(&mut recognizer, LEFT_OPEN);
        send(&mut recognizer, 0.2, Phase::Changed, 60.0, 0.0);
        let momentum = send(&mut recognizer, 0.3, Phase::Momentum(Native::Began), 8.0, 1.0);
        assert_eq!(momentum.cancelled, Some(LEFT_OPEN.finish(false)));
        assert!(!momentum.blocks_content);

        start(&mut recognizer, LEFT_OPEN);
        send(&mut recognizer, 0.2, Phase::Changed, 60.0, 0.0);
        send(&mut recognizer, 0.3, Phase::Ended, 0.0, 0.0);
        let other_window = recognizer.advance(Err(Rejection::OtherWindow), VIEW_SURFACES);
        assert!(!other_window.blocks_content);
        let momentum = send(&mut recognizer, 0.32, Phase::Momentum(Native::Began), 8.0, 1.0);
        assert!(!momentum.blocks_content);
    }

    fn start_navigation() -> Recognizer {
        let zones = PanelSwipeZones { views: true, ..PanelSwipeZones::default() };
        let target = zones.target_at(200.0, 100.0, 500.0, 360.0, true, VIEW_SURFACES).unwrap();
        let mut recognizer = Recognizer { zones, ..Recognizer::default() };
        let began = send(&mut recognizer, 0.1, Phase::Began(target), 0.0, 0.0);
        assert_eq!(began.rejection, None);
        assert!(!began.blocks_content);
        recognizer
    }

    fn navigation_finish(direction: Option<SwipeDirection>) -> Option<PanelSwipeAction> {
        Some(PanelSwipeAction::NavigationFinish { surface: SwipeSurface::Views, direction })
    }

    #[test]
    fn sidebar_precedes_navigation_and_chrome_only_excludes_sidebar() {
        let bounds = SwipeRect { left: 0.0, top: 0.0, right: 100.0, bottom: 60.0 };
        let surfaces = SwipeSurfaces { views: Some(bounds), ..SwipeSurfaces::default() };
        let zones =
            PanelSwipeZones { left: Some(LEFT_CLOSED_ZONE), skip_top: 24.0, views: true, ..PanelSwipeZones::default() };
        let nav = Some(Target::Navigation { surface: SwipeSurface::Views, bounds });
        for flipped in [true, false] {
            let at =
                |x, top| zones.target_at(x, if flipped { top } else { 360.0 - top }, 500.0, 360.0, flipped, surfaces);
            assert_eq!(at(20.0, 24.0), Some(Target::Panel(LEFT_OPEN)));
            assert_eq!(at(20.0, 23.0), nav);
            assert_eq!(at(64.0, 24.0), nav);
            assert_eq!(at(100.0, 24.0), None);
            assert_eq!(at(80.0, 60.0), None);
        }
    }

    #[test]
    fn each_navigation_flag_works_independently_of_the_sidebar_and_other_flags() {
        use SwipeSurface::{FullscreenTrack, PlayerTrack, Views};

        let surfaces = SwipeSurfaces {
            views: Some(VIEW_BOUNDS),
            player_track: Some(SwipeRect { top: 300.0, bottom: 360.0, ..VIEW_BOUNDS }),
            fullscreen_track: Some(SwipeRect { top: 0.0, bottom: 24.0, ..VIEW_BOUNDS }),
        };
        for expected in [None, Some(Views), Some(PlayerTrack), Some(FullscreenTrack)] {
            let zones = PanelSwipeZones {
                views: expected == Some(Views),
                player_track: expected == Some(PlayerTrack),
                fullscreen_track: expected == Some(FullscreenTrack),
                ..PanelSwipeZones::default()
            };
            for (top, surface) in [(50.0, Views), (330.0, PlayerTrack), (10.0, FullscreenTrack)] {
                let target = zones.target_at(200.0, top, 500.0, 360.0, true, surfaces);
                let bounds = surfaces.enabled_bounds(zones, surface);
                assert_eq!(target, bounds.map(|bounds| Target::Navigation { surface, bounds }));
                assert_eq!(target.is_some(), expected == Some(surface));
                assert_eq!(zones.target_at(200.0, top, 500.0, 360.0, true, SwipeSurfaces::default()), None);
            }
        }
    }

    #[test]
    fn navigation_progress_is_signed_and_release_commits_once_in_either_direction() {
        for (physical, direction) in [(-1.0, SwipeDirection::Next), (1.0, SwipeDirection::Previous)] {
            let mut recognizer = start_navigation();
            let locked = send(&mut recognizer, 0.2, Phase::Changed, 8.0 * physical, 0.0);
            assert_eq!(
                locked.progress,
                Some(PanelSwipeAction::NavigationProgress { surface: SwipeSurface::Views, progress: 0.0 })
            );
            assert!(locked.blocks_content);
            assert_eq!(locked.finish, None);
            let released = send(&mut recognizer, 0.3, Phase::Ended, 40.0 * physical, 0.0);
            assert!(released.blocks_content);
            assert_eq!(
                released.progress,
                Some(PanelSwipeAction::NavigationProgress {
                    surface: SwipeSurface::Views,
                    progress: (physical * 40.0 / (NAVIGATION_FULL_TRAVEL - LOCK_TRAVEL)) as f32,
                })
            );
            assert_eq!(released.finish, navigation_finish(Some(direction)));
            assert_eq!(send(&mut recognizer, 0.4, Phase::Ended, 100.0 * physical, 0.0).finish, None);
        }
    }

    #[test]
    fn navigation_reverses_toward_zero_and_keeps_its_initial_direction() {
        for (reverse, progress) in [(12.1, -39.9 / (NAVIGATION_FULL_TRAVEL - LOCK_TRAVEL)), (130.0, 0.0)] {
            let mut recognizer = start_navigation();
            send(&mut recognizer, 0.2, Phase::Changed, -60.0, 0.0);
            let reversed = send(&mut recognizer, 0.3, Phase::Changed, reverse, 0.0);
            assert_eq!(
                reversed.progress,
                Some(PanelSwipeAction::NavigationProgress { surface: SwipeSurface::Views, progress: progress as f32 })
            );
            assert!(reversed.blocks_content);
            let released = send(&mut recognizer, 0.4, Phase::Ended, 0.0, 0.0);
            assert!(!released.blocks_content);
            assert_eq!(released.finish, navigation_finish(None));
        }
    }

    #[test]
    fn vertical_and_ambiguous_navigation_leave_content_scroll_available() {
        for (x, y, reason) in [(10.0, 40.0, Rejection::VerticalTravel), (56.0, 50.0, Rejection::ShortTravel)] {
            let mut recognizer = start_navigation();
            let outcome = send(&mut recognizer, 0.3, Phase::Ended, x, y);
            assert_eq!(outcome.rejection, Some(reason));
            assert_eq!(outcome.finish, None);
            assert_eq!(outcome.progress, None);
            assert!(!outcome.blocks_content);
        }
    }

    #[test]
    fn changing_anchored_bounds_cancels_the_preview_and_keeps_claimed_motion_captured() {
        for phase in [Phase::Changed, Phase::Ended] {
            let mut recognizer = start_navigation();
            send(&mut recognizer, 0.2, Phase::Changed, -60.0, 0.0);
            let resized = SwipeSurfaces { views: Some(SwipeRect { right: 380.0, ..VIEW_BOUNDS }), ..VIEW_SURFACES };
            let outcome = recognizer
                .advance(Ok(Sample { time: 0.3, phase, motion: Motion { x: -5.0, y: 0.0 }, modified: false }), resized);
            assert_eq!(outcome.rejection, Some(Rejection::SurfaceChanged));
            assert_eq!(outcome.cancelled, navigation_finish(None));
            assert_eq!(outcome.finish, None);
            assert!(outcome.blocks_content);
            if matches!(phase, Phase::Changed) {
                let released = send(&mut recognizer, 0.4, Phase::Ended, -6.0, 0.0);
                assert!(released.blocks_content);
                assert_eq!(released.finish, None);
            }
            let momentum = send(&mut recognizer, 0.41, Phase::Momentum(NSEventPhase::Began), -8.0, 0.0);
            assert!(momentum.blocks_content);
            assert_eq!(momentum.finish, None);
        }
    }

    #[test]
    fn interrupted_navigation_cannot_commit_and_does_not_leak_its_tail() {
        for (phase, modified) in
            [(Phase::Changed, true), (Phase::Cancelled, false), (Phase::Momentum(NSEventPhase::Began), false)]
        {
            let mut recognizer = start_navigation();
            send(&mut recognizer, 0.2, Phase::Changed, 60.0, 0.0);
            let outcome = recognizer
                .advance(Ok(Sample { time: 0.3, phase, motion: Motion { x: 8.0, y: 0.0 }, modified }), VIEW_SURFACES);
            assert_eq!(outcome.cancelled, navigation_finish(None));
            assert_eq!(outcome.finish, None);
            assert!(outcome.blocks_content);
        }
        let mut recognizer = start_navigation();
        send(&mut recognizer, 0.2, Phase::Changed, -60.0, 0.0);
        let interrupted = recognizer.advance(Err(Rejection::Interrupted), VIEW_SURFACES);
        assert_eq!(interrupted.cancelled, navigation_finish(None));
        assert!(!interrupted.blocks_content);
        let ended = send(&mut recognizer, 0.3, Phase::Ended, -8.0, 0.0);
        assert_eq!(ended.finish, None);
        assert!(ended.blocks_content);
    }
}
