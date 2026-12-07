//! Finding an artist's picture: MusicBrainz for an artist known only by name, Wikidata
//! for the picture of an artist known by MusicBrainz ID, Wikimedia Commons for the
//! picture itself.
//!
//! - An artist without a MusicBrainz ID is looked up by name
//!   (`musicbrainz.org/ws/2/artist?query=artist:"…"`), and taken only when exactly one
//!   artist found carries that name (or has it as an alias) with a high score: two
//!   artists of the same name are left alone rather than guessed.
//! - Wikidata's search finds the item whose MusicBrainz artist ID (property P434) is the
//!   artist's; there must be exactly one. Its image (property P18) is a file on Commons:
//!   the preferred one when there are several.
//! - Commons' `Special:FilePath` gives that file scaled to the width asked for.

use honeyamp_library::Mbid;
use honeyamp_library::ids::fold_name;
use serde::Deserialize;

use super::{Gate, HttpError, Service, encode};

/// The width of the picture asked from Commons: one of its standard thumbnail widths,
/// large enough for a square of [`super::pictures::SIDE`] pixels out of a landscape picture.
pub(crate) const THUMB_WIDTH: u32 = 960;

/// The lowest MusicBrainz search score that counts as the name itself.
const MIN_SCORE: u32 = 90;

/// What looking for an artist's picture found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// The picture's bytes (JPEG or PNG, at [`THUMB_WIDTH`]), and the artist's ID.
    Picture { bytes: Vec<u8>, mbid: Mbid },
    /// No picture: no confident match by name, no Wikidata item, or no image there.
    Nothing,
}

#[derive(Debug, Deserialize)]
struct ArtistSearch {
    #[serde(default)]
    artists: Vec<FoundArtist>,
}

#[derive(Debug, Deserialize)]
struct FoundArtist {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    score: u32,
    #[serde(default)]
    aliases: Vec<Alias>,
}

#[derive(Debug, Deserialize)]
struct Alias {
    #[serde(default)]
    name: String,
}

/// The MusicBrainz ID of the one artist that carries `name`; `None` when there is no such
/// artist, or more than one.
pub(crate) fn artist_by_name(gate: &Gate, name: &str) -> Result<Option<Mbid>, HttpError> {
    let folded = fold_name(name);
    if folded.is_empty() {
        return Ok(None);
    }
    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
    let url = format!(
        "https://musicbrainz.org/ws/2/artist?query={}&limit=10&fmt=json",
        encode(&format!("artist:\"{escaped}\""))
    );
    let response = gate.get(Service::MusicBrainz, &url)?;
    if response.status != 200 {
        return Err(HttpError::Transport(format!("MusicBrainz answered {}", response.status)));
    }
    let search: ArtistSearch = serde_json::from_slice(&response.body).unwrap_or(ArtistSearch { artists: Vec::new() });
    Ok(confident(&search.artists, &folded))
}

fn confident(artists: &[FoundArtist], folded: &str) -> Option<Mbid> {
    let named = |artist: &&FoundArtist| {
        fold_name(&artist.name) == folded || artist.aliases.iter().any(|alias| fold_name(&alias.name) == folded)
    };
    let mut matches = artists.iter().filter(named);
    let first = matches.next()?;
    if matches.next().is_some() || first.score < MIN_SCORE {
        return None;
    }
    Mbid::parse(&first.id)
}

#[derive(Debug, Deserialize)]
struct SearchAnswer {
    query: Option<SearchQuery>,
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    #[serde(default)]
    search: Vec<SearchHit>,
}

#[derive(Debug, Deserialize)]
struct SearchHit {
    title: String,
}

#[derive(Debug, Deserialize)]
struct Claims {
    #[serde(default)]
    claims: std::collections::HashMap<String, Vec<Claim>>,
}

#[derive(Debug, Deserialize)]
struct Claim {
    mainsnak: Snak,
    #[serde(default)]
    rank: String,
}

#[derive(Debug, Deserialize)]
struct Snak {
    datavalue: Option<DataValue>,
}

#[derive(Debug, Deserialize)]
struct DataValue {
    value: serde_json::Value,
}

/// The Commons file of the artist's picture, by the artist's MusicBrainz ID.
pub(crate) fn picture_file(gate: &Gate, mbid: Mbid) -> Result<Option<String>, HttpError> {
    let url = format!(
        "https://www.wikidata.org/w/api.php?action=query&list=search&srsearch={}&srlimit=2&format=json",
        encode(&format!("haswbstatement:P434={mbid}"))
    );
    let response = gate.get(Service::Wikidata, &url)?;
    if response.status != 200 {
        return Err(HttpError::Transport(format!("Wikidata answered {}", response.status)));
    }
    let answer: SearchAnswer = serde_json::from_slice(&response.body).unwrap_or(SearchAnswer { query: None });
    let hits = answer.query.map(|query| query.search).unwrap_or_default();
    let [hit] = hits.as_slice() else { return Ok(None) };
    if !hit.title.starts_with('Q') || !hit.title[1..].bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let url =
        format!("https://www.wikidata.org/w/api.php?action=wbgetclaims&entity={}&property=P18&format=json", hit.title);
    let response = gate.get(Service::Wikidata, &url)?;
    if response.status != 200 {
        return Err(HttpError::Transport(format!("Wikidata answered {}", response.status)));
    }
    let claims: Claims = serde_json::from_slice(&response.body).unwrap_or(Claims { claims: Default::default() });
    let images = claims.claims.get("P18").map(Vec::as_slice).unwrap_or_default();
    let file = |claim: &Claim| claim.mainsnak.datavalue.as_ref()?.value.as_str().map(str::to_string);
    let preferred = images.iter().filter(|claim| claim.rank == "preferred").find_map(file);
    Ok(preferred.or_else(|| images.iter().filter(|claim| claim.rank != "deprecated").find_map(file)))
}

/// The URL of a Commons file scaled to [`THUMB_WIDTH`].
pub(crate) fn thumb_url(file: &str) -> String {
    format!(
        "https://commons.wikimedia.org/wiki/Special:FilePath/{}?width={THUMB_WIDTH}",
        encode(&file.replace(' ', "_"))
    )
}

/// Looks for the picture of an artist, by MusicBrainz ID or else by name.
///
/// # Errors
///
/// When a service gave no usable answer: worth trying again later.
pub(crate) fn lookup(gate: &Gate, mbid: Option<Mbid>, name: &str) -> Result<Lookup, HttpError> {
    let mbid = match mbid {
        Some(mbid) => mbid,
        None => match artist_by_name(gate, name)? {
            Some(mbid) => mbid,
            None => return Ok(Lookup::Nothing),
        },
    };
    let Some(file) = picture_file(gate, mbid)? else { return Ok(Lookup::Nothing) };
    let response = gate.get(Service::Commons, &thumb_url(&file))?;
    match response.status {
        200 => Ok(Lookup::Picture { bytes: response.body, mbid }),
        404 => Ok(Lookup::Nothing),
        status => Err(HttpError::Transport(format!("Commons answered {status}"))),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::net::NetworkSwitch;
    use crate::net::fixture::Fixtures;

    const ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    fn artist(id: &str, name: &str, score: u32, aliases: &[&str]) -> FoundArtist {
        FoundArtist {
            id: id.into(),
            name: name.into(),
            score,
            aliases: aliases.iter().map(|name| Alias { name: (*name).into() }).collect(),
        }
    }

    #[test]
    fn only_one_artist_of_the_name_is_taken() {
        let other = "1f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
        let id = Mbid::parse(ID);
        assert_eq!(confident(&[artist(ID, "The Tin Foxes", 100, &[])], "the tin foxes"), id);
        assert_eq!(confident(&[artist(ID, "Tin Foxes", 100, &["The Tin Foxes"])], "the tin foxes"), id);
        // Another name scoring high is no match; two of the same name are ambiguous.
        assert_eq!(confident(&[artist(ID, "Tin Foxes", 100, &[])], "the tin foxes"), None);
        let two = [artist(ID, "The Tin Foxes", 100, &[]), artist(other, "The Tin Foxes", 100, &[])];
        assert_eq!(confident(&two, "the tin foxes"), None);
        assert_eq!(confident(&[artist(ID, "The Tin Foxes", 60, &[])], "the tin foxes"), None);
    }

    #[test]
    fn from_a_name_to_the_picture() {
        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer(
            "https://musicbrainz.org/ws/2/artist?query=artist%3A%22The%20Tin%20Foxes%22",
            200,
            format!(r#"{{"artists":[{{"id":"{ID}","name":"The Tin Foxes","score":100}},{{"id":"x","name":"Foxes","score":70}}]}}"#),
        );
        fixtures.answer(
            "https://www.wikidata.org/w/api.php?action=query&list=search&srsearch=haswbstatement%3AP434%3D0f1e2d3c",
            200,
            r#"{"query":{"search":[{"title":"Q42"}]}}"#,
        );
        fixtures.answer(
            "https://www.wikidata.org/w/api.php?action=wbgetclaims&entity=Q42&property=P18",
            200,
            r#"{"claims":{"P18":[{"mainsnak":{"datavalue":{"value":"Old one.jpg"}},"rank":"normal"},
                {"mainsnak":{"datavalue":{"value":"Tin Foxes live.jpg"}},"rank":"preferred"}]}}"#,
        );
        fixtures.answer("https://commons.wikimedia.org/wiki/Special:FilePath/Tin_Foxes_live", 200, b"picture".to_vec());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let found = lookup(&gate, None, "The Tin Foxes").expect("answered");
        assert_eq!(found, Lookup::Picture { bytes: b"picture".to_vec(), mbid: Mbid::parse(ID).expect("id") });
        let asked = fixtures.asked();
        assert_eq!(asked.len(), 4);
        assert_eq!(asked[3], "https://commons.wikimedia.org/wiki/Special:FilePath/Tin_Foxes_live.jpg?width=960");
    }

    #[test]
    fn no_item_or_no_image_is_nothing() {
        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer("https://www.wikidata.org/w/api.php?action=query", 200, r#"{"query":{"search":[]}}"#);
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true));
        let id = Mbid::parse(ID);
        assert_eq!(lookup(&gate, id, "x"), Ok(Lookup::Nothing));
        let fixtures = Arc::new(Fixtures::default());
        fixtures.answer(
            "https://www.wikidata.org/w/api.php?action=query",
            200,
            r#"{"query":{"search":[{"title":"Q1"}]}}"#,
        );
        fixtures.answer("https://www.wikidata.org/w/api.php?action=wbgetclaims", 200, r#"{"claims":{}}"#);
        let gate = Gate::unspaced(fixtures, NetworkSwitch::new(true));
        assert_eq!(lookup(&gate, id, "x"), Ok(Lookup::Nothing));
    }
}
