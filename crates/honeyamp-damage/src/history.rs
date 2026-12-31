use super::{AtlasChanges, Damage, Rect, Tracker};
use gpui::Scene;

/// A renderer keeps at most one previous frame, in device memory. A new
/// swapchain image has no defined contents, even if its dimensions match.
pub struct History<T> {
    tracker: Tracker,
    image: Option<T>,
    ready: bool,
    atlas_revision: u64,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self { tracker: Tracker::default(), image: None, ready: false, atlas_revision: 0 }
    }
}

impl<T: Clone> History<T> {
    /// Only an opted-in window needs a drawable that supports texture copies.
    pub fn enabled(&self) -> bool {
        self.tracker.policy.enabled()
    }

    /// Keep a full draw in the trace when the platform cannot copy its drawable.
    pub fn full_draw(&mut self, screen: Rect) {
        self.clear();
        if self.tracker.policy.mode() != 0 {
            super::measure::record(
                super::measure::begin(),
                screen,
                Err(if self.enabled() { "no_copy" } else { "disabled" }),
            );
        }
    }

    /// Force a full draw after changing devices, losing a frame or changing
    /// pipeline state that isn't encoded in a GPUI scene.
    pub fn clear(&mut self) {
        self.ready = false;
        self.tracker.reset();
        self.image = None;
    }

    /// The first small update seeds the texture with a complete frame.
    /// A larger change or an atlas reset needs a fresh baseline.
    pub fn plan(
        &mut self,
        scene: &Scene,
        screen: Rect,
        atlas: &AtlasChanges,
        allocate: impl FnOnce() -> Option<T>,
    ) -> Option<Repaint<T>> {
        let mut probe = super::measure::begin();
        let uploads = atlas.since(std::mem::replace(&mut self.atlas_revision, atlas.revision));
        if self.tracker.screen != Some(screen) {
            self.clear();
        }
        let mut damage = self.tracker.diff(screen, scene, uploads, probe.as_mut());
        if self.tracker.screen.is_none() {
            self.clear();
        }
        // Keep the allocation across scrolling and atlas uploads, but don't
        // copy full frames while the entire window keeps changing.
        let previous = if damage.is_ok() {
            if self.image.is_none() {
                self.image = allocate();
            }
            if self.image.is_none() {
                damage = Err("no_copy");
            } else if !self.ready {
                damage = Err("warmup");
            }
            self.image.clone()
        } else {
            None
        };
        self.ready = previous.is_some();
        if self.tracker.policy.mode() != 0 {
            super::measure::record(probe, screen, damage.as_ref().map_err(|&why| why));
        }
        Some(Repaint { previous: previous?, screen, damage: damage.ok() })
    }
}

/// A plan owns a reference to the texture until all copies are encoded.
pub struct Repaint<T> {
    previous: T,
    screen: Rect,
    damage: Option<Damage>,
}

impl<T> Repaint<T> {
    /// Target the renderer can seed on the first frame and update in place.
    pub fn retained(&self) -> &T {
        &self.previous
    }

    pub fn damage(&self) -> Option<&Damage> {
        self.damage.as_ref()
    }

    /// Encode after drawing and before presenting, in the same submission.
    /// The changed and unchanged rectangles partition the entire output.
    pub fn copy_regions(&self, output: &T, mut copy: impl FnMut(Rect, &T, &T)) {
        let previous = &self.previous;
        if let Some(damage) = &self.damage {
            for &rect in &damage.changed {
                copy(rect, output, previous);
            }
            for &rect in &damage.unchanged {
                copy(rect, previous, output);
            }
        } else {
            copy(self.screen, output, previous);
        }
    }
}
