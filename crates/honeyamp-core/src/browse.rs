//! Browse views arranged: what the grid of a [`View`] shows, in order.
//!
//! [`arrange`] turns the description of a view (from the config file) into its **units**,
//! the tiles of the grid:
//!
//! - a view that groups by nothing shows albums;
//! - a view that groups by artist, year, decade or genre shows one tile per group
//!   ([`ViewGroup`]): an artist with the covers of a few of their albums, a year, a genre.
//!   Opening a group shows its albums, opening an album its tracks.
//!
//! Artists are the library's artists (one MusicBrainz artist ID, or one name without an
//! ID), as album artists: an album credited to two artists is in both their groups, as an
//! album with two genres is in both genres. Text is compared case-insensitively; albums
//! without a year, a genre or a play come after the others whatever the direction, and so
//! do their groups. "Date added" is the newest modification time of an album's files: the
//! library keeps no other date, and a new album's files are new.
//!
//! In a view whose units come in the order of a name ([`has_letter_index`]: albums by
//! title or artist, artists, genres), every unit has a letter for the letter index
//! ([`index_letter`]): Latin letters without their diacritics, one entry for all of
//! Cyrillic, `#` for numbers, and text that starts with a symbol (`“Heroes”`, `…I Care
//! Because You Do`) under its first letter or digit. Years and views by date have none.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::SystemTime;

use honeyamp_library::ids::fold_name;
use honeyamp_library::{Album, AlbumId, AlbumKey, ArtistKey, CoverKey, Library};

use crate::catalog::Catalog;
use crate::config::{GroupBy, SortKey, SortOrder, View};

/// A view's units, grouped and ordered.
#[derive(Clone, Debug)]
pub struct ArrangedView {
    /// The view's name.
    pub name: String,
    /// The groups in order. A view that groups by nothing has one group with an empty
    /// title, whose albums are the view's units.
    pub groups: Vec<ViewGroup>,
    /// The catalog the album ids belong to.
    pub catalog: Arc<Catalog>,
    /// Tells arrangements apart: every call of [`arrange`] gives a new, larger number.
    /// A [`ViewFilter`](crate::player::ViewFilter) names the generation it was made for.
    pub generation: u64,
    /// What the view groups by: [`GroupBy::None`] when its units are albums, otherwise
    /// its units are the groups.
    pub group: GroupBy,
    /// What the view sorts albums by within a group.
    pub sort: SortKey,
    /// The letter of each unit for the letter index, in unit order. Empty when the view
    /// has no letter index ([`ArrangedView::has_letter_index`]).
    pub letters: Vec<IndexLetter>,
}

/// One group of a view: an artist, a year, a decade or a genre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewGroup {
    /// The display name: the artist, `1997`, `1990s`, the genre, or `Unknown` for albums
    /// without the value. Empty when the view groups by nothing.
    pub title: String,
    /// The albums in order, as ids into the catalog's library: an artist's by the view's
    /// sort (oldest first in the default view), a year's by artist and title, a genre's by
    /// artist.
    pub albums: Vec<AlbumId>,
    /// What the group stands for, stable from one arrangement to the next.
    pub key: GroupKey,
    /// The name the group sorts by, folded: the artist's sort name where the library has
    /// one. Empty for years, decades and the unknown group.
    pub sort_name: String,
    /// The display title folded for the live filter, even when the group
    /// sorts under a different name.
    pub search_name: String,
    /// Up to four covers of the group's albums, spread over them, for a collage tile.
    /// Empty when the view groups by nothing.
    pub covers: Vec<CoverKey>,
}

impl ViewGroup {
    /// The number of albums in the group.
    pub fn album_count(&self) -> usize {
        self.albums.len()
    }
}

/// What a group of a view stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GroupKey {
    /// The one group of a view that groups by nothing.
    All,
    /// Albums without the grouped value: no album artist, year or genre.
    Unknown,
    /// An album artist.
    Artist(ArtistKey),
    /// A release year.
    Year(u16),
    /// A decade, by its first year: `1990` for the 1990s.
    Decade(u16),
    /// A genre, by its folded name (`post-rock`), so that spellings that differ in case
    /// only are one genre.
    Genre(String),
}

impl GroupKey {
    /// The groups `album` belongs to when a view groups by `group`, each once: its album
    /// artists, its year or decade, its genres, or [`GroupKey::Unknown`]. For the album
    /// panel's links into the group views; [`ArrangedView::group_position`] then finds the
    /// group in a view.
    pub fn of_album(group: GroupBy, album: &Album, library: &Library) -> Vec<GroupKey> {
        group_names(group, album, library).into_iter().map(|(key, _)| key).collect()
    }
}

/// What a unit of a view stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnitKey {
    /// An album of a view that groups by nothing.
    Album(AlbumKey),
    /// A group of a view that groups.
    Group(GroupKey),
}

/// The units of a view, in order.
#[derive(Clone, Copy, Debug)]
pub enum Units<'a> {
    /// The albums of a view that groups by nothing.
    Albums(&'a [AlbumId]),
    /// The groups of a view that groups.
    Groups(&'a [ViewGroup]),
}

/// An entry of the letter index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IndexLetter {
    /// Numbers, and text without a letter or a digit: `#`.
    Number,
    /// A Latin letter, upper case, without diacritics: `É` is under `E`.
    Latin(char),
    /// Every Cyrillic letter: `А–Я`.
    Cyrillic,
    /// Letters of any other script: `…`.
    Other,
}

impl fmt::Display for IndexLetter {
    /// `#`, `A` … `Z`, `А–Я`, `…`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexLetter::Number => f.write_str("#"),
            IndexLetter::Latin(letter) => write!(f, "{letter}"),
            IndexLetter::Cyrillic => f.write_str("А–Я"),
            IndexLetter::Other => f.write_str("…"),
        }
    }
}

/// The letter index entry of a title or name: its first letter or digit decides, so that
/// `“Heroes”` is under `H`, `.5: The Gray Chapter` and `1999` under `#`, `Ёлка` under
/// `А–Я`.
///
/// ```
/// use honeyamp_core::browse::{IndexLetter, index_letter};
///
/// assert_eq!(index_letter("“Heroes”"), IndexLetter::Latin('H'));
/// assert_eq!(index_letter("…I Care Because You Do"), IndexLetter::Latin('I'));
/// assert_eq!(index_letter("Évangile"), IndexLetter::Latin('E'));
/// assert_eq!(index_letter(".5: The Gray Chapter"), IndexLetter::Number);
/// assert_eq!(index_letter("Кино"), IndexLetter::Cyrillic);
/// assert_eq!(index_letter("!!!"), IndexLetter::Number);
/// ```
pub fn index_letter(text: &str) -> IndexLetter {
    for c in text.chars() {
        if c.is_numeric() {
            return IndexLetter::Number;
        }
        if !c.is_alphabetic() {
            continue;
        }
        if ('\u{0400}'..='\u{052f}').contains(&c) {
            return IndexLetter::Cyrillic;
        }
        let mut buffer = [0; 4];
        return match honeyamp_search::fold(c.encode_utf8(&mut buffer)).chars().next() {
            Some(latin) if latin.is_ascii_alphabetic() => IndexLetter::Latin(latin.to_ascii_uppercase()),
            _ => IndexLetter::Other,
        };
    }
    IndexLetter::Number
}

/// The heading of the group of albums that lack the grouped value.
pub const UNKNOWN_GROUP: &str = "Unknown";

/// The most covers of a group's collage.
const COLLAGE: usize = 4;

/// The last generation handed out to a reader or filter.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Keep the most recent tab orders for one immutable catalog. A rescan,
/// new cover colours or a change in reachable roots replaces the catalog.
#[derive(Default)]
pub(crate) struct ViewCache {
    entries: Vec<(View, Arc<ArrangedView>)>,
}

impl ViewCache {
    pub(crate) fn arrange(
        &mut self,
        catalog: Arc<Catalog>,
        view: &View,
        last_played: &HashMap<AlbumKey, SystemTime>,
    ) -> Arc<ArrangedView> {
        // Room for all static default tabs, even with Playlists enabled.
        const LIMIT: usize = 6;
        if self.entries.first().is_some_and(|(_, old)| !Arc::ptr_eq(&old.catalog, &catalog)) {
            self.entries.clear();
        }
        // This is the only order that can change within a catalog.
        if view.sort == SortKey::LastPlayed {
            return Arc::new(arrange(catalog, view, last_played));
        }

        let entry = if let Some(i) = self.entries.iter().position(|(key, _)| key == view) {
            let (key, mut order) = self.entries.remove(i);
            // Late search results must never match a new visit to the tab.
            // Ordinarily the cache is now the sole owner of its old order.
            Arc::make_mut(&mut order).generation = next_generation();
            (key, order)
        } else {
            if self.entries.len() == LIMIT {
                self.entries.remove(0);
            }
            (view.clone(), Arc::new(arrange(catalog, view, last_played)))
        };
        let order = entry.1.clone();
        self.entries.push(entry);
        order
    }
}

fn next_generation() -> u64 {
    GENERATION.fetch_add(1, AtomicOrdering::Relaxed) + 1
}

impl ArrangedView {
    /// Every album of the view in order, group by group. An album in several groups (two
    /// genres, two artists) appears once per group.
    pub fn albums(&self) -> impl Iterator<Item = AlbumId> + '_ {
        self.groups.iter().flat_map(|group| group.albums.iter().copied())
    }

    /// The units in order: the albums of a view that groups by nothing, else the groups.
    pub fn units(&self) -> Units<'_> {
        match (self.group, self.groups.first()) {
            (GroupBy::None, Some(group)) => Units::Albums(&group.albums),
            (GroupBy::None, None) => Units::Albums(&[]),
            _ => Units::Groups(&self.groups),
        }
    }

    /// The number of units.
    pub fn unit_count(&self) -> usize {
        match self.units() {
            Units::Albums(albums) => albums.len(),
            Units::Groups(groups) => groups.len(),
        }
    }

    /// The key of the unit at `index`.
    pub fn unit_key(&self, index: usize) -> Option<UnitKey> {
        match self.units() {
            Units::Albums(albums) => {
                let album = self.catalog.library().album(*albums.get(index)?)?;
                Some(UnitKey::Album(album.key))
            }
            Units::Groups(groups) => Some(UnitKey::Group(groups.get(index)?.key.clone())),
        }
    }

    /// The position of the unit with `key`, to select it.
    pub fn unit_position(&self, key: &UnitKey) -> Option<usize> {
        match (self.units(), key) {
            (Units::Albums(albums), UnitKey::Album(key)) => {
                let library = self.catalog.library();
                albums.iter().position(|&id| library.album(id).is_some_and(|album| album.key == *key))
            }
            (Units::Groups(_), UnitKey::Group(key)) => self.group_position(key),
            _ => None,
        }
    }

    /// The position of the group with `key` among the view's units: where to select and
    /// open it. `None` in a view that groups by nothing or by something else.
    pub fn group_position(&self, key: &GroupKey) -> Option<usize> {
        match self.units() {
            Units::Groups(groups) => groups.iter().position(|group| group.key == *key),
            Units::Albums(_) => None,
        }
    }

    /// Whether the view has a letter index: only when its units come in the order of a
    /// name, see [`has_letter_index`]. An interface hides the index otherwise.
    pub fn has_letter_index(&self) -> bool {
        has_letter_index(self.group, self.sort)
    }

    /// The entries of the letter index: each letter once, with the first unit that has
    /// it, in the order the units come. Empty for a view without a letter index.
    pub fn letter_index(&self) -> Vec<(IndexLetter, usize)> {
        let mut seen = HashSet::new();
        self.letters.iter().enumerate().filter(|(_, letter)| seen.insert(**letter)).map(|(i, l)| (*l, i)).collect()
    }

    /// The album that follows the one with `key` in the view, going round to the first
    /// at the end; the first album when `key` is `None` or not in the view.
    pub fn album_after(&self, key: Option<AlbumKey>) -> Option<AlbumId> {
        let library = self.catalog.library();
        let key_of = |id: AlbumId| library.album(id).map(|album| album.key);
        let mut albums = self.albums();
        let first = self.albums().next()?;
        let Some(key) = key else { return Some(first) };
        if albums.by_ref().find(|&id| key_of(id) == Some(key)).is_none() {
            return Some(first);
        }
        Some(albums.find(|&id| key_of(id) != Some(key)).unwrap_or(first))
    }

    /// Like [`album_after`](ArrangedView::album_after), passing over the albums for which
    /// `skip` holds (such as those queued already), going round once. When every album is
    /// passed over, the plain next album.
    pub fn album_after_skipping(&self, key: Option<AlbumKey>, skip: impl Fn(AlbumKey) -> bool) -> Option<AlbumId> {
        let library = self.catalog.library();
        let key_of = |id: AlbumId| library.album(id).map(|album| album.key);
        let albums: Vec<AlbumId> = self.albums().collect();
        let start = key
            .and_then(|key| albums.iter().position(|&id| key_of(id) == Some(key)))
            .map_or(0, |position| position + 1);
        let len = albums.len();
        (0..len)
            .map(|step| albums[(start + step) % len.max(1)])
            .find(|&id| key_of(id).is_some_and(|candidate| Some(candidate) != key && !skip(candidate)))
            .or_else(|| self.album_after(key))
    }
}

fn group_albums(catalog: &Catalog, view: &View) -> Vec<(GroupKey, GroupName, Vec<AlbumId>)> {
    if catalog.albums().is_empty() {
        return Vec::new();
    }
    if view.group == GroupBy::None {
        return vec![(GroupKey::All, GroupName::unknown(false), catalog.albums().to_vec())];
    }

    let library = catalog.library();
    let mut grouped: HashMap<GroupKey, (GroupName, Vec<AlbumId>)> = HashMap::new();
    for &id in catalog.albums() {
        let Some(album) = library.album(id) else { continue };
        for (key, name) in group_names(view.group, album, library) {
            grouped.entry(key).or_insert_with(|| (name, Vec::new())).1.push(id);
        }
    }
    let mut groups: Vec<_> = grouped.into_iter().map(|(key, (name, albums))| (key, name, albums)).collect();
    groups.sort_by(|(a_key, a, _), (b_key, b, _)| a.compare(b, view.group_order).then_with(|| a_key.cmp(b_key)));
    groups
}

/// Arranges the catalog's albums as `view` says. `last_played` gives when each album was
/// last played, for [`SortKey::LastPlayed`].
pub fn arrange(catalog: Arc<Catalog>, view: &View, last_played: &HashMap<AlbumKey, SystemTime>) -> ArrangedView {
    let library = catalog.library();
    let groups = group_albums(&catalog, view);
    let grouping = view.group != GroupBy::None;
    let groups: Vec<ViewGroup> = groups
        .into_iter()
        .map(|(key, name, mut albums)| {
            if albums.len() > 1 {
                // Keep each folded key next to its id throughout the sort.
                let mut keys: Vec<_> = albums
                    .drain(..)
                    .filter_map(|id| Some((id, sort_value(view.sort, library.album(id)?, last_played))))
                    .collect();
                keys.sort_unstable_by(|(a, x), (b, y)| x.compare(y, view.order).then_with(|| a.cmp(b)));
                albums.extend(keys.into_iter().map(|(id, _)| id));
            }
            let covers = if grouping { collage(&albums, library) } else { Vec::new() };
            let search_name = honeyamp_search::fold(&name.title);
            ViewGroup { title: name.title, albums, key, sort_name: name.folded, search_name, covers }
        })
        .collect();
    let letters = if !has_letter_index(view.group, view.sort) {
        Vec::new()
    } else if grouping {
        groups
            .iter()
            .map(|group| index_letter(if group.sort_name.is_empty() { &group.title } else { &group.sort_name }))
            .collect()
    } else {
        let albums = groups.first().map(|group| group.albums.as_slice()).unwrap_or_default();
        albums.iter().filter_map(|&id| library.album(id)).map(|album| album_letter(album, view.sort)).collect()
    };
    ArrangedView {
        name: view.name.clone(),
        groups,
        catalog,
        generation: next_generation(),
        group: view.group,
        sort: view.sort,
        letters,
    }
}

/// Whether a view that groups by `group` and sorts by `sort` has a letter index: when its
/// units come in the order of a name. Groups of artists and genres come by their names;
/// albums by title or artist. Years and decades, and albums by date added or last played,
/// come in an order that letters say nothing about.
///
/// ```
/// use honeyamp_core::browse::has_letter_index;
/// use honeyamp_core::config::{GroupBy, SortKey};
///
/// assert!(has_letter_index(GroupBy::None, SortKey::Title));
/// assert!(has_letter_index(GroupBy::Genre, SortKey::Year));
/// assert!(!has_letter_index(GroupBy::Year, SortKey::Artist));
/// assert!(!has_letter_index(GroupBy::None, SortKey::LastPlayed));
/// ```
pub fn has_letter_index(group: GroupBy, sort: SortKey) -> bool {
    match group {
        GroupBy::Artist | GroupBy::Genre => true,
        GroupBy::Year | GroupBy::Decade => false,
        GroupBy::None => match sort {
            SortKey::Title | SortKey::Artist => true,
            SortKey::Year | SortKey::DateAdded | SortKey::LastPlayed => false,
        },
    }
}

/// The letter of an album tile: by the artist when the view sorts by artist, by the
/// title otherwise.
fn album_letter(album: &Album, sort: SortKey) -> IndexLetter {
    match sort {
        SortKey::Artist => index_letter(album.artist_sort.as_deref().unwrap_or(&album.artist)),
        _ => index_letter(&album.title),
    }
}

/// Up to [`COLLAGE`] different covers of `albums`, spread over them.
fn collage(albums: &[AlbumId], library: &Library) -> Vec<CoverKey> {
    let mut seen = HashSet::new();
    let covers: Vec<CoverKey> = albums
        .iter()
        .filter_map(|&id| library.album(id)?.cover.as_ref().map(|cover| cover.key))
        .filter(|key| seen.insert(*key))
        .collect();
    if covers.len() <= COLLAGE {
        return covers;
    }
    (0..COLLAGE).map(|i| covers[i * covers.len() / COLLAGE]).collect()
}

/// A group's heading with what it sorts by.
#[derive(Clone, Debug, PartialEq, Eq)]
struct GroupName {
    /// Known values first, then the unknown group.
    unknown: bool,
    number: Option<u16>,
    folded: String,
    title: String,
}

impl GroupName {
    fn text(title: &str, sort: Option<&str>) -> GroupName {
        GroupName { unknown: false, number: None, folded: sort_text(sort.unwrap_or(title)), title: title.to_string() }
    }

    fn number(number: u16, title: String) -> GroupName {
        GroupName { unknown: false, number: Some(number), folded: String::new(), title }
    }

    fn unknown(grouped: bool) -> GroupName {
        let title = if grouped { UNKNOWN_GROUP } else { "" };
        GroupName { unknown: true, number: None, folded: String::new(), title: title.to_string() }
    }

    fn compare(&self, other: &GroupName, order: SortOrder) -> Ordering {
        self.unknown.cmp(&other.unknown).then_with(|| {
            let known = (self.number, &self.folded, &self.title).cmp(&(other.number, &other.folded, &other.title));
            directed(known, order)
        })
    }
}

/// The groups of an album with their headings, each once.
fn group_names(group: GroupBy, album: &Album, library: &Library) -> Vec<(GroupKey, GroupName)> {
    let unknown = || vec![(GroupKey::Unknown, GroupName::unknown(true))];
    match group {
        GroupBy::None => vec![(GroupKey::All, GroupName::unknown(false))],
        GroupBy::Artist => {
            let mut names: Vec<(GroupKey, GroupName)> = album
                .artists
                .iter()
                .filter_map(|&id| library.artist(id))
                .map(|artist| {
                    (GroupKey::Artist(artist.key), GroupName::text(&artist.name, artist.sort_name.as_deref()))
                })
                .collect();
            names.dedup_by(|a, b| a.0 == b.0);
            if names.is_empty() { unknown() } else { names }
        }
        GroupBy::Year => match album.year {
            Some(year) => vec![(GroupKey::Year(year), GroupName::number(year, year.to_string()))],
            None => unknown(),
        },
        GroupBy::Decade => match album.year {
            Some(year) => {
                let decade = year - year % 10;
                vec![(GroupKey::Decade(decade), GroupName::number(decade, format!("{decade}s")))]
            }
            None => unknown(),
        },
        GroupBy::Genre => {
            let mut names: Vec<(GroupKey, GroupName)> = Vec::new();
            for genre in album.genres.iter().filter_map(|&id| library.genre(id)) {
                let name = GroupName::text(genre, None);
                let key = GroupKey::Genre(name.folded.clone());
                if !names.iter().any(|(known, _)| *known == key) {
                    names.push((key, name));
                }
            }
            if names.is_empty() { unknown() } else { names }
        }
    }
}

/// Text as it sorts: folded, from its first letter or digit on, as [`index_letter`] reads
/// it, so that `“Heroes”` sorts with the H. Text without either sorts as it is.
fn sort_text(text: &str) -> String {
    match text.trim_start_matches(|c: char| !c.is_alphanumeric()) {
        "" => fold_name(text),
        rest => fold_name(rest),
    }
}

/// What an album sorts by within its group. `None` parts sort last in both directions.
#[derive(Debug)]
struct SortValue {
    primary: Primary,
    title: String,
}

#[derive(Debug)]
enum Primary {
    Text(String, Option<u16>),
    Number(Option<i64>),
    None,
}

fn sort_value(key: SortKey, album: &Album, last_played: &HashMap<AlbumKey, SystemTime>) -> SortValue {
    let title = sort_text(&album.title);
    let primary = match key {
        SortKey::Title => Primary::None,
        SortKey::Artist => Primary::Text(sort_text(album.artist_sort.as_deref().unwrap_or(&album.artist)), album.year),
        SortKey::Year => Primary::Number(album.year.map(i64::from)),
        SortKey::DateAdded => Primary::Number(Some(album.modified_ns)),
        SortKey::LastPlayed => Primary::Number(last_played.get(&album.key).map(|time| millis_since_epoch(*time))),
    };
    SortValue { primary, title }
}

impl SortValue {
    fn compare(&self, other: &SortValue, order: SortOrder) -> Ordering {
        let primary = match (&self.primary, &other.primary) {
            (Primary::Text(a, a_year), Primary::Text(b, b_year)) => {
                directed(a.cmp(b), order).then(a_year.is_none().cmp(&b_year.is_none())).then(a_year.cmp(b_year))
            }
            (Primary::Number(a), Primary::Number(b)) => match (a, b) {
                (Some(a), Some(b)) => directed(a.cmp(b), order),
                (a, b) => a.is_none().cmp(&b.is_none()),
            },
            _ => Ordering::Equal,
        };
        primary.then_with(|| match self.primary {
            // Sorting by title follows the view's direction; as a tie-breaker it is A to Z.
            Primary::None => directed(self.title.cmp(&other.title), order),
            _ => self.title.cmp(&other.title),
        })
    }
}

fn directed(ordering: Ordering, order: SortOrder) -> Ordering {
    match order {
        SortOrder::Ascending => ordering,
        SortOrder::Descending => ordering.reverse(),
    }
}

fn millis_since_epoch(time: SystemTime) -> i64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_millis()).unwrap_or(i64::MAX),
        Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_views, find_view};
    use crate::testlib::{AlbumSpec, library};

    fn view(name: &str) -> View {
        find_view(&default_views(), name).cloned().expect("a default view")
    }

    fn titles(view: &ArrangedView, albums: &[AlbumId]) -> Vec<String> {
        albums.iter().filter_map(|&id| view.catalog.library().album(id)).map(|album| album.title.clone()).collect()
    }

    fn sample() -> Arc<Catalog> {
        library(&[
            AlbumSpec::new("Beta", "The Tin Foxes", 1999).sort("Tin Foxes, The").genres(&["Rock", "Post-Rock"]),
            AlbumSpec::new("Alpha", "The Tin Foxes", 1995).genres(&["rock"]).cover(),
            AlbumSpec::new("“Heroes”", "Bowie", 1977).genres(&["Rock"]).cover(),
            AlbumSpec::new("Кино", "Кино", 1988).cover(),
            AlbumSpec::new("Duet", "Bowie & Кино", 1988).artists(&["Bowie", "Кино"]).genres(&["Pop"]),
            AlbumSpec::new("Untitled", "", 0),
        ])
    }

    #[test]
    fn revisiting_a_tab_reuses_its_order_and_rejects_late_filters() {
        let catalog = sample();
        let mut tabs = ViewCache::default();
        let played = HashMap::new();
        let albums = view("Albums");
        let first = tabs.arrange(catalog.clone(), &albums, &played);
        let generation = first.generation;
        let order = first.groups.as_ptr();
        drop(first);
        let artists = tabs.arrange(catalog.clone(), &view("Artists"), &played);
        let second = tabs.arrange(catalog.clone(), &albums, &played);
        assert!(second.generation > artists.generation && artists.generation > generation);
        assert_eq!(second.groups.as_ptr(), order);
        // A queue or filter can still own the old arrangement.
        let old = second.generation;
        let third = tabs.arrange(catalog, &albums, &played);
        assert!(third.generation > old);
        assert_eq!(second.generation, old);
        assert_eq!(third.groups, second.groups);
    }

    #[test]
    fn tab_order_follows_new_settings_play_history_and_catalogs() {
        let catalog = sample();
        let mut tabs = ViewCache::default();
        let mut played = HashMap::new();
        let mut albums = view("Albums");
        let first = tabs.arrange(catalog.clone(), &albums, &played);
        albums.order = SortOrder::Descending;
        let reversed = tabs.arrange(catalog.clone(), &albums, &played);
        assert_ne!(first.groups, reversed.groups);
        albums.sort = SortKey::LastPlayed;
        let before = tabs.arrange(catalog.clone(), &albums, &played);
        let last = before.albums().last().unwrap();
        played.insert(catalog.library().album(last).unwrap().key, SystemTime::now());
        let after = tabs.arrange(catalog.clone(), &albums, &played);
        assert_eq!(after.albums().next(), Some(last));

        let changed = Arc::new(Catalog::new(catalog.library().clone()));
        let updated = tabs.arrange(changed.clone(), &view("Albums"), &played);
        assert!(Arc::ptr_eq(&updated.catalog, &changed));
        assert_eq!(tabs.entries.len(), 1);
    }

    #[test]
    fn an_empty_catalog_has_no_units() {
        let catalog = Arc::new(Catalog::new(Arc::new(Library::default())));
        let view = arrange(catalog, &default_views()[0], &HashMap::new());
        assert_eq!(view.albums().count(), 0);
        assert_eq!(view.unit_count(), 0);
        assert_eq!(view.album_after(None), None);
        assert!(view.letter_index().is_empty());
    }

    #[test]
    fn albums_are_the_units_of_a_view_without_groups() {
        let view = arrange(sample(), &view("Albums"), &HashMap::new());
        let Units::Albums(albums) = view.units() else { panic!("albums") };
        assert_eq!(titles(&view, albums), ["Alpha", "Beta", "Duet", "“Heroes”", "Untitled", "Кино"]);
        assert_eq!(view.letters.len(), 6);
        assert_eq!(view.letters[3], IndexLetter::Latin('H'));
        assert_eq!(view.letters[5], IndexLetter::Cyrillic);
        let key = view.unit_key(1).expect("a unit");
        assert_eq!(view.unit_position(&key), Some(1));
        assert_eq!(view.group_position(&GroupKey::Unknown), None);
        let index: Vec<String> = view.letter_index().iter().map(|(letter, _)| letter.to_string()).collect();
        assert_eq!(index, ["A", "B", "D", "H", "U", "А–Я"]);
    }

    #[test]
    fn artists_are_groups_by_identity_with_their_albums_oldest_first() {
        let catalog = sample();
        let view = arrange(catalog.clone(), &view("Artists"), &HashMap::new());
        let Units::Groups(groups) = view.units() else { panic!("groups") };
        let names: Vec<&str> = groups.iter().map(|group| group.title.as_str()).collect();
        assert_eq!(names, ["Bowie", "The Tin Foxes", "Кино", UNKNOWN_GROUP], "by sort name, unknown last");
        let foxes = &groups[1];
        assert_eq!(foxes.sort_name, "tin foxes, the");
        assert_eq!(titles(&view, &foxes.albums), ["Alpha", "Beta"]);
        assert_eq!(foxes.album_count(), 2);
        assert_eq!(foxes.covers.len(), 1, "only Alpha has a cover");
        // The duet is with both artists.
        assert_eq!(titles(&view, &groups[0].albums), ["“Heroes”", "Duet"]);
        assert_eq!(titles(&view, &groups[2].albums), ["Duet", "Кино"]);
        assert_eq!(
            view.letters,
            [IndexLetter::Latin('B'), IndexLetter::Latin('T'), IndexLetter::Cyrillic, IndexLetter::Latin('U')]
        );
        // From an album to its groups, and to their place in the view.
        let library = catalog.library();
        let duet = library.albums.iter().find(|album| album.title == "Duet").expect("duet");
        let keys = GroupKey::of_album(GroupBy::Artist, duet, library);
        let places: Vec<Option<usize>> = keys.iter().map(|key| view.group_position(key)).collect();
        assert_eq!(places, [Some(0), Some(2)]);
        assert!(matches!(view.unit_key(0), Some(UnitKey::Group(GroupKey::Artist(_)))));
    }

    #[test]
    fn years_genres_and_decades() {
        let catalog = sample();
        let years = arrange(catalog.clone(), &view("Years"), &HashMap::new());
        let names: Vec<&str> = years.groups.iter().map(|group| group.title.as_str()).collect();
        assert_eq!(names, ["1999", "1995", "1988", "1977", UNKNOWN_GROUP], "newest first, unknown last");
        assert_eq!(titles(&years, &years.groups[2].albums), ["Duet", "Кино"], "by artist");
        assert!(!years.has_letter_index() && years.letters.is_empty() && years.letter_index().is_empty());
        assert_eq!(years.group_position(&GroupKey::Year(1988)), Some(2));

        let genres = arrange(catalog.clone(), &view("Genres"), &HashMap::new());
        let names: Vec<&str> = genres.groups.iter().map(|group| group.title.as_str()).collect();
        assert_eq!(names, ["Pop", "Post-Rock", "Rock", UNKNOWN_GROUP], "Rock and rock are one genre");
        let rock = &genres.groups[2];
        assert_eq!(rock.key, GroupKey::Genre("rock".into()));
        assert_eq!(titles(&genres, &rock.albums), ["“Heroes”", "Alpha", "Beta"], "by artist, then year");
        assert_eq!(rock.covers.len(), 2);

        let decades = View { group: GroupBy::Decade, ..view("Years") };
        let decades = arrange(catalog, &decades, &HashMap::new());
        let names: Vec<&str> = decades.groups.iter().map(|group| group.title.as_str()).collect();
        assert_eq!(names, ["1990s", "1980s", "1970s", UNKNOWN_GROUP]);
        assert!(decades.generation > years.generation, "every arrangement has a new generation");
        assert!(decades.letters.is_empty());
        assert!(genres.has_letter_index() && genres.letters.len() == genres.unit_count());
    }

    #[test]
    fn only_views_in_the_order_of_a_name_have_a_letter_index() {
        let catalog = sample();
        for (name, indexed) in [
            ("Albums", true),
            ("Artists", true),
            ("Years", false),
            ("Genres", true),
            ("Recently added", false),
            ("Recently played", false),
        ] {
            let view = arrange(catalog.clone(), &view(name), &HashMap::new());
            assert_eq!(view.has_letter_index(), indexed, "{name}");
            assert_eq!(view.letter_index().is_empty(), !indexed, "{name}");
            assert_eq!(view.letters.len(), if indexed { view.unit_count() } else { 0 }, "{name}");
        }
        let by_artist = View { sort: SortKey::Artist, ..view("Recently added") };
        assert!(arrange(catalog.clone(), &by_artist, &HashMap::new()).has_letter_index());
        let by_year = View { sort: SortKey::Year, ..view("Albums") };
        assert!(!arrange(catalog, &by_year, &HashMap::new()).has_letter_index());
    }

    #[test]
    fn a_collage_spreads_over_the_albums() {
        let specs: Vec<AlbumSpec> =
            (0..10).map(|n| AlbumSpec::new(&format!("Album {n}"), "Prolific", 1990 + n).cover()).collect();
        let catalog = library(&specs);
        let view = arrange(catalog.clone(), &view("Artists"), &HashMap::new());
        let library = catalog.library();
        let cover_of = |title: &str| {
            library.albums.iter().find(|a| a.title == title).and_then(|a| a.cover.as_ref()).map(|c| c.key)
        };
        let expected: Vec<CoverKey> =
            ["Album 0", "Album 2", "Album 5", "Album 7"].iter().filter_map(|title| cover_of(title)).collect();
        assert_eq!(view.groups[0].covers, expected);
    }

    #[test]
    fn letters() {
        assert_eq!(index_letter("abba"), IndexLetter::Latin('A'));
        assert_eq!(index_letter("  ...and Justice for All"), IndexLetter::Latin('A'));
        assert_eq!(index_letter("21st Century"), IndexLetter::Number);
        assert_eq!(index_letter("Ёлка"), IndexLetter::Cyrillic);
        assert_eq!(index_letter("Ωmega"), IndexLetter::Other);
        assert_eq!(index_letter("Øresund"), IndexLetter::Latin('O'));
        assert_eq!(index_letter(""), IndexLetter::Number);
        assert_eq!(IndexLetter::Cyrillic.to_string(), "А–Я");
    }

    #[test]
    fn group_names_order_with_unknown_last() {
        let a = GroupName::number(1990, "1990".into());
        let b = GroupName::number(2000, "2000".into());
        let unknown = GroupName::unknown(true);
        assert_eq!(a.compare(&b, SortOrder::Ascending), Ordering::Less);
        assert_eq!(a.compare(&b, SortOrder::Descending), Ordering::Greater);
        assert_eq!(unknown.compare(&a, SortOrder::Descending), Ordering::Greater);
        assert_eq!(unknown.compare(&a, SortOrder::Ascending), Ordering::Greater);
        let x = GroupName::text("apple", None);
        let y = GroupName::text("Banana", None);
        assert_eq!(x.compare(&y, SortOrder::Ascending), Ordering::Less, "case does not matter");
        let sorted = GroupName::text("The Beatles", Some("Beatles, The"));
        assert_eq!(sorted.compare(&y, SortOrder::Ascending), Ordering::Greater, "the sort name counts");
    }

    #[test]
    fn sort_values_put_missing_values_last() {
        let value = |primary| SortValue { primary, title: "t".into() };
        let early = value(Primary::Number(Some(1)));
        let late = value(Primary::Number(Some(2)));
        let never = value(Primary::Number(None));
        assert_eq!(early.compare(&late, SortOrder::Descending), Ordering::Greater);
        assert_eq!(never.compare(&late, SortOrder::Descending), Ordering::Greater);
        assert_eq!(never.compare(&early, SortOrder::Ascending), Ordering::Greater);
        let titled = |title: &str| SortValue { primary: Primary::None, title: title.into() };
        assert_eq!(titled("a").compare(&titled("b"), SortOrder::Descending), Ordering::Greater);
    }
}
