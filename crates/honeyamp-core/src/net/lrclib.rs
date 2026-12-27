//! Translate the library's track metadata to the public lyrics interface.

use super::{Gate, HttpError};
use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};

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

    pub(crate) fn from_display(artist: &str, title: &str, album: &str, ms: u64) -> Option<Self> {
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

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct Lyricsfile {
    version: String,
    pub metadata: Metadata,
    #[serde(default)]
    pub lines: Vec<Line>,
    pub plain: Option<String>,
    // Supplied by the provider alongside this file, never by its YAML.
    #[serde(skip)]
    pub line_edition: Option<LineEdition>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum LineEdition {
    File(Box<Lyricsfile>),
    Lrc(String),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct Metadata {
    title: String,
    artist: String,
    album: Option<String>,
    duration_ms: Option<u32>,
    offset_ms: Option<i64>,
    pub language: Option<String>,
    #[serde(default)]
    pub instrumental: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct Line {
    #[serde(flatten)]
    pub timing: Segment,
    #[serde(default)]
    pub words: Vec<Segment>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct Segment {
    pub text: String,
    pub start_ms: u32,
    pub end_ms: Option<u32>,
}

// Charge expanded values while reading, before YAML aliases can allocate
// unbounded copies. Accept only the scalar types in Lyricsfile 1.0.
#[derive(Clone, Copy)]
struct Document<'a> {
    remaining: &'a std::cell::Cell<usize>,
    depth: usize,
}

impl Document<'_> {
    fn charge<E: serde::de::Error>(&self, bytes: usize) -> Result<(), E> {
        self.remaining.set(self.remaining.get().checked_sub(bytes).ok_or_else(|| E::custom("oversized Lyricsfile"))?);
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for Document<'_> {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(mut self, de: D) -> Result<Value, D::Error> {
        if self.depth >= 10 {
            return Err(D::Error::custom("nested Lyricsfile"));
        }
        self.charge(16)?;
        self.depth += 1;
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Document<'_> {
    type Value = Value;

    fn expecting(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str("a Lyricsfile value")
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Value, E> {
        self.charge(text.len())?;
        Ok(Value::from(text))
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(self)? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut fields = serde_json::Map::new();
        while let Some(key) = map.next_key_seed(self)? {
            let Value::String(key) = key else { return Err(A::Error::custom("invalid Lyricsfile key")) };
            if fields.insert(key, map.next_value_seed(self)?).is_some() {
                return Err(A::Error::custom("duplicate Lyricsfile key"));
            }
        }
        Ok(Value::Object(fields))
    }
}

impl Lyricsfile {
    fn parse(source: &str) -> Option<Self> {
        if source.len() > 256 * 1024 {
            return None;
        }
        let remaining = std::cell::Cell::new(1024 * 1024);
        let document = Document { remaining: &remaining, depth: 0 };
        let value = document.deserialize(yaml_serde::Deserializer::from_str(source)).ok()?;
        serde_json::from_value::<Self>(value).ok()?.validated()
    }

    fn rank(&self) -> u8 {
        if self.lines.iter().any(|line| !line.words.is_empty()) {
            0
        } else if !self.lines.is_empty() {
            1
        } else {
            2
        }
    }

    pub(crate) fn validated(mut self) -> Option<Self> {
        let valid = |s: &Segment| s.end_ms.is_none_or(|end| end >= s.start_ms);
        let text = self.plain.as_ref().is_some_and(|s| !s.trim().is_empty())
            || self.lines.iter().any(|line| !line.timing.text.trim().is_empty());
        if self.version != "1.0"
            || self.metadata.instrumental == text
            || (self.metadata.instrumental && !self.lines.is_empty())
            || !self.lines.iter().all(|line| valid(&line.timing) && line.words.iter().all(valid))
        {
            return None;
        }
        // A timed separator alone does not make the plain edition synced.
        if self.lines.iter().all(|line| line.timing.text.trim().is_empty()) {
            self.lines.clear();
        }
        self.lines.sort_by_key(|line| line.timing.start_ms);
        Some(self)
    }
}

/// What LRCLIB has for a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    Lyricsfile(Box<Lyricsfile>),
    /// Synced lyrics, as LRC text.
    Synced(String),
    /// Lyrics without times only.
    Plain(String),
    /// The track is marked instrumental.
    Instrumental,
    /// LRCLIB does not know the track.
    Nothing,
}

impl Found {
    pub(crate) fn synced(&self) -> bool {
        matches!(self, Self::Synced(_)) || matches!(self, Self::Lyricsfile(file) if !file.lines.is_empty())
    }
}

pub(crate) fn fetch(gate: &Gate, query: &Query) -> Result<Found, HttpError> {
    let reply = super::providers::lyrics(
        gate,
        json!({
            "artist":query.artist,"title":query.title,"album":query.album,"duration_s":query.duration_s
        }),
    )?;
    decode(reply)
}

/// Empty timed lines can mark rests, but a document made entirely of rests
/// should not displace a cached recording with lyrics.
pub(super) fn usable_lrc(text: &str) -> bool {
    honeyamp_library::lrc::parse(text).lines.iter().any(|line| !line.text.is_empty())
}

fn decode(reply: serde_json::Value) -> Result<Found, HttpError> {
    let alternatives = reply["alternatives"].as_array().into_iter().flatten();
    let mut words = None;
    let mut lines = None;
    let mut untimed = None;
    for file in
        std::iter::once(&reply["lyricsfile"]).chain(alternatives).filter_map(|v| v.as_str().and_then(Lyricsfile::parse))
    {
        let slot = match file.rank() {
            0 => &mut words,
            1 => &mut lines,
            _ => &mut untimed,
        };
        slot.get_or_insert(file);
        if words.is_some() && lines.is_some() {
            break;
        }
    }
    let synced = || reply["text"].as_str().filter(|lrc| reply["kind"] == "synced" && usable_lrc(lrc));
    if let Some(mut file) = words {
        file.line_edition =
            lines.map(|f| LineEdition::File(Box::new(f))).or_else(|| synced().map(|s| LineEdition::Lrc(s.to_owned())));
        return Ok(Found::Lyricsfile(Box::new(file)));
    }
    if let Some(file) = lines.or(untimed) {
        if file.lines.is_empty()
            && let Some(lrc) = synced()
        {
            return Ok(Found::Synced(lrc.to_owned()));
        }
        return Ok(Found::Lyricsfile(Box::new(file)));
    }
    let text = || {
        reply["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| HttpError::Transport("missing lyrics text".into()))
    };
    match reply["kind"].as_str() {
        Some("synced") => synced()
            .map(|s| Found::Synced(s.to_owned()))
            .ok_or_else(|| HttpError::Transport("missing timed lyrics".into())),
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
    fn a_guest_in_the_title_matches_a_stream_only_with_the_same_credits_and_timing() {
        let fixtures = Arc::new(Fixtures::default());
        let search = "https://lrclib.net/api/search?track_name=Lanterns&artist_name=";
        for artist in ["The%20Tin%20Foxes", "The%20Tin"] {
            fixtures.answer(
                &format!("{search}{artist}"),
                200,
                json!([{
                    "trackName":"Lanterns", "artistName":"The Tin Foxes feat. Mira", "duration":201,
                    "syncedLyrics":"[00:02] Two"
                }])
                .to_string(),
            );
        }
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let lookup = |artist, title, millis| {
            let query = Query::from_display(artist, title, "Quiet Water", millis).unwrap();
            fetch(&gate, &query)
        };
        let title = "Lanterns (ft. Mira)";
        assert_eq!(lookup("The Tin Foxes", title, 201_000), Ok(Found::Synced("[00:02] Two".into())));
        assert_eq!(fixtures.asked().len(), 3);
        assert_eq!(lookup("The Tin", title, 201_000), Ok(Found::Nothing));
        assert_eq!(lookup("The Tin Foxes", title, 206_000), Ok(Found::Nothing));
        assert_eq!(lookup("The Tin Foxes", "Lanterns (ft. Ray)", 201_000), Ok(Found::Nothing));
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

    #[test]
    fn lyricsfile_rejects_bad_yaml_and_preserves_a_separate_plain_edition() {
        let file = "version: '1.0'\nmetadata: {title: A, artist: B, language: en}\nplain: |\n  [Verse]\n\n  Sing\n";
        let parsed = Lyricsfile::parse(file).unwrap();
        assert_eq!(parsed.plain.as_deref(), Some("[Verse]\n\nSing\n"));
        assert!(parsed.lines.is_empty() && !parsed.metadata.instrumental);
        for bad in [
            file.replace("'1.0'", "1.0"),
            file.replace("language: en", "instrumental: true"),
            format!("{file}version: '1.0'"),
            format!("{file}---\nextra: 'document'"),
            format!("{file}extra: !tag value"),
            format!("{file}extra: [[[[[[[[[[[]]]]]]]]]]]"),
            format!("{file}extra: &a {}\nmore: [{}]", "x".repeat(4096), "*a, ".repeat(300)),
        ] {
            assert!(Lyricsfile::parse(&bad).is_none());
        }
        let instrumental = "version: '1.0'\nmetadata: {title: A, artist: B, instrumental: true}";
        assert!(Lyricsfile::parse(instrumental).unwrap().metadata.instrumental);
        let timed = "version: '1.0'\nmetadata: {title: A, artist: B}\nlines:\n  - {text: Sun, start_ms: 20}";
        let words = format!("{timed}\n").replace("20}", "20, words: [{text: Sun, start_ms: 20}]}");
        let answer = decode(json!({"lyricsfile":"[", "alternatives":[file, timed, words]})).unwrap();
        assert!(
            matches!(answer, Found::Lyricsfile(f) if f.lines[0].words.len() == 1 && matches!(f.line_edition, Some(LineEdition::File(_))))
        );
    }

    #[test]
    fn synced_answers_need_at_least_one_timed_line_of_text() {
        for text in ["", "Untimed", "[ar:Example]", "[00:01]\n[00:02] "] {
            assert!(matches!(decode(json!({"kind":"synced","text":text})), Err(HttpError::Transport(_))));
        }
        let text = "[00:01]\n[00:02] Example";
        assert_eq!(decode(json!({"kind":"synced","text":text})), Ok(Found::Synced(text.into())));
        assert_eq!(decode(json!({"kind":"plain","text":"Untimed"})), Ok(Found::Plain("Untimed".into())));
    }

    #[test]
    fn synced_lrc_beats_an_untimed_lyricsfile_in_the_same_reply() {
        let header = "version: '1.0'\nmetadata: {title: A, artist: B}";
        let lrc = "[00:02] Old";
        for suffix in ["\nplain: New", "\nplain: New\nlines: [{text: '', start_ms: 10}]", ""] {
            let file = if suffix.is_empty() {
                header.replace("artist: B", "artist: B, instrumental: true")
            } else {
                format!("{header}{suffix}")
            };
            let reply = json!({"kind":"synced", "text":lrc, "lyricsfile":file});
            assert_eq!(decode(reply), Ok(Found::Synced(lrc.into())));
        }
    }

    #[test]
    fn lyricsfile_precedes_legacy_only_if_valid() {
        let reply = |version: &str, end: i32| {
            json!({
                "kind":"synced", "text":"[00:02] Old",
                "lyricsfile":format!("version: '{version}'\nmetadata: {{title: A, artist: B}}\nlines:\n  - {{text: New, start_ms: 500, end_ms: {end}}}")
            })
        };
        assert!(matches!(decode(reply("1.0", 510)), Ok(Found::Lyricsfile(_))));
        for invalid in [reply("1.0", 200), reply("2.0", 510), reply("1.0", -1)] {
            assert_eq!(decode(invalid), Ok(Found::Synced("[00:02] Old".into())));
        }
    }
}
