//! Browse views: ways to arrange the grid, defined as data in the config file.
//!
//! A view groups albums by a tag (or not at all) and sorts them by a key. A view that
//! groups shows one tile per group (an artist, a year, a genre), which opens to its
//! albums; one that does not shows the albums themselves. [`crate::browse`] computes the
//! groups and the order from the library; this module only describes them.

use serde::Deserialize;

/// What albums are grouped by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GroupBy {
    /// One group with every album.
    #[default]
    None,
    /// The album artist.
    Artist,
    /// The release year.
    Year,
    /// The decade of the release year.
    Decade,
    /// Each genre of the album; an album with several genres appears in each.
    Genre,
}

impl GroupBy {
    /// The name used in the config file.
    pub fn name(self) -> &'static str {
        match self {
            GroupBy::None => "none",
            GroupBy::Artist => "artist",
            GroupBy::Year => "year",
            GroupBy::Decade => "decade",
            GroupBy::Genre => "genre",
        }
    }
}

/// What albums are sorted by within a group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortKey {
    /// The album title.
    #[default]
    Title,
    /// The album artist (by its sort name where there is one), then the year.
    Artist,
    /// The release year, then the title.
    Year,
    /// When the album appeared in the library.
    DateAdded,
    /// When the album was last played; albums never played come last.
    LastPlayed,
}

impl SortKey {
    /// The name used in the config file.
    pub fn name(self) -> &'static str {
        match self {
            SortKey::Title => "title",
            SortKey::Artist => "artist",
            SortKey::Year => "year",
            SortKey::DateAdded => "date-added",
            SortKey::LastPlayed => "last-played",
        }
    }
}

/// A sort direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortOrder {
    /// Smallest first: A to Z, oldest first.
    #[default]
    Ascending,
    /// Largest first: Z to A, newest first.
    Descending,
}

impl SortOrder {
    /// The name used in the config file.
    pub fn name(self) -> &'static str {
        match self {
            SortOrder::Ascending => "ascending",
            SortOrder::Descending => "descending",
        }
    }
}

/// A browse view: `[[views]]` in the config file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct View {
    /// The name, shown in the view tabs and used by the `view` command. Unique, ignoring
    /// case.
    #[serde(deserialize_with = "super::non_empty")]
    pub name: String,
    /// What albums are grouped by.
    #[serde(default)]
    pub group: GroupBy,
    /// What albums are sorted by within a group.
    #[serde(default)]
    pub sort: SortKey,
    /// The direction of `sort`.
    #[serde(default)]
    pub order: SortOrder,
    /// The order of the groups themselves, by their names or numbers.
    #[serde(default)]
    pub group_order: SortOrder,
}

impl View {
    fn new(name: &str, group: GroupBy, sort: SortKey, order: SortOrder, group_order: SortOrder) -> View {
        View { name: name.to_string(), group, sort, order, group_order }
    }
}

/// The views used when the config file defines none. The first one is the main view.
pub fn default_views() -> Vec<View> {
    use SortOrder::{Ascending, Descending};
    vec![
        View::new("Albums", GroupBy::None, SortKey::Title, Ascending, Ascending),
        View::new("Artists", GroupBy::Artist, SortKey::Year, Ascending, Ascending),
        View::new("Years", GroupBy::Year, SortKey::Artist, Ascending, Descending),
        View::new("Genres", GroupBy::Genre, SortKey::Artist, Ascending, Ascending),
        View::new("Recently added", GroupBy::None, SortKey::DateAdded, Descending, Ascending),
        View::new("Recently played", GroupBy::None, SortKey::LastPlayed, Descending, Ascending),
    ]
}

/// The view named `name`, ignoring case, as the `view` command looks it up.
pub fn find_view<'a>(views: &'a [View], name: &str) -> Option<&'a View> {
    let name = name.trim().to_lowercase();
    views.iter().find(|view| view.name.to_lowercase() == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_start_with_all_albums_by_title() {
        let views = default_views();
        assert_eq!(
            views[0],
            View::new("Albums", GroupBy::None, SortKey::Title, SortOrder::Ascending, SortOrder::Ascending)
        );
        let mut names: Vec<String> = views.iter().map(|v| v.name.to_lowercase()).collect();
        names.dedup();
        assert_eq!(names.len(), views.len());
    }

    #[test]
    fn lookup_ignores_case() {
        let views = default_views();
        assert_eq!(find_view(&views, "recently ADDED").map(|v| v.sort), Some(SortKey::DateAdded));
        assert_eq!(find_view(&views, " years ").map(|v| v.group), Some(GroupBy::Year));
        assert!(find_view(&views, "nope").is_none());
        let cyrillic =
            vec![View::new("Альбомы", GroupBy::None, SortKey::Title, SortOrder::Ascending, SortOrder::Ascending)];
        assert!(find_view(&cyrillic, "альбомы").is_some());
    }
}
