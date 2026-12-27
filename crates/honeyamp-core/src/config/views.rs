//! Browse views: ways to arrange the grid, defined as data in the config file.
//!
//! A view groups albums by a tag (or not at all) and sorts them by a key. A view that
//! groups shows one tile per group (an artist, a year, a genre), which opens to its
//! albums; one that does not shows the albums themselves. [`crate::browse`] computes the
//! groups and the order from the library; this module only describes them.

use serde::Deserialize;

use super::Config;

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
    #[serde(deserialize_with = "view_name")]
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

// A tab sends its own name to the same lookup as `:view`, which trims its argument.
fn view_name<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    super::non_empty(deserializer).map(|name| name.trim().to_owned())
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

/// The position of the view the `view` command names: the view with that name (ignoring
/// case), else the view with that number (`1` is the first), else, for the name of a
/// default view (`Artists`), the view at that default's place, so that `gr` keeps
/// reaching the second view after the views were renamed.
///
/// ```
/// use honeyamp_core::config::{default_views, resolve_view};
///
/// let mut views = default_views();
/// assert_eq!(resolve_view(&views, "years"), Some(2));
/// assert_eq!(resolve_view(&views, "4"), Some(3));
/// views[1].name = "Musicians".into();
/// assert_eq!(resolve_view(&views, "Artists"), Some(1));
/// assert_eq!(resolve_view(&views, "Nope"), None);
/// ```
pub fn resolve_view(views: &[View], name: &str) -> Option<usize> {
    let wanted = name.trim().to_lowercase();
    let by_name = |views: &[View]| views.iter().position(|view| view.name.to_lowercase() == wanted);
    let by_number =
        || name.trim().parse::<usize>().ok().filter(|number| (1..=views.len()).contains(number)).map(|n| n - 1);
    by_name(views).or_else(by_number).or_else(|| by_name(&default_views()).filter(|&position| position < views.len()))
}

impl Config {
    /// The built-in tab uses a separate name if an album view already owns this one.
    pub fn playlist_tab(&self) -> Option<&'static str> {
        if !self.library.playlists {
            return None;
        }
        ["Playlists", "Playlists (built-in)"]
            .into_iter()
            .find(|name| !self.views.iter().any(|view| view.name.trim().eq_ignore_ascii_case(name)))
    }

    pub(crate) fn playlist_index(&self) -> Option<usize> {
        self.playlist_tab().map(|_| (self.library.playlist_position.get() - 1).min(self.views.len()))
    }

    pub(crate) fn tab_view(&self, index: usize) -> Option<&View> {
        let album = match self.playlist_index() {
            Some(slot) if slot == index => return None,
            Some(slot) if slot < index => index - 1,
            _ => index,
        };
        self.views.get(album)
    }

    /// Tab names in navigation order, before translation.
    pub fn tab_names(&self) -> Vec<String> {
        let mut tabs: Vec<_> = self.views.iter().map(|view| view.name.clone()).collect();
        if let (Some(slot), Some(name)) = (self.playlist_index(), self.playlist_tab()) {
            tabs.insert(slot, name.into());
        }
        tabs
    }

    /// Explicit view names take priority over numeric positions and default aliases.
    pub fn resolve_tab(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        let slot = self.playlist_index();
        if self.playlist_tab().is_some_and(|tab| tab.eq_ignore_ascii_case(name)) {
            return slot;
        }
        if let Ok(number) = name.parse::<usize>()
            && find_view(&self.views, name).is_none()
        {
            return number.checked_sub(1).filter(|&i| i < self.views.len() + usize::from(slot.is_some()));
        }
        resolve_view(&self.views, name).map(|i| i + usize::from(slot.is_some_and(|p| p <= i)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_names_round_trip_through_view_commands() {
        let config = Config::from_toml("[[views]]\nname = '  Live  sessions  '\n").unwrap().config;
        assert_eq!(config.tab_names()[0], "Live  sessions");
        assert_eq!(config.resolve_tab("live  sessions"), Some(0));
        assert_eq!(find_view(&config.views, " Live  sessions "), config.views.first());
        assert!(Config::from_toml("[[views]]\nname = 'First'\n[[views]]\nname = ' first '\n").is_err());
    }

    #[test]
    fn playlist_slot_keeps_numbers_names_and_album_data_in_sync() {
        let mut config = Config::default();
        for position in [5, 1, 3, 99] {
            config.library.playlist_position = std::num::NonZeroUsize::new(position).unwrap();
            let tabs = config.tab_names();
            assert_eq!(tabs[position.min(7) - 1], "Playlists");
            for (index, name) in tabs.iter().enumerate() {
                assert_eq!(config.resolve_tab(name), Some(index));
                assert_eq!(config.resolve_tab(&(index + 1).to_string()), Some(index));
                assert_eq!(config.tab_view(index).map(|v| v.name.as_str()).unwrap_or("Playlists"), name);
            }
        }
        config.library.playlists = false;
        assert_eq!(config.resolve_tab("7"), None);
        assert_eq!(config.tab_view(4).unwrap().name, "Recently added");
    }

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
    fn playlists_follow_album_views_without_taking_over_their_shortcuts() {
        let mut config = Config::default();
        config.views.truncate(1);
        assert_eq!(config.tab_names(), ["Albums", "Playlists"]);
        assert_eq!(config.resolve_tab(" playlists "), Some(1));
        assert_eq!(config.resolve_tab("2"), Some(1));
        assert_eq!(config.resolve_tab("Artists"), None);
        config.views[0].name = "PLAYLISTS".into();
        assert_eq!(config.resolve_tab("Playlists"), Some(0));
        assert_eq!(config.resolve_tab("Playlists (built-in)"), Some(1));
        config.library.playlists = false;
        assert_eq!(config.tab_names(), ["PLAYLISTS"]);
        assert_eq!(config.resolve_tab("2"), None);
        assert_eq!(config.resolve_tab("Playlists (built-in)"), None);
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
