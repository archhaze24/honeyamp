//! The grid uses a 64-bit hash of the full library key, including its kind.
//! Different MusicBrainz release IDs can share the same first eight bytes.
//! Saved selections use the library key, so grid keys can change between builds.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::SharedString;
use honeyamp_core::catalog::Catalog;
use honeyamp_core::library::{AlbumId, AlbumKey as LibraryKey};
use honeyamp_ui::album_grid::AlbumKey;

/// The grid key of a library album.
pub(crate) fn grid_key(key: &LibraryKey) -> AlbumKey {
    let mut hasher = DefaultHasher::new();
    "album".hash(&mut hasher);
    key.hash(&mut hasher);
    AlbumKey(hasher.finish())
}

#[derive(Debug, Clone)]
pub(super) struct Tile {
    pub key: AlbumKey,
    pub first: AlbumId,
    pub caption: OnceCell<(SharedString, SharedString)>,
}

/// The albums of a catalog by grid key.
#[derive(Debug, Default)]
pub(crate) struct KeyTable {
    albums: HashMap<AlbumKey, AlbumId>,
    by_id: Vec<Option<Tile>>,
}

impl KeyTable {
    /// Keep the first album for each grid key and count any collisions.
    pub(crate) fn new(catalog: &Catalog) -> (KeyTable, usize) {
        let library = catalog.library();
        let mut albums = HashMap::with_capacity(catalog.albums().len());
        let mut by_id = vec![None; library.albums.len()];
        let mut clashes = 0;
        for &id in catalog.albums() {
            let Some(album) = library.album(id) else { continue };
            let key = grid_key(&album.key);
            let first = *albums.entry(key).or_insert(id);
            by_id[id.index()] = Some(Tile { key, first, caption: OnceCell::new() });
            if first != id {
                clashes += 1;
            }
        }
        (KeyTable { albums, by_id }, clashes)
    }

    /// The grid key and its first album, shared by every collision.
    pub(super) fn tile(&self, id: AlbumId) -> Option<&Tile> {
        self.by_id.get(id.index())?.as_ref()
    }

    /// The library album behind a grid key.
    pub(crate) fn album(&self, key: AlbumKey) -> Option<AlbumId> {
        self.albums.get(&key).copied()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn releases_that_differ_only_in_the_last_byte_get_distinct_grid_keys() {
        let mut keys = HashSet::new();
        for suffix in 1..=128 {
            let key: LibraryKey = format!("mb:90000000-0000-4000-8000-{suffix:012x}").parse().expect("valid key");
            assert!(keys.insert(grid_key(&key)), "duplicate grid key for {key}");
        }
    }

    #[test]
    fn the_grid_key_also_depends_on_the_first_byte_and_the_key_kind() {
        let mbid: LibraryKey = "mb:01020304-0506-0708-090a-0b0c0d0e0f10".parse().expect("valid key");
        let other: LibraryKey = "mb:11020304-0506-0708-090a-0b0c0d0e0f10".parse().expect("valid key");
        let hashed: LibraryKey = "h:0102030405060708090a0b0c0d0e0f10".parse().expect("valid key");
        assert_ne!(grid_key(&mbid), grid_key(&other));
        assert_ne!(grid_key(&mbid), grid_key(&hashed));
    }

    #[test]
    fn matching_names_keep_the_same_grid_key() {
        assert_eq!(
            grid_key(&LibraryKey::from_names("Artist", "Album")),
            grid_key(&LibraryKey::from_names("artist", "album"))
        );
        assert_ne!(
            grid_key(&LibraryKey::from_names("Artist", "Album")),
            grid_key(&LibraryKey::from_names("Artist", "Other"))
        );
    }
}
