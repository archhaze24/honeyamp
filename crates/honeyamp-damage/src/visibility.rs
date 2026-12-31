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
    pub(super) quads: Vec<Rect>,
    pub(super) shadows: Vec<Rect>,
    pub(super) underlines: Vec<Rect>,
    pub(super) monochrome_sprites: Vec<Rect>,
    pub(super) subpixel_sprites: Vec<Rect>,
    pub(super) polychrome_sprites: Vec<Rect>,
}

impl Coverage {
    pub(super) fn bounds<T: Paint>(screen: Rect, item: &T) -> Rect {
        screen.clip(item.footprint()).unwrap_or(Rect::screen(0, 0))
    }

    pub(super) fn rebuild(&mut self, screen: Rect, scene: &Scene) {
        macro_rules! index {
            ($($list:ident),*) => { $(
                self.$list.clear();
                self.$list.extend(scene.$list.iter().map(|item| Self::bounds(screen, item)));
            )* };
        }
        index!(shadows, quads, underlines, monochrome_sprites, subpixel_sprites, polychrome_sprites);
    }
}

impl Damage {
    /// Keep the original geometry, depth order, masks and atlas coordinates.
    /// The backend scissors draws to the changed regions without rescaling them.
    pub fn visible(&self, scene: &Scene) -> Scene {
        let mut visible = Scene::default();
        if self.changed.is_empty() {
            return visible;
        }
        let coverage = self.coverage.as_deref().filter(|c| c.revision == scene.paint_revision());
        macro_rules! copy {
            ($($list:ident),*) => { $(
                if let Some(c) = coverage {
                    debug_assert_eq!(c.$list.len(), scene.$list.len());
                    for (i,&area) in c.$list.iter().enumerate() {
                        if self.changed.iter().any(|r| r.overlaps(area)) {
                            visible.$list.push(scene.$list[i]);
                        }
                    }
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
        visible
    }
}

impl Rect {
    // The buffer contains the union of the draws needed by all scissors.
    // Avoid submitting distant glyphs and meters again for each scissor.
    fn trim<T: Paint>(self, list: &[T], range: &mut std::ops::Range<usize>) -> bool {
        let visible = |item: &T| self.touches(item.footprint());
        let Some(first) = list[range.clone()].iter().position(visible) else {
            range.end = range.start;
            return false;
        };
        range.start += first;
        range.end -= list[range.clone()].iter().rev().take_while(|item| !visible(item)).count();
        true
    }

    pub(super) fn touches(self, b: Bounds<ScaledPixels>) -> bool {
        // Preserve the outer pixel of antialiased edges, as in clip().
        !(b.left().0 >= self.right as f32 + 1.0
            || b.top().0 >= self.bottom as f32 + 1.0
            || b.right().0 <= self.x as f32 - 1.0
            || b.bottom().0 <= self.y as f32 - 1.0)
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
                if paths.iter().any(|path| self.touches(path.clipped_bounds())) {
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
        let n = scene.quads.len();
        let mut range = 0..n;
        self.trim(&scene.quads, &mut range);
        n - range.end..n - range.start
    }
}
