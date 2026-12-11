//! Recognizes a direct trackpad scroll that starts at a side of the main window.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use gpui::Window;
use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventPhase, NSEventType, NSView};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(crate) struct PanelSwipe {
    monitor: Retained<AnyObject>,
    _main_thread: MainThreadMarker,
}

impl PanelSwipe {
    /// Calls `on_action` on the main thread as the fingers lift. Keep the handle
    /// for the lifetime of the opt-in and use weak references in the callback.
    pub(crate) fn install(window: &Window, on_action: impl FnMut(PanelSwipeAction) + 'static) -> Option<Self> {
        let main_thread = MainThreadMarker::new()?;
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
        // SAFETY: GPUI holds the content NSView while its window handle is borrowed.
        // Convert it to a weak reference before the borrow ends.
        let view = Weak::new(unsafe { handle.ns_view.cast::<NSView>().as_ref() });
        let recognizer = RefCell::new(Recognizer::default());
        let on_action = RefCell::new(on_action);
        let trace = std::env::var("HONEYAMP_TRACE_PANEL_SWIPE").is_ok_and(|value| value == "1");
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit keeps this event alive for the duration of the callback.
            let event_ref = unsafe { event.as_ref() };
            let (outcome, was_tracking) = {
                let mut recognizer = recognizer.borrow_mut();
                let was_tracking = matches!(*recognizer, Recognizer::Tracking { .. });
                (recognizer.advance(native_sample(event_ref, &view, main_thread)), was_tracking)
            };
            if trace {
                if event_ref.r#type() == NSEventType::ScrollWheel {
                    trace_scroll(event_ref, main_thread, outcome);
                } else if was_tracking {
                    crate::log::info("panel swipe trace: interrupted by other input");
                }
            }
            if let Ok(Some(action)) = outcome
                && let Ok(mut on_action) = on_action.try_borrow_mut()
            {
                on_action(action);
            }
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
        Some(Self { monitor, _main_thread: main_thread })
    }
}

impl Drop for PanelSwipe {
    fn drop(&mut self) {
        // SAFETY: This handle is main-thread-bound and owns the registered token.
        unsafe { NSEvent::removeMonitor(&self.monitor) };
    }
}

fn native_sample(event: &NSEvent, view: &Weak<NSView>, main_thread: MainThreadMarker) -> Result<Sample, Rejection> {
    if event.r#type() != NSEventType::ScrollWheel {
        return Err(Rejection::Interrupted);
    }
    if event.momentumPhase() != NSEventPhase::None {
        return Err(Rejection::Momentum);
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
    let target = event.window(main_thread);
    if !window.isKeyWindow() {
        return Err(Rejection::InactiveWindow);
    }
    if target.as_deref().is_some_and(|target| !std::ptr::eq(target, &*window)) {
        return Err(Rejection::OtherWindow);
    }

    let phase = Phase::from_native(event.phase(), || {
        let bounds = view.bounds();
        let location = event.locationInWindow();
        // AppKit uses screen coordinates when the event has no window.
        let location = if target.is_some() { location } else { window.convertPointFromScreen(location) };
        let position = view.convertPoint_fromView(location, None);
        if !(0.0..bounds.size.height).contains(&(position.y - bounds.origin.y)) {
            return None;
        }
        side_at(position.x - bounds.origin.x, bounds.size.width)
    })?;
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

fn trace_scroll(event: &NSEvent, main_thread: MainThreadMarker, outcome: Result<Option<PanelSwipeAction>, Rejection>) {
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

const EDGE_WIDTH: f64 = 64.0;
const MIN_HORIZONTAL_TRAVEL: f64 = 48.0;
const HORIZONTAL_TO_VERTICAL_RATIO: f64 = 1.5;
const MAX_REVERSE_TRAVEL: f64 = 8.0;
const MAX_SWIPE_DURATION: f64 = 1.5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PanelSwipeAction {
    Left { open: bool },
    Right { open: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Side {
    Left,
    Right,
}

fn side_at(x: f64, width: f64) -> Option<Side> {
    if !width.is_finite() || width <= 2.0 * EDGE_WIDTH || !(0.0..width).contains(&x) {
        return None;
    }
    if x < EDGE_WIDTH {
        Some(Side::Left)
    } else if x >= width - EDGE_WIDTH {
        Some(Side::Right)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rejection {
    Interrupted,
    Momentum,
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
    TimedOut,
    ShortTravel,
    VerticalTravel,
    ReverseTravel,
}

enum Phase {
    MayBegin,
    Began(Side),
    Changed,
    Ended,
}

impl Phase {
    fn from_native(phase: NSEventPhase, edge: impl FnOnce() -> Option<Side>) -> Result<Self, Rejection> {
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
    travel_x: f64,
    travel_y: f64,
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
        Ok(Self { x: if natural { x } else { -x }, travel_x: x.abs(), travel_y: y.abs() })
    }

    fn append(&mut self, other: Self) {
        self.x += other.x;
        self.travel_x += other.travel_x;
        self.travel_y += other.travel_y;
    }

    fn action(&self, side: Side) -> Result<PanelSwipeAction, Rejection> {
        // Longer horizontal gestures can drift further without becoming a scroll.
        let horizontal = self.x.abs();
        if horizontal < self.travel_y * HORIZONTAL_TO_VERTICAL_RATIO {
            return Err(Rejection::VerticalTravel);
        }
        if self.travel_x - horizontal > 2.0 * MAX_REVERSE_TRAVEL {
            return Err(Rejection::ReverseTravel);
        }
        if horizontal < MIN_HORIZONTAL_TRAVEL {
            return Err(Rejection::ShortTravel);
        }
        Ok(match side {
            Side::Left => PanelSwipeAction::Left { open: self.x > 0.0 },
            Side::Right => PanelSwipeAction::Right { open: self.x < 0.0 },
        })
    }
}

#[derive(Default)]
enum Recognizer {
    #[default]
    Idle,
    Tracking {
        side: Side,
        started: f64,
        motion: Motion,
    },
}

impl Recognizer {
    fn advance(&mut self, sample: Result<Sample, Rejection>) -> Result<Option<PanelSwipeAction>, Rejection> {
        let previous = std::mem::take(self);
        let Sample { time, phase, motion } = sample?;
        match (previous, phase) {
            (_, Phase::MayBegin) => {}
            (_, Phase::Began(side)) => *self = Self::Tracking { side, started: time, motion },
            (Self::Tracking { side, started, motion: mut total }, phase @ (Phase::Changed | Phase::Ended)) => {
                if !(0.0..=MAX_SWIPE_DURATION).contains(&(time - started)) {
                    return Err(Rejection::TimedOut);
                }
                total.append(motion);
                if matches!(phase, Phase::Ended) {
                    return total.action(side).map(Some);
                }
                *self = Self::Tracking { side, started, motion: total };
            }
            (Self::Idle, Phase::Changed | Phase::Ended) => return Err(Rejection::MissingBegin),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(
        recognizer: &mut Recognizer,
        time: f64,
        phase: Phase,
        x: f64,
        y: f64,
    ) -> Result<Option<PanelSwipeAction>, Rejection> {
        recognizer.advance(Ok(Sample { time, phase, motion: Motion::from_scroll(x, y, true, true).unwrap() }))
    }

    fn start(recognizer: &mut Recognizer, side: Side) {
        assert_eq!(send(recognizer, 0.1, Phase::Began(side), 0.0, 0.0), Ok(None));
    }

    #[test]
    fn edge_strips_are_inside_and_do_not_overlap() {
        assert_eq!(side_at(0.0, 500.0), Some(Side::Left));
        assert_eq!(side_at(63.0, 500.0), Some(Side::Left));
        assert_eq!(side_at(64.0, 500.0), None);
        assert_eq!(side_at(435.0, 500.0), None);
        assert_eq!(side_at(436.0, 500.0), Some(Side::Right));
        assert_eq!(side_at(500.0, 500.0), None);
        assert_eq!(side_at(-1.0, 500.0), None);
        assert_eq!(side_at(63.0, 127.0), None);
    }

    #[test]
    fn inward_opens_and_outward_closes_once_on_release() {
        for (side, delta, expected) in [
            (Side::Left, 32.0, PanelSwipeAction::Left { open: true }),
            (Side::Left, -32.0, PanelSwipeAction::Left { open: false }),
            (Side::Right, -32.0, PanelSwipeAction::Right { open: true }),
            (Side::Right, 32.0, PanelSwipeAction::Right { open: false }),
        ] {
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, side);
            assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, delta, 2.0), Ok(None));
            assert_eq!(send(&mut recognizer, 0.3, Phase::Changed, delta, -2.0), Ok(None));
            assert_eq!(send(&mut recognizer, 0.4, Phase::Ended, 0.0, 0.0), Ok(Some(expected)));
            assert_eq!(send(&mut recognizer, 0.5, Phase::Ended, delta, 0.0), Err(Rejection::MissingBegin));
        }
    }

    #[test]
    fn conventional_and_natural_scrolling_agree_on_physical_direction() {
        for (x, y, natural) in [(50.0, 2.0, true), (-50.0, -2.0, false)] {
            let motion = Motion::from_scroll(x, y, natural, true).unwrap();
            assert_eq!(motion.action(Side::Left), Ok(PanelSwipeAction::Left { open: true }));
        }
    }

    #[test]
    fn phase_only_packets_and_optional_preamble_allow_a_direct_swipe() {
        for preamble in [false, true] {
            let mut recognizer = Recognizer::default();
            if preamble {
                assert_eq!(send(&mut recognizer, 0.0, Phase::MayBegin, 0.0, 0.0), Ok(None));
            }
            // The touch-down can precede the actual scroll by more than a second.
            for (time, phase) in [(2.0, Phase::Began(Side::Left)), (2.1, Phase::Changed)] {
                let motion = Motion::from_scroll(0.0, 0.0, false, false).unwrap();
                assert_eq!(recognizer.advance(Ok(Sample { time, phase, motion })), Ok(None));
            }
            assert_eq!(send(&mut recognizer, 2.2, Phase::Changed, 64.0, 0.0), Ok(None));
            let motion = Motion::from_scroll(0.0, 0.0, false, false).unwrap();
            assert_eq!(
                recognizer.advance(Ok(Sample { time: 2.3, phase: Phase::Ended, motion })),
                Ok(Some(PanelSwipeAction::Left { open: true }))
            );
        }
    }

    #[test]
    fn coalesced_phase_flags_keep_begin_and_release() {
        use NSEventPhase as Native;

        let mut recognizer = Recognizer::default();
        for (time, native, x, expected) in [
            (0.1, Native::MayBegin | Native::Began | Native::Changed, 12.0, None),
            (0.2, Native::Stationary, 0.0, None),
            (0.3, Native::Changed, 24.0, None),
            (0.4, Native::Ended | Native::Changed, 24.0, Some(PanelSwipeAction::Left { open: true })),
        ] {
            let phase = Phase::from_native(native, || Some(Side::Left)).unwrap();
            assert_eq!(send(&mut recognizer, time, phase, x, 0.0), Ok(expected));
        }
    }

    #[test]
    fn requires_a_begin_at_the_edge() {
        let mut recognizer = Recognizer::default();
        assert_eq!(send(&mut recognizer, 0.0, Phase::MayBegin, 0.0, 0.0), Ok(None));
        assert_eq!(send(&mut recognizer, 0.1, Phase::Ended, 0.0, 0.0), Err(Rejection::MissingBegin));
        let phase = Phase::from_native(NSEventPhase::Began, || None);
        assert!(matches!(phase, Err(Rejection::OutsideEdge)));
        assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, 64.0, 0.0), Err(Rejection::MissingBegin));
        assert_eq!(send(&mut recognizer, 0.3, Phase::Ended, 0.0, 0.0), Err(Rejection::MissingBegin));
    }

    #[test]
    fn rejects_vertical_diagonal_short_and_reversed_motion() {
        for (x1, y1, x2, y2, rejection) in [
            (0.0, 64.0, 0.0, 0.0, Rejection::VerticalTravel),
            (64.0, 44.0, 0.0, 0.0, Rejection::VerticalTravel),
            (32.0, 32.0, 32.0, -32.0, Rejection::VerticalTravel),
            (32.0, 0.0, 0.0, 0.0, Rejection::ShortTravel),
            (72.0, 0.0, -12.0, 0.0, Rejection::ReverseTravel),
        ] {
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, Side::Left);
            assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, x1, y1), Ok(None));
            assert_eq!(send(&mut recognizer, 0.3, Phase::Ended, x2, y2), Err(rejection));
        }
    }

    #[test]
    fn horizontal_swipe_can_drift_vertically() {
        let mut recognizer = Recognizer::default();
        start(&mut recognizer, Side::Left);
        assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, 32.0, 17.0), Ok(None));
        assert_eq!(send(&mut recognizer, 0.3, Phase::Changed, 32.0, -17.0), Ok(None));
        assert_eq!(send(&mut recognizer, 0.4, Phase::Ended, 0.0, 0.0), Ok(Some(PanelSwipeAction::Left { open: true })));
    }

    #[test]
    fn cancelled_conflicting_and_unphased_packets_cannot_release_a_swipe() {
        use NSEventPhase as Native;

        for (native, reason) in [
            (Native::Cancelled | Native::Ended, Rejection::Cancelled),
            (Native::Began | Native::Ended, Rejection::ConflictingPhase),
            (Native::None, Rejection::Unphased), // Even a precise wheel can have no phases.
        ] {
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, Side::Left);
            assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, 64.0, 0.0), Ok(None));
            let sample = Phase::from_native(native, || panic!("a rejected phase must not sample the edge"))
                .map(|phase| Sample { time: 0.3, phase, motion: Motion::default() });
            assert_eq!(recognizer.advance(sample), Err(reason));
            assert_eq!(send(&mut recognizer, 0.4, Phase::Ended, 0.0, 0.0), Err(Rejection::MissingBegin));
        }
    }

    #[test]
    fn requires_finite_precise_motion_and_uninterrupted_direct_scroll() {
        assert!(matches!(Motion::from_scroll(64.0, 0.0, true, false), Err(Rejection::ImpreciseMotion)));
        assert!(matches!(Motion::from_scroll(f64::NAN, 0.0, true, true), Err(Rejection::InvalidMotion)));
        let mut recognizer = Recognizer::default();
        for reason in [Rejection::Momentum, Rejection::Interrupted, Rejection::OtherWindow, Rejection::ImpreciseMotion]
        {
            start(&mut recognizer, Side::Left);
            assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, 64.0, 0.0), Ok(None));
            assert_eq!(recognizer.advance(Err(reason)), Err(reason));
            assert_eq!(send(&mut recognizer, 0.3, Phase::Ended, 64.0, 0.0), Err(Rejection::MissingBegin));
        }

        start(&mut recognizer, Side::Left);
        assert_eq!(send(&mut recognizer, 1.7, Phase::Ended, 64.0, 0.0), Err(Rejection::TimedOut));
    }
}
