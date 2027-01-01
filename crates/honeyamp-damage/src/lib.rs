//! Compare consecutive GPUI scenes for one window. Work in physical pixels.
//! No colour, font, shadow or time information is approximated.

mod atlas;
mod backdrop;
mod history;
pub mod measure;
#[cfg(test)]
mod tests;
mod visibility;

pub use atlas::AtlasChanges;
pub use backdrop::{Backdrop, BackdropCache, BackdropPass, Backdrops};
pub use history::{History, Repaint};
use visibility::Coverage;
pub use visibility::{BatchDepth, Region};

use gpui::{
    Bounds, ContentMask, MonochromeSprite, PaintedPath, PolychromeSprite, Quad, ScaledPixels, Scene, Shadow,
    SubpixelSprite, TransformationMatrix, Underline,
};
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

thread_local! {
    static CREATED: RefCell<WindowPolicy> = RefCell::default();
}

/// GPUI creates the platform renderer and then builds the root view in one
/// synchronous window update. Each root can opt its own renderer in.
#[derive(Clone, Default)]
pub struct WindowPolicy(Option<Arc<AtomicU8>>);

impl WindowPolicy {
    const FULL: u8 = 1;
    const PARTIAL: u8 = 2;
    const AUXILIARY: u8 = 3;

    fn register() -> Self {
        let policy = Self(Some(Arc::default()));
        CREATED.set(policy.clone());
        policy
    }

    pub fn claim() -> Self {
        CREATED.take()
    }

    /// A separate window can keep its own frame without contributing to
    /// the main window's redraw counts.
    pub fn claim_auxiliary() {
        if let Some(flag) = Self::claim().0 {
            flag.store(Self::AUXILIARY, Ordering::Relaxed);
        }
    }

    pub fn enable(&self, active: bool) {
        if let Some(flag) = &self.0 {
            flag.store(if active { Self::PARTIAL } else { Self::FULL }, Ordering::Relaxed);
        }
    }

    fn mode(&self) -> u8 {
        self.0.as_ref().map_or(0, |flag| flag.load(Ordering::Relaxed))
    }

    fn enabled(&self) -> bool {
        matches!(self.mode(), Self::PARTIAL | Self::AUXILIARY)
    }

    fn traced(&self) -> bool {
        matches!(self.mode(), Self::FULL | Self::PARTIAL)
    }
}

/// A half-open rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    right: u32,
    bottom: u32,
}

impl Rect {
    pub fn screen(width: u32, height: u32) -> Self {
        Self { x: 0, y: 0, right: width, bottom: height }
    }

    pub fn width(self) -> u32 {
        self.right - self.x
    }

    pub fn height(self) -> u32 {
        self.bottom - self.y
    }

    fn area(self) -> u64 {
        u64::from(self.width()) * u64::from(self.height())
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.right && other.x < self.right && self.y < other.bottom && other.y < self.bottom
    }

    fn union(self, other: Self) -> Self {
        Self {
            x: self.x.min(other.x),
            y: self.y.min(other.y),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    // When the grid crosses a glow at its edge, keep the grid in one draw.
    // Widen it just enough to leave one short strip above or below it.
    fn split_edge(self, other: Self) -> Option<(Self, Self)> {
        let (large, small) = if self.area() > other.area() { (self, other) } else { (other, self) };
        if large.width() <= small.width() {
            return None;
        }
        let edge = if small.y < large.y && small.bottom <= large.bottom {
            Self { bottom: large.y, ..small }
        } else if small.bottom > large.bottom && small.y >= large.y {
            Self { y: large.bottom, ..small }
        } else {
            return None;
        };
        let span = large.union(small);
        Some((Self { x: span.x, right: span.right, ..large }, edge))
    }

    // Only the backends that draw into a fresh output need these copies.
    // Split around the first overlapping change and emit each surviving
    // rectangle directly. Each level consumes a cut, at most MAX_REGIONS.
    fn outside(self, changes: &[Self], copy: &mut impl FnMut(Self)) {
        let Some(i) = changes.iter().position(|&r| self.overlaps(r)) else {
            copy(self);
            return;
        };
        let cut = changes[i];
        let rest = &changes[i + 1..];
        let inner = Self { y: self.y.max(cut.y), bottom: self.bottom.min(cut.bottom), ..self };
        if self.y < inner.y {
            Self { bottom: inner.y, ..self }.outside(rest, copy);
        }
        if inner.bottom < self.bottom {
            Self { y: inner.bottom, ..self }.outside(rest, copy);
        }
        if self.x < cut.x {
            Self { right: cut.x, ..inner }.outside(rest, copy);
        }
        if self.right > cut.right {
            Self { x: cut.right, ..inner }.outside(rest, copy);
        }
    }

    fn clip(self, bounds: Bounds<ScaledPixels>) -> Option<Self> {
        let edges = [bounds.left().0, bounds.top().0, bounds.right().0, bounds.bottom().0];
        if !edges.iter().all(|v| v.is_finite()) {
            return Some(self);
        }
        let [l, t, r, b] = edges;
        if r <= l || b <= t {
            return None;
        }
        // Include the outer pixel of antialiased edges.
        let rect = Self {
            x: (l.floor() as u32).saturating_sub(1),
            y: (t.floor() as u32).saturating_sub(1),
            right: (r.ceil() as u32).saturating_add(1).min(self.right),
            bottom: (b.ceil() as u32).saturating_add(1).min(self.bottom),
        };
        (rect.x < rect.right && rect.y < rect.bottom).then_some(rect)
    }
}

/// Largest list of disjoint regions in a partial frame.
pub const MAX_REGIONS: usize = 12;

/// Scissors cannot overlap, including where two moving objects cross.
pub struct Damage {
    screen: Rect,
    pub changed: Vec<Rect>,
    packed: u8,
    fragmented: bool,
    coverage: Option<Arc<Coverage>>,
}

impl Damage {
    fn new(screen: Rect) -> Self {
        Self { screen, changed: Vec::new(), packed: 0, fragmented: false, coverage: None }
    }

    fn is_full(&self) -> bool {
        self.changed.as_slice() == [self.screen]
    }

    fn add(&mut self, bounds: Bounds<ScaledPixels>) {
        if self.is_full() {
            return;
        }
        let Some(region) = self.screen.clip(bounds) else { return };
        self.include(region);
        // A line of moving text can span many small, disjoint glyph bounds.
        // Keep the number of GPU passes bounded even when the text is large.
        if self.changed.len() > MAX_REGIONS && !self.pack_pair() {
            self.fragmented = true;
            self.changed.clear();
            self.changed.push(self.screen);
        }
    }

    fn include(&mut self, mut region: Rect) {
        // Physical glyph gaps grow with display scale. Joining nearby marks
        // costs less than submitting a complete batch for each small gap.
        let gap = (self.screen.area() / 2048).clamp(1024, 4096);
        let mut i = 0;
        while i < self.changed.len() {
            let other = self.changed[i];
            let joined = other.union(region);
            if joined == other {
                return;
            }
            let overlaps = region.overlaps(other);
            let area = region.area() + other.area();
            if overlaps
                && joined.area() > area + self.screen.area() / 96
                && let Some((main, edge)) = region.split_edge(other)
                && joined.area() > main.area() + edge.area() + self.screen.area() / 96
                && self.changed.iter().enumerate().all(|(j, r)| j == i || !r.overlaps(edge))
            {
                // The smaller strip is final. Check the wider region against
                // the other scissors again in case it now reaches a neighbour.
                self.changed[i] = edge;
                region = main;
                i = 0;
                continue;
            }
            if overlaps || joined.area() <= area + gap {
                self.changed.swap_remove(i);
                region = joined;
                i = 0;
            } else {
                i += 1;
            }
        }
        self.changed.push(region);
    }

    // Prefer a cheap merge for the latest glyph once a scroll has needed
    // many searches. The first cell of a new row may have no neighbour,
    // but we can still make room by merging cells in an earlier row.
    fn pack_pair(&mut self) -> bool {
        let mut best = None;
        let mut cost = self.screen.area() / 96;
        for (i, &a) in self.changed.iter().enumerate().rev() {
            for (j, &b) in self.changed[..i].iter().enumerate() {
                let merged = a.union(b);
                // The input rectangles are disjoint.
                let extra = merged.area() - a.area() - b.area();
                if extra <= cost {
                    best = Some((i, j, merged));
                    cost = extra;
                }
            }
            if self.packed >= 32 && best.is_some() {
                break;
            }
        }
        let Some((i, j, merged)) = best else { return false };
        self.packed = self.packed.saturating_add(1);
        self.changed.swap_remove(i);
        self.changed.swap_remove(j);
        // The gap between the pair can contain another changed rectangle.
        self.include(merged);
        true
    }

    fn limit(&self) -> Option<&'static str> {
        if self.fragmented {
            return Some("region_limit");
        }
        let pixels = self.changed.iter().map(|r| r.area()).sum::<u64>();
        // The album grid can cover more than half the window. Keep the
        // side panels and player bar intact during continuous scrolling.
        (pixels * 5 > self.screen.area() * 4).then_some("area_limit")
    }

    fn finish(self) -> Result<Self, &'static str> {
        if let Some(reason) = self.limit() {
            return Err(reason);
        }
        Ok(self)
    }
}

trait Paint: Clone {
    fn order(&self) -> u32;
    fn same(&self, other: &Self) -> bool;
    fn footprint(&self) -> Bounds<ScaledPixels>;
}

impl Paint for PaintedPath {
    fn order(&self) -> u32 {
        self.draw_order()
    }

    fn same(&self, other: &Self) -> bool {
        self.same_paint(other)
    }

    fn footprint(&self) -> Bounds<ScaledPixels> {
        self.clipped_bounds()
    }
}

fn clipped(
    b: Bounds<ScaledPixels>,
    mask: ContentMask<ScaledPixels>,
    transform: TransformationMatrix,
) -> Bounds<ScaledPixels> {
    if transform == TransformationMatrix::unit() { b.intersect(&mask.bounds) } else { mask.bounds }
}

macro_rules! compare {
    ($ty:ty, $transform:expr, $($field:ident),*) => {
        impl Paint for $ty {
            fn order(&self) -> u32 { self.order }
            fn same(&self, other: &Self) -> bool {
                self.order == other.order && self.bounds == other.bounds && self.content_mask == other.content_mask
                $(&& self.$field == other.$field)*
            }
            fn footprint(&self) -> Bounds<ScaledPixels> {
                clipped(self.bounds, self.content_mask, ($transform)(self))
            }
        }
    }
}
compare!(Quad, |_| TransformationMatrix::unit(), background, border_color, border_style, corner_radii, border_widths);
compare!(
    Shadow,
    |_| TransformationMatrix::unit(),
    blur_radius,
    corner_radii,
    color,
    shape_bounds,
    shape_corner_radii,
    inset
);
compare!(Underline, |_| TransformationMatrix::unit(), color, thickness, wavy);
compare!(PolychromeSprite, |_| TransformationMatrix::unit(), tile, grayscale, opacity, corner_radii);
compare!(MonochromeSprite, |s: &MonochromeSprite| s.transformation, tile, color, transformation);
compare!(SubpixelSprite, |s: &SubpixelSprite| s.transformation, tile, color, transformation);

// Match an unchanged run again after an insertion or deletion. Consuming
// both lists in order also handles identical overlapping glyphs correctly.
// An unrecognised edit can only add extra work, never hide changed pixels.
fn skip_to_match<T: Paint>(longer: &[T], other: &[T]) -> Option<usize> {
    let extra = longer.len().saturating_sub(other.len());
    if extra > 0 && longer[extra].same(&other[0]) {
        return Some(extra);
    }
    (1..longer.len().min(9)).find(|&n| longer[n].same(&other[0]))
}

// Each list is sorted by draw order. A line entering the lyrics and a
// letter leaving a title can change the lengths of different runs at once.
// Match their edits separately so one cannot displace the other's suffix.
fn mark_edits<T: Paint>(mut a: &[T], mut b: &[T], dirty: &mut Damage) {
    while !a.is_empty() && !b.is_empty() && !dirty.is_full() {
        let order = a[0].order().min(b[0].order());
        let (left, more_a) = a.split_at(a.iter().take_while(|v| v.order() == order).count());
        let (right, more_b) = b.split_at(b.iter().take_while(|v| v.order() == order).count());
        let suffix = left.iter().rev().zip(right.iter().rev()).take_while(|(l, r)| l.same(r)).count();
        mark_run(&left[..left.len() - suffix], &right[..right.len() - suffix], dirty);
        a = more_a;
        b = more_b;
    }
    mark_run(a, b, dirty);
}

fn mark_run<T: Paint>(mut a: &[T], mut b: &[T], dirty: &mut Damage) {
    while !a.is_empty() && !b.is_empty() && !dirty.is_full() {
        if !a[0].same(&b[0]) {
            if let Some(n) = skip_to_match(a, b) {
                for item in &a[..n] {
                    dirty.add(item.footprint());
                }
                a = &a[n..];
            } else if let Some(n) = skip_to_match(b, a) {
                for item in &b[..n] {
                    dirty.add(item.footprint());
                }
                b = &b[n..];
            } else {
                dirty.add(a[0].footprint());
                dirty.add(b[0].footprint());
            }
        }
        a = &a[1..];
        b = &b[1..];
    }
    for item in a.iter().chain(b) {
        if dirty.is_full() {
            break;
        }
        dirty.add(item.footprint());
    }
}

fn update<T: Paint>(old: &mut Vec<T>, new: &[T], dirty: &mut Damage) {
    if dirty.is_full() {
        old.clear();
        old.extend_from_slice(new);
        return;
    }
    replace_run(old, 0, old.len(), new, dirty, None);
}

// Restrict writes to the moving portion. A playhead tick usually changes
// just one pair of colours among hundreds of stationary bars.
fn replace_run<T: Paint>(
    old: &mut Vec<T>,
    start: usize,
    end: usize,
    next: &[T],
    dirty: &mut Damage,
    coverage: Option<&mut visibility::Areas>,
) {
    let before = &old[start..end];
    let prefix = before.iter().zip(next).take_while(|(a, b)| a.same(b)).count();
    if prefix == next.len() && prefix == before.len() {
        return;
    }
    let suffix = before[prefix..].iter().rev().zip(next[prefix..].iter().rev()).take_while(|(a, b)| a.same(b)).count();
    let changed = &next[prefix..next.len() - suffix];
    let (a, b) = (start + prefix, end - suffix);
    mark_edits(&old[a..b], changed, dirty);
    if let Some(bounds) = coverage {
        bounds.replace(a..b, dirty.screen, changed);
    }
    if changed.len() == b - a {
        old[a..b].clone_from_slice(changed);
    } else {
        old.splice(a..b, changed.iter().cloned());
    }
}

// The scene replaces isolated canvases in painter order. After applying
// each edit, the next unchanged prefix has the same length in both lists.
fn update_canvases<T: Paint>(
    old: &mut Vec<T>,
    new: &[T],
    edits: &[std::ops::Range<u32>],
    dirty: &mut Damage,
    mut coverage: Option<&mut visibility::Areas>,
) {
    for edit in edits {
        let start = new.partition_point(|item| item.order() < edit.start);
        debug_assert_eq!(start, old.partition_point(|item| item.order() < edit.start));
        let end = start + old[start..].partition_point(|item| item.order() < edit.end);
        let count = new[start..].partition_point(|item| item.order() < edit.end);
        if start != end || count != 0 {
            replace_run(old, start, end, &new[start..start + count], dirty, coverage.as_deref_mut());
        }
    }
    debug_assert_eq!(old.len(), new.len());
}

/// The last submitted primitives for one swapchain. Texture data stays on the GPU.
struct Tracker {
    policy: WindowPolicy,
    screen: Option<Rect>,
    revision: u64,
    coverage: Arc<Coverage>,
    quads: Vec<Quad>,
    shadows: Vec<Shadow>,
    underlines: Vec<Underline>,
    monochrome_sprites: Vec<MonochromeSprite>,
    subpixel_sprites: Vec<SubpixelSprite>,
    polychrome_sprites: Vec<PolychromeSprite>,
    paths: Vec<PaintedPath>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            policy: WindowPolicy::register(),
            screen: None,
            revision: 0,
            coverage: Arc::default(),
            quads: Vec::new(),
            shadows: Vec::new(),
            underlines: Vec::new(),
            monochrome_sprites: Vec::new(),
            subpixel_sprites: Vec::new(),
            polychrome_sprites: Vec::new(),
            paths: Vec::new(),
        }
    }
}

impl Tracker {
    fn reset(&mut self) {
        self.screen = None;
        self.revision = 0;
        self.paths.clear();
    }

    /// Report why a full draw is needed, even when we can keep a baseline for the next frame.
    fn diff(
        &mut self,
        screen: Rect,
        scene: &Scene,
        uploads: Option<&[atlas::Edit]>,
        mut probe: Option<&mut measure::Probe>,
    ) -> Result<Damage, &'static str> {
        if !self.policy.enabled() {
            self.reset();
            return Err("disabled");
        }
        if !scene.surfaces.is_empty()
            || !scene.native_views.is_empty()
            || screen.area() == 0
            || screen.area() > 16 * 1024 * 1024
        {
            self.reset();
            return Err("unsupported");
        }
        let mut dirty = Damage::new(screen);
        let first = self.screen.replace(screen) != Some(screen);
        if first {
            self.coverage = Arc::default();
        }
        if first || uploads.is_none() {
            dirty.changed.push(screen);
            probe = None;
        }
        let previous = std::mem::replace(&mut self.revision, scene.paint_revision());
        let edits = scene.canvas_edits_since(previous);
        let reuse = edits.is_some() && self.coverage.revision == previous && !first;
        let mut bounds = reuse.then(|| Arc::make_mut(&mut self.coverage));
        macro_rules! track {
            ($($list:ident),*) => { $(
                if let Some(edits) = edits {
                    update_canvases(&mut self.$list, &scene.$list, edits, &mut dirty, bounds.as_mut().map(|c| &mut c.$list));
                } else {
                    update(&mut self.$list, &scene.$list, &mut dirty);
                }
                if let Some(probe) = &mut probe {
                    probe.observe(&dirty, stringify!($list));
                }
            )* };
        }
        // Include moving covers first. Their bounds can absorb rows of
        // labels before the separate glyphs exhaust the scissor budget.
        track!(polychrome_sprites, shadows, quads, underlines, monochrome_sprites, subpixel_sprites);
        if let Some(edits) = edits {
            update_canvases(&mut self.paths, &scene.paths, edits, &mut dirty, None);
        } else {
            update(&mut self.paths, &scene.paths, &mut dirty);
        }
        if first {
            Err("new_frame")
        } else if let Some(uploads) = uploads {
            if let Some(probe) = &mut probe {
                probe.observe(&dirty, "paths");
            }
            atlas::mark_uploads(&mut dirty, scene, uploads);
            if let Some(probe) = probe {
                probe.observe(&dirty, "atlas_uploads");
            }
            let mut damage = dirty.finish()?;
            if self.revision != 0 {
                let coverage = Arc::make_mut(&mut self.coverage);
                if !reuse {
                    coverage.rebuild(screen, scene);
                }
                coverage.revision = self.revision;
                damage.coverage = Some(self.coverage.clone());
            }
            Ok(damage)
        } else {
            Err("atlas")
        }
    }
}
