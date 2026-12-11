//! Recognizes a direct trackpad scroll that starts at a side of the main window.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use gpui::Window;
use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventPhase, NSEventType, NSView};
use objc2_core_graphics::{CGEvent, CGEventField};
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
            let sample = native_sample(event_ref, &view, main_thread);
            let accepted = sample.is_some();
            let action = recognizer.borrow_mut().advance(sample);
            if trace && event_ref.r#type() == NSEventType::ScrollWheel {
                trace_scroll(event_ref, main_thread, accepted, action);
            }
            if let Some(action) = action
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

fn native_sample(event: &NSEvent, view: &Weak<NSView>, main_thread: MainThreadMarker) -> Option<Sample> {
    if event.r#type() != NSEventType::ScrollWheel
        || event.momentumPhase() != NSEventPhase::None
        || event.modifierFlags().intersects(
            NSEventModifierFlags::Shift
                | NSEventModifierFlags::Control
                | NSEventModifierFlags::Option
                | NSEventModifierFlags::Command
                | NSEventModifierFlags::Function,
        )
    {
        return None;
    }

    let view = view.load()?;
    let window = view.window()?;
    let target = event.window(main_thread);
    if !window.isKeyWindow() || target.as_deref().is_some_and(|target| !std::ptr::eq(target, &*window)) {
        return None;
    }

    let time = event.timestamp();
    let phase = match event.phase() {
        // A two-finger rest can precede a trackpad scroll. A Magic Mouse can
        // also send precise phased scrolls, but never sends MayBegin.
        NSEventPhase::MayBegin => return Some(Sample { time, phase: Phase::MayBegin, motion: Motion::default() }),
        NSEventPhase::Began => {
            let bounds = view.bounds();
            let location = event.locationInWindow();
            // AppKit reports the event location in screen coordinates when
            // no window is associated with it.
            let location = if target.is_some() { location } else { window.convertPointFromScreen(location) };
            let position = view.convertPoint_fromView(location, None);
            if !(0.0..bounds.size.height).contains(&(position.y - bounds.origin.y)) {
                return None;
            }
            Phase::Began(side_at(position.x - bounds.origin.x, bounds.size.width)?)
        }
        NSEventPhase::Changed => Phase::Changed,
        NSEventPhase::Ended => Phase::Ended,
        _ => return None,
    };
    // Phase-only events can carry no precise deltas and have no target. Only
    // count movement with precise deltas routed to the main window.
    let motion = Motion::from_scroll(
        event.scrollingDeltaX(),
        event.scrollingDeltaY(),
        event.isDirectionInvertedFromDevice(),
        target.is_some() && event.hasPreciseScrollingDeltas(),
    )?;
    Some(Sample { time, phase, motion })
}

fn trace_scroll(event: &NSEvent, main_thread: MainThreadMarker, accepted: bool, action: Option<PanelSwipeAction>) {
    // Quartz metadata can be absent, and a source PID describes the Quartz
    // event source. Record its presence for diagnosis without exposing the PID.
    let source = match event.CGEvent() {
        None => "unavailable",
        Some(quartz) if CGEvent::integer_value_field(Some(&quartz), CGEventField::EventSourceUnixProcessID) == 0 => {
            "zero"
        }
        Some(_) => "nonzero",
    };
    let phase = event.phase();
    let momentum = event.momentumPhase();
    let window = event.window(main_thread).is_some();
    let precise = event.hasPreciseScrollingDeltas();
    let moving = event.scrollingDeltaX() != 0.0 || event.scrollingDeltaY() != 0.0;
    crate::log::info(format_args!(
        "panel swipe trace: phase={phase:?} momentum={momentum:?} window={window} precise={precise} \
         moving={moving} quartz_source={source} accepted={accepted} action={action:?}"
    ));
}

const EDGE_WIDTH: f64 = 20.0;
const MIN_HORIZONTAL_TRAVEL: f64 = 48.0;
const MAX_VERTICAL_TRAVEL: f64 = 18.0;
const MAX_REVERSE_TRAVEL: f64 = 8.0;
const MAX_START_DELAY: f64 = 1.0;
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

enum Phase {
    MayBegin,
    Began(Side),
    Changed,
    Ended,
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
    fn from_scroll(x: f64, y: f64, natural: bool, can_count_delta: bool) -> Option<Self> {
        if x == 0.0 && y == 0.0 {
            return Some(Self::default());
        }
        // With natural scrolling the content follows the fingers. The delta is
        // positive when the content moves right. Conventional scrolling reverses it.
        (can_count_delta && x.is_finite() && y.is_finite()).then_some(Self {
            x: if natural { x } else { -x },
            travel_x: x.abs(),
            travel_y: y.abs(),
        })
    }

    fn append(&mut self, other: Self) {
        self.x += other.x;
        self.travel_x += other.travel_x;
        self.travel_y += other.travel_y;
    }

    fn action(&self, side: Side) -> Option<PanelSwipeAction> {
        if self.x.abs() < MIN_HORIZONTAL_TRAVEL
            || self.travel_y > MAX_VERTICAL_TRAVEL
            || self.travel_x - self.x.abs() > 2.0 * MAX_REVERSE_TRAVEL
        {
            return None;
        }
        Some(match side {
            Side::Left => PanelSwipeAction::Left { open: self.x > 0.0 },
            Side::Right => PanelSwipeAction::Right { open: self.x < 0.0 },
        })
    }
}

#[derive(Default)]
enum Recognizer {
    #[default]
    Idle,
    Ready(f64),
    Tracking {
        side: Side,
        started: f64,
        motion: Motion,
    },
}

impl Recognizer {
    fn advance(&mut self, sample: Option<Sample>) -> Option<PanelSwipeAction> {
        let previous = std::mem::take(self);
        let Sample { time, phase, motion } = sample?;
        match (previous, phase) {
            (_, Phase::MayBegin) => *self = Self::Ready(time),
            (Self::Ready(touched), Phase::Began(side)) if (0.0..=MAX_START_DELAY).contains(&(time - touched)) => {
                *self = Self::Tracking { side, started: time, motion };
            }
            (Self::Tracking { side, started, motion: mut total }, phase @ (Phase::Changed | Phase::Ended))
                if (0.0..=MAX_SWIPE_DURATION).contains(&(time - started)) =>
            {
                total.append(motion);
                if matches!(phase, Phase::Ended) {
                    return total.action(side);
                }
                *self = Self::Tracking { side, started, motion: total };
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(recognizer: &mut Recognizer, time: f64, phase: Phase, x: f64, y: f64) -> Option<PanelSwipeAction> {
        recognizer.advance(Some(Sample { time, phase, motion: Motion::from_scroll(x, y, true, true).unwrap() }))
    }

    fn start(recognizer: &mut Recognizer, side: Side) {
        assert_eq!(send(recognizer, 0.0, Phase::MayBegin, 0.0, 0.0), None);
        assert_eq!(send(recognizer, 0.1, Phase::Began(side), 0.0, 0.0), None);
    }

    #[test]
    fn edge_strips_are_inside_and_do_not_overlap() {
        assert_eq!(side_at(0.0, 500.0), Some(Side::Left));
        assert_eq!(side_at(19.0, 500.0), Some(Side::Left));
        assert_eq!(side_at(20.0, 500.0), None);
        assert_eq!(side_at(480.0, 500.0), Some(Side::Right));
        assert_eq!(side_at(500.0, 500.0), None);
        assert_eq!(side_at(-1.0, 500.0), None);
        assert_eq!(side_at(19.0, 39.0), None);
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
            assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, delta, 2.0), None);
            assert_eq!(send(&mut recognizer, 0.3, Phase::Changed, delta, -2.0), None);
            assert_eq!(send(&mut recognizer, 0.4, Phase::Ended, 0.0, 0.0), Some(expected));
            assert_eq!(send(&mut recognizer, 0.5, Phase::Ended, delta, 0.0), None);
        }
    }

    #[test]
    fn conventional_and_natural_scrolling_agree_on_physical_direction() {
        for (x, y, natural) in [(50.0, 2.0, true), (-50.0, -2.0, false)] {
            let motion = Motion::from_scroll(x, y, natural, true).unwrap();
            assert_eq!(motion.action(Side::Left), Some(PanelSwipeAction::Left { open: true }));
        }
    }

    #[test]
    fn phase_only_begin_and_end_need_no_precise_deltas() {
        let mut recognizer = Recognizer::default();
        for (time, phase) in [(0.0, Phase::MayBegin), (0.1, Phase::Began(Side::Left)), (0.2, Phase::Changed)] {
            let motion = Motion::from_scroll(0.0, 0.0, false, false).unwrap();
            assert_eq!(recognizer.advance(Some(Sample { time, phase, motion })), None);
        }
        assert_eq!(send(&mut recognizer, 0.3, Phase::Changed, 64.0, 0.0), None);
        let motion = Motion::from_scroll(0.0, 0.0, false, false).unwrap();
        assert_eq!(
            recognizer.advance(Some(Sample { time: 0.4, phase: Phase::Ended, motion })),
            Some(PanelSwipeAction::Left { open: true })
        );
        assert!(Motion::from_scroll(64.0, 0.0, true, false).is_none());
        assert!(Motion::from_scroll(f64::NAN, 0.0, true, true).is_none());
    }

    #[test]
    fn preamble_followed_by_release_cannot_arm_a_later_scroll() {
        let mut recognizer = Recognizer::default();
        assert_eq!(send(&mut recognizer, 0.0, Phase::MayBegin, 0.0, 0.0), None);
        assert_eq!(send(&mut recognizer, 0.1, Phase::Ended, 0.0, 0.0), None);
        assert_eq!(send(&mut recognizer, 0.2, Phase::Began(Side::Left), 0.0, 0.0), None);
        assert_eq!(send(&mut recognizer, 0.3, Phase::Changed, 64.0, 0.0), None);
        assert_eq!(send(&mut recognizer, 0.4, Phase::Ended, 0.0, 0.0), None);
    }

    #[test]
    fn rejects_vertical_diagonal_short_and_reversed_motion() {
        for (x1, y1, x2, y2) in [
            (0.0, 64.0, 0.0, 0.0),
            (64.0, 24.0, 0.0, 0.0),
            (32.0, 12.0, 32.0, -12.0),
            (32.0, 0.0, 0.0, 0.0),
            (72.0, 0.0, -12.0, 0.0),
        ] {
            let mut recognizer = Recognizer::default();
            start(&mut recognizer, Side::Left);
            assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, x1, y1), None);
            assert_eq!(send(&mut recognizer, 0.3, Phase::Ended, x2, y2), None);
        }
    }

    #[test]
    fn requires_a_fresh_trackpad_preamble_and_uninterrupted_direct_scroll() {
        let mut recognizer = Recognizer::default();
        assert_eq!(send(&mut recognizer, 0.1, Phase::Began(Side::Left), 50.0, 0.0), None);
        assert_eq!(send(&mut recognizer, 0.2, Phase::Ended, 50.0, 0.0), None);

        assert_eq!(send(&mut recognizer, 0.0, Phase::MayBegin, 0.0, 0.0), None);
        assert_eq!(send(&mut recognizer, 1.1, Phase::Began(Side::Left), 50.0, 0.0), None);
        assert_eq!(send(&mut recognizer, 1.2, Phase::Ended, 50.0, 0.0), None);

        start(&mut recognizer, Side::Left);
        assert_eq!(send(&mut recognizer, 0.2, Phase::Changed, 64.0, 0.0), None);
        // Momentum, cancellation, or another input the app did not recognize.
        assert_eq!(recognizer.advance(None), None);
        assert_eq!(send(&mut recognizer, 0.3, Phase::Ended, 64.0, 0.0), None);

        start(&mut recognizer, Side::Left);
        assert_eq!(send(&mut recognizer, 1.7, Phase::Ended, 64.0, 0.0), None);
    }
}
