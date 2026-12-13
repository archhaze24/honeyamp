//! Decode the final artist picture response without exposing image bytes in JSON.
use super::{Gate, HttpError};
use honeyamp_library::Mbid;
use serde_json::json;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    Picture { bytes: Vec<u8>, mbid: Mbid },
    Nothing,
}

pub(crate) fn lookup(gate: &Gate, mbid: Option<Mbid>, name: &str) -> Result<Lookup, HttpError> {
    let (reply, blob) = super::providers::picture(gate, json!({"name":name,"mbid":mbid.map(|id|id.to_string())}))?;
    match reply["kind"].as_str() {
        Some("nothing") => Ok(Lookup::Nothing),
        Some("picture") => {
            let mbid = reply["mbid"]
                .as_str()
                .and_then(Mbid::parse)
                .ok_or_else(|| HttpError::Transport("missing artist ID".into()))?;
            let (_, bytes) = blob
                .filter(|(key, _)| reply["blob"].as_str() == Some(key))
                .ok_or_else(|| HttpError::Transport("missing picture".into()))?;
            Ok(Lookup::Picture { bytes, mbid })
        }
        _ => Err(HttpError::Transport("unexpected picture response".into())),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::net::NetworkSwitch;
    use crate::net::fixture::Fixtures;

    const ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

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
