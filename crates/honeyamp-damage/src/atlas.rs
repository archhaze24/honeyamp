//! Each window remembers the revision of its own last frame, even when
//! it shares the atlas. A recycled texture ID can affect all its tiles.
use super::{Damage, Paint};
use gpui::{AtlasTextureId, AtlasTile, Scene};
use std::sync::Arc;

// One line of lyrics can populate several font sizes in a single frame.
pub(super) const UPLOADS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edit {
    Tile(AtlasTile),
    Texture(AtlasTextureId),
}

#[derive(Clone, Default)]
pub struct AtlasChanges {
    pub(super) revision: u64,
    recent: Arc<Vec<Edit>>,
}

impl AtlasChanges {
    /// A tile was uploaded or retired on a shared texture.
    pub fn tile_changed(&mut self, tile: AtlasTile) {
        self.record(Edit::Tile(tile));
    }

    /// The backend dropped a texture or assigned its ID to a new one.
    pub fn texture_changed(&mut self, id: AtlasTextureId) {
        self.record(Edit::Texture(id));
    }

    fn record(&mut self, edit: Edit) {
        let recent = Arc::make_mut(&mut self.recent);
        // Keep a contiguous slice for readers. Compact only after another
        // full history of writes, so insertion is amortized constant time.
        if recent.len() == 2 * UPLOADS {
            recent.drain(..UPLOADS);
        }
        recent.push(edit);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Discard every window's baseline when the backend resets its atlas.
    pub fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(UPLOADS as u64 + 1);
    }

    // Check the entire saved area, even when only a smaller patch is needed
    // this frame. Later pulses can grow back into the unused margins.
    pub(super) fn affects(&self, previous: u64, scene: &Scene) -> bool {
        let Some(edits) = self.since(previous) else { return true };
        if edits.is_empty() {
            return false;
        }
        scene
            .monochrome_sprites
            .iter()
            .map(|s| &s.tile)
            .chain(scene.subpixel_sprites.iter().map(|s| &s.tile))
            .chain(scene.polychrome_sprites.iter().map(|s| &s.tile))
            .any(|tile| edits.iter().any(|edit| touches(tile, edit)))
    }

    pub(super) fn since(&self, previous: u64) -> Option<&[Edit]> {
        let count = usize::try_from(self.revision.wrapping_sub(previous)).ok()?;
        if count > UPLOADS {
            return None;
        }
        self.recent.get(self.recent.len().checked_sub(count)?..)
    }
}

// Linear filtering can read the texel just across a tile edge or corner.
fn touches(sprite: &AtlasTile, edit: &Edit) -> bool {
    let upload = match edit {
        Edit::Texture(id) => return sprite.texture_id == *id,
        Edit::Tile(tile) => tile,
    };
    let (a, b) = (sprite.bounds, upload.bounds);
    sprite.texture_id == upload.texture_id
        && a.left() <= b.right()
        && a.top() <= b.bottom()
        && b.left() <= a.right()
        && b.top() <= a.bottom()
}

pub(super) fn mark_uploads(dirty: &mut Damage, scene: &Scene, uploads: &[Edit]) {
    if uploads.is_empty() || dirty.is_full() {
        return;
    }
    // Apart from freshly inserted sprites (covered by the scene comparison),
    // an unchanged sprite can sample a tile that has just been written.
    macro_rules! sprites {
        ($($list:ident),*) => { $(
            for sprite in &scene.$list {
                if uploads.iter().any(|edit| touches(&sprite.tile, edit)) {
                    dirty.add(sprite.footprint());
                }
            }
        )* };
    }
    sprites!(monochrome_sprites, subpixel_sprites, polychrome_sprites);
}
