//! Recognizes a direct trackpad scroll that starts at a side of the main window.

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
    /// Calls `on_action` on the main thread. Defer GPUI updates from this callback
    /// and keep the handle for the lifetime of the opt-in.
    pub(crate) fn install(window: &Window, on_action: impl FnMut(PanelSwipeAction) + 'static) -> Option<Self> {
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
            let (outcome, was_tracking) = {
                let mut recognizer = monitor_state.recognizer.borrow_mut();
                let was_tracking = recognizer.gesture.is_some();
                let sample = native_sample(event_ref, &view, main_thread, recognizer.zones);
                (recognizer.advance(sample), was_tracking)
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
) -> Result<Sample, Rejection> {
    if event.r#type() != NSEventType::ScrollWheel {
        return Err(Rejection::Interrupted);
    }
    if event.modifierFlags().intersects(
        NSEventModifierFlags::Shift
            | NSEventModifierFlags::Control
            | NSEventModifierFlags::Option
            | NSEventModifierFlags::Command
            | NSEventModifierFlags::Function,
    ) {
        return Err(Rejection::Modified);
    }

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
            )
        })?
    };
    // The local stream can omit its window on individual packets. Once a
    // gesture starts at the edge, count precise direct motion in that stream.
    let motion = Motion::from_scroll(
        event.scrollingDeltaX(),
        event.scrollingDeltaY(),
        event.isDirectionInvertedFromDevice(),
        event.hasPreciseScrollingDeltas(),
    )?;
    Ok(Sample { time: event.timestamp(), phase, motion })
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
// Momentum starts as the physical scroll ends. Limit matching to the next
// stream near release so an abandoned tail cannot claim an unrelated scroll.
const MOMENTUM_START_WINDOW: f64 = 0.15;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Target {
    side: PanelSwipeSide,
    open: bool,
}

impl Target {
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

impl PanelSwipeZones {
    fn target_at(self, x: f64, y: f64, width: f64, height: f64, flipped: bool) -> Option<Target> {
        if !width.is_finite()
            || !height.is_finite()
            || !(0.0..width).contains(&x)
            || !(0.0..height).contains(&y)
            || !self.skip_top.is_finite()
            || !self.skip_bottom.is_finite()
            || self.skip_top < 0.0
            || self.skip_bottom < 0.0
        {
            return None;
        }
        let from_top = if flipped { y } else { height - y };
        if !(self.skip_top..height - self.skip_bottom).contains(&from_top) {
            return None;
        }
        let left = self
            .left
            .filter(|zone| zone.width.is_finite() && x < zone.width)
            .map(|zone| Target { side: PanelSwipeSide::Left, open: !zone.open });
        let right = self
            .right
            .filter(|zone| zone.width.is_finite() && x >= width - zone.width)
            .map(|zone| Target { side: PanelSwipeSide::Right, open: !zone.open });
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
    OutsideEdge,
    Cancelled,
    Unphased,
    ConflictingPhase,
    ImpreciseMotion,
    InvalidMotion,
    MissingBegin,
    ShortTravel,
    VerticalTravel,
    OppositeDirection,
}

#[derive(Clone, Copy)]
enum Phase {
    MayBegin,
    Began(Target),
    Changed,
    Ended,
    Momentum(NSEventPhase),
}

impl Phase {
    fn from_native(phase: NSEventPhase, edge: impl FnOnce() -> Option<Target>) -> Result<Self, Rejection> {
        if phase.contains(NSEventPhase::Cancelled) {
            return Err(Rejection::Cancelled);
        }
        let begins = phase.intersects(NSEventPhase::MayBegin | NSEventPhase::Began);
        if !NSEventPhase::all().contains(phase) || (begins && phase.contains(NSEventPhase::Ended)) {
            return Err(Rejection::ConflictingPhase);
        }
        // MayBegin is a touch-down hint. Some trackpad streams start at
        // Began, which also anchors the scroll to the view under the pointer.
        if phase.contains(NSEventPhase::Began) {
            Ok(Self::Began(edge().ok_or(Rejection::OutsideEdge)?))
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
    claimed: bool,
}

impl Gesture {
    fn new(target: Target) -> Self {
        Self { target, travel: 0.0, vertical: 0.0, claimed: false }
    }

    fn advance(&mut self, motion: &Motion) -> Result<(), Rejection> {
        self.travel += motion.x * self.target.direction();
        self.vertical += motion.y;
        if !(self.travel.is_finite() && self.vertical.is_finite()) {
            return Err(Rejection::InvalidMotion);
        }
        if !self.claimed {
            let vertical = self.vertical.abs();
            if vertical >= LOCK_TRAVEL && vertical > VERTICAL_TO_HORIZONTAL_RATIO * self.travel.abs() {
                return Err(Rejection::VerticalTravel);
            }
            if self.travel <= -LOCK_TRAVEL {
                return Err(Rejection::OppositeDirection);
            }
            self.claimed = self.travel >= LOCK_TRAVEL && self.travel >= HORIZONTAL_TO_VERTICAL_RATIO * vertical;
        }
        Ok(())
    }

    fn progress(&self) -> Option<f32> {
        self.claimed.then(|| ((self.travel - LOCK_TRAVEL) / (FULL_TRAVEL - LOCK_TRAVEL)).clamp(0.0, 1.0) as f32)
    }

    fn cancel(&self) -> Option<PanelSwipeAction> {
        self.claimed.then(|| self.target.finish(false))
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
}

impl Recognizer {
    fn set_zones(&mut self, zones: PanelSwipeZones) -> Option<PanelSwipeAction> {
        if self.zones == zones {
            return None;
        }
        self.zones = zones;
        if zones.left.is_none() && zones.right.is_none() {
            self.momentum = Momentum::None;
        }
        // A release can change the panel's zone. Keep its tail attached to the
        // scroll that just ended so it does not move the newly exposed content.
        self.cancel()
    }

    fn cancel(&mut self) -> Option<PanelSwipeAction> {
        self.gesture.take().and_then(|gesture| gesture.cancel())
    }

    fn advance(&mut self, sample: Result<Sample, Rejection>) -> Outcome {
        let mut outcome = Outcome::default();
        let Sample { time, phase, motion } = match sample {
            Ok(sample) => sample,
            Err(reason) => {
                self.momentum = Momentum::None;
                outcome.cancelled = self.cancel();
                outcome.rejection = Some(reason);
                return outcome;
            }
        };
        if let Phase::Momentum(phase) = phase {
            outcome.cancelled = self.cancel();
            outcome.blocks_content = self.momentum.advance(phase, time) && motion.moved();
            return outcome;
        }
        self.momentum = Momentum::None;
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
        let previous_progress = gesture.progress();
        if let Err(reason) = gesture.advance(&motion) {
            outcome.cancelled = outcome.cancelled.or_else(|| gesture.cancel());
            outcome.rejection = Some(reason);
            return outcome;
        }
        let progress = gesture.progress();
        if progress != previous_progress {
            outcome.progress = progress.map(|progress| gesture.target.progress(progress));
        }
        outcome.blocks_content = gesture.claimed && motion.moved();
        if matches!(phase, Phase::Ended) {
            if gesture.claimed {
                outcome.finish = Some(gesture.target.finish(gesture.travel >= RELEASE_TRAVEL));
                self.momentum = Momentum::Awaiting(time);
            } else {
                outcome.rejection = Some(Rejection::ShortTravel);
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

    const LEFT_OPEN: Target = Target { side: PanelSwipeSide::Left, open: true };
    const LEFT_CLOSED_ZONE: PanelSwipeZone = PanelSwipeZone { width: 64.0, open: false };

    fn send(recognizer: &mut Recognizer, time: f64, phase: Phase, x: f64, y: f64) -> Outcome {
        recognizer.advance(Ok(Sample { time, phase, motion: Motion::from_scroll(x, y, true, true).unwrap() }))
    }

    fn start(recognizer: &mut Recognizer, target: Target) {
        let began = send(recognizer, 0.1, Phase::Began(target), 0.0, 0.0);
        assert_eq!(began.progress, None);
        assert_eq!(began.rejection, None);
        assert!(!began.blocks_content);
    }

    #[test]
    fn zones_use_committed_visibility_and_exclude_chrome() {
        let right = Target { side: PanelSwipeSide::Right, open: false };
        let zones = PanelSwipeZones {
            left: Some(LEFT_CLOSED_ZONE),
            right: Some(PanelSwipeZone { width: 210.0, open: true }),
            skip_top: 24.0,
            skip_bottom: 80.0,
        };
        for flipped in [true, false] {
            let at = |x, top| zones.target_at(x, if flipped { top } else { 360.0 - top }, 500.0, 360.0, flipped);
            assert_eq!(at(0.0, 24.0), Some(LEFT_OPEN));
            assert_eq!(at(63.0, 45.0), Some(LEFT_OPEN));
            assert_eq!(at(64.0, 45.0), None);
            assert_eq!(at(289.0, 45.0), None);
            assert_eq!(at(290.0, 279.0), Some(right));
            assert_eq!(at(500.0, 45.0), None);
            assert_eq!(at(20.0, 23.0), None);
            assert_eq!(at(499.0, 280.0), None);
        }
        assert_eq!(PanelSwipeZones::default().target_at(0.0, 50.0, 500.0, 360.0, true), None);
    }

    #[test]
    fn overlapping_zones_select_the_nearer_edge() {
        let zones = PanelSwipeZones {
            left: Some(LEFT_CLOSED_ZONE),
            right: Some(LEFT_CLOSED_ZONE),
            ..PanelSwipeZones::default()
        };
        assert_eq!(zones.target_at(49.0, 50.0, 100.0, 360.0, true), Some(LEFT_OPEN));
        assert_eq!(
            zones.target_at(51.0, 50.0, 100.0, 360.0, true),
            Some(Target { side: PanelSwipeSide::Right, open: true })
        );
    }

    #[test]
    fn moves_inward_to_open_and_outward_to_close_once_on_release() {
        use PanelSwipeSide::{Left, Right};

        for (side, open, direction) in
            [(Left, true, 1.0), (Left, false, -1.0), (Right, true, -1.0), (Right, false, 1.0)]
        {
            let target = Target { side, open };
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
            let began =
                Phase::from_native(Native::MayBegin | Native::Began | Native::Changed, || Some(LEFT_OPEN)).unwrap();
            let outcome = send(&mut recognizer, 2.0, began, 12.0, 0.0);
            assert_eq!(outcome.progress, Some(LEFT_OPEN.progress(4.0 / 92.0)));
            assert!(outcome.blocks_content);
            let stationary = Phase::from_native(Native::Stationary, || panic!("Stationary must not anchor")).unwrap();
            let outcome = recognizer.advance(Ok(Sample {
                time: 2.1,
                phase: stationary,
                motion: Motion::from_scroll(0.0, 0.0, false, false).unwrap(),
            }));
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
        assert!(matches!(no_edge, Err(Rejection::OutsideEdge)));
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

        for (native, reason) in [
            (Native::Cancelled | Native::Ended, Rejection::Cancelled),
            (Native::Began | Native::Ended, Rejection::ConflictingPhase),
            (Native::None, Rejection::Unphased),
        ] {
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
            let interrupted = recognizer.advance(Err(reason));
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
        let other_window = recognizer.advance(Err(Rejection::OtherWindow));
        assert!(!other_window.blocks_content);
        let momentum = send(&mut recognizer, 0.32, Phase::Momentum(Native::Began), 8.0, 1.0);
        assert!(!momentum.blocks_content);
    }
}
