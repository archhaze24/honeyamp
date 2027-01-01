//! Save a small patch behind an animated shadow. The patch stops immediately
//! before the shadow in painter order. Foreground controls are always redrawn.
use super::{AtlasChanges, Damage, Paint, Rect, Region};
use gpui::{Scene, Shadow};

/// At most one background per window. Reuse it only when every underlying
/// draw that reaches the requested pixels still matches, in the same order.
pub struct BackdropCache<T> {
    prefix: Scene,
    previous: Option<Shadow>,
    saved: Option<Backdrop<T>>,
    atlas_revision: u64,
}

impl<T> Default for BackdropCache<T> {
    fn default() -> Self {
        Self { prefix: Scene::default(), previous: None, saved: None, atlas_revision: 0 }
    }
}

#[derive(Clone)]
pub struct Backdrop<T> {
    pub texture: T,
    capacity: Rect,
    /// The extent of the saved pixels in screen coordinates.
    pub bounds: Rect,
    /// Restore only the part of the patch inside this frame's scissor.
    pub region: Rect,
    pub order: u32,
    pub capture: bool,
}

/// Split only the scissor with a new patch. The foreground and all other
/// scissors share the main pass. Transfer the patch just before that pass.
pub enum BackdropPass<'a, T> {
    Save(&'a Backdrop<T>),
    Main(Option<&'a Backdrop<T>>),
}

impl<'a, T> BackdropPass<'a, T> {
    pub fn for_frame(patch: Option<&'a Backdrop<T>>) -> impl Iterator<Item = Self> {
        patch.filter(|p| p.capture).map(Self::Save).into_iter().chain([Self::Main(patch)])
    }

    pub fn region(&self, rect: Rect) -> Option<Region> {
        match self {
            Self::Save(p) => (p.region == rect).then_some(Region::before(rect, p.order)),
            Self::Main(Some(p)) if p.region == rect => Some(Region::from_order(rect, p.order)),
            Self::Main(_) => Some(Region::all(rect)),
        }
    }
}

impl<T: Clone> BackdropCache<T> {
    pub fn clear(&mut self) {
        self.saved = None;
        self.previous = None;
        self.prefix.clear();
    }

    /// The caller supplies the union of the draws for this frame's scissors.
    /// On a miss, draw the prefix into the retained image, save it and then
    /// draw the remainder. Discard the cache on submission or device failure.
    pub fn prepare(
        &mut self,
        visible: &Scene,
        damage: &Damage,
        atlas: &AtlasChanges,
        allocate: impl FnOnce(Rect) -> Option<T>,
    ) -> Option<Backdrop<T>> {
        // Don't split a large scrolling pass just to save its changing background.
        if visible.shadows.is_empty() || damage.changed.iter().any(|r| r.area() * 4 > damage.screen.area()) {
            return None;
        }
        let (shadow, region) = visible.shadows.iter().find_map(|s| {
            let footprint = damage.screen.clip(s.footprint())?;
            if s.order == 0 || footprint.area() < 16_384 || s.blur_radius.0 <= 0. {
                return None;
            }
            let &region = damage.changed.iter().find(|r| r.union(footprint) == **r)?;
            // Ignore window transitions and large scrolling areas.
            (region.area() <= 1024 * 1024
                && region.area() <= 2 * footprint.area()
                && region.area() * 8 <= damage.screen.area())
            .then_some((s, region))
        })?;
        let order = shadow.order;
        let old = self.previous.replace(*shadow)?;
        // Favour a pulsing control. A moving or resizing window shadow
        // is unlikely to reuse the same pixels on its next frame.
        let twice_center = |s: &Shadow| {
            let b = s.shape_bounds;
            (b.left().0 + b.right().0, b.top().0 + b.bottom().0)
        };
        let (x, y) = twice_center(shadow);
        let (old_x, old_y) = twice_center(&old);
        if old.order != order || old.same(shadow) || (old_x - x).abs() > 2. || (old_y - y).abs() > 2. {
            return None;
        }
        if let Some(saved) = &self.saved
            && saved.order == order
            && saved.bounds.union(region) == saved.bounds
            && !atlas.affects(self.atlas_revision, &self.prefix)
            && matches_prefix(&self.prefix, visible, region, order)
        {
            self.atlas_revision = atlas.revision;
            return Some(Backdrop { region, capture: false, ..saved.clone() });
        }

        self.prefix.clear();
        macro_rules! copy {
            ($($list:ident),*) => { $(
                self.prefix.$list.extend(visible.$list.iter().take_while(|v| v.order() < order)
                    .filter(|v| region.touches(v.footprint())).cloned());
            )* };
        }
        copy!(quads, shadows, underlines, paths, monochrome_sprites, subpixel_sprites, polychrome_sprites);
        self.atlas_revision = atlas.revision;
        let (texture, capacity) = if let Some(old) = self.saved.take()
            && old.capacity.width() >= region.width()
            && old.capacity.height() >= region.height()
        {
            (old.texture, old.capacity)
        } else {
            // Reserve a little growth so a rising pulse can reuse its allocation.
            let capacity = Rect::screen(
                region.width().next_multiple_of(32).min(damage.screen.width()),
                region.height().next_multiple_of(32).min(damage.screen.height()),
            );
            (allocate(capacity)?, capacity)
        };
        let next = Backdrop { region, bounds: region, order, texture, capacity, capture: true };
        self.saved = Some(next.clone());
        Some(next)
    }
}

fn matches_prefix(old: &Scene, new: &Scene, region: Rect, order: u32) -> bool {
    fn matches<P: Paint>(old: &[P], new: &[P], region: Rect, order: u32) -> bool {
        let needed = |p: &&P| region.touches(p.footprint());
        let mut stored = old.iter().filter(needed);
        for p in new.iter().take_while(|p| p.order() < order).filter(needed) {
            if stored.next().is_none_or(|old| !p.same(old)) {
                return false;
            }
        }
        stored.next().is_none()
    }
    macro_rules! same {
        ($($list:ident),*) => { $(matches(&old.$list, &new.$list, region, order))&&* };
    }
    same!(quads, shadows, underlines, paths, monochrome_sprites, subpixel_sprites, polychrome_sprites)
}
