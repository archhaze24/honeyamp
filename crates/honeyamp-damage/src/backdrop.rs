//! Keep the pixels underneath a pulsing shadow and a crossfade. In each
//! scissor, only draws below the animation in painter order can be reused.
use super::{AtlasChanges, Damage, Paint, Rect, Region};
use gpui::{PolychromeSprite, Scene, Shadow};

/// A window can show both animations at once. Keep their histories separate
/// so a changing banner doesn't evict the background behind the play button.
pub struct BackdropCache<T> {
    pulse: Slot<Shadow, T>,
    fade: Slot<PolychromeSprite, T>,
}

impl<T> Default for BackdropCache<T> {
    fn default() -> Self {
        Self { pulse: Slot::default(), fade: Slot::default() }
    }
}

struct Slot<P, T> {
    prefix: Scene,
    previous: Option<P>,
    saved: Option<Backdrop<T>>,
    atlas_revision: u64,
}

impl<P, T> Default for Slot<P, T> {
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

pub struct Backdrops<T>([Option<Backdrop<T>>; 2]);

impl<T> Backdrops<T> {
    pub fn iter(&self) -> impl Iterator<Item = &Backdrop<T>> {
        self.0.iter().flatten()
    }

    fn at(&self, rect: Rect) -> Option<&Backdrop<T>> {
        self.iter().find(|p| p.region == rect)
    }
}

/// Capture all missing backgrounds in one pass. Transfer the patches just
/// before the main pass, which also handles all ordinary scissors.
pub enum BackdropPass<'a, T> {
    Save(&'a Backdrops<T>),
    Main(Option<&'a Backdrops<T>>),
}

impl<'a, T> BackdropPass<'a, T> {
    pub fn for_frame(patches: Option<&'a Backdrops<T>>) -> impl Iterator<Item = Self> {
        patches.filter(|p| p.iter().any(|layer| layer.capture)).map(Self::Save).into_iter().chain([Self::Main(patches)])
    }

    pub fn region(&self, rect: Rect) -> Option<Region> {
        match self {
            Self::Save(p) => p.at(rect).filter(|p| p.capture).map(|p| Region::before(rect, p.order)),
            Self::Main(p) => {
                Some(p.and_then(|p| p.at(rect)).map_or(Region::all(rect), |p| Region::from_order(rect, p.order)))
            }
        }
    }
}

impl<T: Clone> BackdropCache<T> {
    pub fn clear(&mut self) {
        self.pulse.clear();
        self.fade.clear();
    }

    /// The caller supplies the union of the draws for this frame's scissors.
    /// On a miss, draw the prefix into the retained image, save it and then
    /// draw the remainder. Discard the cache on submission or device failure.
    pub fn prepare(
        &mut self,
        visible: &Scene,
        damage: &Damage,
        atlas: &AtlasChanges,
        mut allocate: impl FnMut(Rect) -> Option<T>,
    ) -> Option<Backdrops<T>> {
        // Don't split a large scrolling pass just to save its changing background.
        if damage.changed.iter().any(|r| r.area() * 4 > damage.screen.area()) {
            return None;
        }
        let pulse = self
            .pulsing_shadow(visible, damage)
            .and_then(|cut| self.pulse.prepare(visible, damage.screen, atlas, cut, &mut allocate));
        // A scissor can have only one cut in painter order. Never mark a
        // second patch as captured if the pass won't render its prefix.
        let fade = self
            .crossfade(visible, damage)
            .filter(|(_, rect)| pulse.as_ref().is_none_or(|p| p.region != *rect))
            .and_then(|cut| self.fade.prepare(visible, damage.screen, atlas, cut, &mut allocate));
        (pulse.is_some() || fade.is_some()).then_some(Backdrops([pulse, fade]))
    }

    fn pulsing_shadow(&mut self, visible: &Scene, damage: &Damage) -> Option<(u32, Rect)> {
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
        let old = self.pulse.previous.replace(*shadow)?;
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
        Some((order, region))
    }

    fn crossfade(&mut self, visible: &Scene, damage: &Damage) -> Option<(u32, Rect)> {
        let (top, region) = visible.polychrome_sprites.windows(2).find_map(|pair| {
            let (base, top) = (&pair[0], &pair[1]);
            if top.opacity <= 0.
                || top.opacity >= 1.
                || base.opacity != 1.
                || base.order >= top.order
                || base.bounds != top.bounds
                || base.content_mask != top.content_mask
            {
                return None;
            }
            let footprint = damage.screen.clip(top.footprint())?;
            if footprint.area() < 65_536 {
                return None;
            }
            let &region = damage.changed.iter().find(|r| r.union(footprint) == **r)?;
            (region.area() <= 1536 * 1024 && region.area() <= 2 * footprint.area()).then_some((top, region))
        })?;
        let old = self.fade.previous.replace(*top)?;
        (old.order == top.order && old.bounds == top.bounds && !old.same(top)).then_some((top.order, region))
    }
}

impl<P, T: Clone> Slot<P, T> {
    fn clear(&mut self) {
        self.previous = None;
        self.saved = None;
        self.prefix.clear();
    }

    fn prepare(
        &mut self,
        visible: &Scene,
        screen: Rect,
        atlas: &AtlasChanges,
        (order, region): (u32, Rect),
        allocate: impl FnOnce(Rect) -> Option<T>,
    ) -> Option<Backdrop<T>> {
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
                region.width().next_multiple_of(32).min(screen.width()),
                region.height().next_multiple_of(32).min(screen.height()),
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
