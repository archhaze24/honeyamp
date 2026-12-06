//! Learned ranking: what the listener picked from search results, for which query.
//!
//! A pick is kept under the free text of its query, folded, and counts 1, fading by half
//! every [`SearchPick::HALF_LIFE`]; picking the same result for the same query again adds
//! to what is left. A query being typed is like a stored one when either begins with the
//! other (`lo` and `low` alike lift what was picked for `low`): the weights of every such
//! pick add up per result, and the sum `w` becomes a boost of `w / (w + 1)`, from 0 to 1.
//! The search crate orders by it only within a tier of precision.

use std::collections::HashMap;
use std::time::SystemTime;

use honeyamp_library::{ArtistId, Library};
use honeyamp_search::Kind;

use crate::catalog::Catalog;
use crate::store::SearchPick;

use super::Target;

/// Picks below this weight count for nothing.
const NEGLIGIBLE: f64 = 0.01;

/// The picks of the listener, as the player keeps them in memory.
#[derive(Clone, Debug, Default)]
pub(crate) struct Picks {
    picks: Vec<SearchPick>,
}

/// The free text of a query as picks are kept under it: folded, without filters.
pub(crate) fn pick_query(text: &str) -> String {
    honeyamp_search::fold(honeyamp_search::Query::parse(text).text())
}

/// A target in the text form picks are kept under; a lyric line counts for its track.
pub(crate) fn target_text(target: &Target) -> String {
    match target {
        Target::Album(key) => format!("album:{key}"),
        Target::Track(key) | Target::LyricLine { track: key, .. } => format!("track:{key}"),
        Target::Artist(key) => format!("artist:{key}"),
        // Not found by a search: kept under a name no item of the index has.
        Target::Year(year) => format!("year:{year}"),
        Target::Genre(genre) => format!("genre:{genre}"),
    }
}

/// The item of the search index a target text names in `catalog`.
fn item_of(text: &str, catalog: &Catalog) -> Option<(Kind, u64)> {
    let library: &Library = catalog.library();
    match text.split_once(':')? {
        ("album", key) => catalog.album(key.parse().ok()?).map(|id| (Kind::Album, u64::from(id.0))),
        ("track", key) => catalog.track(key.parse().ok()?).map(|id| (Kind::Track, u64::from(id.0))),
        ("artist", key) => {
            let key = key.parse().ok()?;
            let position = library.artists.iter().position(|artist| artist.key == key)?;
            Some((Kind::Artist, u64::from(ArtistId(u32::try_from(position).ok()?).0)))
        }
        _ => None,
    }
}

impl Picks {
    /// The picks read from the user data.
    pub(crate) fn new(picks: Vec<SearchPick>) -> Picks {
        Picks { picks }
    }

    /// Records that `target` was picked for the query typed as `text` at `now`; returns the
    /// pick to store, or `None` for a query without free text.
    pub(crate) fn record(&mut self, text: &str, target: &Target, now: SystemTime) -> Option<SearchPick> {
        let query = pick_query(text);
        if query.is_empty() {
            return None;
        }
        let target = target_text(target);
        let pick = match self.picks.iter_mut().find(|pick| pick.query == query && pick.target == target) {
            Some(pick) => {
                pick.weight = pick.weight_at(now) + 1.0;
                pick.picked_at = now;
                pick.clone()
            }
            None => {
                let pick = SearchPick { query, target, weight: 1.0, picked_at: now };
                self.picks.push(pick.clone());
                pick
            }
        };
        self.picks.retain(|pick| pick.weight_at(now) >= NEGLIGIBLE);
        Some(pick)
    }

    /// The boosts for the query typed as `text` at `now`, by the items of `catalog`.
    pub(crate) fn boosts(&self, text: &str, catalog: &Catalog, now: SystemTime) -> Vec<(Kind, u64, f32)> {
        let query = pick_query(text);
        if query.is_empty() || self.picks.is_empty() {
            return Vec::new();
        }
        let mut sums: HashMap<&str, f64> = HashMap::new();
        for pick in &self.picks {
            if pick.query.starts_with(&query) || query.starts_with(&pick.query) {
                *sums.entry(&pick.target).or_default() += pick.weight_at(now);
            }
        }
        sums.into_iter()
            .filter(|(_, weight)| *weight >= NEGLIGIBLE)
            .filter_map(|(target, weight)| {
                let (kind, id) = item_of(target, catalog)?;
                Some((kind, id, (weight / (weight + 1.0)) as f32))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::testlib::{AlbumSpec, library};

    #[test]
    fn picks_add_up_fade_and_match_by_beginnings() {
        let catalog = library(&[AlbumSpec::new("Low", "Bowie", 1977), AlbumSpec::new("Lowlands", "Fen", 2001)]);
        let lib: &Arc<Library> = catalog.library();
        let (low, lowlands) = (lib.albums[0].key, lib.albums[1].key);
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let mut picks = Picks::default();
        assert_eq!(picks.record("  year:1977 ", &Target::Album(low), start), None, "no free text");
        let first = picks.record("Low", &Target::Album(lowlands), start).expect("a pick");
        assert_eq!((first.query.as_str(), first.weight), ("low", 1.0));
        picks.record("low", &Target::Album(lowlands), start);
        let boost = |picks: &Picks, text: &str, at: SystemTime| {
            picks.boosts(text, &catalog, at).into_iter().map(|(_, id, weight)| (id, weight)).collect::<Vec<_>>()
        };
        // Two picks: a weight of 2, a boost of 2/3, for the query, its beginning and more.
        for text in ["low", "lo", "lowl", "LOW"] {
            let found = boost(&picks, text, start);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].0, 1);
            assert!((found[0].1 - 2.0 / 3.0).abs() < 1e-6, "{text}: {found:?}");
        }
        assert!(boost(&picks, "fen", start).is_empty());
        // A half-life later the weight is 1, the boost 1/2.
        let later = start + SearchPick::HALF_LIFE;
        assert!((boost(&picks, "low", later)[0].1 - 0.5).abs() < 1e-6);
        // Picking again adds to what is left.
        let again = picks.record("low", &Target::Album(lowlands), later).expect("a pick");
        assert!((again.weight - 2.0).abs() < 1e-9);
        // Long forgotten picks are dropped.
        let much_later = later + SearchPick::HALF_LIFE * 20;
        picks.record("bowie", &Target::Album(low), much_later);
        assert!(boost(&picks, "low", much_later).is_empty());
        assert_eq!(picks.picks.len(), 1);
    }

    #[test]
    fn targets_have_a_text_form_and_lyric_lines_count_for_their_track() {
        let catalog = library(&[AlbumSpec::new("Low", "Bowie", 1977).tracks(&["Speed of Life"])]);
        let lib = catalog.library();
        let track = lib.tracks[0].key;
        let line = Target::LyricLine { track, time: Duration::from_secs(3) };
        assert_eq!(target_text(&line), target_text(&Target::Track(track)));
        assert_eq!(item_of(&target_text(&line), &catalog), Some((Kind::Track, 0)));
        let artist = lib.artists[0].key;
        assert_eq!(item_of(&target_text(&Target::Artist(artist)), &catalog), Some((Kind::Artist, 0)));
        assert_eq!(item_of("album:not-a-key", &catalog), None);
        assert_eq!(item_of("playlist:x", &catalog), None);
    }
}
