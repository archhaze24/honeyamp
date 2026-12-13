//! Music source and local playback interfaces, version 1. IDs and cursors
//! belong to the selected provider. Discard both when the selection changes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::settings::valid_text;

pub const SOURCE: &str = "honeyamp.music-source";
pub const PLAYBACK: &str = "honeyamp.playback";
pub const MAX_ITEMS: usize = 100;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    Describe,
    Browse { tab: String, cursor: Option<String> },
    Detail { id: String, cursor: Option<String> },
    Search { query: String, cursor: Option<String> },
    Resolve { id: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Descriptor(Descriptor),
    Page(Page),
    Playback(Playback),
}

impl Reply {
    pub fn into_value(self) -> Value {
        json!(self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    pub name: String,
    pub icon: Option<Icon>,
    pub tabs: Vec<Tab>,
    pub search: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Icon {
    Music,
    Disc,
    Radio,
    Cloud,
    Folder,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// Ordered occurrences. A playlist may contain the same track more than once.
    pub items: Vec<Item>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub subtitle: Option<String>,
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub play: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Album,
    Artist,
    Track,
    Playlist,
    Collection,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playback {
    /// The host must look up this key in its current library before playing.
    pub track_key: String,
}

impl Request {
    pub fn interface(&self) -> &'static str {
        match self {
            Self::Resolve { .. } => PLAYBACK,
            _ => SOURCE,
        }
    }

    pub fn method(&self) -> &'static str {
        match self {
            Self::Describe => "describe",
            Self::Browse { .. } => "browse",
            Self::Detail { .. } => "detail",
            Self::Search { .. } => "search",
            Self::Resolve { .. } => "resolve",
        }
    }

    pub fn parse(interface: &str, method: &str, params: Value) -> Result<Self, String> {
        if !params.is_object() {
            return Err("expected source parameters object".into());
        }
        let request = if method == "describe" && params == json!({}) {
            Self::Describe
        } else {
            serde_json::from_value(json!({(method): params})).map_err(|_| "invalid source method or parameters")?
        };
        if interface != request.interface() {
            return Err("wrong source interface".into());
        }
        request.validate()?;
        Ok(request)
    }

    fn cursor(&self) -> Option<&str> {
        match self {
            Self::Browse { cursor, .. } | Self::Detail { cursor, .. } | Self::Search { cursor, .. } => {
                cursor.as_deref()
            }
            _ => None,
        }
    }

    fn validate(&self) -> Result<(), String> {
        let valid = match self {
            Self::Describe => true,
            Self::Browse { tab, .. } => valid_text(tab, 64),
            Self::Detail { id, .. } | Self::Resolve { id } => valid_text(id, 256),
            Self::Search { query, .. } => valid_text(query, 512),
        };
        if !valid || self.cursor().is_some_and(|s| !valid_text(s, 1024)) {
            return Err("invalid source parameters".into());
        }
        Ok(())
    }

    pub fn params(&self) -> Result<Value, String> {
        self.validate()?;
        let mut params = match self {
            Self::Describe => json!({}),
            Self::Browse { tab, .. } => json!({"tab":tab}),
            Self::Detail { id, .. } | Self::Resolve { id } => json!({"id":id}),
            Self::Search { query, .. } => json!({"query":query}),
        };
        if let Some(cursor) = self.cursor() {
            params["cursor"] = json!(cursor);
        }
        Ok(params)
    }

    /// Decode only the reply shape allowed for this method.
    pub fn reply(&self, value: Value) -> Result<Reply, String> {
        self.validate()?;
        if !value.is_object() {
            return Err("expected source reply object".into());
        }
        match self {
            Self::Describe => {
                let error = "invalid source descriptor";
                let tabs = value["tabs"].as_array().ok_or(error)?;
                if !(1..=12).contains(&tabs.len()) || !tabs.iter().all(Value::is_object) || value["icon"].is_object() {
                    return Err(error.into());
                }
                let descriptor: Descriptor = serde_json::from_value(value).map_err(|_| error)?;
                let mut ids = BTreeSet::new();
                if !valid_text(&descriptor.name, 128)
                    || descriptor
                        .tabs
                        .iter()
                        .any(|tab| !valid_text(&tab.id, 64) || !valid_text(&tab.title, 128) || !ids.insert(&tab.id))
                {
                    return Err(error.into());
                }
                Ok(Reply::Descriptor(descriptor))
            }
            Self::Resolve { .. } => {
                let error = "invalid local playback key";
                let playback: Playback = serde_json::from_value(value).map_err(|_| error)?;
                if !valid_key(&playback.track_key) {
                    return Err(error.into());
                }
                Ok(Reply::Playback(playback))
            }
            _ => {
                let error = "invalid source page";
                let items = value["items"].as_array().ok_or(error)?;
                if items.len() > MAX_ITEMS || !items.iter().all(|item| item["kind"].is_string()) {
                    return Err(error.into());
                }
                let page: Page = serde_json::from_value(value).map_err(|_| error)?;
                if page
                    .next_cursor
                    .as_deref()
                    .is_some_and(|s| !valid_text(s, 1024) || page.items.is_empty() || Some(s) == self.cursor())
                    || page.items.iter().any(|item| {
                        !valid_text(&item.id, 256)
                            || !valid_text(&item.title, 512)
                            || item.subtitle.as_ref().is_some_and(|s| !valid_text(s, 512))
                            || (item.play && item.kind != Kind::Track)
                    })
                {
                    return Err(error.into());
                }
                Ok(Reply::Page(page))
            }
        }
    }
}

// Keep the wire format independent of the library crate.
fn valid_key(key: &str) -> bool {
    if let Some(hash) = key.strip_prefix("h:") {
        return hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    }
    key.strip_prefix("mb:").is_some_and(|uuid| {
        uuid.len() == 36
            && uuid != "00000000-0000-0000-0000-000000000000"
            && uuid.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_methods_and_rejects_mismatched_interfaces() {
        for (interface, method, params) in [
            (SOURCE, "describe", json!({})),
            (SOURCE, "browse", json!({"tab":"artists"})),
            (SOURCE, "detail", json!({"id":"a:1","cursor":"next"})),
            (SOURCE, "search", json!({"query":"夜"})),
            (PLAYBACK, "resolve", json!({"id":"t:2"})),
        ] {
            let request = Request::parse(interface, method, params.clone()).unwrap();
            assert_eq!(request.interface(), interface);
            assert_eq!(request.method(), method);
            assert_eq!(request.params().unwrap(), params);
            let other = if interface == SOURCE { PLAYBACK } else { SOURCE };
            assert!(Request::parse(other, method, params).is_err());
        }
        for (method, params) in [
            ("play", json!({"id":"1"})),
            ("describe", json!({"tab":"x"})),
            ("browse", json!(["artists", null])),
            ("browse", json!({"tab":"x","cursor":" ".repeat(1025)})),
            ("detail", json!({"id":"x","query":"x"})),
            ("search", json!({"query":"\n"})),
        ] {
            assert!(Request::parse(SOURCE, method, params).is_err());
        }
        assert!(Request::Resolve { id: "x".repeat(257) }.params().is_err());
    }

    #[test]
    fn keeps_tab_order_but_requires_unique_ids_and_symbolic_icons() {
        let tab = json!({"id":"z","title":"Latest"});
        let descriptor = json!({
            "name":"Source", "icon":"radio", "search":true,
            "tabs":[tab,{"id":"a","title":"Artists"}]
        });
        let reply = Request::Describe.reply(descriptor.clone()).unwrap();
        assert_eq!(reply.into_value(), descriptor);
        for (key, value) in [
            ("icon", json!("/tmp/icon.svg")),
            ("icon", json!({"radio":null})),
            ("name", json!("  ")),
            ("tabs", json!([])),
            ("tabs", json!([tab, tab])),
            ("tabs", json!([["x", "X"]])),
            ("tabs", json!([{"id":"a","title":"x".repeat(129)}])),
        ] {
            let mut bad = descriptor.clone();
            bad[key] = value;
            assert!(Request::Describe.reply(bad).is_err());
        }
    }

    #[test]
    fn pages_keep_repeated_tracks_and_require_cursor_progress() {
        let detail = Request::Detail { id: "playlist".into(), cursor: Some("two".into()) };
        let track = json!({"id":"t","kind":"track","title":"Song","duration_ms":9000,"play":true});
        let Reply::Page(page) = detail.reply(json!({"items":[track,track],"next_cursor":"three"})).unwrap() else {
            panic!("expected page");
        };
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0], page.items[1]);
        assert!(!page.items[0].open);
        assert!(detail.reply(json!({"items":[]})).is_ok());
        for invalid in [
            json!({"items":[track],"next_cursor":"two"}),
            json!({"items":[],"next_cursor":"three"}),
            json!({"items":[track],"next_cursor":"x".repeat(1025)}),
            json!({"items":vec![track.clone();MAX_ITEMS+1]}),
            json!({"items":[{"kind":"artist","id":"a","title":"A","play":true}]}),
            json!({"items":[{"kind":"album","id":"a","title":"A","path":"file"}]}),
            json!({"items":[{"kind":"track","id":"a","title":"A","duration_ms":-1}]}),
        ] {
            assert!(detail.reply(invalid).is_err());
        }
    }

    #[test]
    fn playback_accepts_only_stable_keys() {
        let resolve = Request::Resolve { id: "t".into() };
        for key in ["h:abcdef1234567890abcdef1234567890", "mb:12345678-1234-1234-1234-123456789abc"] {
            let reply = json!({"track_key":key});
            assert!(resolve.reply(reply.clone()).is_ok());
            assert!(Request::Describe.reply(reply).is_err());
            assert!(resolve.reply(json!({"track_key":key,"path":"/tmp/song"})).is_err());
        }
        for key in ["/tmp/song", "https://example.com/song", "h:123", "mb:00000000-0000-0000-0000-000000000000"] {
            assert!(resolve.reply(json!({"track_key":key})).is_err());
        }
    }
}
