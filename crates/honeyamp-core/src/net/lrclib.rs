//! Asking [LRCLIB](https://lrclib.net) for the lyrics of a track.
//!
//! `GET /api/get` with the artist, title, album and duration finds a track when LRCLIB
//! knows it by those (it takes the duration within two seconds); when it answers that it
//! does not, `GET /api/search` by title and artist is tried, and its best record taken:
//! the same title and artist, the duration within two seconds, synced lyrics before plain.

use honeyamp_library::ids::fold_name;
use serde::Deserialize;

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
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

impl Record {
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

    /// How good a match for `query` the record is; `None` when it is not one.
    fn rank(&self, query: &Query) -> Option<u8> {
        if fold_name(&self.track_name) != fold_name(&query.title) {
            return None;
        }
        let (theirs, ours) = (fold_name(&self.artist_name), fold_name(&query.artist));
        // "A feat. B" against "A": one credit holds the other.
        if theirs != ours && !theirs.contains(&ours) && !ours.contains(&theirs) {
            return None;
        }
        if let (Some(duration), Some(wanted)) = (self.duration, query.duration_s)
            && (duration - f64::from(wanted)).abs() > DURATION_SLACK
        {
            return None;
        }
        let lyrics = if self.synced_lyrics.as_deref().is_some_and(|text| !text.trim().is_empty()) {
            3
        } else if self.plain_lyrics.as_deref().is_some_and(|text| !text.trim().is_empty()) {
            2
        } else if self.instrumental {
            1
        } else {
            0
        };
        Some(lyrics * 2 + u8::from(theirs == ours))
    }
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
                    return Ok(record.found());
                }
            }
            404 => {}
            status => return Err(HttpError::Transport(format!("LRCLIB answered {status}"))),
        }
    }
    let url = format!("{BASE}/search?track_name={}&artist_name={}", encode(&query.title), encode(&query.artist));
    let response = gate.get(Service::Lrclib, &url)?;
    match response.status {
        200 => {}
        404 => return Ok(Found::Nothing),
        status => return Err(HttpError::Transport(format!("LRCLIB answered {status}"))),
    }
    let records: Vec<Record> = serde_json::from_slice(&response.body).unwrap_or_default();
    let best =
        records.into_iter().filter_map(|record| Some((record.rank(query)?, record))).max_by_key(|(rank, _)| *rank);
    Ok(best.map_or(Found::Nothing, |(_, record)| record.found()))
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
    fn nothing_found_and_server_trouble_are_told_apart() {
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/search?", 200, "[]");
        assert_eq!(fetch_with(fixtures).0, Ok(Found::Nothing));
        let fixtures = Fixtures::default();
        fixtures.answer("https://lrclib.net/api/get?", 503, "busy");
        assert!(matches!(fetch_with(fixtures).0, Err(HttpError::Transport(_))));
    }
}
