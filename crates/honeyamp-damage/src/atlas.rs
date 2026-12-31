//! An upload changes only one tile in an existing atlas texture. Each window
//! remembers the revision of its own last frame, even when it shares the atlas.
use super::{Damage, Paint};
use gpui::{AtlasTile, Scene};

const UPLOADS: usize = 8;

#[derive(Clone, Copy, Default)]
pub struct AtlasChanges {
    pub(super) revision: u64,
    recent: [Option<AtlasTile>; UPLOADS],
}

impl AtlasChanges {
    /// Record the physical texels written by a successful upload.
    pub fn inserted(&mut self, tile: AtlasTile) {
        self.recent.rotate_right(1);
        self.recent[0] = Some(tile);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Retired tiles, reused texture IDs and device resets need a new baseline.
    pub fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(UPLOADS as u64 + 1);
    }

    pub(super) fn since(&self, previous: u64) -> Option<&[Option<AtlasTile>]> {
        let count = usize::try_from(self.revision.wrapping_sub(previous)).ok()?;
        self.recent.get(..count)
    }
}

// Linear filtering can read the texel just across a tile edge or corner.
fn touches(sprite: &AtlasTile, upload: &AtlasTile) -> bool {
    let (a, b) = (sprite.bounds, upload.bounds);
    sprite.texture_id == upload.texture_id
        && a.left() <= b.right()
        && a.top() <= b.bottom()
        && b.left() <= a.right()
        && b.top() <= a.bottom()
}

pub(super) fn mark_uploads(dirty: &mut Damage, scene: &Scene, uploads: &[Option<AtlasTile>]) {
    if uploads.is_empty() || dirty.is_full() {
        return;
    }
    // Apart from freshly inserted sprites (covered by the scene comparison),
    // an unchanged sprite can sample a tile that has just been written.
    macro_rules! sprites {
        ($($list:ident),*) => { $(
            for sprite in &scene.$list {
                if uploads.iter().flatten().any(|tile| touches(&sprite.tile, tile)) {
                    dirty.add(sprite.footprint());
                }
            }
        )* };
    }
    sprites!(monochrome_sprites, subpixel_sprites, polychrome_sprites);
}
