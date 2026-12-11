//! Horizontal swipe targets and travel shared by the native and GPUI event paths.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::PanelSwipe;
#[cfg(not(target_os = "macos"))]
mod pointer;
#[cfg(not(target_os = "macos"))]
pub(crate) use pointer::PanelSwipe;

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

const LOCK_TRAVEL: f64 = 8.0;
const HORIZONTAL_TO_VERTICAL_RATIO: f64 = 1.4;
const VERTICAL_TO_HORIZONTAL_RATIO: f64 = 1.15;
const RELEASE_TRAVEL: f64 = 52.0;
const FULL_TRAVEL: f64 = 100.0;
const NAVIGATION_RELEASE_TRAVEL: f64 = 48.0;
// The bar's original 0.22 point of feedback per point of travel, up to 16.
const NAVIGATION_FULL_TRAVEL: f64 = 16.0 / 0.22;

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
enum TravelError {
    InvalidMotion,
    VerticalTravel,
    OppositeDirection,
}

#[derive(Default)]
struct Motion {
    x: f64,
    y: f64,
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

    fn advance(&mut self, motion: &Motion) -> Result<(), TravelError> {
        self.travel += motion.x;
        self.vertical += motion.y;
        if !(self.travel.is_finite() && self.vertical.is_finite()) {
            return Err(TravelError::InvalidMotion);
        }
        if self.direction.is_none() {
            let vertical = self.vertical.abs();
            let horizontal = self.travel.abs();
            if vertical >= LOCK_TRAVEL && vertical > VERTICAL_TO_HORIZONTAL_RATIO * horizontal {
                return Err(TravelError::VerticalTravel);
            }
            if let Target::Panel(panel) = self.target
                && self.travel * panel.direction() <= -LOCK_TRAVEL
            {
                return Err(TravelError::OppositeDirection);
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
