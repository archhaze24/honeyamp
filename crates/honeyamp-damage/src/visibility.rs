//! Keep only draws that cover changed pixels. The three backends share
//! the same per-frame selection and per-scissor buffer ranges.

use super::{Damage, Paint, Rect};
use gpui::{Bounds, ScaledPixels, Scene};

// The rectangles are much smaller than the instance buffers. Cache their
// device-pixel edges while the scene stays in place. A layout pass gives
// it a new revision, even if its primitive counts have not changed.
#[derive(Clone, Default)]
pub(super) struct Coverage {
    pub(super) revision: u64,
    pub(super) quads: Areas,
    pub(super) shadows: Areas,
    pub(super) underlines: Areas,
    pub(super) monochrome_sprites: Areas,
    pub(super) subpixel_sprites: Areas,
    pub(super) polychrome_sprites: Areas,
}

// Paint order places adjacent glyphs and waveform bars together. A small
// update can reject a whole run by testing its enclosing rectangle first.
const RUN: usize = 16;

#[derive(Clone, Default)]
pub(super) struct Areas {
    pub(super) items: Vec<Rect>,
    runs: Vec<Rect>,
}

impl Areas {
    pub(super) fn replace<T: Paint>(&mut self, range: std::ops::Range<usize>, screen: Rect, items: &[T]) {
        let start = range.start / RUN;
        let end = range.start + items.len();
        let same_len = range.len() == items.len();
        self.items.splice(range, items.iter().map(|item| Coverage::bounds(screen, item)));
        // Inserting or removing items can move every later run boundary.
        let stop = if same_len { end } else { self.items.len() }.div_ceil(RUN);
        self.runs.resize(self.items.len().div_ceil(RUN), Rect::screen(0, 0));
        for (area, run) in self.runs[start..stop].iter_mut().zip(self.items[start * RUN..].chunks(RUN)) {
            *area = run.iter().copied().reduce(Rect::union).unwrap();
        }
    }

    fn copy<T: Copy>(&self, changed: &[Rect], items: &[T], out: &mut Vec<T>) {
        debug_assert_eq!(items.len(), self.items.len());
        let visible = |area| changed.iter().any(|r| r.overlaps(area));
        for (i, &area) in self.runs.iter().enumerate() {
            if visible(area) {
                let start = i * RUN;
                for (offset, &b) in self.items[start..].iter().take(RUN).enumerate() {
                    if visible(b) {
                        out.push(items[start + offset]);
                    }
                }
            }
        }
    }
}

impl Coverage {
    pub(super) fn bounds<T: Paint>(screen: Rect, item: &T) -> Rect {
        screen.clip(item.footprint()).unwrap_or(Rect::screen(0, 0))
    }

    pub(super) fn rebuild(&mut self, screen: Rect, scene: &Scene) {
        macro_rules! index {
            ($($list:ident),*) => { $(
                self.$list.replace(0..self.$list.items.len(), screen, &scene.$list);
            )* };
        }
        index!(shadows, quads, underlines, monochrome_sprites, subpixel_sprites, polychrome_sprites);
    }
}

impl Damage {
    /// Draw only the instances that intersect the damage. Each renderer uploads
    /// the selected instances before returning, so it can reuse the storage
    /// on the next frame, even when a different window draws next.
    pub fn with_visible<R>(scene: &Scene, damage: Option<&Self>, draw: impl FnOnce(&Scene) -> R) -> R {
        let Some(damage) = damage else {
            return draw(scene);
        };
        thread_local! {
            static SPARE: std::cell::Cell<Option<Box<Scene>>> = const { std::cell::Cell::new(None) };
        }
        let mut visible = SPARE.take().unwrap_or_default();
        damage.select(scene, &mut visible);
        let result = draw(&visible);

        // Drop references to the previous frame. Do not retain oversized lists
        // after scrolling through a large view.
        visible.clear();
        let capacity = visible.quads.capacity()
            + visible.shadows.capacity()
            + visible.paths.capacity()
            + visible.underlines.capacity()
            + visible.monochrome_sprites.capacity()
            + visible.subpixel_sprites.capacity()
            + visible.polychrome_sprites.capacity();
        if capacity <= 4096 {
            SPARE.set(Some(visible));
        }
        result
    }

    /// Keep the original geometry, depth order, masks and atlas coordinates.
    /// The backend scissors draws to the changed regions without rescaling them.
    pub(super) fn select(&self, scene: &Scene, visible: &mut Scene) {
        if self.changed.is_empty() {
            return;
        }
        let coverage = self.coverage.as_deref().filter(|c| c.revision == scene.paint_revision());
        macro_rules! copy {
            ($($list:ident),*) => { $(
                if let Some(c) = coverage {
                    c.$list.copy(&self.changed, &scene.$list, &mut visible.$list);
                } else {
                    visible.$list.extend(scene.$list.iter().filter(|item| {
                        self.screen.clip(item.footprint()).is_some_and(|b| self.changed.iter().any(|r| r.overlaps(b)))
                    }).copied());
                }
            )* };
        }
        copy!(shadows, quads, underlines, monochrome_sprites, subpixel_sprites, polychrome_sprites);
        visible.paths.extend(
            scene
                .paths
                .iter()
                .filter(|path| {
                    let b = path.clipped_bounds();
                    self.changed.iter().any(|r| r.touches(b))
                })
                .cloned(),
        );
    }
}

/// The opaque pass and each scissor start with the full depth range.
/// Subsequent batches only read depth, so equal ranges can share a viewport.
pub struct BatchDepth {
    scale: f32,
    range: (f32, f32),
    empty: bool,
}

impl BatchDepth {
    pub fn new(scale: f32, opaque: &std::ops::Range<usize>) -> Self {
        Self { scale, range: (0., 1.), empty: opaque.is_empty() }
    }

    /// Return a new viewport range only when the previous one no longer fits.
    #[inline]
    pub fn change(&mut self, batch: &gpui::PrimitiveBatch, cursor: u32) -> Option<(f32, f32)> {
        let next = if self.empty {
            // No opaque draws wrote depth here. A fixed positive depth passes
            // the Greater test against zero for every remaining primitive.
            (1., 1.)
        } else if matches!(batch, gpui::PrimitiveBatch::Quads(_)) {
            // Only quads assign per-instance depths in the vertex shader.
            (0., 1.)
        } else {
            let depth = gpui::quad_depth(cursor, self.scale);
            (depth, depth)
        };
        if self.range == next {
            return None;
        }
        self.range = next;
        Some(next)
    }
}

impl Rect {
    pub(super) fn touches(self, b: Bounds<ScaledPixels>) -> bool {
        // Preserve the outer pixel of antialiased edges, as in clip().
        !(b.left().0 >= self.right as f32 + 1.0
            || b.top().0 >= self.bottom as f32 + 1.0
            || b.right().0 <= self.x as f32 - 1.0
            || b.bottom().0 <= self.y as f32 - 1.0)
    }

    pub fn trim_batch(
        self,
        scene: &Scene,
        batch: &mut gpui::PrimitiveBatch,
        quads: &mut u32,
        tiles: &mut usize,
    ) -> bool {
        Region::all(self).trim_batch(scene, batch, quads, tiles)
    }

    pub fn opaque_instances(self, scene: &Scene) -> std::ops::Range<usize> {
        Region::all(self).opaque_instances(scene)
    }
}

/// A scissor can be split at a draw order to save the pixels behind a moving shadow.
#[derive(Clone, Copy)]
pub struct Region {
    rect: Rect,
    first: u32,
    end: Option<u32>,
}

impl Region {
    /// The saved color replaces the usual clear in the foreground pass.
    pub fn clears_color(self) -> bool {
        self.first == 0
    }

    pub(super) fn all(rect: Rect) -> Self {
        Self { rect, first: 0, end: None }
    }

    pub(super) fn before(rect: Rect, order: u32) -> Self {
        Self { rect, first: 0, end: Some(order) }
    }

    pub(super) fn from_order(rect: Rect, order: u32) -> Self {
        Self { rect, first: order, end: None }
    }

    fn includes(&self, order: u32) -> bool {
        order >= self.first && self.end.is_none_or(|end| order < end)
    }

    // The buffer contains the union of the draws needed by all scissors.
    // Avoid submitting distant glyphs and meters again for each scissor.
    fn trim<T: Paint>(self, list: &[T], range: &mut std::ops::Range<usize>) -> bool {
        let visible = |item: &T| self.includes(item.order()) && self.rect.touches(item.footprint());
        let Some(first) = list[range.clone()].iter().position(visible) else {
            range.end = range.start;
            return false;
        };
        range.start += first;
        range.end -= list[range.clone()].iter().rev().take_while(|item| !visible(item)).count();
        true
    }

    /// Keep offsets in the original buffers, including the depth of skipped
    /// quads and the tiles occupied by paths outside this scissor.
    pub fn trim_batch(
        self,
        scene: &Scene,
        batch: &mut gpui::PrimitiveBatch,
        quads: &mut u32,
        tiles: &mut usize,
    ) -> bool {
        use gpui::PrimitiveBatch::*;
        match batch {
            Quads(range) => {
                let total = range.len();
                let draw = self.trim(&scene.quads, range);
                *quads += (total - range.len()) as u32;
                draw
            }
            Shadows(range) => self.trim(&scene.shadows, range),
            Underlines(range) => self.trim(&scene.underlines, range),
            MonochromeSprites { range, .. } => self.trim(&scene.monochrome_sprites, range),
            SubpixelSprites { range, .. } => self.trim(&scene.subpixel_sprites, range),
            PolychromeSprites { range, .. } => self.trim(&scene.polychrome_sprites, range),
            Paths(range) => {
                let paths = &scene.paths[range.clone()];
                let prefix = if self.first == 0 { 0 } else { paths.partition_point(|p| p.draw_order() < self.first) };
                let end = self.end.map_or(paths.len(), |end| paths.partition_point(|p| p.draw_order() < end));
                if paths[prefix..end].iter().any(|path| self.rect.touches(path.clipped_bounds())) {
                    // Once the upper limit cuts a batch, all later batches
                    // are above it too. Preserve offsets for the skipped prefix.
                    *tiles += paths[..prefix].iter().map(gpui::PaintedPath::tile_count).sum::<usize>();
                    range.end = range.start + end;
                    range.start += prefix;
                    true
                } else {
                    *tiles += paths.iter().map(gpui::PaintedPath::tile_count).sum::<usize>();
                    false
                }
            }
            NativeViews(_) | Surfaces(_) => true,
        }
    }

    /// The opaque pass reads the quad buffer in reverse order.
    pub fn opaque_instances(self, scene: &Scene) -> std::ops::Range<usize> {
        // Match is_opaque_rectangle in the three vertex shaders. Small
        // updates often contain only glyphs and rounded or translucent
        // quads, so no geometry survives this pass.
        let visible = |quad: &gpui::Quad| {
            self.includes(quad.order)
                && quad.background.as_solid().is_some_and(|color| color.a >= 1.0)
                && quad.corner_radii == Default::default()
                && quad.border_widths == Default::default()
                && self.rect.touches(quad.footprint())
        };
        let mut indices = scene.quads.iter().rev().enumerate().filter_map(|(i, q)| visible(q).then_some(i));
        let Some(first) = indices.next() else {
            return 0..0;
        };
        first..indices.next_back().unwrap_or(first) + 1
    }
}
