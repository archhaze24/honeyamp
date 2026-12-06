//! The library as the player uses it: one copy of every album.
//!
//! A library can hold the same album more than once: the FLAC masters in one root and the
//! Opus copies in another share their stable keys. The player shows, plays and indexes
//! each album once, and picks the copy deterministically: **the copy in the root listed
//! first** (the order of `roots` in the config file), and within one root the copy whose
//! folder sorts first. Reordering the roots therefore chooses which copy plays.
//!
//! The catalog is built once per [`Library`] value, off the interface thread; lookups by
//! stable key are hash lookups.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use honeyamp_library::{Album, AlbumId, AlbumKey, ArtistKey, Library, Track, TrackId, TrackKey};

use crate::queue;

/// One copy of every album of a library, with lookups by stable key.
#[derive(Debug)]
pub struct Catalog {
    library: Arc<Library>,
    /// The chosen copies, in library order.
    albums: Vec<AlbumId>,
    album_by_key: HashMap<AlbumKey, AlbumId>,
    track_by_key: HashMap<TrackKey, TrackId>,
}

impl Catalog {
    /// Chooses one copy of every album of `library`.
    pub fn new(library: Arc<Library>) -> Catalog {
        let mut album_by_key: HashMap<AlbumKey, AlbumId> = HashMap::with_capacity(library.albums.len());
        for (position, album) in library.albums.iter().enumerate() {
            let id = AlbumId(u32::try_from(position).unwrap_or(u32::MAX));
            match album_by_key.entry(album.key) {
                Entry::Vacant(slot) => {
                    slot.insert(id);
                }
                Entry::Occupied(mut slot) => {
                    let current = library.album(*slot.get());
                    if current.is_some_and(|current| preferred(album, current)) {
                        slot.insert(id);
                    }
                }
            }
        }
        let mut albums: Vec<AlbumId> = album_by_key.values().copied().collect();
        albums.sort_unstable();
        let mut track_by_key = HashMap::with_capacity(library.tracks.len());
        for &album in &albums {
            for track in library.album(album).map(Album::track_ids).into_iter().flatten() {
                if let Some(key) = library.track(track).map(|t| t.key) {
                    track_by_key.entry(key).or_insert(track);
                }
            }
        }
        Catalog { library, albums, album_by_key, track_by_key }
    }

    /// The library the catalog was built from. Ids handed out by the catalog index it.
    pub fn library(&self) -> &Arc<Library> {
        &self.library
    }

    /// The chosen copy of every album, in library order.
    pub fn albums(&self) -> &[AlbumId] {
        &self.albums
    }

    /// The chosen copy of the album with this key.
    pub fn album(&self, key: AlbumKey) -> Option<AlbumId> {
        self.album_by_key.get(&key).copied()
    }

    /// The track with this key in the chosen copy of its album.
    pub fn track(&self, key: TrackKey) -> Option<TrackId> {
        self.track_by_key.get(&key).copied()
    }

    /// The track for a key in its text form, as the queue and the user data hold it.
    pub fn track_by_text(&self, key: &str) -> Option<(TrackId, &Track)> {
        let id = self.track(key.parse().ok()?)?;
        Some((id, self.library.track(id)?))
    }

    /// The chosen copies of the albums of an artist as album artist, oldest first; for an
    /// artist without albums of their own, the albums they appear on.
    pub fn artist_albums(&self, key: ArtistKey) -> Vec<AlbumId> {
        let library = &self.library;
        let Some(artist) = library.artist_by_key(key).and_then(|id| library.artist(id)) else {
            return Vec::new();
        };
        let own = if artist.albums.is_empty() { &artist.appears_on } else { &artist.albums };
        let mut albums: Vec<AlbumId> = own.iter().filter_map(|&id| self.album(library.album(id)?.key)).collect();
        albums.sort_unstable_by_key(|&id| (library.album(id).map(|album| album.year), id));
        albums.dedup();
        albums
    }

    /// The tracks of an album as the queue holds them, in playing order.
    pub fn queue_tracks(&self, album: AlbumId) -> Vec<queue::Track> {
        self.library
            .album(album)
            .map(Album::track_ids)
            .into_iter()
            .flatten()
            .filter_map(|id| self.queue_track(id))
            .collect()
    }

    /// A track as the queue holds it.
    pub fn queue_track(&self, id: TrackId) -> Option<queue::Track> {
        let track = self.library.track(id)?;
        let album = self.library.album(track.album)?;
        Some(queue::Track {
            key: track.key.to_string(),
            album_key: album.key.to_string(),
            path: self.library.track_path(id)?,
        })
    }
}

/// Whether `candidate` is the better copy of an album than `current`: an earlier root,
/// then a folder that sorts first.
fn preferred(candidate: &Album, current: &Album) -> bool {
    (candidate.root, &candidate.dir) < (current.root, &current.dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_library() {
        let catalog = Catalog::new(Arc::new(Library::default()));
        assert!(catalog.albums().is_empty());
        assert_eq!(catalog.track_by_text("h:00"), None);
        assert_eq!(catalog.track_by_text("not a key"), None);
    }
}
