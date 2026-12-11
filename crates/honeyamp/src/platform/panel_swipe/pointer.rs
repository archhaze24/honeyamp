//! Precision scrolling on Windows has explicit phases. Wayland only delivers
//! moved packets, so an idle gap separates bursts, including rejected ones.

use std::time::{Duration, Instant};

use gpui::{Bounds, Pixels, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::*;

const GAP: Duration = Duration::from_millis(140);

pub(crate) struct PanelSwipe {
    phased: bool,
    surfaces: Box<dyn Fn() -> SwipeSurfaces>,
    zones: PanelSwipeZones,
    gesture: Option<Gesture>,
    last: Option<Instant>,
    pending: bool,
    origin: (f64, f64),
}

#[derive(Default)]
pub(crate) struct Update {
    pub previous: Option<PanelSwipeAction>,
    pub progress: Option<PanelSwipeAction>,
    pub captured: bool,
    pub schedule: Option<Duration>,
}

impl PanelSwipe {
    pub(crate) fn install(window: &Window, surfaces: impl Fn() -> SwipeSurfaces + 'static) -> Option<Self> {
        let phased = match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(_) => true,
            RawWindowHandle::Wayland(_) => false,
            _ => return None,
        };
        Some(Self::new(phased, surfaces))
    }

    fn new(phased: bool, surfaces: impl Fn() -> SwipeSurfaces + 'static) -> Self {
        Self {
            phased,
            surfaces: Box::new(surfaces),
            zones: PanelSwipeZones::default(),
            gesture: None,
            last: None,
            pending: false,
            origin: (0.0, 0.0),
        }
    }

    pub(crate) fn set_zones(&mut self, zones: PanelSwipeZones) -> bool {
        if self.zones == zones {
            return false;
        }
        self.zones = zones;
        self.finish(false).is_some()
    }

    pub(crate) fn cancel(&mut self) -> bool {
        self.finish(false).is_some()
    }

    fn current_surfaces(&self) -> SwipeSurfaces {
        let shift = |rect: SwipeRect| SwipeRect {
            left: rect.left - self.origin.0,
            right: rect.right - self.origin.0,
            top: rect.top - self.origin.1,
            bottom: rect.bottom - self.origin.1,
        };
        let bounds = (self.surfaces)();
        SwipeSurfaces {
            views: bounds.views.map(shift),
            player_track: bounds.player_track.map(shift),
            fullscreen_track: bounds.fullscreen_track.map(shift),
        }
    }

    fn valid(&self, gesture: &Gesture) -> bool {
        match gesture.target {
            Target::Navigation { surface, bounds } => {
                self.current_surfaces().enabled_bounds(self.zones, surface) == Some(bounds)
            }
            Target::Panel(_) => true,
        }
    }

    fn finish(&mut self, release: bool) -> Option<PanelSwipeAction> {
        self.pending = false;
        let gesture = self.gesture.take()?;
        gesture.finish(release && self.valid(&gesture))
    }

    /// A delayed event from a previous gesture cannot finish a fresh one.
    pub(crate) fn release(&mut self, now: Instant) -> Result<Option<PanelSwipeAction>, Duration> {
        if !self.pending {
            return Ok(None);
        }
        if !self.phased
            && let Some(last) = self.last
        {
            let wait = GAP.saturating_sub(now.saturating_duration_since(last));
            if !wait.is_zero() {
                return Err(wait);
            }
        }
        Ok(self.finish(true))
    }

    pub(crate) fn scroll(&mut self, event: &ScrollEvent, area: Bounds<Pixels>, now: Instant) -> Update {
        let mut update = Update::default();
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) if event.source == ScrollSource::Pointer => delta,
            _ => {
                update.previous = self.finish(false);
                return update;
            }
        };
        let begin = if self.phased {
            event.touch_phase == TouchPhase::Started
        } else {
            self.last.is_none_or(|last| now.saturating_duration_since(last) >= GAP)
        };
        self.last = Some(now);
        if event.modifiers.modified() || event.touch_phase == TouchPhase::Cancelled {
            update.previous = self.finish(false);
            return update;
        }
        if begin {
            update.previous = self.finish(self.pending);
            self.origin = (f64::from(f32::from(area.origin.x)), f64::from(f32::from(area.origin.y)));
            self.gesture = self
                .zones
                .target_at(
                    f64::from(f32::from(event.position.x)) - self.origin.0,
                    f64::from(f32::from(event.position.y)) - self.origin.1,
                    f64::from(f32::from(area.size.width)),
                    f64::from(f32::from(area.size.height)),
                    true,
                    self.current_surfaces(),
                )
                .map(Gesture::new);
        }
        let Some(mut gesture) = self.gesture.take() else { return update };
        let motion = Motion { x: f64::from(f32::from(delta.x)), y: f64::from(f32::from(delta.y)) };
        let old = gesture.progress();
        if !self.valid(&gesture) || gesture.advance(&motion).is_err() {
            self.pending = false;
            update.previous = update.previous.or_else(|| gesture.finish(false));
            return update;
        }
        let progress = gesture.progress();
        if old != progress {
            update.progress = progress;
        }
        update.captured = progress.is_some();
        let ended = self.phased && event.touch_phase == TouchPhase::Ended;
        if update.captured && !self.pending && (!self.phased || ended) {
            // Direct Manipulation emits a scroll end immediately before a pinch
            // begins. Wait one frame so that pinch can cancel the release.
            update.schedule = Some(if ended { Duration::ZERO } else { GAP });
            self.pending = true;
        }
        if !ended || update.captured {
            self.gesture = Some(gesture);
        }
        update
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn panel(phased: bool) -> PanelSwipe {
        let mut swipe = PanelSwipe::new(phased, || SwipeSurfaces {
            views: Some(SwipeRect { left: 56.0, top: 50.0, right: 406.0, bottom: 500.0 }),
            ..Default::default()
        });
        swipe.set_zones(PanelSwipeZones {
            views: true,
            left: Some(PanelSwipeZone { width: 50.0, open: false }),
            skip_top: 40.0,
            ..Default::default()
        });
        swipe
    }

    fn area() -> Bounds<Pixels> {
        Bounds::new(point(px(6.0), px(0.0)), size(px(400.0), px(500.0)))
    }

    fn packet(phase: TouchPhase, x: f32, y: f32) -> ScrollEvent {
        ScrollEvent {
            position: point(px(150.0), px(80.0)),
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            touch_phase: phase,
            ..Default::default()
        }
    }

    fn next() -> Option<PanelSwipeAction> {
        Some(PanelSwipeAction::NavigationFinish { surface: SwipeSurface::Views, direction: Some(SwipeDirection::Next) })
    }

    #[test]
    fn phased_scroll_requires_start_and_can_turn_into_a_pinch_before_the_next_frame() {
        let mut swipe = panel(true);
        let now = Instant::now();
        let start = packet(TouchPhase::Started, -61.0, 0.0);
        let end = packet(TouchPhase::Ended, 0.0, 0.0);
        assert!(!swipe.scroll(&packet(TouchPhase::Moved, -60.0, 0.0), area(), now).captured);
        assert!(swipe.scroll(&start, area(), now).captured);
        assert_eq!(swipe.scroll(&end, area(), now).schedule, Some(Duration::ZERO));
        assert!(swipe.cancel());
        assert_eq!(swipe.release(now), Ok(None));
        swipe.scroll(&start, area(), now);
        swipe.scroll(&end, area(), now);
        assert_eq!(swipe.scroll(&start, area(), now).previous, next());
        assert_eq!(swipe.release(now), Ok(None));
        swipe.scroll(&end, area(), now);
        assert_eq!(swipe.release(now), Ok(next()));
        assert_eq!(swipe.release(now), Ok(None));
    }

    #[test]
    fn horizontal_tails_never_claim_rejected_bursts() {
        let mut swipe = panel(false);
        let mut now = Instant::now();
        let horizontal = packet(TouchPhase::Moved, -64.0, 0.0);
        let mut modified = horizontal.clone();
        modified.modifiers.shift = true;
        let mut outside = horizontal.clone();
        outside.position.x = px(2.0);
        for event in [packet(TouchPhase::Moved, 2.0, 20.0), modified, outside] {
            assert!(!swipe.scroll(&event, area(), now).captured);
            now += GAP / 2;
            assert!(!swipe.scroll(&horizontal, area(), now).captured);
            now += GAP;
        }
        let mut touch = horizontal.clone();
        touch.source = ScrollSource::Touch;
        assert!(!swipe.scroll(&touch, area(), now).captured);
        let mut lines = horizontal.clone();
        lines.delta = ScrollDelta::Lines(point(-80.0, 0.0));
        assert!(!swipe.scroll(&lines, area(), now).captured);
        assert_eq!(swipe.scroll(&horizontal, area(), now).schedule, Some(GAP));
        assert_eq!(swipe.scroll(&horizontal, area(), now + GAP / 2).schedule, None);
        assert_eq!(swipe.release(now + GAP), Err(GAP / 2));
        assert_eq!(swipe.release(now + GAP * 2), Ok(next()));
        assert_eq!(swipe.release(now + GAP * 3), Ok(None));
    }

    #[test]
    fn content_local_edges_reversal_and_layout_changes() {
        let mut swipe = panel(false);
        let now = Instant::now();
        let mut open = packet(TouchPhase::Moved, 65.0, 0.0);
        open.position.x = px(54.0);
        assert!(matches!(
            swipe.scroll(&open, area(), now).progress,
            Some(PanelSwipeAction::Progress { side: PanelSwipeSide::Left, .. })
        ));
        swipe.scroll(&packet(TouchPhase::Moved, -58.0, 0.0), area(), now);
        assert!(matches!(swipe.release(now + GAP), Ok(Some(PanelSwipeAction::Finish { commit: false, .. }))));
        swipe.scroll(&open, area(), now + GAP * 2);
        assert!(swipe.set_zones(Default::default()));
        assert_eq!(swipe.release(now + GAP * 3), Ok(None));
    }
}
