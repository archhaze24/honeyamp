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

use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use honeyamp_library::ids::fold_name;
use honeyamp_library::{Album, AlbumId, AlbumKey, ArtistKey, Library, PartialDate, Track, TrackId, TrackKey};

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
}
