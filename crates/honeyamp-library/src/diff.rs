//! What changed between two versions of the library.
//!
//! Positions shift from one [`Library`] to the next, so old and new items are matched by
//! where they are: a track by its file, an album by its folder and stable key. A file or
//! folder that was moved or renamed therefore shows up as removed and added; the stable
//! keys of both entries are equal, which lets a caller connect them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ids::{AlbumKey, TrackKey, fold_name};
use crate::model::{Album, AlbumId, Codec, Library, Track, TrackId, index_u32};
use crate::versions::{keyed_by_ids, samples};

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
    /// An older index could give several FLAC masters the same key. When
    /// reading their checksums for the first time, keep each queued file
    /// under its new key. The shared key still owns the listening history.
    fn first_flac_splits(&self, old: &Library, new: &Library) -> HashMap<PathBuf, (TrackKey, TrackKey)> {
        let mut splits = HashMap::new();
        // The diff already matched the full path. The file stamp must also
        // agree, and only the checksum may account for the new key.
        for &(from, to) in &self.tracks_changed {
            if let (Some(before), Some(after)) = (old.track(from), new.track(to))
                && before.key != after.key
                && before.unsettled
                && before.audio.codec == Codec::Flac
                && before.flac_signature.is_none()
                && before.stamp == after.stamp
                && let Some(audio) = samples(after)
                && audio.master_key(before.key) == after.key
                && let Some(path) = new.track_path(to)
            {
                splits.insert(path, (before.key, after.key));
            }
        }
        splits
    }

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

impl Library {
    /// Recover a queue saved before FLAC masters had separate keys. A restored
    /// profile may have no matching index to diff. Only accept the exact saved
    /// path and a key derived from the old key and this file's samples.
    pub fn legacy_flac_splits<'a>(
        &self,
        files: impl Iterator<Item = (&'a Path, TrackKey)>,
    ) -> HashMap<PathBuf, (TrackKey, TrackKey)> {
        let wanted: HashMap<_, _> = files.collect();
        let mut splits = HashMap::new();
        if wanted.is_empty() {
            return splits;
        }
        for (index, track) in self.tracks.iter().enumerate() {
            if let Some(audio) = samples(track)
                && !keyed_by_ids(&self.albums, track)
                && let Some(path) = self.track_path(TrackId(index_u32(index)))
                && let Some(&old) = wanted.get(path.as_path())
                && old != track.key
                && audio.master_key(old) == track.key
            {
                splits.insert(path, (old, track.key));
            }
        }
        splits
    }
}

/// A rescan matched the same music under new keys. Move local user data
/// such as plays and lyric offsets along with the queue.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyMoves {
    /// `(old key, new key)` of tracks.
    pub tracks: Vec<(TrackKey, TrackKey)>,
    /// `(old key, new key)` of albums.
    pub albums: Vec<(AlbumKey, AlbumKey)>,
    /// Only a queued entry with this path and old key belongs to the new master.
    pub split_files: HashMap<PathBuf, (TrackKey, TrackKey)>,
}

impl KeyMoves {
    /// Whether no key moved.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.albums.is_empty() && self.split_files.is_empty()
    }
}

/// Move only one-to-one pairs. Never move a key that is still in use, or
/// overwrite an existing track's history when two names happen to converge.
fn unambiguous<K: Copy + Eq + std::hash::Hash>(
    moves: &mut Vec<(K, K)>,
    old: impl Iterator<Item = K>,
    new: impl Iterator<Item = K>,
) {
    if moves.is_empty() {
        return;
    }
    let mut seen = HashSet::new();
    moves.retain(|pair| seen.insert(*pair));
    let mut origins = HashMap::new();
    let mut destinations = HashMap::new();
    for &(from, to) in moves.iter() {
        *origins.entry(from).or_insert(0_u32) += 1;
        *destinations.entry(to).or_insert(0_u32) += 1;
    }
    for key in old {
        destinations.remove(&key);
    }
    for key in new {
        origins.remove(&key);
    }
    moves.retain(|(from, to)| origins.get(from) == Some(&1) && destinations.get(to) == Some(&1));
}

type TrackPlace = (String, String, u16, Option<u16>, String);

fn place_of(library: &Library, track: &Track) -> Option<TrackPlace> {
    let album = library.album(track.album)?;
    Some((fold_name(&album.artist), fold_name(&album.title), track.disc, track.number, fold_name(&track.title)))
}

fn conflict<T: Eq>(before: Option<T>, after: Option<T>) -> bool {
    matches!((before, after), (Some(a), Some(b)) if a != b)
}

impl Changes {
    /// Match retagged tracks even when the file moved in the same scan.
    /// Without audio evidence, only adopt MusicBrainz IDs at the same track
    /// position and with matching names. A path alone can be reused.
    pub fn key_moves(&self, old: &Library, new: &Library) -> KeyMoves {
        let mut moves = KeyMoves { split_files: self.first_flac_splits(old, new), ..Default::default() };
        let mut pair = |before: &Track, after: &Track| {
            let (Some(a), Some(b)) = (old.album(before.album), new.album(after.album)) else { return };
            if before.key == after.key && a.key == b.key {
                return;
            }
            if conflict(a.mbid, b.mbid)
                || conflict(before.recording_mbid, after.recording_mbid)
                || conflict(before.release_track_mbid, after.release_track_mbid)
            {
                return;
            }
            let same_audio = match (samples(before), samples(after)) {
                (Some(left), Some(right)) if left != right => return,
                // Silence and short interludes can have identical samples on
                // unrelated releases. Require some of the old tags as well.
                (Some(_), Some(_)) => {
                    let album = a.key == b.key || fold_name(&a.title) == fold_name(&b.title);
                    let artist = a.key == b.key || fold_name(&a.artist) == fold_name(&b.artist);
                    let title = fold_name(&before.title) == fold_name(&after.title);
                    if [album, artist, title].into_iter().filter(|same| *same).count() < 2 {
                        return;
                    }
                    true
                }
                _ if place_of(old, before) == place_of(new, after) => false,
                _ => return,
            };
            if before.key != after.key
                && !keyed_by_ids(&old.albums, before)
                && (same_audio || keyed_by_ids(&new.albums, after))
            {
                moves.tracks.push((before.key, after.key));
            }
            if a.key != b.key && a.mbid.is_none() && (same_audio || b.mbid.is_some()) {
                moves.albums.push((a.key, b.key));
            }
        };
        for &(from, to) in &self.tracks_changed {
            if let (Some(before), Some(after)) = (old.track(from), new.track(to)) {
                pair(before, after);
            }
        }
        if !self.tracks_added.is_empty() && !self.tracks_removed.is_empty() {
            let mut locations = HashMap::new();
            let mut audio = HashMap::new();
            for track in self.tracks_removed.iter().filter_map(|id| old.track(*id)) {
                if let Some(place) = place_of(old, track) {
                    locations.entry(place).and_modify(|seen| *seen = None).or_insert(Some(track));
                }
                if let Some(key) = samples(track) {
                    audio.entry(key).and_modify(|seen| *seen = None).or_insert(Some(track));
                }
            }
            for track in self.tracks_added.iter().filter_map(|id| new.track(*id)) {
                if let Some(before) = samples(track)
                    .and_then(|key| audio.get(&key).copied().flatten())
                    .or_else(|| place_of(new, track).and_then(|place| locations.get(&place).copied().flatten()))
                {
                    pair(before, track);
                }
            }
        }
        unambiguous(&mut moves.tracks, old.tracks.iter().map(|t| t.key), new.tracks.iter().map(|t| t.key));
        unambiguous(&mut moves.albums, old.albums.iter().map(|a| a.key), new.albums.iter().map(|a| a.key));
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
        && old.flac_signature == new.flac_signature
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
    use crate::ids::Mbid;
    use crate::model::EmbeddedLyrics;

    fn flac(dir: &str, name: &str, title: &str, signature: u8) -> crate::assemble::FileRecord {
        record(dir, name, |tags| {
            tags.album = Some("Night".into());
            tags.artist = Some("Juniper".into());
            tags.title = Some(title.into());
            tags.track_number = Some(1);
            tags.audio.codec = Codec::Flac;
            tags.audio.bit_depth = Some(16);
            tags.flac_signature = (signature != 0).then_some([signature; 16]);
        })
    }

    fn moves(old: &Library, new: &Library) -> KeyMoves {
        diff(old, new).key_moves(old, new)
    }

    #[test]
    fn a_first_checksum_can_split_one_queued_file_without_moving_shared_history() {
        let pair = |a, b| build(vec![flac("A", "1.flac", "Lullaby", a), flac("B", "1.flac", "Lullaby", b)]);
        let mut old = pair(0, 0);
        for track in &mut old.tracks {
            track.unsettled = true;
        }
        let mut new = pair(1, 2);
        assert!(crate::TrackVersions::default().assign(&old, &mut new, &[]));
        let changes = diff(&old, &new);
        let moves = changes.key_moves(&old, &new);
        assert!(moves.tracks.is_empty() && moves.albums.is_empty());
        let path = new.track_path(TrackId(1)).unwrap();
        let keys = (old.tracks[1].key, new.tracks[1].key);
        assert_ne!(keys.0, keys.1);
        assert_eq!(moves.split_files, HashMap::from([(path, keys)]));

        let mut changed = new.clone();
        changed.tracks[1].stamp.changed_ns += 1;
        assert!(diff(&old, &changed).first_flac_splits(&old, &changed).is_empty());
        old.tracks[1].unsettled = false;
        assert!(changes.first_flac_splits(&old, &new).is_empty());
        old.tracks[1].unsettled = true;
        old.tracks[1].flac_signature = Some([1; 16]);
        assert!(changes.first_flac_splits(&old, &new).is_empty());
    }

    #[test]
    fn a_retag_can_also_rename_the_file_and_its_folder() {
        let old = build(vec![flac("A", "1.flac", "Lullaby", 1)]);
        for (dir, file) in [("A", "1.flac"), ("Elsewhere", "Track.flac")] {
            let new = build(vec![flac(dir, file, "Berceuse", 1)]);
            assert_eq!(moves(&old, &new).tracks, [(old.tracks[0].key, new.tracks[0].key)]);
            assert_eq!(moves(&new, &old).tracks, [(new.tracks[0].key, old.tracks[0].key)]);
        }
    }

    #[test]
    fn a_replacement_does_not_inherit_the_previous_plays() {
        let old = build(vec![flac("A", "1.flac", "Lullaby", 1)]);
        for file in ["1.flac", "renamed.flac"] {
            for (signature, title) in [(2, "Lullaby"), (2, "Other"), (0, "Other")] {
                let mut new = build(vec![flac("A", file, title, signature)]);
                new.tracks[0].release_track_mbid = Some(Mbid([1; 16]));
                new.tracks[0].key = TrackKey::from_mbid(Mbid([1; 16]));
                new.albums[0].mbid = Some(Mbid([2; 16]));
                new.albums[0].key = AlbumKey::from_mbid(Mbid([2; 16]));
                assert!(moves(&old, &new).is_empty(), "{file} {signature} {title}");
            }
        }
        let mut changed_rate = build(vec![flac("A", "1.flac", "Berceuse", 1)]);
        changed_rate.tracks[0].audio.sample_rate = 96_000;
        assert!(moves(&old, &changed_rate).is_empty());
    }

    #[test]
    fn identical_audio_on_two_tracks_can_still_gain_ids_by_position() {
        let old = build(vec![flac("A", "1.flac", "Intro", 1), flac("A", "2.flac", "Outro", 1)]);
        let mut new = build(vec![flac("B", "Intro.flac", "Intro", 1), flac("B", "Outro.flac", "Outro", 1)]);
        for (i, track) in new.tracks.iter_mut().enumerate() {
            let id = Mbid([if i == 0 { 1 } else { 2 }; 16]);
            track.release_track_mbid = Some(id);
            track.key = TrackKey::from_mbid(id);
        }
        let moved = moves(&old, &new);
        assert_eq!(moved.tracks.len(), 2);
        for track in &old.tracks {
            let identified = new.tracks.iter().find(|other| other.title == track.title).unwrap();
            assert!(moved.tracks.contains(&(track.key, identified.key)));
        }
    }

    #[test]
    fn identical_audio_without_shared_tags_does_not_move_history() {
        let old = build(vec![flac("A", "1.flac", "Intro", 1)]);
        let mut replacement = flac("B", "New.flac", "Pause", 1);
        let tags = replacement.content.as_mut().unwrap();
        tags.album = Some("Other".into());
        tags.artist = Some("Another".into());
        let new = build(vec![replacement]);
        assert!(moves(&old, &new).is_empty());
    }

    #[test]
    fn a_matching_checksum_is_not_enough_when_the_keys_overlap() {
        let original = || flac("A", "1.flac", "Lullaby", 1);
        let another = || flac("B", "2.flac", "Lullaby", 1);
        let other_track = || flac("B", "2.flac", "Different", 2);
        let renamed = || flac("A", "1.flac", "Different", 1);
        let old = build(vec![original(), another()]);
        let split = build(vec![renamed(), another()]);
        assert!(moves(&old, &split).is_empty(), "the old key still exists");
        let before = build(vec![original(), other_track()]);
        let after = build(vec![renamed(), other_track()]);
        assert!(moves(&before, &after).is_empty(), "another track already owns the new key");
        let ambiguous = build(vec![flac("D", "3.flac", "Another", 1), flac("E", "4.flac", "More", 1)]);
        assert!(moves(&old, &ambiguous).is_empty(), "several possible destinations");
        assert!(moves(&ambiguous, &old).is_empty(), "several possible sources");
    }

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
