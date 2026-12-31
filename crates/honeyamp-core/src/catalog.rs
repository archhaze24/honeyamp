//! The library as the player uses it: one copy of every album.
//!
//! A library can hold the same album more than once: the FLAC masters in one root and the
//! Opus copies in another share their stable keys. The player shows, plays and indexes
//! each album once, and picks the copy deterministically: **the first copy that can be
//! reached, in the order of the roots** (the order of `roots` in the config file), and
//! within one root the copy whose folder sorts first. Reordering the roots therefore
//! chooses which copy plays; a root on a drive that is not connected is passed over
//! until it is back ([`Catalog::with_available_roots`]).
//!
//! The catalog also knows every copy of a track, so that a queued track that keeps
//! playing the copy it was queued with is described by that copy
//! ([`Catalog::queued`]).
//!
//! The catalog is built once per [`Library`] value, off the interface thread; lookups by
//! stable key are hash lookups.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;
use std::sync::Arc;

use honeyamp_library::ids::fold_name;
use honeyamp_library::{Album, AlbumId, AlbumKey, ArtistKey, Library, PartialDate, Track, TrackId, TrackKey};

use crate::queue;

/// One copy of every album of a library, with lookups by stable key.
#[derive(Debug)]
pub struct Catalog {
    library: Arc<Library>,
    /// Whether each root of the library can be reached; roots past its end can.
    available: Arc<[bool]>,
    /// The chosen copies, in library order.
    albums: Vec<AlbumId>,
    album_by_key: HashMap<AlbumKey, AlbumId>,
    track_by_key: HashMap<TrackKey, TrackId>,
    // The filter only needs these two fields. Keep them together so a broad
    // query can scan tracks in album order without loading full records.
    track_keys: Vec<(TrackKey, AlbumId)>,
    /// Tracks outside the chosen copies and extra files with a duplicate key.
    other_copies: HashMap<TrackKey, Vec<TrackId>>,
}

impl Catalog {
    /// Chooses one copy of every album of `library`, taking every root as reachable.
    pub fn new(library: Arc<Library>) -> Catalog {
        Catalog::with_available_roots(library, Arc::from([]))
    }

    /// Chooses one copy of every album of `library`: a copy in a root that can be reached
    /// before one in a root that cannot, then by the order of the roots. `available` says
    /// for each root of the library, in order, whether it can be reached
    /// ([`available_roots`](honeyamp_library::available_roots)); a root it does not
    /// mention counts as reachable.
    pub fn with_available_roots(library: Arc<Library>, available: Arc<[bool]>) -> Catalog {
        let mut album_by_key: HashMap<AlbumKey, AlbumId> = HashMap::with_capacity(library.albums.len());
        let reachable = |album: &Album| available.get(album.root as usize).copied().unwrap_or(true);
        for (position, album) in library.albums.iter().enumerate() {
            let id = AlbumId(u32::try_from(position).unwrap_or(u32::MAX));
            match album_by_key.entry(album.key) {
                Entry::Vacant(slot) => {
                    slot.insert(id);
                }
                Entry::Occupied(mut slot) => {
                    let current = library.album(*slot.get());
                    if current
                        .is_some_and(|current| preferred((album, reachable(album)), (current, reachable(current))))
                    {
                        slot.insert(id);
                    }
                }
            }
        }
        let mut albums: Vec<AlbumId> = album_by_key.values().copied().collect();
        albums.sort_unstable();
        let track_keys: Vec<_> = library.tracks.iter().map(|track| (track.key, track.album)).collect();
        let mut track_by_key = HashMap::with_capacity(track_keys.len());
        for &album in &albums {
            for track in library.album(album).map(Album::track_ids).into_iter().flatten() {
                if let Some(&(key, _)) = track_keys.get(track.index()) {
                    track_by_key.entry(key).or_insert(track);
                }
            }
        }
        // Even a single album can contain two files tagged with the same track ID.
        let mut other_copies: HashMap<TrackKey, Vec<TrackId>> = HashMap::new();
        if track_by_key.len() < library.tracks.len() {
            for (position, &(key, _)) in track_keys.iter().enumerate() {
                let id = TrackId(u32::try_from(position).unwrap_or(u32::MAX));
                if track_by_key.get(&key) != Some(&id) {
                    other_copies.entry(key).or_default().push(id);
                }
            }
        }
        Catalog { library, available, albums, album_by_key, track_by_key, track_keys, other_copies }
    }

    pub(crate) fn track_identity(&self, id: TrackId) -> Option<(TrackKey, AlbumId)> {
        self.track_keys.get(id.index()).copied()
    }

    /// The library the catalog was built from. Ids handed out by the catalog index it.
    pub fn library(&self) -> &Arc<Library> {
        &self.library
    }

    /// Whether each root of the library could be reached when the catalog was built, in
    /// the order of its roots; empty when every root was taken as reachable.
    pub fn available_roots(&self) -> &[bool] {
        &self.available
    }

    /// Whether the roots that could be reached are the same as in `other`, root by root.
    pub fn same_availability(&self, other: &Catalog) -> bool {
        let roots = self.library.roots.len().max(other.library.roots.len());
        (0..roots).all(|root| self.root_available(root) == other.root_available(root))
    }

    fn root_available(&self, root: usize) -> bool {
        self.available.get(root).copied().unwrap_or(true)
    }

    /// Whether a file of the library lies in a root that could be reached; a file in no
    /// root counts as reachable.
    pub fn is_reachable(&self, path: &Path) -> bool {
        self.library
            .roots
            .iter()
            .enumerate()
            .all(|(root, folder)| self.root_available(root) || !path.starts_with(folder))
    }

    /// Keep a queued file while its drive is available. If the file moved,
    /// look for the track even in copies missing from the album grid.
    pub fn queued(&self, track: &queue::Track) -> Option<(TrackId, &Track)> {
        if track.remote.is_some() {
            return None;
        }
        let key: TrackKey = track.key.parse().ok()?;
        let at_file = self
            .other_copies
            .get(&key)
            .filter(|_| self.is_reachable(&track.path))
            .and_then(|_| self.track_at_file(key, &track.path));
        let id = at_file.or_else(|| self.playlist_track(key))?;
        Some((id, self.library.track(id)?))
    }

    /// The indexed copy of a track at this exact path.
    pub fn track_at_file(&self, key: TrackKey, path: &Path) -> Option<TrackId> {
        let copies = self.other_copies.get(&key).into_iter().flatten().copied();
        self.track(key)
            .into_iter()
            .chain(copies)
            .find(|&id| self.library.track_path(id).is_some_and(|source| source == path))
    }

    /// Locate the playing file in the displayed album. A different edition
    /// of that album can still show the matching track by key.
    pub fn playing_row(&self, album: AlbumId, key: TrackKey, path: &Path) -> Option<usize> {
        if self.other_copies.contains_key(&key)
            && let Some(id) = self.track_at_file(key, path)
            && self.library.track(id)?.album == album
        {
            return id.index().checked_sub(self.library.album(album)?.first_track as usize);
        }
        self.library.album_tracks(album).iter().position(|track| track.key == key)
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

    /// A playlist may select an Opus copy even when the FLAC is still present.
    pub(crate) fn saved_recording(&self, key: TrackKey) -> Option<honeyamp_library::SavedRecording> {
        self.track(key)
            .into_iter()
            .chain(self.other_copies.get(&key).into_iter().flatten().copied())
            .find_map(|id| honeyamp_library::SavedRecording::from_track(&self.library, self.library.track(id)?))
            .or_else(|| self.library.missing_recordings().get(&key).copied())
    }

    /// A playlist names a track independently of the album grid. If the
    /// preferred release is incomplete, look for this exact key in the other
    /// folders. Keep the album and its track numbers unchanged in the grid.
    pub fn playlist_track(&self, key: TrackKey) -> Option<TrackId> {
        self.track(key).or_else(|| {
            self.other_copies
                .get(&key)?
                .iter()
                .copied()
                .filter_map(|id| Some((id, self.library.album_of(id)?)))
                .min_by_key(|(_, album)| (!self.root_available(album.root as usize), album.root, &album.dir))
                .map(|(id, _)| id)
        })
    }

    /// The position in the chosen album and the matching track in that same copy.
    pub fn track_in_album(&self, key: TrackKey) -> Option<(usize, &Track)> {
        let id = self.track(key)?;
        let track = self.library.track(id)?;
        let album = self.library.album(track.album)?;
        let at = id.0.checked_sub(album.first_track)?;
        (at < album.track_count).then_some((at as usize, track))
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

    /// The chosen copies of the albums of a year (as [`Album::year`] has it), by release
    /// date ([`release_order`]), then album artist and title.
    pub fn year_albums(&self, year: u16) -> Vec<AlbumId> {
        self.sorted_albums(|album| album.year == Some(year))
    }

    /// The chosen copies of the albums of a genre, chronologically: by release date
    /// ([`release_order`]), then album artist and title. `genre` is the folded name a
    /// genre group of a view has ([`GroupKey::Genre`](crate::browse::GroupKey::Genre)),
    /// so spellings that differ in case only are one genre.
    pub fn genre_albums(&self, genre: &str) -> Vec<AlbumId> {
        let key = crate::browse::GroupKey::Genre(genre.to_string());
        let library = &self.library;
        self.sorted_albums(|album| {
            crate::browse::GroupKey::of_album(crate::config::GroupBy::Genre, album, library).contains(&key)
        })
    }

    /// The chosen copies of the albums that `keep` keeps, in [`release_order`].
    fn sorted_albums(&self, keep: impl Fn(&Album) -> bool) -> Vec<AlbumId> {
        let library = &self.library;
        let mut albums: Vec<(ReleaseOrder, AlbumId)> = self
            .albums
            .iter()
            .filter_map(|&id| Some((library.album(id)?, id)))
            .filter(|(album, _)| keep(album))
            .map(|(album, id)| (ReleaseOrder::of(album), id))
            .collect();
        albums.sort_unstable();
        albums.into_iter().map(|(_, id)| id).collect()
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
            remote: None,
            key: track.key.to_string(),
            album_key: album.key.to_string(),
            path: self.library.track_path(id)?,
        })
    }
}

/// The release date an album is placed by: the date of the year it shows
/// ([`Album::year`]: the original release where known), as precise as the tags have it.
/// An album whose year comes from its folder name alone has that year without a month; one
/// without a year has no date.
pub fn release_date(album: &Album) -> Option<PartialDate> {
    let year = album.year?;
    let of_year = [album.original_date, album.date].into_iter().flatten().find(|date| date.year == year);
    Some(of_year.unwrap_or(PartialDate { year, month: None, day: None }))
}

/// The order of the albums of a year or a genre when they play: by release date
/// ([`release_date`]), a date without its month or day after the dates of that year or
/// month that have one, albums without a year last; then by album artist (its sort name
/// where there is one) and title.
pub fn release_order(a: &Album, b: &Album) -> Ordering {
    ReleaseOrder::of(a).cmp(&ReleaseOrder::of(b))
}

/// What [`release_order`] compares.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ReleaseOrder {
    /// Year, month and day; what is unknown sorts after what is known.
    date: (u16, u8, u8),
    artist: String,
    title: String,
}

impl ReleaseOrder {
    fn of(album: &Album) -> ReleaseOrder {
        let date = release_date(album)
            .map_or((u16::MAX, u8::MAX, u8::MAX), |date| (date.year, date.month.unwrap_or(13), date.day.unwrap_or(32)));
        ReleaseOrder {
            date,
            artist: fold_name(album.artist_sort.as_deref().unwrap_or(&album.artist)),
            title: fold_name(&album.title),
        }
    }
}

/// Whether `candidate` is the better copy of an album than `current`, each with whether
/// its root can be reached: one that can be reached, then an earlier root, then a folder
/// that sorts first.
fn preferred((candidate, candidate_reachable): (&Album, bool), (current, current_reachable): (&Album, bool)) -> bool {
    (!candidate_reachable, candidate.root, &candidate.dir) < (!current_reachable, current.root, &current.dir)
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

    fn titles(catalog: &Catalog, albums: &[AlbumId]) -> Vec<String> {
        albums.iter().map(|&id| catalog.library().album(id).expect("album").title.clone()).collect()
    }

    #[test]
    fn the_albums_of_a_year_go_by_release_date_then_artist() {
        use crate::testlib::{AlbumSpec, library};
        let catalog = library(&[
            AlbumSpec::new("Year Only", "Alpha", 1997),
            AlbumSpec::new("March", "Zeta", 1997).date("1997-03"),
            AlbumSpec::new("May 21", "Beta", 1997).date("1997-05-21"),
            AlbumSpec::new("March 11", "Gamma", 1997).date("1997-03-11"),
            AlbumSpec::new("May 21 Too", "Alpha", 1997).date("1997-05-21"),
            AlbumSpec::new("Other Year", "Alpha", 1998).date("1998-01-01"),
            AlbumSpec::new("Folder Year", "Delta", 1997),
        ]);
        assert_eq!(
            titles(&catalog, &catalog.year_albums(1997)),
            ["March 11", "March", "May 21 Too", "May 21", "Year Only", "Folder Year"],
            "a date without its day after the days of its month; without a month after the months"
        );
        assert!(catalog.year_albums(2001).is_empty());
    }

    #[test]
    fn the_albums_of_a_genre_go_chronologically() {
        use crate::testlib::{AlbumSpec, library};
        let catalog = library(&[
            AlbumSpec::new("Late", "Alpha", 2004).genres(&["Rock"]),
            AlbumSpec::new("Early", "Zeta", 1971).date("1971-11-08").genres(&["rock", "Folk"]),
            AlbumSpec::new("Same Day", "Beta", 1971).date("1971-11-08").genres(&["Rock"]),
            AlbumSpec::new("Undated", "Alpha", 0).genres(&["Rock"]),
            AlbumSpec::new("Elsewhere", "Alpha", 1980).genres(&["Jazz"]),
        ]);
        assert_eq!(
            titles(&catalog, &catalog.genre_albums("rock")),
            ["Same Day", "Early", "Late", "Undated"],
            "by date, then artist; spellings of a genre are one genre; no year last"
        );
        assert_eq!(titles(&catalog, &catalog.genre_albums("folk")), ["Early"]);
        assert!(catalog.genre_albums("Rock").is_empty(), "the folded name");
    }

    /// A library with the album in two roots: `/music` (FLAC) first, `/opus` second.
    fn two_copies() -> Arc<Library> {
        use crate::testlib::{AlbumSpec, library};
        let mut library = (**library(&[AlbumSpec::new("Loveless", "My Bloody Valentine", 1991)]).library()).clone();
        library.roots.push("/opus".into());
        let mut copy = library.albums[0].clone();
        copy.root = 1;
        copy.first_track = library.tracks.len() as u32;
        let tracks: Vec<Track> =
            library.tracks.iter().map(|track| Track { album: AlbumId(1), ..track.clone() }).collect();
        library.tracks.extend(tracks);
        library.albums.push(copy);
        Arc::new(library)
    }

    #[test]
    fn playlists_and_queues_find_a_track_missing_from_the_preferred_album() {
        let mut library = two_copies();
        let other = library.albums[1].first_track as usize;
        let key = TrackKey::from_names("Artist", "Album", 1, Some(7), "Bonus");
        Arc::make_mut(&mut library).tracks[other].key = key;
        let catalog = Catalog::new(library.clone());
        assert_eq!(catalog.albums(), [AlbumId(0)]);
        assert!(catalog.track_in_album(key).is_none());
        let id = catalog.playlist_track(key).unwrap();
        assert_eq!(id.index(), other);
        let queued = catalog.queue_track(id).unwrap();
        assert!(queued.path.starts_with("/opus"));
        assert_eq!(catalog.queued(&queued).unwrap().0, id);
        let moved = queue::Track { path: "/before/Bonus.opus".into(), ..queued.clone() };
        assert_eq!(catalog.queued(&moved).map(|(id, _)| id), Some(id));
        let away = Catalog::with_available_roots(library.clone(), Arc::from([true, false]));
        assert!(!away.is_reachable(&queued.path));
        let back = Catalog::with_available_roots(library, Arc::from([false, true]));
        assert_eq!(back.track(key), Some(id));
        assert_eq!(back.playlist_track(key), Some(id));
    }

    #[test]
    fn the_first_reachable_copy_is_chosen() {
        let library = two_copies();
        let key = library.albums[0].key;
        let catalog = Catalog::new(library.clone());
        assert_eq!(catalog.album(key), Some(AlbumId(0)), "the first root");
        assert_eq!(catalog.albums().len(), 1);
        let away = Catalog::with_available_roots(library.clone(), Arc::from([false, true]));
        assert_eq!(away.album(key), Some(AlbumId(1)), "the first root cannot be reached");
        let track = library.tracks[0].key;
        let (place, selected) = away.track_in_album(track).unwrap();
        assert_eq!((place, selected.album), (0, AlbumId(1)));
        let queued = catalog.queue_track(TrackId(0)).unwrap();
        assert_eq!(away.queued(&queued).unwrap().1.album, AlbumId(1));
        assert_eq!(catalog.track_in_album(track).unwrap().1.album, AlbumId(0));
        assert!(!away.same_availability(&catalog));
        assert!(!away.is_reachable(Path::new("/music/x/01.flac")));
        assert!(away.is_reachable(Path::new("/opus/x/01.flac")));
        assert!(away.is_reachable(Path::new("/elsewhere/01.flac")));
        let back = Catalog::with_available_roots(library.clone(), Arc::from([true, true]));
        assert!(back.same_availability(&catalog), "every root reachable either way");
        assert_eq!(back.album(key), Some(AlbumId(0)));
        // Neither can be reached: the order of the roots decides.
        let none = Catalog::with_available_roots(library, Arc::from([false, false]));
        assert_eq!(none.album(key), Some(AlbumId(0)));
    }

    #[test]
    fn duplicate_track_ids_in_one_album_still_resolve_by_file() {
        use crate::testlib::{AlbumSpec, library};
        let mut library = (**library(&[AlbumSpec::new("One", "Artist", 1991)]).library()).clone();
        library.tracks[1].key = library.tracks[0].key;
        let catalog = Catalog::new(Arc::new(library));
        let other = catalog.queue_track(TrackId(1)).unwrap();
        assert_eq!(catalog.queued(&other).unwrap().0, TrackId(1));
        let second = catalog.library().track(TrackId(1)).unwrap();
        assert_eq!(catalog.playing_row(second.album, second.key, &other.path), Some(1));
    }

    #[test]
    fn a_queued_track_is_described_by_the_copy_it_plays() {
        let library = two_copies();
        let catalog = Catalog::new(library.clone());
        let chosen = catalog.queue_track(TrackId(0)).expect("a track");
        assert_eq!(catalog.queued(&chosen).map(|(id, _)| id), Some(TrackId(0)));
        let other = queue::Track { path: library.track_path(TrackId(2)).expect("a path"), ..chosen.clone() };
        assert_eq!(catalog.queued(&other).map(|(id, _)| id), Some(TrackId(2)), "the other copy, at its file");
        assert_eq!(catalog.track_at_file(chosen.key.parse().unwrap(), &other.path), Some(TrackId(2)));
        let gone = queue::Track { path: "/gone/01.flac".into(), ..chosen };
        assert_eq!(catalog.queued(&gone).map(|(id, _)| id), Some(TrackId(0)), "the chosen copy");
    }
}
