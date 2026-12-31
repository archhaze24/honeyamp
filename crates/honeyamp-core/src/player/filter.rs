//! The live filter of a browse view: which units of the view match what was typed.
//!
//! An album matches when its title or artist, its year or a genre, a track title, a
//! track's own artist or a lyric line does, by the search crate's rules (folding, the
//! other keyboard layout, transliteration, typo correction, numbers as numbers, `year:`
//! and the other filters). A group matches when its name does or any of its albums
//! matches. Unlike search, every match counts, not the best few: the result is the view
//! with only the matching units, each whole, and every matching album and track says why,
//! in the views of albums and of groups alike.
//!
//! The units come by relevance ([`FilterOrder::Relevance`], the default) or in view order.
//! A match in the unit's own name leads. Otherwise its best nested match counts.
//! A unit found only in lyrics is [`Tier::Lyrics`], after every other.
//! Equal units keep their view order.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use honeyamp_library::{Album, AlbumId, AlbumKey, ArtistKey, Library, TrackId, TrackKey};
use honeyamp_search::{Filter, Kind, LyricIndex, LyricMatches, MatchedIn, NameMatches, Place, Query, Relevance, Tier};

use crate::browse::{ArrangedView, GroupKey, UnitKey, Units, ViewGroup};
use crate::catalog::Catalog;
use crate::command::FilterOrder;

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
    /// The matching units, in the order `order` says.
    pub units: Arc<Vec<UnitMatch>>,
    /// The order of `units`: by relevance (then an interface hides the letter index while
    /// the filter is active) or in view order. See
    /// [`UiSettings::filter_order`](super::UiSettings::filter_order).
    pub order: FilterOrder,
}

impl ViewFilter {
    /// The keys of the matching units, in the order of `units`.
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
    /// Relevance of the unit's name or, failing that, its best nested match.
    pub relevance: Relevance,
}

impl UnitMatch {
    /// The first song with matching lyrics, in the order of the albums and their tracks.
    /// A match in a title can precede it. Untimed lyrics count too.
    pub fn first_lyric(&self) -> Option<(&AlbumMatch, &TrackMatch)> {
        self.albums.iter().find_map(|album| {
            let track = album.tracks.iter().find(|track| track.lyrics)?;
            Some((album, track))
        })
    }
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
    /// What matched besides the title: its album artist, its year, its genres. Empty
    /// when only the title, tracks or lyrics matched.
    pub fields: Vec<FieldMatch>,
    /// The tracks that matched, in album order.
    pub tracks: Vec<TrackMatch>,
}

/// A field of an album or a track that the text of a query matched, to show why it
/// matched: `year 2020`, `genre Shoegaze`, `artist The Tin Foxes` (its `Display`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FieldMatch {
    /// The release year.
    Year(u16),
    /// A genre, as the library writes it.
    Genre(String),
    /// The artist: of an album, its album artist; of a track, its own.
    Artist(String),
}

impl fmt::Display for FieldMatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FieldMatch::Year(year) => write!(f, "year {year}"),
            FieldMatch::Genre(genre) => write!(f, "genre {genre}"),
            FieldMatch::Artist(artist) => write!(f, "artist {artist}"),
        }
    }
}

/// The fields of `album` that the query matched, by where the search found it.
pub(crate) fn album_fields(album: &Album, library: &Library, query: &Query, matched: MatchedIn) -> Vec<FieldMatch> {
    let mut fields = Vec::new();
    if matched.artist && !album.artist.is_empty() {
        fields.push(FieldMatch::Artist(album.artist.clone()));
    }
    if matched.year
        && let Some(year) = album.year
    {
        fields.push(FieldMatch::Year(year));
    }
    if matched.genre {
        let genres = album.genres.iter().filter_map(|&id| library.genre(id)).filter(|genre| query.matches_genre(genre));
        fields.extend(genres.map(|genre| FieldMatch::Genre(genre.to_string())));
    }
    fields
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

    /// Whether the artist of a track matched (a guest, a track of a compilation).
    pub fn by_track_artist(&self) -> bool {
        self.tracks.iter().any(|track| track.artist)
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
    /// Whether its own artist matched: alone for a track whose artist is not its album's
    /// (a guest, a compilation), or next to its title.
    pub artist: bool,
    /// Whether a line of its lyrics matched.
    pub lyrics: bool,
    /// When a timed line matched: when the first such line starts, as
    /// [`Target::LyricLine`](super::Target::LyricLine) takes it, for playing from the line
    /// ([`Request::PlayFromLine`](super::Request::PlayFromLine)).
    pub line: Option<Duration>,
}

const ALBUM_NAME: u8 = 1;
const ALBUM_TRACK: u8 = 2;
const ALBUM_LYRICS: u8 = 4;
/// The album matched by its year or a genre.
const ALBUM_FIELD: u8 = 8;
const TRACK_TITLE: u8 = 1;
const TRACK_LYRICS: u8 = 2;
const TRACK_ARTIST: u8 = 4;

#[derive(Clone, Copy, Default)]
struct AlbumTracks {
    count: u32,
    best: Option<Relevance>,
}

/// What matched so far, by the ids of the view's library.
pub(crate) struct Matched<'v> {
    view: &'v ArrangedView,
    text: String,
    query: Query,
    /// Per album of the library: which of `ALBUM_*` matched.
    albums: Vec<u8>,
    /// Per album of the library: where it matched by itself, for the fields it matched.
    album_fields: Vec<MatchedIn>,
    /// Per track of the library: which of `TRACK_*` matched.
    tracks: Vec<u8>,
    /// Distinct matches per album, across both passes.
    album_tracks: Vec<AlbumTracks>,
    /// When the first matching lyric line of a track starts, in milliseconds.
    lines: HashMap<TrackId, u32>,
    /// The artists the search found, with their relevance.
    artists: HashMap<ArtistKey, Relevance>,
    /// The relevance of each album's own fields.
    album_relevance: Vec<Option<Relevance>>,
    /// The folded words of the query's text, for the names of groups.
    words: String,
    correction: Option<String>,
    order: FilterOrder,
}

impl<'v> Matched<'v> {
    /// The matches by name, to be ordered by `order`. `index` is the catalog the search
    /// index was built from: when it is not the view's, ids are mapped by stable keys.
    pub(crate) fn new(
        view: &'v ArrangedView,
        text: &str,
        query: &Query,
        index: &Catalog,
        names: &NameMatches,
        order: FilterOrder,
    ) -> Self {
        let library = view.catalog.library();
        let mut matched = Matched {
            view,
            text: text.to_string(),
            query: query.clone(),
            albums: vec![0; library.albums.len()],
            album_fields: vec![MatchedIn::default(); library.albums.len()],
            tracks: vec![0; library.tracks.len()],
            album_tracks: vec![AlbumTracks::default(); library.albums.len()],
            lines: HashMap::new(),
            artists: HashMap::new(),
            album_relevance: vec![None; library.albums.len()],
            words: honeyamp_search::fold(query.text()),
            correction: names.correction.clone(),
            order,
        };
        let ids = Ids { view: &view.catalog, index };
        for (at, &id) in names.albums.iter().enumerate() {
            let Some(album) = ids.album(id) else { continue };
            if let Some(slot) = matched.album_relevance.get_mut(album.index()) {
                *slot = names.albums_relevance.get(at).copied();
            }
            let found = names.albums_in.get(at).copied().unwrap_or_default();
            let mut flags = 0;
            if found.name || found.artist || found.filters {
                flags |= ALBUM_NAME;
            }
            if found.year || found.genre {
                flags |= ALBUM_FIELD;
            }
            matched.albums[album.index()] |= if flags == 0 { ALBUM_NAME } else { flags };
            matched.album_fields[album.index()] = found;
        }
        let artist_filter = query.filters().iter().any(|filter| matches!(filter, Filter::Artist(_)));
        // Several copies in an older index can resolve to the same track.
        // Visit the last match first. Its rank wins, but all flags count.
        for (at, &id) in names.tracks.iter().enumerate().rev() {
            let found = names.tracks_in.get(at).copied().unwrap_or_default();
            if found.filters && !artist_filter {
                continue;
            }
            let Some(track) = ids.track(id) else { continue };
            let Some((_, album)) = view.catalog.track_identity(track) else { continue };
            let mut flags = 0;
            if found.name {
                flags |= TRACK_TITLE;
            }
            // A guest can match an artist filter on a track even when the album artist does not.
            if found.artist || (found.filters && !matched.album_fields[album.index()].filters) {
                flags |= TRACK_ARTIST;
            }
            if flags == 0 {
                continue;
            }
            if matched.tracks[track.index()] == 0 {
                let hits = &mut matched.album_tracks[album.index()];
                hits.count += 1;
                hits.best = hits.best.max(names.tracks_relevance.get(at).copied());
            }
            matched.tracks[track.index()] |= flags;
            matched.albums[album.index()] |= ALBUM_TRACK;
        }
        let index_library = index.library();
        matched.artists = names
            .artists
            .iter()
            .enumerate()
            .filter_map(|(at, &id)| {
                let artist = index_library.artist(honeyamp_library::ArtistId(u32::try_from(id).ok()?))?;
                Some((artist.key, names.artists_relevance.get(at).copied().unwrap_or(LYRICS_ONLY)))
            })
            .collect();
        matched
    }

    /// Adds the tracks whose lyrics matched.
    pub(crate) fn add_lyrics(&mut self, index: &Catalog, lyrics: &LyricMatches, timing: &LyricIndex) {
        let ids = Ids { view: &self.view.catalog, index };
        for (at, &id) in lyrics.tracks.iter().enumerate() {
            let Some(track) = ids.track(id) else { continue };
            let fresh = self.tracks[track.index()] == 0;
            self.tracks[track.index()] |= TRACK_LYRICS;
            if timing.is_synced(id)
                && let Some(&time) = lyrics.first_line_ms.get(at)
            {
                self.lines.insert(track, time);
            }
            if let Some((_, album)) = self.view.catalog.track_identity(track) {
                self.album_tracks[album.index()].count += u32::from(fresh);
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
                        let relevance = self.album_relevance(&album);
                        units.push(UnitMatch {
                            index,
                            key: UnitKey::Album(album.key),
                            name: false,
                            albums: vec![album],
                            relevance,
                        });
                    }
                }
            }
            Units::Groups(groups) => {
                for (index, group) in groups.iter().enumerate() {
                    let albums: Vec<AlbumMatch> =
                        group.albums.iter().filter_map(|&id| self.album_match(library, id)).collect();
                    // A plain group name cannot overrule an explicit field constraint.
                    if albums.is_empty() && !self.query.filters().is_empty() {
                        continue;
                    }
                    let name = self.group_name_relevance(group);
                    let best_album = || albums.iter().map(|album| self.album_relevance(album)).max();
                    if let Some(relevance) = name.or_else(best_album) {
                        let key = UnitKey::Group(group.key.clone());
                        units.push(UnitMatch { index, key, name: name.is_some(), albums, relevance });
                    }
                }
            }
        }
        if self.order == FilterOrder::Relevance {
            // Stable: equal units keep their view order.
            units.sort_by_cached_key(|unit| {
                let primary = match unit.key {
                    UnitKey::Group(_) => unit.name,
                    UnitKey::Album(_) => self.title_match(unit.albums[0].id).is_some(),
                };
                std::cmp::Reverse((primary, unit.relevance.sort_key()))
            });
        }
        ViewFilter {
            text: self.text.clone(),
            active: true,
            view_generation: self.view.generation,
            complete,
            correction: self.correction.clone(),
            units: Arc::new(units),
            order: self.order,
        }
    }

    fn title_match(&self, id: AlbumId) -> Option<Relevance> {
        self.album_relevance[id.index()].filter(|r| r.place == Place::Name && self.album_fields[id.index()].name)
    }

    fn album_relevance(&self, album: &AlbumMatch) -> Relevance {
        if matches!(self.view.units(), Units::Albums(_))
            && let Some(title) = self.title_match(album.id)
        {
            return title;
        }
        let by_name = self.album_relevance[album.id.index()].max(self.album_tracks[album.id.index()].best);
        by_name
            .unwrap_or_else(|| Relevance { boost: self.query.boost(Kind::Album, u64::from(album.id.0)), ..LYRICS_ONLY })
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
            let mut tracks = Vec::with_capacity(self.album_tracks[id.index()].count as usize);
            for id in album.track_ids() {
                let Some(&flags) = self.tracks.get(id.index()) else { continue };
                if flags == 0 {
                    continue;
                }
                let Some((key, _)) = self.view.catalog.track_identity(id) else { continue };
                tracks.push(TrackMatch {
                    id,
                    key,
                    title: flags & TRACK_TITLE != 0,
                    artist: flags & TRACK_ARTIST != 0,
                    lyrics: flags & TRACK_LYRICS != 0,
                    line: if flags & TRACK_LYRICS != 0 {
                        self.lines.get(&id).map(|&ms| Duration::from_millis(u64::from(ms)))
                    } else {
                        None
                    },
                });
            }
            tracks
        };
        let found = self.album_fields.get(id.index()).copied().unwrap_or_default();
        let fields = album_fields(album, library, &self.query, found);
        Some(AlbumMatch { id, key: album.key, name: flags & ALBUM_NAME != 0, fields, tracks })
    }

    /// How relevant the name of a group is, when it matches: an artist the search found,
    /// as the search ranked it, or a name whose words begin with the words typed: all of
    /// it, whole words or beginnings.
    fn group_name_relevance(&self, group: &ViewGroup) -> Option<Relevance> {
        if let GroupKey::Artist(key) = &group.key
            && let Some(&relevance) = self.artists.get(key)
        {
            return Some(relevance);
        }
        if self.words.is_empty() {
            return None;
        }
        let title = group.search_name.as_str();
        let tier = if self.words == title {
            Tier::Exact
        } else if !self.words.split(' ').all(|wanted| title.split(' ').any(|word| word.starts_with(wanted))) {
            return None;
        } else if self.words.split(' ').all(|wanted| title.split(' ').any(|word| word == wanted)) {
            Tier::Word
        } else {
            Tier::Prefix
        };
        Some(Relevance { tier, detail: tier, place: Place::Name, boost: 0, popularity: 0, score: 0 })
    }
}

/// What a unit found only in lyrics is worth: the least relevant of all.
const LYRICS_ONLY: Relevance =
    Relevance { tier: Tier::Lyrics, detail: Tier::Lyrics, place: Place::Name, boost: 0, popularity: 0, score: 0 };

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
        shared.order_for_test(FilterOrder::View);
        let view = view_of(&catalog, "Albums");
        let steps = filter_now(&shared, view.clone(), "water");
        assert!(steps.iter().all(|step| step.order == FilterOrder::View));
        assert_eq!(steps.len(), 2, "names first, then lyrics");
        assert!(!steps[0].complete && steps[1].complete);
        assert!(!Arc::ptr_eq(&steps[0].units, &steps[1].units));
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
        assert!(full.units[0].first_lyric().is_none());
        assert_eq!(full.units[1].first_lyric(), Some((night, &night.tracks[0])));
        let quiet = &full.units[2].albums[0];
        assert!(quiet.name && quiet.tracks.is_empty());
        assert_eq!(full.unit_keys().count(), 3);
        assert_eq!(full.units[1].index, 1, "the unit's place in the view");
    }

    #[test]
    fn empty_lyric_pass_completes_the_same_ranked_result() {
        let catalog = library(&specs());
        let view = view_of(&catalog, "Albums");
        let steps = filter_now(&indexed(&catalog), view.clone(), "quiet");
        assert_eq!(steps.len(), 2);
        assert!(!steps[0].complete && steps[1].complete);
        assert_eq!(names(&view, &steps[0]), ["Quiet Water"]);
        assert!(Arc::ptr_eq(&steps[0].units, &steps[1].units));
    }

    #[test]
    fn remapped_copies_combine_fields_but_keep_the_last_tracks_rank() {
        let album = || AlbumSpec::new("One", "North", 1999).tracks(&["Signal"]);
        let index = library(&[album(), album()]);
        let catalog = library(&[album()]);
        let view = view_of(&catalog, "Albums");
        let last = Relevance { score: 9, tier: Tier::Word, ..LYRICS_ONLY };
        let names = NameMatches {
            tracks: vec![0, 1],
            tracks_in: vec![
                MatchedIn { name: true, ..Default::default() },
                MatchedIn { artist: true, ..Default::default() },
            ],
            tracks_relevance: vec![Relevance { score: 70, ..last }, last],
            ..NameMatches::default()
        };
        let mut matched =
            Matched::new(&view, "signal", &Query::parse("signal"), &index, &names, FilterOrder::Relevance);
        let lyrics = LyricMatches { tracks: vec![0, 1], ..LyricMatches::default() };
        matched.add_lyrics(&index, &lyrics, &LyricIndex::default());
        let filter = matched.filter(true);
        assert_eq!(filter.units[0].relevance, last);
        let tracks = &filter.units[0].albums[0].tracks;
        assert_eq!(tracks.len(), 1);
        assert!(tracks[0].title && tracks[0].artist && tracks[0].lyrics);
        assert_eq!(matched.album_tracks[0].count, 1);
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
        let short = filter_now(&shared, view.clone(), "wa");
        assert_eq!(short.len(), 1, "a short query needs only the name result");
        assert!(short[0].complete);
        assert!(names(&view, &short[0]).contains(&"Quiet Water".to_string()));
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
        let artist = FieldMatch::Artist("The Tin Foxes".into());
        assert!(by_name.units[0].albums.iter().all(|album| album.name && album.fields == [artist.clone()]));
        // Inside a group, every album and track says why, as in the view of albums.
        let library = catalog.library();
        let title = |track: &TrackMatch| library.track(track.id).map(|t| t.title.clone()).unwrap_or_default();
        let by_track = filter_now(&shared, artists.clone(), "ember").pop().expect("a filter");
        assert_eq!(names(&artists, &by_track), ["The Tin Foxes"]);
        assert!(!by_track.units[0].name);
        assert_eq!(by_track.units[0].albums.len(), 1);
        let ember = &by_track.units[0].albums[0];
        assert!(!ember.name && ember.by_track() && ember.fields.is_empty());
        assert_eq!(ember.tracks.iter().map(title).collect::<Vec<_>>(), ["Ember"]);
        let by_lyrics = filter_now(&shared, artists.clone(), "violet").pop().expect("a filter");
        assert_eq!(names(&artists, &by_lyrics), ["Velvet North"]);
        let lanterns = &by_lyrics.units[0].albums[0].tracks[0];
        assert!(lanterns.lyrics && !lanterns.title);
        assert_eq!(lanterns.line, Some(Duration::from_secs(2)), "where to play it from");
        let mut group = by_lyrics.units[0].clone();
        group.albums.insert(0, ember.clone());
        assert_eq!(group.first_lyric().map(|(_, track)| track), Some(lanterns));
        let mut plain = *lanterns;
        plain.line = None;
        group.albums[0].tracks.push(plain);
        assert_eq!(group.first_lyric(), Some((&group.albums[0], &plain)));

        let genres = view_of(&catalog, "Genres");
        let post = filter_now(&shared, genres.clone(), "post").pop().expect("a filter");
        assert_eq!(names(&genres, &post), ["Post-Rock"]);
        assert!(post.units[0].name);
        let night = &post.units[0].albums;
        assert_eq!(night.len(), 1, "the album of the genre matches by it");
        assert!(!night[0].name && night[0].fields == [FieldMatch::Genre("Post-Rock".into())]);
        let years = view_of(&catalog, "Years");
        let year = filter_now(&shared, years.clone(), "1988").pop().expect("a filter");
        assert_eq!(names(&years, &year), ["1988"]);
        assert_eq!(year.units[0].albums[0].fields, [FieldMatch::Year(1988)]);
        assert_eq!(FieldMatch::Year(1988).to_string(), "year 1988");
    }

    #[test]
    fn fields_numbers_and_guests_in_the_view_of_albums() {
        let mut specs = specs();
        specs.push(
            AlbumSpec::new("Misplaced Misanthropy (2016/2026)", "Grey Rooms", 2016)
                .genres(&["Shoegaze"])
                .tracks(&["Open", "Close"])
                .guest(1, "Velvet North"),
        );
        specs.push(AlbumSpec::new("Hymns 2020", "Grey Rooms", 2020).tracks(&["Anthem"]));
        let catalog = library(&specs);
        let shared = indexed(&catalog);
        let view = view_of(&catalog, "Albums");
        let last = |text: &str| filter_now(&shared, view.clone(), text).pop().expect("a filter");
        // Numbers as numbers, never the digits of 2016/2026; the title has it, so the year
        // is not asked.
        let twenty = last("2020");
        assert_eq!(names(&view, &twenty), ["Hymns 2020"]);
        assert!(twenty.units[0].albums[0].name && twenty.units[0].albums[0].fields.is_empty());
        // A year alone, a decade, a genre: matched by the field, with the reason.
        let nineties = last("199");
        assert_eq!(names(&view, &nineties), ["Loud Fire", "Night Drive", "Quiet Water"]);
        assert!(nineties.units.iter().all(|unit| !unit.albums[0].name && unit.albums[0].tracks.is_empty()));
        let shoegaze = last("shoegaze");
        assert_eq!(names(&view, &shoegaze), ["Misplaced Misanthropy (2016/2026)"]);
        assert_eq!(shoegaze.units[0].albums[0].fields, [FieldMatch::Genre("Shoegaze".into())]);
        // A guest finds the album through the track, marked as matched by its artist.
        let guest = last("velvet");
        assert_eq!(names(&view, &guest), ["Night Drive", "Misplaced Misanthropy (2016/2026)"]);
        let misplaced = &guest.units[1].albums[0];
        assert!(!misplaced.name && misplaced.by_track_artist() && !misplaced.by_track());
        assert_eq!(misplaced.tracks.len(), 1);
        assert!(misplaced.tracks[0].artist && !misplaced.tracks[0].title);
        // Filters alone select albums, without marking every track.
        let filtered = last("year:1997");
        assert!(filtered.units.iter().all(|unit| unit.albums[0].name && unit.albums[0].tracks.is_empty()));
    }

    #[test]
    fn artist_filters_keep_guest_tracks_without_marking_an_entire_album() {
        let catalog = library(&[AlbumSpec::new("Sessions", "Grey Rooms", 2016)
            .genres(&["Jazz"])
            .tracks(&["Open", "First", "Second", "Close"])
            .guest(1, "Sky")
            .guest(2, "Sky")
            .guest(3, "Velvet North")]);
        let shared = SearchShared::new(Some(2)).expect("search starts");
        index_with_lyrics(&shared, catalog.clone(), &[]);
        let view = view_of(&catalog, "Albums");
        let last = |text| filter_now(&shared, view.clone(), text).pop().expect("a filter");

        let guest = last("artist:Sky");
        assert_eq!(names(&view, &guest), ["Sessions"]);
        let album = &guest.units[0].albums[0];
        assert!(!album.name && album.by_track_artist() && !album.by_track());
        let title = |track: &TrackMatch| catalog.library().track(track.id).unwrap().title.as_str();
        assert_eq!(album.tracks.iter().map(title).collect::<Vec<_>>(), ["First", "Second"]);
        assert!(last("artist:Sky year:2017").units.is_empty());
        for text in ["artist:Grey", "year:2016", "genre:Jazz", "album:Sessions"] {
            let direct = last(text);
            let album = &direct.units[0].albums[0];
            assert!(album.name && album.tracks.is_empty(), "{text}");
        }

        let artists = view_of(&catalog, "Artists");
        let filter = filter_now(&shared, artists.clone(), r#"artist:"Velvet North" year:2016"#).pop().unwrap();
        assert_eq!(names(&artists, &filter), ["Grey Rooms"]);
        let tracks = &filter.units[0].albums[0].tracks;
        assert_eq!(tracks.iter().map(title).collect::<Vec<_>>(), ["Close"]);
        assert!(tracks[0].artist);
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
        assert_eq!(names(&view, &full), ["Quiet Water", "Loud Fire", "Night Drive"]);
        assert!(full.units[1].albums[0].by_track());
        assert!(full.units[2].albums[0].by_lyrics());
    }

    #[test]
    fn units_come_by_relevance_with_lyrics_last_or_in_view_order() {
        let specs = vec![
            AlbumSpec::new("Krautrock Nights", "Fen", 1990).tracks(&["One"]),
            AlbumSpec::new("Bright Days", "Fen", 1991).genres(&["Indie Rock"]).tracks(&["Two"]),
            AlbumSpec::new("Copper", "Fen", 1992).tracks(&["Three"]),
            AlbumSpec::new("Quiet", "Fen", 1993).genres(&["Rock"]).tracks(&["Four"]),
            AlbumSpec::new("Rock Bottom", "Glass Harbor", 1994).tracks(&["Five"]),
        ];
        let catalog = library(&specs);
        let shared = SearchShared::new(Some(2)).expect("search starts");
        let library = catalog.library();
        let three = library.tracks.iter().position(|track| track.title == "Three").expect("a track");
        index_with_lyrics(&shared, catalog.clone(), &[(TrackId(three as u32), vec![(500, "rock me".into())])]);
        let view = view_of(&catalog, "Albums");
        let full = filter_now(&shared, view.clone(), "rock").pop().expect("a filter");
        assert_eq!(full.order, FilterOrder::Relevance);
        // Titles first, then genre matches and lyrics.
        assert_eq!(names(&view, &full), ["Rock Bottom", "Krautrock Nights", "Quiet", "Bright Days", "Copper"]);
        let tiers: Vec<Tier> = full.units.iter().map(|unit| unit.relevance.tier).collect();
        assert_eq!(tiers, [Tier::Word, Tier::Inside, Tier::Exact, Tier::Word, Tier::Lyrics]);
        assert_eq!(full.units[2].index, 3, "the place in the view stays known");
        // The other order: the view's.
        shared.order_for_test(FilterOrder::View);
        let in_view = filter_now(&shared, view.clone(), "rock").pop().expect("a filter");
        assert_eq!(in_view.order, FilterOrder::View);
        assert_eq!(names(&view, &in_view), ["Bright Days", "Copper", "Krautrock Nights", "Quiet", "Rock Bottom"]);
        // Groups take the relevance of what matched in them.
        shared.order_for_test(FilterOrder::Relevance);
        let genres = view_of(&catalog, "Genres");
        let groups = filter_now(&shared, genres.clone(), "rock").pop().expect("a filter");
        assert_eq!(names(&genres, &groups), ["Rock", "Indie Rock", "Unknown"]);
        assert_eq!(groups.units[0].relevance.tier, Tier::Exact);
    }

    #[test]
    fn the_active_view_names_come_before_nested_hits() {
        let catalog = library(&[
            AlbumSpec::new("Waves", "Radiohead", 1999).tracks(&["Signal"]),
            AlbumSpec::new("Radio Days", "Unwound", 1997).tracks(&["Radio"]),
        ]);
        let shared = SearchShared::new(Some(2)).unwrap();
        index_with_lyrics(&shared, catalog.clone(), &[]);
        for (tab, expected) in [
            ("Artists", ["Radiohead", "Unwound"]),
            ("Albums", ["Radio Days", "Waves"]),
            ("Recently added", ["Radio Days", "Waves"]),
        ] {
            let view = view_of(&catalog, tab);
            for query in ["rad", "radio", "radio year:1990s"] {
                let result = filter_now(&shared, view.clone(), query).pop().unwrap();
                assert_eq!(names(&view, &result), expected, "{tab} {query}");
            }
            assert!(!filter_now(&shared, view, "").pop().unwrap().active);
        }
        let artists = view_of(&catalog, "Artists");
        let filtered = filter_now(&shared, artists.clone(), "radio year:1997").pop().unwrap();
        assert_eq!(names(&artists, &filtered), ["Unwound"]);
    }

    #[test]
    fn picks_lift_a_unit_within_its_tier() {
        let specs = vec![
            AlbumSpec::new("Lantern Song", "Fen", 1990),
            AlbumSpec::new("Lantern Light", "Fen", 1991),
            AlbumSpec::new("Lanterns", "Fen", 1992),
        ];
        let catalog = library(&specs);
        let shared = SearchShared::new(Some(2)).expect("search starts");
        index_with_lyrics(&shared, catalog.clone(), &[]);
        let view = view_of(&catalog, "Albums");
        let order =
            |shared: &SearchShared| names(&view, &filter_now(shared, view.clone(), "lantern").pop().expect("a filter"));
        assert_eq!(order(&shared), ["Lantern Song", "Lantern Light", "Lanterns"], "shorter titles first");
        let library = catalog.library();
        let key = |title: &str| library.albums.iter().find(|album| album.title == title).map(|album| album.key);
        let mut picks = super::super::picks::Picks::default();
        let now = std::time::SystemTime::now();
        for title in ["Lantern Light", "Lanterns", "Lanterns"] {
            picks.record("lant", &super::super::Target::Album(key(title).expect("an album")), now);
        }
        shared.picks_for_test(picks);
        // Picked once, "Lantern Light" goes first among the whole words; picked twice,
        // "Lanterns" stays below them.
        assert_eq!(order(&shared), ["Lantern Light", "Lantern Song", "Lanterns"]);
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
        // profile) everything is several times slower. Unoptimized runs on shared CI
        // runners swing by 5x (a median of 280 ms against the usual 50-80 ms), so there
        // the limits only catch a change in complexity, not a few percent.
        let (names_budget, lyrics_budget) = if cfg!(debug_assertions) {
            (Duration::from_millis(1_000), Duration::from_millis(4_000))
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
                        let filter =
                            Matched::new(&view, text, &query, &catalog, &names, FilterOrder::Relevance).filter(false);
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
