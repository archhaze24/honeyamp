//! The live filter of a browse view: which units of the view match what was typed.
//!
//! An album matches when its title or artist, a track title or a lyric line does, by the
//! search crate's rules (folding, the other keyboard layout, transliteration, typo
//! correction, `year:` and the other filters). A group matches when its name does or any
//! of its albums matches. Unlike search, every match counts, not the best few: the result
//! is the view with only the matching units, each whole, in view order.

use std::collections::HashSet;

use honeyamp_library::{AlbumId, AlbumKey, ArtistKey, Library, TrackId, TrackKey};
use honeyamp_search::{LyricMatches, NameMatches, Query};

use crate::browse::{ArrangedView, GroupKey, UnitKey, Units, ViewGroup};
use crate::catalog::Catalog;

/// The units of a view that match a filter, published as
/// [`Update::Filter`](super::Update::Filter) on every keystroke of
/// [`Player::filter`](super::Player::filter).
///
/// A filter with text arrives in two steps: first with what matched by name, then, with
/// [`complete`](ViewFilter::complete) set, with the matches in lyrics added. When the
/// view changes while a filter is set, the filter of the new view follows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewFilter {
    /// The text as given to [`Player::filter`](super::Player::filter).
    pub text: String,
    /// Whether the text filters at all. When `false` (no text, or only an unfinished
    /// filter such as `year:`), the whole view is shown and `units` is empty.
    pub active: bool,
    /// The [`ArrangedView::generation`] of the view filtered; a filter of another
    /// generation is stale.
    pub view_generation: u64,
    /// Whether the lyrics have been searched too; `false` while their matches are still to
    /// come in a second update.
    pub complete: bool,
    /// When the matches needed a corrected spelling: the text as corrected.
    pub correction: Option<String>,
    /// The matching units in view order.
    pub units: Vec<UnitMatch>,
}

impl ViewFilter {
    /// The keys of the matching units, in view order.
    pub fn unit_keys(&self) -> impl Iterator<Item = &UnitKey> {
        self.units.iter().map(|unit| &unit.key)
    }
}

/// A unit of the view that matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitMatch {
    /// The unit's position in the view.
    pub index: usize,
    /// The unit.
    pub key: UnitKey,
    /// For a group: whether its name matched (then the group matches with all its albums,
    /// and `albums` holds those that match by themselves). Always `false` for an album.
    pub name: bool,
    /// The matching albums: the album itself for an album unit, the matching albums of a
    /// group in the group's order.
    pub albums: Vec<AlbumMatch>,
}

/// An album that matches, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumMatch {
    /// The album, as an id into the view's catalog.
    pub id: AlbumId,
    /// Its stable key.
    pub key: AlbumKey,
    /// Whether its title or album artist matched.
    pub name: bool,
    /// The tracks that matched, in album order.
    pub tracks: Vec<TrackMatch>,
}

impl AlbumMatch {
    /// Whether a track title matched.
    pub fn by_track(&self) -> bool {
        self.tracks.iter().any(|track| track.title)
    }

    /// Whether a lyric line matched.
    pub fn by_lyrics(&self) -> bool {
        self.tracks.iter().any(|track| track.lyrics)
    }
}

/// A track that matches, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackMatch {
    /// The track, as an id into the view's catalog.
    pub id: TrackId,
    /// Its stable key.
    pub key: TrackKey,
    /// Whether its title matched (with its artist or album for the other words).
    pub title: bool,
    /// Whether a line of its lyrics matched.
    pub lyrics: bool,
}

const ALBUM_NAME: u8 = 1;
const ALBUM_TRACK: u8 = 2;
const ALBUM_LYRICS: u8 = 4;
const TRACK_TITLE: u8 = 1;
const TRACK_LYRICS: u8 = 2;

/// What matched so far, by the ids of the view's library.
pub(crate) struct Matched<'v> {
    view: &'v ArrangedView,
    text: String,
    /// Per album of the library: which of `ALBUM_*` matched.
    albums: Vec<u8>,
    /// Per track of the library: which of `TRACK_*` matched.
    tracks: Vec<u8>,
    artists: HashSet<ArtistKey>,
    /// The folded words of the query's text, for the names of groups.
    words: Vec<String>,
    correction: Option<String>,
}

impl<'v> Matched<'v> {
    /// The matches by name. `index` is the catalog the search index was built from: when
    /// it is not the view's, ids are mapped by stable keys.
    pub(crate) fn new(view: &'v ArrangedView, text: &str, query: &Query, index: &Catalog, names: &NameMatches) -> Self {
        let library = view.catalog.library();
        let mut matched = Matched {
            view,
            text: text.to_string(),
            albums: vec![0; library.albums.len()],
            tracks: vec![0; library.tracks.len()],
            artists: HashSet::new(),
            words: honeyamp_search::fold(query.text()).split(' ').filter(|w| !w.is_empty()).map(String::from).collect(),
            correction: names.correction.clone(),
        };
        let ids = Ids { view: &view.catalog, index };
        for album in names.albums.iter().filter_map(|&id| ids.album(id)) {
            matched.albums[album.index()] |= ALBUM_NAME;
        }
        for track in names.tracks.iter().filter_map(|&id| ids.track(id)) {
            matched.tracks[track.index()] |= TRACK_TITLE;
            if let Some(album) = library.track(track).map(|track| track.album) {
                matched.albums[album.index()] |= ALBUM_TRACK;
            }
        }
        let index_library = index.library();
        matched.artists = names
            .artists
            .iter()
            .filter_map(|&id| index_library.artist(honeyamp_library::ArtistId(u32::try_from(id).ok()?)))
            .map(|artist| artist.key)
            .collect();
        matched
    }

    /// Adds the tracks whose lyrics matched.
    pub(crate) fn add_lyrics(&mut self, index: &Catalog, lyrics: &LyricMatches) {
        let library = self.view.catalog.library();
        let ids = Ids { view: &self.view.catalog, index };
        for track in lyrics.tracks.iter().filter_map(|&id| ids.track(id)) {
            self.tracks[track.index()] |= TRACK_LYRICS;
            if let Some(album) = library.track(track).map(|track| track.album) {
                self.albums[album.index()] |= ALBUM_LYRICS;
            }
        }
    }

    /// The filter of the view as matched so far.
    pub(crate) fn filter(&self, complete: bool) -> ViewFilter {
        let library = self.view.catalog.library();
        let mut units = Vec::new();
        match self.view.units() {
            Units::Albums(albums) => {
                for (index, &id) in albums.iter().enumerate() {
                    if let Some(album) = self.album_match(library, id) {
                        units.push(UnitMatch {
                            index,
                            key: UnitKey::Album(album.key),
                            name: false,
                            albums: vec![album],
                        });
                    }
                }
            }
            Units::Groups(groups) => {
                for (index, group) in groups.iter().enumerate() {
                    let name = self.group_name_matches(group);
                    let albums: Vec<AlbumMatch> =
                        group.albums.iter().filter_map(|&id| self.album_match(library, id)).collect();
                    if name || !albums.is_empty() {
                        units.push(UnitMatch { index, key: UnitKey::Group(group.key.clone()), name, albums });
                    }
                }
            }
        }
        ViewFilter {
            text: self.text.clone(),
            active: true,
            view_generation: self.view.generation,
            complete,
            correction: self.correction.clone(),
            units,
        }
    }

    fn album_match(&self, library: &Library, id: AlbumId) -> Option<AlbumMatch> {
        let flags = *self.albums.get(id.index())?;
        if flags == 0 {
            return None;
        }
        let album = library.album(id)?;
        let tracks = if flags & (ALBUM_TRACK | ALBUM_LYRICS) == 0 {
            Vec::new()
        } else {
            album
                .track_ids()
                .filter_map(|track| {
                    let flags = *self.tracks.get(track.index())?;
                    if flags == 0 {
                        return None;
                    }
                    Some(TrackMatch {
                        id: track,
                        key: library.track(track)?.key,
                        title: flags & TRACK_TITLE != 0,
                        lyrics: flags & TRACK_LYRICS != 0,
                    })
                })
                .collect()
        };
        Some(AlbumMatch { id, key: album.key, name: flags & ALBUM_NAME != 0, tracks })
    }

    /// Whether the name of a group matches: an artist the search found, or a name whose
    /// words begin with the words typed.
    fn group_name_matches(&self, group: &ViewGroup) -> bool {
        if let GroupKey::Artist(key) = &group.key
            && self.artists.contains(key)
        {
            return true;
        }
        if self.words.is_empty() {
            return false;
        }
        let title = honeyamp_search::fold(&group.title);
        let words: Vec<&str> = title.split(' ').collect();
        self.words.iter().all(|wanted| words.iter().any(|word| word.starts_with(wanted.as_str())))
    }
}

/// Translates the ids of the search index into ids of the view's catalog.
struct Ids<'a> {
    view: &'a Catalog,
    index: &'a Catalog,
}

impl Ids<'_> {
    fn same(&self) -> bool {
        self.view.library().generation() == self.index.library().generation()
    }

    fn album(&self, id: u64) -> Option<AlbumId> {
        let id = AlbumId(u32::try_from(id).ok()?);
        if self.same() {
            return Some(id);
        }
        self.view.album(self.index.library().album(id)?.key)
    }

    fn track(&self, id: u64) -> Option<TrackId> {
        let id = TrackId(u32::try_from(id).ok()?);
        if self.same() {
            return Some(id);
        }
        self.view.track(self.index.library().track(id)?.key)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::browse::arrange;
    use crate::config::{default_views, find_view};
    use crate::player::search::{SearchShared, filter_now, index_with_lyrics};
    use crate::testlib::{AlbumSpec, big_library, library};

    fn specs() -> Vec<AlbumSpec> {
        vec![
            AlbumSpec::new("Quiet Water", "The Tin Foxes", 1995)
                .genres(&["Rock"])
                .tracks(&["Harbor Lights", "Paper Boats"]),
            AlbumSpec::new("Loud Fire", "The Tin Foxes", 1999).genres(&["Rock"]).tracks(&["Water Song", "Ember"]),
            AlbumSpec::new("Лето", "Кино", 1988).tracks(&["Звезда", "Город"]),
            AlbumSpec::new("Night Drive", "Velvet North", 1997).genres(&["Post-Rock"]).tracks(&["Lanterns", "Echo"]),
        ]
    }

    /// An index of `catalog` with a lyric line for "Ember" and for "Lanterns".
    fn indexed(catalog: &Arc<Catalog>) -> SearchShared {
        let shared = SearchShared::new(Some(2)).expect("search starts");
        let library = catalog.library();
        let track = |title: &str| {
            let position = library.tracks.iter().position(|track| track.title == title).expect("a track");
            TrackId(position as u32)
        };
        let lyrics = vec![
            (track("Ember"), vec![(1_000, "the copper lake".to_string())]),
            (track("Lanterns"), vec![(2_000, "violet water over stones".to_string())]),
        ];
        index_with_lyrics(&shared, catalog.clone(), &lyrics);
        shared
    }

    fn view_of(catalog: &Arc<Catalog>, name: &str) -> Arc<ArrangedView> {
        let view = find_view(&default_views(), name).cloned().expect("a view");
        Arc::new(arrange(catalog.clone(), &view, &HashMap::new()))
    }

    fn names(view: &ArrangedView, filter: &ViewFilter) -> Vec<String> {
        let library = view.catalog.library();
        filter
            .units
            .iter()
            .map(|unit| match &unit.key {
                UnitKey::Album(_) => library.album(unit.albums[0].id).map(|a| a.title.clone()).unwrap_or_default(),
                UnitKey::Group(_) => view.groups[unit.index].title.clone(),
            })
            .collect()
    }

    #[test]
    fn albums_match_by_name_track_and_lyrics_in_two_steps() {
        let catalog = library(&specs());
        let shared = indexed(&catalog);
        let view = view_of(&catalog, "Albums");
        let steps = filter_now(&shared, view.clone(), "water");
        assert_eq!(steps.len(), 2, "names first, then lyrics");
        assert!(!steps[0].complete && steps[1].complete);
        assert!(steps.iter().all(|step| step.active && step.view_generation == view.generation));
        assert_eq!(names(&view, &steps[0]), ["Loud Fire", "Quiet Water"]);
        assert_eq!(names(&view, &steps[1]), ["Loud Fire", "Night Drive", "Quiet Water"], "in view order");
        let full = &steps[1];
        let loud = &full.units[0].albums[0];
        assert!(!loud.name && loud.by_track() && !loud.by_lyrics());
        let library = catalog.library();
        let title = |track: &TrackMatch| library.track(track.id).map(|t| t.title.clone()).unwrap_or_default();
        assert_eq!(loud.tracks.iter().map(title).collect::<Vec<_>>(), ["Water Song"]);
        let night = &full.units[1].albums[0];
        assert!(night.by_lyrics() && !night.by_track());
        assert!(night.tracks[0].lyrics && !night.tracks[0].title);
        let quiet = &full.units[2].albums[0];
        assert!(quiet.name && quiet.tracks.is_empty());
        assert_eq!(full.unit_keys().count(), 3);
        assert_eq!(full.units[1].index, 1, "the unit's place in the view");
    }

    #[test]
    fn the_search_crates_readings_apply() {
        let catalog = library(&specs());
        let shared = indexed(&catalog);
        let view = view_of(&catalog, "Albums");
        let last = |text: &str| filter_now(&shared, view.clone(), text).pop().expect("a filter");
        assert_eq!(names(&view, &last("leto")), ["Лето"], "transliteration");
        assert_eq!(names(&view, &last("дщгв")), ["Loud Fire"], "the other keyboard layout");
        let corrected = last("embre");
        assert_eq!(names(&view, &corrected), ["Loud Fire"]);
        assert!(corrected.correction.is_some(), "a typo corrected");
        let years = filter_now(&shared, view.clone(), "year:1997");
        assert_eq!(years.len(), 1, "no text: no lyrics to wait for");
        assert_eq!(names(&view, &years[0]), ["Night Drive"]);
        assert!(names(&view, &last("nothing like this")).is_empty());
        let cleared = filter_now(&shared, view.clone(), "  ");
        assert_eq!(cleared.len(), 1);
        assert!(!cleared[0].active && cleared[0].units.is_empty());
        assert!(!filter_now(&shared, view, "year:")[0].active, "an unfinished filter shows everything");
    }

    #[test]
    fn groups_match_by_name_or_by_their_albums() {
        let catalog = library(&specs());
        let shared = indexed(&catalog);
        let artists = view_of(&catalog, "Artists");
        let by_name = filter_now(&shared, artists.clone(), "tin").pop().expect("a filter");
        assert_eq!(names(&artists, &by_name), ["The Tin Foxes"]);
        assert!(by_name.units[0].name);
        assert_eq!(by_name.units[0].albums.len(), 2, "both albums name the artist");
        let by_track = filter_now(&shared, artists.clone(), "ember").pop().expect("a filter");
        assert_eq!(names(&artists, &by_track), ["The Tin Foxes"]);
        assert!(!by_track.units[0].name);
        assert_eq!(by_track.units[0].albums.len(), 1);
        let by_lyrics = filter_now(&shared, artists.clone(), "violet").pop().expect("a filter");
        assert_eq!(names(&artists, &by_lyrics), ["Velvet North"]);

        let genres = view_of(&catalog, "Genres");
        let post = filter_now(&shared, genres.clone(), "post").pop().expect("a filter");
        assert_eq!(names(&genres, &post), ["Post-Rock"]);
        assert!(post.units[0].name && post.units[0].albums.is_empty());
        let years = view_of(&catalog, "Years");
        let year = filter_now(&shared, years.clone(), "1988").pop().expect("a filter");
        assert_eq!(names(&years, &year), ["1988"]);
    }

    #[test]
    fn an_index_of_an_older_library_is_mapped_by_keys() {
        let indexed_catalog = library(&specs());
        let shared = indexed(&indexed_catalog);
        // The same albums in a library scanned again: other ids would do, keys stay.
        let mut reordered = specs();
        reordered.reverse();
        let catalog = library(&reordered);
        let view = view_of(&catalog, "Albums");
        let full = filter_now(&shared, view.clone(), "water").pop().expect("a filter");
        assert_eq!(names(&view, &full), ["Loud Fire", "Night Drive", "Quiet Water"]);
    }

    #[test]
    fn speed_on_a_hundred_thousand_tracks() {
        let catalog = big_library(10_000);
        assert_eq!(catalog.library().tracks.len(), 100_000);
        let shared = SearchShared::new(None).expect("search starts");
        let lyrics: Vec<(TrackId, Vec<(u32, String)>)> = (0..catalog.library().tracks.len())
            .step_by(2)
            .map(|track| {
                let lines = (0..30)
                    .map(|line| (line * 1000, format!("we walk the night road number {track} line {line}")))
                    .collect();
                (TrackId(track as u32), lines)
            })
            .collect();
        index_with_lyrics(&shared, catalog.clone(), &lyrics);
        // The aim is 10 ms for the names on an idle machine with optimizations; the limits
        // leave room for a busy machine, and without optimizations (the default test
        // profile) everything is several times slower.
        let (names_budget, lyrics_budget) = if cfg!(debug_assertions) {
            (Duration::from_millis(250), Duration::from_millis(2_000))
        } else {
            (Duration::from_millis(25), Duration::from_millis(150))
        };
        for name in ["Albums", "Artists", "Genres"] {
            let view = view_of(&catalog, name);
            for text in ["w", "wa", "wat", "water", "water li", "лето", "zzzz", "year:1990-1999 n", "nihgt"] {
                let started = Instant::now();
                let steps = filter_now(&shared, view.clone(), text);
                let total = started.elapsed();
                let first = steps.first().expect("a filter");
                assert!(first.active);
                eprintln!("{name:>8} {text:>18}: {:>4} units, {total:?} with lyrics", first.units.len());
                assert!(total < lyrics_budget, "{name} {text:?}: {total:?}");
            }
            // Names alone, as the first update: the median of a few rounds, since one run
            // can always be delayed by something else on the machine.
            for text in ["w", "water", "nihgt"] {
                let query = Query::parse(text);
                let mut rounds: Vec<(Duration, Duration, usize)> = (0..5)
                    .map(|_| {
                        let started = Instant::now();
                        let cancel = honeyamp_search::Cancel::new();
                        let names = shared.engine_for_test().match_names(&query, &cancel).expect("ran");
                        let matched_at = started.elapsed();
                        let filter = Matched::new(&view, text, &query, &catalog, &names).filter(false);
                        (started.elapsed(), matched_at, filter.units.len())
                    })
                    .collect();
                rounds.sort();
                let (total, matching, units) = rounds[rounds.len() / 2];
                eprintln!("{name:>8} names of {text:>6}: {units:>4} units in {total:?} ({matching:?} matching)");
                assert!(units > 0);
                assert!(total < names_budget, "{name} {text:?}: {total:?}");
            }
        }
    }
}
