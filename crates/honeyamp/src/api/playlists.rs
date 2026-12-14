//! Playlist requests use stable track keys and per-occurrence entry IDs.

use base64::{Engine, engine::general_purpose::STANDARD};
use honeyamp_core::store::{CoverLayer, PlaylistError, PlaylistItem, PlaylistSummary, PlaylistTrack, Playlists};
use serde::Deserialize;
use serde_json::{Value, json};

use super::ApiError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_limit")]
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    id: i64,
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_limit")]
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: i64,
    revision: i64,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetCover {
    id: i64,
    revision: i64,
    // Only an explicit null removes the provider image.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    image: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    id: i64,
    revision: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replace {
    id: i64,
    revision: i64,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Splice {
    id: i64,
    revision: i64,
    offset: usize,
    remove: usize,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Item {
    EntryId(i64),
    Track(Track),
}

#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Track {
    Local { id: String },
    Provider { provider: String, id: String },
}

impl Item {
    pub(super) fn into_item(self) -> Result<PlaylistItem, ApiError> {
        Ok(match self {
            Self::EntryId(id) => PlaylistItem::Existing(positive(id)?),
            Self::Track(Track::Local { id }) => {
                let key = id.parse().map_err(|_| ApiError::invalid("Invalid local track ID."))?;
                PlaylistItem::New(PlaylistTrack::Local(key))
            }
            Self::Track(Track::Provider { provider, id }) => {
                PlaylistItem::New(PlaylistTrack::Provider { provider, id })
            }
        })
    }
}

fn track_ref(track: PlaylistTrack) -> Value {
    match track {
        PlaylistTrack::Local(id) => json!({"source": "local", "id": id.to_string()}),
        PlaylistTrack::Stream(item) => json!({"source":"provider","provider":item.provider,"id":item.id}),
        PlaylistTrack::Provider { provider, id } => json!({"source": "provider", "provider": provider, "id": id}),
    }
}

pub(super) fn summary(playlist: PlaylistSummary) -> Value {
    let PlaylistSummary { id, name, revision, entry_count } = playlist;
    json!({"id": id, "name": name, "revision": revision, "entry_count": entry_count})
}

fn default_limit() -> usize {
    100
}

fn check_limit(limit: usize) -> Result<(), ApiError> {
    if !(1..=500).contains(&limit) {
        return Err(ApiError::invalid("Limit must be between 1 and 500."));
    }
    Ok(())
}

fn positive(value: i64) -> Result<i64, ApiError> {
    if value <= 0 {
        return Err(ApiError::invalid("IDs and revisions must be positive integers."));
    }
    Ok(value)
}

impl From<PlaylistError> for ApiError {
    fn from(error: PlaylistError) -> Self {
        match error {
            PlaylistError::Disabled => Self::new("disabled", error),
            PlaylistError::NotFound => Self::new("not_found", error),
            PlaylistError::Stale => Self::new("stale_revision", error),
            PlaylistError::RuleQuota => Self::new("quota_exceeded", error),
            PlaylistError::InvalidEntry(_)
            | PlaylistError::InvalidName
            | PlaylistError::InvalidTrack
            | PlaylistError::InvalidCover => Self::invalid(error),
            PlaylistError::InvalidKey | PlaylistError::Sqlite(_) => {
                Self::new("storage_error", "Cannot access playlist data.")
            }
        }
    }
}

pub(super) fn playback(mut lists: Playlists<'_>, id: i64) -> Result<honeyamp_core::store::Playlist, ApiError> {
    let playlist = lists.get(positive(id)?)?;
    Ok(playlist)
}

pub(super) fn call(mut lists: Playlists<'_>, method: &str, params: Value) -> Result<Value, ApiError> {
    if !params.is_object() {
        return Err(ApiError::invalid("Expected a JSON object."));
    }
    match method {
        "playlists.list" => {
            let List { offset, limit } = super::params(params)?;
            check_limit(limit)?;
            let playlists = lists.list()?;
            let total = playlists.len();
            let page: Vec<_> = playlists.into_iter().skip(offset).take(limit).map(summary).collect();
            Ok(json!({"playlists": page, "total": total, "offset": offset, "limit": limit}))
        }
        "playlists.get" => {
            let Get { id, offset, limit } = super::params(params)?;
            check_limit(limit)?;
            let playlist = lists.get(positive(id)?)?;
            let entries: Vec<_> = playlist
                .entries
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|entry| json!({"entry_id": entry.id, "track": track_ref(entry.track)}))
                .collect();
            Ok(json!({"playlist": summary(playlist.summary), "entries": entries, "offset": offset, "limit": limit}))
        }
        "playlists.create" => {
            let Create { name } = super::params(params)?;
            Ok(summary(lists.create(&name)?.summary))
        }
        "playlists.rename" => {
            let Rename { id, revision, name } = super::params(params)?;
            Ok(summary(lists.rename(positive(id)?, positive(revision)?, &name)?.summary))
        }
        "playlists.set_cover" => {
            let SetCover { id, revision, image } = super::params(params)?;
            let bytes = image
                .map(|encoded| {
                    if encoded.len() > honeyamp_plugins::MAX_MESSAGE {
                        return Err(ApiError::invalid("Playlist cover is too large."));
                    }
                    STANDARD.decode(encoded).map_err(|_| ApiError::invalid("Invalid base64 playlist cover."))
                })
                .transpose()?;
            let playlist =
                lists.set_cover(positive(id)?, positive(revision)?, CoverLayer::Provider, bytes.as_deref())?;
            Ok(summary(playlist.summary))
        }
        "playlists.delete" => {
            let Delete { id, revision } = super::params(params)?;
            lists.delete(positive(id)?, positive(revision)?)?;
            Ok(json!({"id": id, "deleted": true}))
        }
        "playlists.splice" => {
            let Splice { id, revision, offset, remove, items } = super::params(params)?;
            let playlist = lists.get(positive(id)?)?;
            if playlist.summary.revision != positive(revision)? {
                return Err(PlaylistError::Stale.into());
            }
            let end = offset
                .checked_add(remove)
                .filter(|end| *end <= playlist.entries.len())
                .ok_or_else(|| ApiError::invalid("The range is outside the playlist."))?;
            let mut order: Vec<_> = playlist.entries.into_iter().map(|e| PlaylistItem::Existing(e.id)).collect();
            let insert = items.into_iter().map(Item::into_item).collect::<Result<Vec<_>, _>>()?;
            order.splice(offset..end, insert);
            Ok(summary(lists.replace_entries(id, revision, &order)?.summary))
        }
        "playlists.replace" => {
            let Replace { id, revision, items } = super::params(params)?;
            let items = items.into_iter().map(Item::into_item).collect::<Result<Vec<_>, _>>()?;
            Ok(summary(lists.replace_entries(positive(id)?, positive(revision)?, &items)?.summary))
        }
        _ => Err(ApiError::new("method_not_found", "Unknown playlist method.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::store::UserStore;

    fn request(store: &mut UserStore, method: &str, params: Value) -> Value {
        call(store.playlists(true), method, params).unwrap()
    }

    #[test]
    fn a_known_id_does_not_grant_access_to_another_library() {
        let mut store = UserStore::open(":memory:").unwrap();
        let old = request(&mut store, "playlists.create", json!({"name":"Mix"}));
        let source = Some("local");
        let lists = store.playlists_for(true, source);
        let new = call(lists, "playlists.create", json!({"name":"Mix"})).unwrap();
        assert_ne!(old["id"], new["id"]);
        let page = call(store.playlists_for(true, source), "playlists.list", json!({})).unwrap();
        assert_eq!(page["playlists"], json!([new]));
        assert_eq!(playback(store.playlists_for(true, source), 1).unwrap_err().code, "not_found");
        for (method, params) in [
            ("playlists.get", json!({"id":1})),
            ("playlists.rename", json!({"id":1,"revision":1,"name":"Other"})),
            ("playlists.replace", json!({"id":1,"revision":1,"items":[]})),
            ("playlists.splice", json!({"id":1,"revision":1,"offset":0,"remove":0,"items":[]})),
            ("playlists.set_cover", json!({"id":1,"revision":1,"image":null})),
            ("playlists.delete", json!({"id":1,"revision":1})),
        ] {
            assert_eq!(call(store.playlists_for(true, source), method, params).unwrap_err().code, "not_found");
        }
        assert_eq!(request(&mut store, "playlists.list", json!({}))["playlists"], json!([old]));
    }

    #[test]
    fn cover_edits_only_change_the_provider_image() {
        let mut store = UserStore::open(":memory:").unwrap();
        request(&mut store, "playlists.create", json!({"name":"Mix"}));
        let method = "playlists.set_cover";
        let png = include_bytes!("../../../../assets/icon/menu-bar-template.png");
        let set = json!({"id":1,"revision":1,"image":STANDARD.encode(png)});
        assert_eq!(request(&mut store, method, set.clone())["revision"], 2);
        assert_eq!(store.playlists(true).cover(1).unwrap().unwrap().0, CoverLayer::Provider);
        assert_eq!(call(store.playlists(true), method, set).unwrap_err().code, "stale_revision");

        for invalid in [
            json!({"id":1,"revision":2}),
            json!({"id":1,"revision":2,"image":null,"layer":"user"}),
            json!({"id":1,"revision":2,"image":"!"}),
            json!({"id":1,"revision":2,"image":STANDARD.encode("invalid image")}),
            json!({"id":1,"revision":2,"image":"A".repeat(honeyamp_plugins::MAX_MESSAGE + 4)}),
        ] {
            assert_eq!(call(store.playlists(true), method, invalid).unwrap_err().code, "invalid_params");
        }

        store.playlists(true).set_cover(1, 2, CoverLayer::User, Some(png)).unwrap();
        let cleared = request(&mut store, method, json!({"id":1,"revision":3,"image":null}));
        assert_eq!(cleared["revision"], 4);
        assert_eq!(store.playlists(true).cover(1).unwrap().unwrap().0, CoverLayer::User);
        store.playlists(true).set_cover(1, 4, CoverLayer::User, None).unwrap();
        assert!(store.playlists(true).cover(1).unwrap().is_none());
    }

    #[test]
    fn editing_a_range_protects_the_rest_and_checks_the_revision() {
        let mut store = UserStore::open(":memory:").unwrap();
        request(&mut store, "playlists.create", json!({"name":"Mix"}));
        let item = json!({"track":{"source":"local","id":"h:1234567890abcdef1234567890abcdef"}});
        request(&mut store, "playlists.replace", json!({"id":1,"revision":1,"items":[item,item,item]}));
        let edit = json!({"id":1,"revision":2,"offset":1,"remove":1,"items":[]});
        for offset in [3, usize::MAX] {
            let mut invalid = edit.clone();
            invalid["offset"] = json!(offset);
            assert!(call(store.playlists(true), "playlists.splice", invalid).is_err());
        }
        request(&mut store, "playlists.splice", edit.clone());
        assert_eq!(call(store.playlists(true), "playlists.splice", edit).unwrap_err().code, "stale_revision");
        let page = request(&mut store, "playlists.get", json!({"id":1}));
        assert_eq!(page["entries"][0]["entry_id"], 1);
        assert_eq!(page["entries"][1]["entry_id"], 3);
        assert_eq!(page["playlist"]["entry_count"], 2);
    }

    #[test]
    fn duplicate_tracks_have_distinct_ids_and_keep_the_requested_order() {
        let mut store = UserStore::open(":memory:").unwrap();
        let created = request(&mut store, "playlists.create", json!({"name":"One"}));
        assert_eq!(created, json!({"id":1,"name":"One","revision":1,"entry_count":0}));
        let renamed = request(&mut store, "playlists.rename", json!({"id":1,"revision":1,"name":"Mix"}));
        assert_eq!(renamed["revision"], 2);
        let local = json!({"source":"local","id":"h:1234567890abcdef1234567890abcdef"});
        let provider = json!({"source":"provider","provider":"local","id":"opaque"});
        let items = json!([{"track":local},{"track":provider},{"track":local}]);
        let saved = request(&mut store, "playlists.replace", json!({"id":1,"revision":2,"items":items}));
        assert_eq!(saved, json!({"id":1,"name":"Mix","revision":3,"entry_count":3}));
        let page = request(&mut store, "playlists.get", json!({"id":1,"offset":1,"limit":1}));
        assert_eq!(page["playlist"], saved);
        assert_eq!(page["entries"], json!([{"entry_id":2,"track":provider}]));
        let entries = request(&mut store, "playlists.get", json!({"id":1}));
        assert_eq!(entries["limit"], 100);
        assert_eq!(entries["entries"][0]["track"], local);
        assert_eq!(entries["entries"][2]["track"], local);
        assert_ne!(entries["entries"][0]["entry_id"], entries["entries"][2]["entry_id"]);
        let reorder = json!([{"entry_id":3},{"entry_id":1},{"entry_id":2}]);
        request(&mut store, "playlists.replace", json!({"id":1,"revision":3,"items":reorder}));
        let tracks: Vec<_> =
            playback(store.playlists(true), 1).unwrap().entries.into_iter().map(|e| track_ref(e.track)).collect();
        assert_eq!(tracks, [local.clone(), local, provider]);
        assert_eq!(playback(store.playlists(false), 1).unwrap_err().code, "disabled");
        let second = request(&mut store, "playlists.create", json!({"name":"Two"}));
        let page = request(&mut store, "playlists.list", json!({"offset":1,"limit":500}));
        assert_eq!(page, json!({"offset":1,"limit":500,"total":2,"playlists":[second]}));
        let deleted = request(&mut store, "playlists.delete", json!({"id":1,"revision":4}));
        assert_eq!(deleted, json!({"id":1,"deleted":true}));
        assert_eq!(playback(store.playlists(true), 1).unwrap_err().code, "not_found");
    }

    #[test]
    fn invalid_requests_and_stale_revisions_leave_the_playlist_intact() {
        let mut store = UserStore::open(":memory:").unwrap();
        let original = request(&mut store, "playlists.create", json!({"name":"Mix"}));
        for (method, params) in [
            ("playlists.list", json!({"limit":0})),
            ("playlists.list", json!({"offset":-1})),
            ("playlists.get", json!({"id":0})),
            ("playlists.get", json!({"id":1,"limit":501})),
            ("playlists.get", json!({"id":1,"limit":null})),
            ("playlists.create", json!(["Array"])),
            ("playlists.create", json!({"name":"  "})),
            ("playlists.rename", json!({"id":1,"revision":0,"name":"X"})),
            ("playlists.delete", json!({"id":1,"revision":1,"extra":false})),
            ("playlists.delete", json!({"id":1})),
        ] {
            assert_eq!(call(store.playlists(true), method, params).unwrap_err().code, "invalid_params");
        }
        for item in [
            json!({"entry_id":-1}),
            json!({"entry_id":42}),
            json!({"entry_id":1,"track":{"source":"local","id":"x"}}),
            json!({"track":{"source":"local","id":"bad key"}}),
            json!({"track":{"source":"provider","provider":"p","id":"x","extra":false}}),
            json!({"track":{"source":"provider","provider":"","id":"x"}}),
            json!({"track":{"source":"unknown","id":"x"}}),
        ] {
            let params = json!({"id":1,"revision":1,"items":[item]});
            assert_eq!(call(store.playlists(true), "playlists.replace", params).unwrap_err().code, "invalid_params");
        }
        for (method, params) in [
            ("playlists.rename", json!({"id":1,"revision":2,"name":"X"})),
            ("playlists.replace", json!({"id":1,"revision":2,"items":[]})),
            ("playlists.delete", json!({"id":1,"revision":2})),
        ] {
            assert_eq!(call(store.playlists(true), method, params).unwrap_err().code, "stale_revision");
        }
        assert_eq!(call(store.playlists(false), "playlists.list", json!({})).unwrap_err().code, "disabled");
        assert_eq!(request(&mut store, "playlists.list", json!({}))["playlists"], json!([original]));
    }
}
