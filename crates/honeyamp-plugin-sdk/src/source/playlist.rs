//! Opt-in playlist editing for `honeyamp.music-source` 1.3.
//! Only the service can verify ownership, revision and occurrence before a write.

use crate::{Request, Value};
use serde::Serialize;
use serde_json::json;

/// Add the service's picker to this track's menu on supported players.
pub fn offer_add(params: &Value, track: &mut Value) {
    if params["playlist_edits"] == true && track["kind"] == "track" {
        track["playlist_edit"]["add"] = json!(true);
    }
}

/// Call when describing a service that can add tracks by ID from its
/// Recently played list. The player supplies no original playlist context.
pub fn offer_add_for_recent(params: &Value, descriptor: &mut Value) {
    if params["playlist_add_for_recent"] == true {
        descriptor["playlist_add_for_recent"] = json!(true);
    }
}

/// Call on the first liked tracks page after setting the complete `queue_ids`.
/// Only opt in if every playable ID can be added, including rows the player
/// fills from cached titles. Use [`offer_add`] for the rows you send.
pub fn offer_add_for_queue_ids(params: &Value, page: &mut Value) {
    if params["playlist_edits"] == true
        && params["playlist_add_for_queue_ids"] == true
        && page["liked_collection"] == true
        && page["queue_ids"].as_array().is_some_and(|ids| !ids.is_empty())
    {
        page["playlist_add_for_queue_ids"] = json!(true);
    }
}

/// Call only for a track on a writable playlist's detail page. Use a
/// non-secret occurrence ID or a revision and absolute position for `entry`.
pub fn offer_remove(params: &Value, track: &mut Value, title: &str, entry: &str) {
    if params["playlist_edits"] == true
        && track["kind"] == "track"
        && let Some(id) = params["id"].as_str()
    {
        track["playlist_edit"]["remove"] = json!({"playlist": id, "title": title, "entry": entry});
    }
}

#[derive(Debug, PartialEq)]
pub enum Command<'a> {
    Choices { selection: &'a Value, cursor: Option<&'a str> },
    Add { selection: &'a Value, playlist: &'a str },
    Remove { selection: &'a Value, playlist: &'a str, entry: &'a str },
}

/// Match the two playlist methods before dispatching ordinary source requests.
/// Listing choices is read-only. Check the current account again for each edit.
pub fn command(request: &Request) -> Option<Command<'_>> {
    let v = &request.params;
    if request.method != "interface.call" || v["interface"] != "honeyamp.music-source" {
        return None;
    }
    let params = &v["params"];
    let selection = &params["selection"];
    if selection["kind"] != "track" || selection["id"].as_str()?.is_empty() {
        return None;
    }
    match v["method"].as_str()? {
        "playlist_choices" if params.get("op").is_none() => {
            let cursor = match params.get("cursor") {
                Some(cursor) => Some(cursor.as_str()?),
                None => None,
            };
            Some(Command::Choices { selection, cursor })
        }
        "playlist_edit" => {
            let playlist = params["playlist"].as_str().filter(|s| !s.is_empty())?;
            match params["op"].as_str()? {
                "add" if params.get("entry").is_none() => Some(Command::Add { selection, playlist }),
                "remove" => Some(Command::Remove {
                    selection,
                    playlist,
                    entry: params["entry"].as_str().filter(|s| !s.is_empty())?,
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

#[derive(Serialize)]
pub struct Destination<'a> {
    pub id: &'a str,
    pub title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<&'a str>,
}

/// Return at most 100 writable playlists per page. Each ID must occur only once.
pub fn choices(items: &[Destination<'_>], next_cursor: Option<&str>) -> Value {
    json!({"items":items, "next_cursor":next_cursor})
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Changed,
    NotAllowed,
    Unavailable,
    Uncertain,
}

/// Report success only after confirmation. A lost response is `Uncertain`.
pub fn edited(result: Result<(), Failure>) -> Value {
    match result {
        Ok(()) => json!({"ok":true}),
        Err(reason) => json!({"ok":false, "error":reason}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_add_for_recent_is_optional() {
        let mut descriptor = json!({});
        offer_add_for_recent(&json!({}), &mut descriptor);
        assert_eq!(descriptor, json!({}));
        offer_add_for_recent(&json!({"playlist_add_for_recent":true}), &mut descriptor);
        assert_eq!(descriptor["playlist_add_for_recent"], true);
    }

    #[test]
    fn cached_likes_need_both_capabilities_and_a_live_list() {
        let support = json!({"playlist_edits":true, "playlist_add_for_queue_ids":true});
        let mut page = json!({"liked_collection":true, "queue_ids":["one","two"]});
        for params in [json!({}), json!({"playlist_edits":true}), json!({"playlist_add_for_queue_ids":true})] {
            offer_add_for_queue_ids(&params, &mut page);
            assert!(page.get("playlist_add_for_queue_ids").is_none());
        }
        for mut invalid in [json!({"liked_collection":true,"queue_ids":[]}), json!({"queue_ids":["one"]})] {
            offer_add_for_queue_ids(&support, &mut invalid);
            assert!(invalid.get("playlist_add_for_queue_ids").is_none());
        }
        offer_add_for_queue_ids(&support, &mut page);
        assert_eq!(page["playlist_add_for_queue_ids"], true);
    }

    #[test]
    fn only_a_negotiated_detail_row_carries_its_own_occurrence() {
        let mut item = json!({"kind":"track","id":"7"});
        for params in [json!({"id":"songs"}), json!({"playlist_edits":false})] {
            offer_remove(&params, &mut item, "Rain", "6:1");
            offer_add(&params, &mut item);
            assert!(item.get("playlist_edit").is_none());
        }
        offer_remove(&json!({"playlist_edits":true}), &mut item, "Rain", "6:1");
        assert!(item.get("playlist_edit").is_none());
        let params = json!({"id":"songs","playlist_edits":true});
        offer_remove(&params, &mut item, "Rain", "6:1");
        offer_add(&params, &mut item);
        assert_eq!(
            item["playlist_edit"],
            json!({"remove":{"playlist":"songs","entry":"6:1","title":"Rain"},"add":true})
        );
    }

    #[test]
    fn choices_do_not_turn_into_writes() {
        let mut request = Request {
            method: "interface.call".into(),
            params: json!({"interface":"honeyamp.music-source",
            "method":"playlist_choices","params":{"selection":{"kind":"track","id":"7"},"cursor":"c"}}),
        };
        assert!(matches!(command(&request), Some(Command::Choices { cursor: Some("c"), .. })));
        let dest = Destination { id: "p", title: "Rain", subtitle: None };
        assert_eq!(choices(&[dest], None)["items"], json!([{"id":"p","title":"Rain"}]));
        request.params["params"]["op"] = json!("remove");
        assert!(command(&request).is_none());
        request.params["method"] = json!("playlist_edit");
        request.params["params"] = json!({"selection":{"kind":"track","id":"7"},"op":"remove","playlist":"p"});
        assert!(command(&request).is_none());
        request.params["params"]["entry"] = json!("6:1");
        assert!(matches!(command(&request), Some(Command::Remove { playlist: "p", entry: "6:1", .. })));
        request.params["params"]["op"] = json!("add");
        assert!(command(&request).is_none());
        request.params["params"].as_object_mut().unwrap().remove("entry");
        assert!(matches!(command(&request), Some(Command::Add { playlist: "p", .. })));
        request.params["interface"] = json!("other");
        assert!(command(&request).is_none());
        assert_eq!(edited(Err(Failure::NotAllowed)), json!({"ok":false,"error":"not_allowed"}));
    }
}
