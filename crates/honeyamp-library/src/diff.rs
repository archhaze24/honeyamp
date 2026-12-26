//! What changed between two versions of the library.
//!
//! Positions shift from one [`Library`] to the next, so old and new items are matched by
//! where they are: a track by its file, an album by its folder and stable key. A file or
//! folder that was moved or renamed therefore shows up as removed and added; the stable
//! keys of both entries are equal, which lets a caller connect them.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::ids::{AlbumKey, TrackKey, fold_name};
use crate::model::{Album, AlbumId, Library, Track, TrackId, index_u32};

/// The difference between the library before and after a rescan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// New albums, as positions in the new library.
    pub albums_added: Vec<AlbumId>,
    /// Albums whose own data, cover or track list changed: `(old position, new position)`.
    pub albums_changed: Vec<(AlbumId, AlbumId)>,
    /// Albums that are gone, as positions in the old library.
    pub albums_removed: Vec<AlbumId>,
    /// New tracks, as positions in the new library.
    pub tracks_added: Vec<TrackId>,
    /// Tracks whose tags, audio file or lyrics file changed: `(old position, new position)`.
    pub tracks_changed: Vec<(TrackId, TrackId)>,
    /// Tracks that are gone, as positions in the old library.
    pub tracks_removed: Vec<TrackId>,
}

impl Changes {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.albums_added.is_empty()
            && self.albums_changed.is_empty()
            && self.albums_removed.is_empty()
            && self.tracks_added.is_empty()
            && self.tracks_changed.is_empty()
            && self.tracks_removed.is_empty()
    }
}

/// Stable keys that changed because the tags gained MusicBrainz IDs: a track or album
/// keyed by its names before a rescan is keyed by its IDs after it. Whoever keeps data
/// under the keys (plays, lyric offsets) moves it from the old key to the new one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyMoves {
    /// `(old key, new key)` of tracks.
    pub tracks: Vec<(TrackKey, TrackKey)>,
    /// `(old key, new key)` of albums.
    pub albums: Vec<(AlbumKey, AlbumKey)>,
}

impl KeyMoves {
    /// Whether no key moved.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.albums.is_empty()
    }
}

/// Whether a track's key comes from MusicBrainz IDs (as the model builds it): the
/// release-track ID, or the release and recording IDs.
fn keyed_by_ids(library: &Library, track: &Track) -> bool {
    track.release_track_mbid.is_some()
        || (track.recording_mbid.is_some() && library.album(track.album).is_some_and(|album| album.mbid.is_some()))
}

/// A split into different releases cannot assign existing plays to one of
/// them. Multiple copies of the same destination need just one move.
fn unique_destinations<K: Copy + Eq + std::hash::Hash>(moves: &mut Vec<(K, K)>) {
    let mut destinations = HashMap::new();
    for &(from, to) in moves.iter() {
        let known = destinations.entry(from).or_insert(Some(to));
        if *known != Some(to) {
            *known = None;
        }
    }
    moves.retain(|(from, to)| destinations.remove(from) == Some(Some(*to)));
}

type TrackPlace = (String, String, u16, Option<u16>, String);

/// Where a track sits by its names, to find it again after its file was renamed.
fn place_of(library: &Library, track: &Track) -> Option<TrackPlace> {
    let album = library.album(track.album)?;
    Some((fold_name(&album.artist), fold_name(&album.title), track.disc, track.number, fold_name(&track.title)))
}

impl Changes {
    /// The keys that moved from names to MusicBrainz IDs between `old` (the library these
    /// changes were made from) and `new`.
    ///
    /// A track counts when its file was keyed by names before and by IDs now; a file
    /// renamed at the same time is matched by album artist, album title, disc,
    /// track number and track title if they identify one removed track. The
    /// album moves when it gains a release ID. A key with competing destinations
    /// stays put.
    pub fn key_moves(&self, old: &Library, new: &Library) -> KeyMoves {
        let mut moves = KeyMoves::default();
        let mut pair = |old_track: &Track, new_track: &Track| {
            if old_track.key != new_track.key && !keyed_by_ids(old, old_track) && keyed_by_ids(new, new_track) {
                moves.tracks.push((old_track.key, new_track.key));
            }
            if let (Some(old_album), Some(new_album)) = (old.album(old_track.album), new.album(new_track.album))
                && old_album.mbid.is_none()
                && new_album.mbid.is_some()
                && old_album.key != new_album.key
            {
                moves.albums.push((old_album.key, new_album.key));
            }
        };
        for (old_id, new_id) in &self.tracks_changed {
            if let (Some(old_track), Some(new_track)) = (old.track(*old_id), new.track(*new_id)) {
                pair(old_track, new_track);
            }
        }
        if !self.tracks_added.is_empty() && !self.tracks_removed.is_empty() {
            // The tracks that went, by their places; a place two of them shared is no clue.
            let mut gone: HashMap<TrackPlace, Option<&Track>> = HashMap::new();
            for track in self.tracks_removed.iter().filter_map(|id| old.track(*id)) {
                if let Some(place) = place_of(old, track) {
                    gone.entry(place).and_modify(|seen| *seen = None).or_insert(Some(track));
                }
            }
            for new_track in self.tracks_added.iter().filter_map(|id| new.track(*id)) {
                if let Some(Some(old_track)) = place_of(new, new_track).and_then(|place| gone.get(&place)) {
                    pair(old_track, new_track);
                }
            }
        }
        unique_destinations(&mut moves.tracks);
        unique_destinations(&mut moves.albums);
        moves
    }
}

fn root_of(library: &Library, root: u32) -> &Path {
    library.roots.get(root as usize).map_or(Path::new(""), |path| path.as_path())
}

fn artist_keys<'a>(
    library: &'a Library,
    ids: &'a [crate::model::ArtistId],
) -> impl Iterator<Item = Option<crate::ids::ArtistKey>> + 'a {
    ids.iter().map(|id| library.artist(*id).map(|artist| artist.key))
}

fn genre_names<'a>(
    library: &'a Library,
    ids: &'a [crate::model::GenreId],
) -> impl Iterator<Item = Option<&'a str>> + 'a {
    ids.iter().map(|id| library.genre(*id))
}

/// Whether two tracks at the same path are the same in everything a user could notice.
/// The scanner uses `unsettled` only to decide when to read the file again.
fn same_track(old_library: &Library, old: &Track, new_library: &Library, new: &Track) -> bool {
    old.key == new.key
        && old.title == new.title
        && old.artist == new.artist
        && old.artist_sort == new.artist_sort
        && old.disc == new.disc
        && old.number == new.number
        && old.duration_ms == new.duration_ms
        && old.audio == new.audio
        && old.recording_mbid == new.recording_mbid
        && old.release_track_mbid == new.release_track_mbid
        && old.loudness == new.loudness
        && old.stamp == new.stamp
        && old.lyrics == new.lyrics
        && old.embedded_lyrics == new.embedded_lyrics
        && old.picture == new.picture
        && artist_keys(old_library, &old.artists).eq(artist_keys(new_library, &new.artists))
        && genre_names(old_library, &old.genres).eq(genre_names(new_library, &new.genres))
}

/// Whether two albums in the same folder agree in their own data (not their tracks).
fn same_album(old_library: &Library, old: &Album, new_library: &Library, new: &Album) -> bool {
    old.kind == new.kind
        && old.title == new.title
        && old.artist == new.artist
        && old.artist_sort == new.artist_sort
        && old.date == new.date
        && old.original_date == new.original_date
        && old.year == new.year
        && old.disc_count == new.disc_count
        && old.duration_ms == new.duration_ms
        && old.loudness == new.loudness
        && old.cover == new.cover
        && old.mbid == new.mbid
        && old.release_group_mbid == new.release_group_mbid
        && old.artist_mbids == new.artist_mbids
        && old.track_count == new.track_count
        && artist_keys(old_library, &old.artists).eq(artist_keys(new_library, &new.artists))
        && genre_names(old_library, &old.genres).eq(genre_names(new_library, &new.genres))
}

/// Compares two versions of the library.
pub(crate) fn diff(old: &Library, new: &Library) -> Changes {
    let mut changes = Changes::default();

    // Tracks, matched by root path, folder and file name.
    let mut old_tracks: HashMap<(&Path, &str, &str), u32> = HashMap::with_capacity(old.tracks.len());
    for (position, track) in old.tracks.iter().enumerate() {
        if let Some(album) = old.album(track.album) {
            let location = (root_of(old, album.root), album.dir.as_str(), track.file_name.as_str());
            old_tracks.insert(location, index_u32(position));
        }
    }
    // Albums that had a track added, changed or removed, by position in the new library.
    let mut touched_new: HashSet<u32> = HashSet::new();
    let mut touched_old: HashSet<u32> = HashSet::new();
    for (position, track) in new.tracks.iter().enumerate() {
        let Some(album) = new.album(track.album) else { continue };
        let location = (root_of(new, album.root), album.dir.as_str(), track.file_name.as_str());
        let position = index_u32(position);
        match old_tracks.remove(&location) {
            None => {
                changes.tracks_added.push(TrackId(position));
                touched_new.insert(track.album.0);
            }
            Some(old_position) => {
                let same = old
                    .tracks
                    .get(old_position as usize)
                    .is_some_and(|old_track| same_track(old, old_track, new, track));
                if !same {
                    changes.tracks_changed.push((TrackId(old_position), TrackId(position)));
                    touched_new.insert(track.album.0);
                }
            }
        }
    }
    for old_position in old_tracks.into_values() {
        changes.tracks_removed.push(TrackId(old_position));
        if let Some(track) = old.tracks.get(old_position as usize) {
            touched_old.insert(track.album.0);
        }
    }
    changes.tracks_removed.sort();

    // Albums, matched by root path, folder and stable key.
    let mut old_albums: HashMap<(&Path, &str, AlbumKey), u32> = HashMap::with_capacity(old.albums.len());
    for (position, album) in old.albums.iter().enumerate() {
        old_albums.entry((root_of(old, album.root), album.dir.as_str(), album.key)).or_insert(index_u32(position));
    }
    for (position, album) in new.albums.iter().enumerate() {
        let position = index_u32(position);
        match old_albums.remove(&(root_of(new, album.root), album.dir.as_str(), album.key)) {
            None => changes.albums_added.push(AlbumId(position)),
            Some(old_position) => {
                // The notes count too: an album elsewhere can make an artist name
                // ambiguous without changing anything in this folder.
                let same = !touched_new.contains(&position)
                    && !touched_old.contains(&old_position)
                    && old
                        .albums
                        .get(old_position as usize)
                        .is_some_and(|old_album| same_album(old, old_album, new, album))
                    && old.album_notes(AlbumId(old_position)) == new.album_notes(AlbumId(position));
                if !same {
                    changes.albums_changed.push((AlbumId(old_position), AlbumId(position)));
                }
            }
        }
    }
    changes.albums_removed = old_albums.into_values().map(AlbumId).collect();
    changes.albums_removed.sort();
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::tests::{build, record};
    use crate::model::EmbeddedLyrics;

    #[test]
    fn embedded_lyrics_can_change_without_a_new_file_stamp() {
        let old = build(vec![record("Artist/Album", "Song.opus", |_| {})]);
        let mut new = old.clone();
        new.tracks[0].embedded_lyrics = EmbeddedLyrics::Synced;
        let changes = diff(&old, &new);
        assert_eq!(changes.tracks_changed, [(TrackId(0), TrackId(0))]);
        assert_eq!(changes.albums_changed, [(AlbumId(0), AlbumId(0))]);
    }
}
