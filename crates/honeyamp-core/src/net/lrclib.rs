//! Asking [LRCLIB](https://lrclib.net) for the lyrics of a track.
//!
//! `GET /api/get` with the artist, title, album and duration finds a track when LRCLIB
//! knows it by those (it takes the duration within two seconds). When it answers that it
//! does not, or has no synced lyrics, `GET /api/search` by title and artist is tried, and
//! again with the first credited artist alone for "A feat. B" (LRCLIB often lists only
//! "A"). A record of a search matches when its title and artist agree, ignoring case,
//! punctuation and Unicode variants (for the artist the first credited name is enough),
//! and its duration is within two seconds. Of the matches, synced lyrics come first, then
//! the closest duration; the album only breaks ties, so a single released on a
//! compilation still finds its lyrics.

use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

use super::{Gate, HttpError, Service, encode};

const BASE: &str = "https://lrclib.net/api";

/// How far the duration of a record may be from the track's, in seconds: LRCLIB's own
/// rule for `/api/get`.
const DURATION_SLACK: f64 = 2.0;

/// The track to find.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Query {
    pub(crate) artist: String,
    pub(crate) title: String,
    pub(crate) album: String,
    /// In whole seconds; `None` when unknown.
    pub(crate) duration_s: Option<u32>,
}

impl Query {
    pub(crate) fn for_track(library: &honeyamp_library::Library, track: &honeyamp_library::Track) -> Query {
        let album = library
            .album(track.album)
            .filter(|album| album.kind != honeyamp_library::AlbumKind::NonAlbumTracks)
            .map_or(String::new(), |album| album.title.clone());
        Query {
            artist: track.artist.clone(),
            title: track.title.clone(),
            album,
            duration_s: (track.duration_ms > 0).then(|| track.duration_ms.saturating_add(500) / 1000),
        }
    }
}

/// What LRCLIB has for a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// Synced lyrics, as LRC text.
    Synced(String),
    /// Lyrics without times only.
    Plain(String),
    /// The track is marked instrumental.
    Instrumental,
    /// LRCLIB does not know the track.
    Nothing,
}

/// One record of LRCLIB.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    album_name: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

impl Record {
    /// Whether the record has lyrics with times.
    fn is_synced(&self) -> bool {
        !self.instrumental
            && self.synced_lyrics.as_deref().is_some_and(|text| honeyamp_library::lrc::parse(text).is_synced())
    }

    fn found(self) -> Found {
        let synced = self.synced_lyrics.filter(|text| honeyamp_library::lrc::parse(text).is_synced());
        let plain = self.plain_lyrics.filter(|text| !text.trim().is_empty());
        match (self.instrumental, synced, plain) {
            (true, _, _) => Found::Instrumental,
            (false, Some(synced), _) => Found::Synced(synced),
            (false, None, Some(plain)) => Found::Plain(plain),
            (false, None, None) => Found::Nothing,
        }
    }

    /// How far the record's duration is from the track's, in seconds, when the record is
    /// a match for `query`; `None` when it is not one. A track of unknown length takes
    /// any duration, at a distance of 0.
    fn distance(&self, query: &Query) -> Option<f64> {
        if normalize(&self.track_name) != normalize(&query.title) || !same_artist(&self.artist_name, &query.artist) {
            return None;
        }
        let Some(wanted) = query.duration_s else { return Some(0.0) };
        let duration = self.duration.filter(|duration| duration.is_finite() && *duration > 0.0)?;
        let distance = (duration - f64::from(wanted)).abs();
        (distance <= DURATION_SLACK).then_some(distance)
    }
}

/// A title or a name for comparing: NFKC, lower case, letters and digits only.
fn normalize(value: &str) -> String {
    value.nfkc().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()).collect()
}

/// Separators between credited artists, compared in ASCII lower case.
const ARTIST_SEPARATORS: [&str; 11] =
    [" feat. ", " feat ", " ft. ", " ft ", " featuring ", " with ", " & ", ", ", " x ", "/", "; "];

/// The first credited artist: "A feat. B", "A & B" and "A, B" all give "A".
fn primary_artist(artist: &str) -> &str {
    // ASCII lower case keeps byte offsets, so they are valid in `artist` too.
    let lower = artist.to_ascii_lowercase();
    let end = ARTIST_SEPARATORS.iter().filter_map(|separator| lower.find(separator)).min().unwrap_or(artist.len());
    let primary = artist[..end].trim();
    if primary.is_empty() { artist } else { primary }
}

/// The same artist: the whole credit matches, or at least the first credited artist does.
fn same_artist(record: &str, track: &str) -> bool {
    normalize(record) == normalize(track) || normalize(primary_artist(record)) == normalize(primary_artist(track))
}

/// The best match for `query` of a search answer: synced lyrics first, then the closest
/// duration, then the track's own album; of equals, the first in LRCLIB's order.
fn best_of(records: Vec<Record>, query: &Query) -> Option<Record> {
    let album = normalize(&query.album);
    let mut best: Option<((bool, f64, bool), Record)> = None;
    for record in records {
        let Some(distance) = record.distance(query) else { continue };
        let key = (!record.is_synced(), distance, normalize(&record.album_name) != album);
        let better = best
            .as_ref()
            .is_none_or(|(kept, _)| key.0.cmp(&kept.0).then(key.1.total_cmp(&kept.1)).then(key.2.cmp(&kept.2)).is_lt());
        if better {
            best = Some((key, record));
        }
    }
    best.map(|(_, record)| record)
}

/// Asks LRCLIB for the lyrics of the track.
///
/// # Errors
///
/// When there was no answer, or an answer that says nothing (a server error, too many
/// requests): worth asking again later, unlike [`Found::Nothing`].
pub(crate) fn fetch(gate: &Gate, query: &Query) -> Result<Found, HttpError> {
    if query.title.trim().is_empty() {
        return Ok(Found::Nothing);
    }
    // Plain lyrics or an instrumental mark found on the way, kept while synced lyrics
    // may still turn up.
    let mut fallback = Found::Nothing;
    if let Some(duration) = query.duration_s {
        let url = format!(
            "{BASE}/get?artist_name={}&track_name={}&album_name={}&duration={duration}",
            encode(&query.artist),
            encode(&query.title),
            encode(&query.album),
        );
        let response = gate.get(Service::Lrclib, &url)?;
        match response.status {
            200 => {
                if let Ok(record) = serde_json::from_slice::<Record>(&response.body) {
                    match record.found() {
                        found @ (Found::Synced(_) | Found::Instrumental) => return Ok(found),
                        found => fallback = found,
                    }
                }
            }
            404 => {}
            status => return Err(HttpError::Transport(format!("LRCLIB answered {status}"))),
        }
    }
    let primary = primary_artist(&query.artist);
    let artists = std::iter::once(query.artist.as_str()).chain((primary.len() < query.artist.len()).then_some(primary));
    for artist in artists {
        let url = format!("{BASE}/search?track_name={}&artist_name={}", encode(&query.title), encode(artist));
        let response = gate.get(Service::Lrclib, &url)?;
        match response.status {
            200 => {}
            404 => continue,
            status => return Err(HttpError::Transport(format!("LRCLIB answered {status}"))),
        }
        let records: Vec<Record> = serde_json::from_slice(&response.body).unwrap_or_default();
        match best_of(records, query).map(Record::found) {
            Some(found @ Found::Synced(_)) => return Ok(found),
            Some(found) if fallback == Found::Nothing => fallback = found,
            _ => {}
        }
    }
    Ok(fallback)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::net::NetworkSwitch;
    use crate::net::fixture::Fixtures;

    fn query() -> Query {
        Query {
            artist: "The Tin Foxes".into(),
            title: "Lanterns".into(),
            album: "Quiet Water".into(),
            duration_s: Some(201),
        }
    }

    const SYNCED: &str = r#"{"id":7,"trackName":"Lanterns","artistName":"The Tin Foxes","albumName":"Quiet Water",
        "duration":201.0,"instrumental":false,"plainLyrics":"One\nTwo","syncedLyrics":"[00:01.00] One\n[00:02.50] Two"}"#;

    fn fetch_with(fixtures: Fixtures) -> (Result<Found, HttpError>, Vec<String>) {
        let fixtures = Arc::new(fixtures);
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        (fetch(&gate, &query()), fixtures.asked())
    }

    #[test]
    fn get_finds_synced_lyrics() {
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 200, SYNCED);
        let (found, asked) = fetch_with(fixtures);
        assert_eq!(found, Ok(Found::Synced("[00:01.00] One\n[00:02.50] Two".into())));
        assert_eq!(
            asked,
            [
                "https://lrclib.net/api/get?artist_name=The%20Tin%20Foxes&track_name=Lanterns&album_name=Quiet%20Water&duration=201"
            ]
        );
    }

    #[test]
    fn instrumental_and_plain_records() {
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 200, r#"{"instrumental":true,"plainLyrics":null}"#);
        assert_eq!(fetch_with(fixtures).0, Ok(Found::Instrumental));
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 200, r#"{"plainLyrics":"Just words","syncedLyrics":""}"#);
        assert_eq!(fetch_with(fixtures).0, Ok(Found::Plain("Just words".into())));
    }

    #[test]
    fn search_is_the_fallback_and_takes_the_best_match() {
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 404, r#"{"code":404,"name":"TrackNotFound"}"#);
        let records = format!(
            "[{{\"trackName\":\"Lanterns\",\"artistName\":\"Someone Else\",\"duration\":201,\"syncedLyrics\":\"[00:01.00] No\"}},
              {{\"trackName\":\"Lanterns\",\"artistName\":\"The Tin Foxes\",\"duration\":260,\"syncedLyrics\":\"[00:01.00] Long\"}},
              {{\"trackName\":\"lanterns\",\"artistName\":\"the tin foxes\",\"duration\":200,\"plainLyrics\":\"Plain\"}},
              {SYNCED}]"
        );
        fixtures.answer("https://lrclib.net/api/search?", 200, records);
        let (found, asked) = fetch_with(fixtures);
        assert_eq!(found, Ok(Found::Synced("[00:01.00] One\n[00:02.50] Two".into())));
        assert_eq!(asked.len(), 2);
        assert!(
            asked[1].starts_with("https://lrclib.net/api/search?track_name=Lanterns&artist_name=The%20Tin%20Foxes")
        );
    }

    #[test]
    fn names_compare_without_case_punctuation_or_width() {
        assert_eq!(normalize("Ｌanterns (Live!)"), normalize("lanterns live"));
        assert_eq!(normalize("Sigur Rós"), "sigurrós");
        assert_eq!(primary_artist("The Tin Foxes feat. Mira"), "The Tin Foxes");
        assert_eq!(primary_artist("A & B"), "A");
        assert_eq!(primary_artist("Solo"), "Solo");
        assert!(same_artist("the tin foxes", "The Tin Foxes feat. Mira"));
        assert!(same_artist("The Tin Foxes, Mira", "The Tin Foxes feat. Mira"));
        assert!(!same_artist("Mira", "The Tin Foxes feat. Mira"));
    }

    #[test]
    fn the_closest_duration_wins_and_the_album_breaks_ties() {
        let record = |album: &str, duration: f64, lyrics: &str| Record {
            track_name: "Lanterns".into(),
            artist_name: "The Tin Foxes".into(),
            album_name: album.into(),
            duration: Some(duration),
            instrumental: false,
            plain_lyrics: None,
            synced_lyrics: Some(format!("[00:01.00] {lyrics}")),
        };
        let pick = |records| best_of(records, &query()).map(Record::found);
        let farther = record("Quiet Water", 202.5, "Farther");
        let closer = record("Singles", 201.4, "Closer");
        assert_eq!(pick(vec![farther, closer]), Some(Found::Synced("[00:01.00] Closer".into())));
        let other = record("Singles", 201.0, "Other album");
        let own = record("Quiet Water", 201.0, "Own album");
        assert_eq!(pick(vec![other, own]), Some(Found::Synced("[00:01.00] Own album".into())));
        let mut plain = record("Quiet Water", 201.0, "");
        plain.synced_lyrics = None;
        plain.plain_lyrics = Some("Plain".into());
        let synced = record("Singles", 202.0, "Synced");
        assert_eq!(pick(vec![plain, synced]), Some(Found::Synced("[00:01.00] Synced".into())), "synced first");
    }

    #[test]
    fn a_featured_artist_is_searched_again_by_the_main_artist() {
        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer("https://lrclib.net/api/get?", 404, r#"{"code":404}"#);
        fixtures.answer(
            "https://lrclib.net/api/search?track_name=Lanterns&artist_name=The%20Tin%20Foxes%20",
            200,
            "[]",
        );
        fixtures.answer("https://lrclib.net/api/search?", 200, format!("[{SYNCED}]"));
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let featured = Query { artist: "The Tin Foxes feat. Mira".into(), ..query() };
        assert_eq!(fetch(&gate, &featured), Ok(Found::Synced("[00:01.00] One\n[00:02.50] Two".into())));
        let asked = fixtures.asked();
        assert_eq!(asked.len(), 3);
        assert!(asked[2].ends_with("&artist_name=The%20Tin%20Foxes"), "{asked:?}");
    }

    #[test]
    fn plain_lyrics_from_get_wait_for_a_search_with_synced_ones() {
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 200, r#"{"plainLyrics":"Just words"}"#);
        fixtures.answer("https://lrclib.net/api/search?", 200, format!("[{SYNCED}]"));
        assert_eq!(fetch_with(fixtures).0, Ok(Found::Synced("[00:01.00] One\n[00:02.50] Two".into())));
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 200, r#"{"plainLyrics":"Just words"}"#);
        fixtures.answer("https://lrclib.net/api/search?", 200, "[]");
        assert_eq!(fetch_with(fixtures).0, Ok(Found::Plain("Just words".into())));
    }

    #[test]
    fn nothing_found_and_server_trouble_are_told_apart() {
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/search?", 200, "[]");
        assert_eq!(fetch_with(fixtures).0, Ok(Found::Nothing));
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 503, "busy");
        assert!(matches!(fetch_with(fixtures).0, Err(HttpError::Transport(_))));
    }
}
