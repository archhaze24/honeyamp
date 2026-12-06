//! Browse views arranged: the albums of a [`View`] in its groups and order.
//!
//! [`arrange`] turns the description of a view (from the config file) into the list the
//! album grid shows. Text is compared case-insensitively; albums without a year, a genre
//! or a play come after the others whatever the direction, and so do their groups.
//! "Date added" is the newest modification time of an album's files: the library keeps no
//! other date, and a new album's files are new.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::SystemTime;

use honeyamp_library::ids::fold_name;
use honeyamp_library::{Album, AlbumId, AlbumKey};

use crate::catalog::Catalog;
use crate::config::{GroupBy, SortKey, SortOrder, View};

/// A view's albums, grouped and ordered.
#[derive(Debug)]
pub struct ArrangedView {
    /// The view's name.
    pub name: String,
    /// The groups in order. A view that groups by nothing has one group with an empty
    /// title.
    pub groups: Vec<ViewGroup>,
    /// The catalog the album ids belong to.
    pub catalog: Arc<Catalog>,
}

/// One group of a view: an artist, a year, a decade or a genre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewGroup {
    /// The heading: the artist, `1997`, `1990s`, the genre, or `Unknown` for albums
    /// without the value. Empty when the view groups by nothing.
    pub title: String,
    /// The albums in order, as ids into the catalog's library.
    pub albums: Vec<AlbumId>,
}

/// The heading of the group of albums that lack the grouped value.
pub const UNKNOWN_GROUP: &str = "Unknown";

impl ArrangedView {
    /// Every album of the view in order. With grouping by genre an album appears once per
    /// genre.
    pub fn albums(&self) -> impl Iterator<Item = AlbumId> + '_ {
        self.groups.iter().flat_map(|group| group.albums.iter().copied())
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

/// Arranges the catalog's albums as `view` says. `last_played` gives when each album was
/// last played, for [`SortKey::LastPlayed`].
pub fn arrange(catalog: Arc<Catalog>, view: &View, last_played: &HashMap<AlbumKey, SystemTime>) -> ArrangedView {
    let library = catalog.library().clone();
    let mut grouped: BTreeMap<GroupName, Vec<AlbumId>> = BTreeMap::new();
    for &id in catalog.albums() {
        let Some(album) = library.album(id) else { continue };
        for name in group_names(view.group, album, &library) {
            grouped.entry(name).or_default().push(id);
        }
    }
    let mut groups: Vec<(GroupName, Vec<AlbumId>)> = grouped.into_iter().collect();
    groups.sort_by(|(a, _), (b, _)| a.compare(b, view.group_order));
    let groups = groups
        .into_iter()
        .map(|(name, mut albums)| {
            let keys: HashMap<AlbumId, SortValue> = albums
                .iter()
                .filter_map(|&id| Some((id, sort_value(view.sort, library.album(id)?, last_played))))
                .collect();
            albums.sort_by(|a, b| match (keys.get(a), keys.get(b)) {
                (Some(x), Some(y)) => x.compare(y, view.order).then(a.cmp(b)),
                _ => a.cmp(b),
            });
            ViewGroup { title: name.title, albums }
        })
        .collect();
    ArrangedView { name: view.name.clone(), groups, catalog }
}

/// A group's heading with what it sorts by.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct GroupName {
    /// Known values first, then the unknown group.
    unknown: bool,
    number: Option<u16>,
    folded: String,
    title: String,
}

impl GroupName {
    fn text(title: &str, sort: Option<&str>) -> GroupName {
        GroupName { unknown: false, number: None, folded: fold_name(sort.unwrap_or(title)), title: title.to_string() }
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

fn group_names(group: GroupBy, album: &Album, library: &honeyamp_library::Library) -> Vec<GroupName> {
    match group {
        GroupBy::None => vec![GroupName::unknown(false)],
        GroupBy::Artist if album.artist.trim().is_empty() => vec![GroupName::unknown(true)],
        GroupBy::Artist => vec![GroupName::text(&album.artist, album.artist_sort.as_deref())],
        GroupBy::Year => match album.year {
            Some(year) => vec![GroupName::number(year, year.to_string())],
            None => vec![GroupName::unknown(true)],
        },
        GroupBy::Decade => match album.year {
            Some(year) => {
                let decade = year - year % 10;
                vec![GroupName::number(decade, format!("{decade}s"))]
            }
            None => vec![GroupName::unknown(true)],
        },
        GroupBy::Genre => {
            let names: Vec<GroupName> = album
                .genres
                .iter()
                .filter_map(|&id| library.genre(id))
                .map(|genre| GroupName::text(genre, None))
                .collect();
            if names.is_empty() { vec![GroupName::unknown(true)] } else { names }
        }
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
    let title = fold_name(&album.title);
    let primary = match key {
        SortKey::Title => Primary::None,
        SortKey::Artist => Primary::Text(fold_name(album.artist_sort.as_deref().unwrap_or(&album.artist)), album.year),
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
        let by_title = match self.primary {
            // Sorting by title follows the view's direction; as a tie-breaker it is A to Z.
            Primary::None => directed(self.title.cmp(&other.title), order),
            _ => self.title.cmp(&other.title),
        };
        primary.then(by_title)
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
    use crate::config::default_views;

    #[test]
    fn an_empty_catalog_has_no_albums() {
        let catalog = Arc::new(Catalog::new(Arc::new(honeyamp_library::Library::default())));
        let view = arrange(catalog, &default_views()[0], &HashMap::new());
        assert_eq!(view.albums().count(), 0);
        assert_eq!(view.album_after(None), None);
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
