//! The grid names albums by a 64-bit [`AlbumKey`]; the library by its 128-bit stable
//! key. The mapping is deterministic, so the same album has the same grid key in every
//! run and after every rescan:
//!
//! - the grid key is the first 8 bytes of the stable key's 16 bytes, read big-endian;
//! - for a key that is a hash of names (no MusicBrainz release ID), the top bit is
//!   flipped, so that the two kinds of key do not meet by construction.
//!
//! Both kinds of key are random in their first bytes (MusicBrainz IDs are random UUIDs,
//! the others hashes), so two albums of one library share a grid key with a chance of
//! about one in 10⁹ even at 100 000 albums. Should it happen, [`KeyTable`] keeps the
//! album it saw first and the other is not shown.

use std::collections::HashMap;

use honeyamp_core::catalog::Catalog;
use honeyamp_core::library::{AlbumId, AlbumKey as LibraryKey, Mbid, StableKey};
use honeyamp_ui::album_grid::AlbumKey;

/// The flag of keys that are hashes of names.
const HASHED: u64 = 1 << 63;

/// The grid key of a library album.
pub(crate) fn grid_key(key: &LibraryKey) -> AlbumKey {
    let (bytes, flag) = match key.0 {
        StableKey::Mbid(Mbid(bytes)) => (bytes, 0),
        StableKey::Hash(bytes) => (bytes, HASHED),
    };
    let mut first = [0u8; 8];
    first.copy_from_slice(&bytes[..8]);
    AlbumKey(u64::from_be_bytes(first) ^ flag)
}

/// The albums of a catalog by grid key.
#[derive(Debug, Default)]
pub(crate) struct KeyTable {
    albums: HashMap<AlbumKey, AlbumId>,
}

impl KeyTable {
    /// The table of every album of `catalog`. Returns it with the number of albums left
    /// out because their grid key was taken.
    pub(crate) fn new(catalog: &Catalog) -> (KeyTable, usize) {
        let library = catalog.library();
        let mut albums = HashMap::with_capacity(catalog.albums().len());
        let mut clashes = 0;
        for &id in catalog.albums() {
            let Some(album) = library.album(id) else { continue };
            if albums.insert(grid_key(&album.key), id).is_some_and(|earlier| earlier != id) {
                clashes += 1;
            }
        }
        (KeyTable { albums }, clashes)
    }

    /// The library album behind a grid key.
    pub(crate) fn album(&self, key: AlbumKey) -> Option<AlbumId> {
        self.albums.get(&key).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_the_first_bytes_with_the_kind_in_the_top_bit() {
        let mbid: LibraryKey = "mb:01020304-0506-0708-090a-0b0c0d0e0f10".parse().expect("valid key");
        assert_eq!(grid_key(&mbid), AlbumKey(0x0102_0304_0506_0708));
        let hashed: LibraryKey = "h:0102030405060708090a0b0c0d0e0f10".parse().expect("valid key");
        assert_eq!(grid_key(&hashed), AlbumKey(0x8102_0304_0506_0708));
        // The same album gives the same key every time.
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
