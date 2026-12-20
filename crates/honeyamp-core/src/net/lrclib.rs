//! Translate the library's track metadata to the public lyrics interface.

use super::{Gate, HttpError};
use serde_json::json;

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
    pub(crate) fn for_stream(track: &super::playback::Remote) -> Option<Self> {
        Self::from_display(&track.artist, &track.title, &track.album, track.duration_ms)
    }

    fn from_display(artist: &str, title: &str, album: &str, ms: u64) -> Option<Self> {
        // A provider can supply arbitrary display strings. Never forward a link,
        // query string or authorization header as a search term.
        let safe = |s: &str| {
            let lower = s.to_ascii_lowercase();
            s.len() <= 512
                && !s.chars().any(char::is_control)
                && !["//", "=", "www.", "bearer ", "oauth ", "authorization:", "token:", "data:", "file:"]
                    .iter()
                    .any(|marker| lower.contains(marker))
        };
        let (artist, title, album) = (artist.trim(), title.trim(), album.trim());
        if artist.is_empty() || title.is_empty() || artist == "Unknown artist" || !safe(artist) || !safe(title) {
            return None;
        }
        Some(Self {
            artist: artist.into(),
            title: title.into(),
            album: if safe(album) { album.into() } else { String::new() },
            duration_s: u32::try_from(ms.saturating_add(500) / 1000).ok().filter(|s| *s > 0),
        })
    }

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

pub(crate) fn fetch(gate: &Gate, query: &Query) -> Result<Found, HttpError> {
    let reply = super::providers::lyrics(
        gate,
        json!({
            "artist":query.artist,"title":query.title,"album":query.album,"duration_s":query.duration_s
        }),
    )?;
    let text = || {
        reply["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| HttpError::Transport("missing lyrics text".into()))
    };
    match reply["kind"].as_str() {
        Some("synced") => Ok(Found::Synced(text()?)),
        Some("plain") => Ok(Found::Plain(text()?)),
        Some("nothing") => Ok(Found::Nothing),
        Some("instrumental") => Ok(Found::Instrumental),
        _ => Err(HttpError::Transport("unexpected lyrics response".into())),
    }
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

    #[test]
    fn streams_use_only_display_metadata() {
        assert_eq!(Query::from_display("The Tin Foxes", "Lanterns", "Quiet Water", 200600), Some(query()));
        for bad in ["", "https://example.org/song", "Bearer example", "id=example", "a\nb"] {
            assert!(Query::from_display(bad, "Title", "", 0).is_none());
            assert!(Query::from_display("Artist", bad, "", 0).is_none());
        }
        let q = Query::from_display("Artist", "Title", "https://example.org/", 0).unwrap();
        assert!(q.album.is_empty() && q.duration_s.is_none());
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
