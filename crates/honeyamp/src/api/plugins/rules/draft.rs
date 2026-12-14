use crate::api::{ApiError, playlist_store, playlists};
use honeyamp_core::store::{PlaylistItem, Playlists};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Draft {
    items: Vec<PlaylistItem>,
    bytes: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    offset: usize,
    items: Vec<playlists::Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    count: usize,
    value: Value,
}

fn store_error(error: honeyamp_core::store::PlaylistError) -> String {
    ApiError::from(error).message
}

pub(super) fn read(provider: &str, params: Value) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Read {
        id: i64,
    }
    let Read { id } = serde_json::from_value(params).map_err(|e| e.to_string())?;
    let mut store = playlist_store().map_err(|e| e.message)?;
    let rule = store.playlists(true).rule(provider, id).map_err(store_error)?;
    let Some((revision, bytes)) = rule else { return Ok(json!({"revision":0,"value":null})) };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid playlist rule.")?;
    Ok(json!({"revision":revision,"value":value}))
}

pub(super) fn managed(provider: &str) -> Result<Vec<(i64, i64, String)>, String> {
    playlist_store().map_err(|e| e.message)?.playlists(true).managed(provider).map_err(store_error)
}

impl Draft {
    pub(super) fn stage(&mut self, params: Value) -> Result<Value, String> {
        let bytes = self.bytes + serde_json::to_vec(&params).map_err(|e| e.to_string())?.len();
        let Batch { offset, items } = serde_json::from_value(params).map_err(|e| e.to_string())?;
        if offset != self.items.len() || offset + items.len() > 10_000 || bytes > 4 * 1024 * 1024 {
            return Err("Invalid playlist batch offset or size.".into());
        }
        let items = items.into_iter().map(playlists::Item::into_item).collect::<Result<Vec<_>, _>>();
        self.items.extend(items.map_err(|e| e.message)?);
        self.bytes = bytes;
        Ok(json!({"count":self.items.len()}))
    }

    pub(super) fn commit(
        &self,
        mut lists: Playlists<'_>,
        provider: &str,
        request: &Value,
        commit: Value,
        current: impl FnOnce() -> bool,
    ) -> Result<Value, String> {
        let Commit { count, value } = serde_json::from_value(commit).map_err(|e| e.to_string())?;
        if count != self.items.len() {
            return Err("Incomplete playlist.".into());
        }
        // Only the editor and scheduler choose the target, revision and name.
        let name = match request["op"].as_str() {
            Some("save") => Some(request["name"].as_str().ok_or("Missing playlist name.")?),
            Some("refresh") => None,
            _ => return Err("Read-only rule operation.".into()),
        };
        let target = match (request["playlist_id"].as_i64(), request["revision"].as_i64()) {
            (Some(id), Some(revision)) if id > 0 && revision > 0 => Some((id, revision)),
            (None, None) if name.is_some() && request["playlist_id"].is_null() && request["revision"].is_null() => None,
            _ => return Err("Invalid playlist target.".into()),
        };
        let value = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
        lists
            .commit_rule(provider, target, name, &self.items, &value, current)
            .map(playlists::summary)
            .map_err(store_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::store::UserStore;

    #[test]
    #[ignore = "requires the release Wasm Playlist Rules example"]
    fn wasm_rule_cancellation_and_large_refresh_through_the_broker() {
        use honeyamp_plugins::{Host, Manifest, Package, Registry};
        const RULES: &str = super::super::RULES;
        struct Library {
            store: UserStore,
            draft: Draft,
            total: usize,
            interrupt: bool,
        }
        impl Host for Library {
            fn cancelled(&self) -> bool {
                self.interrupt && !self.draft.items.is_empty()
            }

            fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
                match method {
                    "library.tracks" => {
                        let offset = params["offset"].as_u64().unwrap() as usize;
                        let rows = (offset..(offset + 500).min(self.total))
                            .map(|i| json!({"id":format!("h:{i:032x}"),"year":2008}))
                            .collect::<Vec<_>>();
                        Ok(json!({"offset":offset,"total":self.total,"items":rows}))
                    }
                    "playlists.get" => {
                        playlists::call(self.store.playlists(true), method, params).map_err(|e| e.message)
                    }
                    "playlists.rule" => {
                        let (revision, bytes) = self.store.playlists(true).rule("example.rules", 1).unwrap().unwrap();
                        let value: Value = serde_json::from_slice(&bytes).unwrap();
                        Ok(json!({"revision":revision,"value":value}))
                    }
                    "playlists.stage" => self.draft.stage(params),
                    _ => panic!("unexpected effect {method}"),
                }
            }
        }

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = root.join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()));
        let file = target.join("wasm32-unknown-unknown/release/examples/rules.wasm");
        let manifest = Manifest::parse(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../honeyamp-plugin-sdk/examples/rules.json"
        )))
        .unwrap();
        let package = Package::build(&manifest, &std::fs::read(file).unwrap()).unwrap();
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        registry.install(&package, "local").unwrap();
        registry.approve(&manifest.id, package.digest()).unwrap();
        registry.select(RULES, Some(&manifest.id)).unwrap();
        let mut host = Library {
            store: UserStore::open(":memory:").unwrap(),
            draft: Draft::default(),
            total: 5000,
            interrupt: true,
        };
        let request = json!({"op":"save","name":"Mix","playlist_id":null,"revision":null,
            "groups":[[{"field":"year","operator":"=","value":"2008"}]]});
        let result = registry.invoke_selected(RULES, "save", request.clone(), &mut host);
        assert_eq!(result.unwrap_err(), "plugin action cancelled");
        assert_eq!(host.draft.items.len(), 250);
        assert!(host.store.playlists(true).list().unwrap().is_empty());
        host.interrupt = false;
        for (method, params, count) in
            [("save", request, 5000), ("refresh", json!({"op":"refresh","playlist_id":1,"revision":1}), 4999)]
        {
            host.draft = Draft::default();
            host.total = count;
            let mut result = registry.invoke_selected(RULES, method, params.clone(), &mut host).unwrap().unwrap();
            let saved = host
                .draft
                .commit(host.store.playlists(true), &manifest.id, &params, result["commit"].take(), || true)
                .unwrap();
            assert_eq!(saved["entry_count"], count);
        }
        let playlist = host.store.playlists(true).get(1).unwrap();
        assert_eq!(playlist.summary.revision, 2);
        assert_eq!(playlist.entries[4998].id, 4999);
    }

    fn batch(offset: usize) -> Value {
        let item = json!({"track":{"source":"local","id":"h:1234567890abcdef1234567890abcdef"}});
        json!({"offset":offset,"items":vec![item;250]})
    }

    #[test]
    fn interrupted_batches_and_cancelled_finalization_leave_no_partial_playlist() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut draft = Draft::default();
        let request = json!({"op":"save","name":"Mix","playlist_id":null,"revision":null});
        let commit = json!({"count":5000,"value":{"groups":[]}});
        draft.stage(batch(0)).unwrap();
        assert!(draft.stage(batch(0)).is_err());
        assert!(draft.commit(store.playlists(true), "rules", &request, commit.clone(), || true).is_err());
        drop(draft);
        assert!(store.playlists(true).list().unwrap().is_empty());
        let mut draft = Draft::default();
        for offset in (0..5000).step_by(250) {
            assert_eq!(draft.stage(batch(offset)).unwrap()["count"], offset + 250);
        }
        assert!(draft.commit(store.playlists(true), "rules", &request, commit.clone(), || false).is_err());
        assert!(store.playlists(true).list().unwrap().is_empty());
        let saved = draft.commit(store.playlists(true), "rules", &request, commit, || true).unwrap();
        assert_eq!(saved, json!({"id":1,"name":"Mix","entry_count":5000,"revision":1}));
        assert_eq!(store.playlists(true).managed("rules").unwrap(), [(1, 1, "Mix".to_owned())]);
    }

    #[test]
    fn failed_edits_leave_name_order_and_rule_untouched() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut draft = Draft::default();
        draft.stage(batch(0)).unwrap();
        let request = json!({"op":"save","name":"Mix"});
        let commit = json!({"count":250,"value":1});
        draft.commit(store.playlists(true), "rules", &request, commit, || true).unwrap();
        let mut edit = Draft::default();
        edit.stage(json!({"offset":0,"items":[{"entry_id":2},{"entry_id":1}]})).unwrap();
        let request = json!({"op":"save","name":"Edited","playlist_id":1,"revision":1});
        let commit = json!({"count":2,"value":2});
        let old = store.playlists(true).get(1).unwrap();
        assert!(edit.commit(store.playlists(true), "rules", &request, commit.clone(), || false).is_err());
        assert_eq!(store.playlists(true).get(1).unwrap(), old);
        let renamed = store.playlists(true).rename(1, 1, "Manual").unwrap();
        assert!(edit.commit(store.playlists(true), "rules", &request, commit.clone(), || true).is_err());
        assert_eq!(store.playlists(true).get(1).unwrap(), renamed);
        assert_eq!(store.playlists(true).rule("rules", 1).unwrap(), Some((1, b"1".to_vec())));
        let refresh = json!({"op":"refresh","playlist_id":1,"revision":2});
        edit.commit(store.playlists(true), "rules", &refresh, commit.clone(), || true).unwrap();
        let updated = store.playlists(true).get(1).unwrap();
        assert_eq!(updated.summary.name, "Manual");
        assert_eq!(updated.entries, [old.entries[1].clone(), old.entries[0].clone()]);
        assert_eq!(store.playlists(true).rule("rules", 1).unwrap(), Some((3, b"2".to_vec())));
        store.playlists(true).delete(1, 3).unwrap();
        assert!(edit.commit(store.playlists(true), "rules", &refresh, commit, || true).is_err());
        assert!(store.playlists(true).list().unwrap().is_empty());
    }
}
