//! A local playlist rule provider. Refresh only replaces lists it still manages.

use honeyamp_plugin_sdk::{Request, Value, export};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Rule {
    field: String,
    operator: String,
    value: String,
}

impl Rule {
    fn matches(&self, track: &Value) -> Result<bool, String> {
        let value = self.value.trim().to_lowercase();
        let field = self.field.as_str();
        let op = self.operator.as_str();
        if matches!(field, "year" | "seconds") {
            let expected = value.parse::<u64>().map_err(|_| "Enter a whole number.")?;
            let actual = if field == "year" {
                track["year"].as_u64()
            } else {
                track["duration_ms"].as_u64().map(|ms| ms / 1000)
            };
            let Some(number) = actual else { return Ok(false) };
            return Ok(match op {
                "=" => number == expected,
                "!=" => number != expected,
                "<" => number < expected,
                ">" => number > expected,
                _ => return Err("Choose a numeric comparison.".into()),
            });
        }
        let text = if field == "genre" {
            track["genres"].as_array().ok_or("Missing genres.")?.iter().filter_map(Value::as_str).collect::<Vec<_>>()
        } else {
            vec![track[field].as_str().unwrap_or_default()]
        };
        let mut values = text.iter().map(|s| s.to_lowercase());
        Ok(match op {
            "contains" => values.any(|v| v.contains(&value)),
            "=" => values.any(|v| v == value),
            "!=" => values.all(|v| v != value),
            _ => return Err("Choose a text comparison.".into()),
        })
    }
}

const PAGE: usize = 500;
// The broker limits messages to 1 MiB and storage values to 512 KiB. Only
// matching IDs travel between scans. Previews keep a count instead.
const MAX_MATCHES: usize = 5000;

fn call(method: &str, params: Value, mut state: Value, next: &str) -> Value {
    state["next"] = json!(next);
    let mut reply = json!({"$call":{"method":method}});
    reply["$call"]["params"] = params;
    reply["$call"]["state"] = state;
    reply
}

fn tracks(mut state: Value) -> Value {
    state["ids"] = json!([]);
    state["matched"] = json!(0);
    state["total"] = Value::Null;
    state["offset"] = json!(0);
    call("library.tracks", json!({"offset":0,"limit":PAGE}), state, "tracks")
}

fn scan(mut state: Value, result: &Value) -> Result<Value, String> {
    let groups: Vec<Vec<Rule>> = serde_json::from_value(state["groups"].clone()).map_err(|_| "Invalid rules.")?;
    if groups.is_empty() || groups.iter().any(Vec::is_empty) {
        return Err("Add a condition.".into());
    }
    let rows = result["items"].as_array().ok_or("Missing tracks.")?;
    let total = result["total"].as_u64().ok_or("Missing track count.")?;
    let offset = state["offset"].as_u64().ok_or("Missing offset.")?;
    let end = offset + rows.len() as u64;
    if result["offset"] != offset
        || end > total
        || (rows.is_empty() && end < total)
        || (!state["total"].is_null() && state["total"] != total)
    {
        return Err("Library changed during the scan.".into());
    }
    let preview = state["op"] == "preview";
    let refresh = state["op"] == "refresh";
    let mut matched = state["matched"].as_u64().ok_or("Missing match count.")?;
    let ids = state["ids"].as_array_mut().ok_or("Missing matches.")?;
    for row in rows {
        let mut matches = false;
        for group in &groups {
            let mut all = true;
            for rule in group {
                all &= rule.matches(row)?;
            }
            matches |= all;
        }
        if matches {
            matched += 1;
            if !preview {
                if ids.len() == MAX_MATCHES {
                    if refresh {
                        return next_playlist(state);
                    }
                    return Err("This example supports up to 5000 matching tracks.".into());
                }
                let id = row["id"].as_str().filter(|s| !s.is_empty() && s.len() <= 48).ok_or("Invalid track ID.")?;
                ids.push(json!(id));
            }
        }
    }
    if end < total {
        state["matched"] = json!(matched);
        state["offset"] = json!(end);
        state["total"] = json!(total);
        return Ok(call("library.tracks", json!({"offset":end,"limit":PAGE}), state, "tracks"));
    }
    if preview {
        return Ok(json!({"message":format!("{matched} matches in {total} tracks")}));
    }
    if refresh && (total == 0 || state["ids"] == state["old"]) {
        return next_playlist(state);
    }
    let unchanged = state["ids"] == state["old"];
    state["old"] = Value::Null;
    if state["playlist_id"].is_null() {
        Ok(call("playlists.create", json!({"name":state["name"]}), state, "created"))
    } else {
        let summary = json!({"id":state["playlist_id"],"revision":state["revision"],"name":state["current_name"]});
        if unchanged { finish(state, &summary) } else { replace(state, &summary) }
    }
}

fn replace(state: Value, summary: &Value) -> Result<Value, String> {
    let items = state["ids"]
        .as_array()
        .ok_or("Missing scanned IDs.")?
        .iter()
        .map(|id| json!({"track":{"source":"local","id":id}}))
        .collect::<Vec<_>>();
    let mut params = json!({"id":summary["id"],"revision":summary["revision"]});
    params["items"] = Value::Array(items);
    Ok(call("playlists.replace", params, state, "replaced"))
}

fn finish(mut state: Value, result: &Value) -> Result<Value, String> {
    if state["op"] == "save" && state["next"] != "renamed" && result["name"] != state["name"] {
        let rename = json!({"id":result["id"],"revision":result["revision"],"name":state["name"]});
        return Ok(call("playlists.rename", rename, state, "renamed"));
    }
    let id = result["id"].as_i64().ok_or("Missing playlist ID.")?;
    let write = json!({
        "area":"data","key":id.to_string(),"if_revision":state["expected"],
        "value":{"groups":state["groups"].take(),"revision":result["revision"],"ids":state["ids"].take()}
    });
    let next = if state["op"] == "refresh" {
        json!({"op":"refresh","pending":state["pending"].take(),"updated":state["updated"]})
    } else {
        json!({"id":id})
    };
    Ok(call("storage.set", write, next, "saved"))
}

fn next_playlist(mut state: Value) -> Result<Value, String> {
    let mut pending = state["pending"].take();
    let Some(list) = pending.as_array_mut().ok_or("Missing playlists.")?.pop() else {
        return Ok(json!({"updated":state["updated"]}));
    };
    let id = list[0].as_i64().ok_or("Invalid playlist ID.")?;
    let next = json!({
        "op":"refresh","pending":pending,"updated":state["updated"],"playlist_id":id,"revision":list[1]
    });
    Ok(call("storage.get", json!({"area":"data","key":id.to_string()}), next, "check"))
}

fn playlists(mut state: Value, result: &Value) -> Result<Value, String> {
    let keys = state["keys"].take();
    let known: std::collections::BTreeSet<_> =
        keys.as_array().ok_or("Missing keys.")?.iter().filter_map(|s| s.as_str()?.parse::<i64>().ok()).collect();
    let lists = result["playlists"].as_array().ok_or("Missing playlists.")?;
    let total = result["total"].as_u64().ok_or("Missing playlist count.")?;
    let offset = state["offset"].as_u64().ok_or("Missing offset.")?;
    let end = offset + lists.len() as u64;
    if result["offset"] != offset
        || end > total
        || (lists.is_empty() && end < total)
        || (!state["total"].is_null() && state["total"] != total)
    {
        return Err("Playlists changed during refresh.".into());
    }
    let pending = state["pending"].as_array_mut().ok_or("Missing playlists.")?;
    for list in lists {
        if let Some(id) = list["id"].as_i64()
            && known.contains(&id)
        {
            pending.push(json!([id, list["revision"]]));
        }
    }
    if end < total {
        state["keys"] = keys;
        state["offset"] = json!(end);
        state["total"] = json!(total);
        return Ok(call("playlists.list", json!({"offset":end,"limit":PAGE}), state, "lists"));
    }
    next_playlist(state)
}

fn conflict(state: Value) -> Result<Value, String> {
    if state["op"] == "refresh" {
        next_playlist(state)
    } else {
        Err("The playlist changed outside the rule editor.".into())
    }
}

fn current(mut state: Value, offset: usize) -> Value {
    state["offset"] = json!(offset);
    let params = json!({"id":state["playlist_id"], "offset":offset, "limit":PAGE});
    call("playlists.get", params, state, "compare")
}

// Renaming or changing a cover also bumps the revision. Check every
// occurrence before accepting a new revision, even when counts agree.
fn compare(mut state: Value, result: &Value) -> Result<Value, String> {
    let list = &result["playlist"];
    let offset = state["offset"].as_u64().ok_or("Missing offset.")? as usize;
    let rows = result["entries"].as_array().ok_or("Missing entries.")?;
    let old = state["old"].as_array().ok_or("Missing saved order.")?;
    let end = offset + rows.len();
    if list["id"] != state["playlist_id"]
        || list["revision"] != state["revision"]
        || list["entry_count"] != old.len()
        || result["offset"] != offset
        || end > old.len()
        || (rows.is_empty() && end < old.len())
        || rows
            .iter()
            .zip(&old[offset..])
            .any(|(row, id)| row["track"]["source"] != "local" || row["track"]["id"] != *id)
    {
        return conflict(state);
    }
    if end < old.len() {
        return Ok(current(state, end));
    }
    state["current_name"] = list["name"].clone();
    Ok(tracks(state))
}

fn resume(mut state: Value, result: &Value) -> Result<Value, String> {
    match state["next"].as_str() {
        Some("keys") => {
            let keys = result["keys"].as_array().ok_or("Missing keys.")?;
            if keys.is_empty() {
                return Ok(json!({"updated":0}));
            }
            let state = json!({"op":"refresh","updated":0,"offset":0,"pending":[],"keys":keys});
            Ok(call("playlists.list", json!({"offset":0,"limit":PAGE}), state, "lists"))
        }
        Some("lists") => playlists(state, result),
        Some("load") => {
            if result["revision"] == 0 {
                return Ok(json!({}));
            }
            Ok(json!({"groups":result["value"]["groups"]}))
        }
        Some("check") => {
            let saved = &result["value"];
            state["expected"] = result["revision"].clone();
            if state["op"] == "refresh" {
                if result["revision"] == 0 {
                    return next_playlist(state);
                }
                state["groups"] = saved["groups"].clone();
            }
            state["old"] = saved["ids"].clone();
            let changed = result["revision"] != 0 && saved["revision"] != state["revision"];
            if changed && !state["old"].is_array() {
                return conflict(state);
            }
            if changed || (state["op"] == "save" && state["old"].is_array()) {
                return Ok(current(state, 0));
            }
            Ok(tracks(state))
        }
        Some("compare") => compare(state, result),
        Some("tracks") => scan(state, result),
        Some("created") => replace(state, result),
        Some("replaced" | "renamed") => finish(state, result),
        Some("saved") if state["op"] == "refresh" => {
            state["updated"] = json!(state["updated"].as_u64().ok_or("Missing count.")? + 1);
            next_playlist(state)
        }
        Some("saved") => Ok(json!({"id":state["id"]})),
        _ => Err("Invalid continuation.".into()),
    }
}

fn handle(request: Request) -> Result<Value, String> {
    let mut input = request.params;
    if request.method == "resume" {
        return resume(input["state"].take(), &input["result"]);
    }
    if request.method != "interface.call" || input["interface"] != "honeyamp.playlist-rules" {
        return Err("Unsupported interface.".into());
    }
    if input["method"] == "refresh" && input["params"] == json!({}) {
        return Ok(call("storage.list", json!({"area":"data"}), json!({}), "keys"));
    }
    let mut state = input["params"].take();
    if state["op"] != input["method"] {
        return Err("Invalid operation.".into());
    }
    let id = state["playlist_id"].as_i64();
    match input["method"].as_str() {
        Some("preview") => Ok(tracks(state)),
        Some("save") if state["playlist_id"].is_null() => {
            state["expected"] = json!(0);
            Ok(tracks(state))
        }
        Some(method @ ("save" | "load")) => {
            let read = json!({"area":"data","key":id.ok_or("Missing playlist ID.")?.to_string()});
            Ok(call("storage.get", read, state, if method == "load" { "load" } else { "check" }))
        }
        _ => Err("Unsupported operation.".into()),
    }
}

export!(handle);

#[cfg(test)]
mod tests {
    use super::*;

    fn start(op: &str, id: Value) -> Value {
        let groups = json!([
            [{"field":"artist","operator":"contains","value":"SKY"},{"field":"seconds","operator":"<","value":"30"}],
            [{"field":"year","operator":"=","value":"2008"}]
        ]);
        let params = json!({"op":op,"playlist_id":id,"revision":3,"name":"Mix","groups":groups});
        let params = json!({"interface":"honeyamp.playlist-rules","method":op,"params":params});
        handle(Request { method: "interface.call".into(), params }).unwrap()
    }

    fn page() -> Value {
        json!({"offset":0,"total":3,"items":[
            {"id":"a","artist":"Skyline","duration_ms":9000},
            {"id":"b","artist":"Skyline","duration_ms":30000},
            {"id":"c","year":2008}
        ]})
    }

    fn step(output: Value, method: &str, result: Value) -> Value {
        assert_eq!(output["$call"]["method"], method);
        resume(output["$call"]["state"].clone(), &result).unwrap()
    }

    #[test]
    fn preview_reads_only_and_save_stores_the_resulting_revision() {
        let preview = step(start("preview", Value::Null), "library.tracks", page());
        assert_eq!(preview["message"], "2 matches in 3 tracks");
        let create = step(start("save", Value::Null), "library.tracks", page());
        let replace = step(create, "playlists.create", json!({"id":7,"revision":1}));
        let params = &replace["$call"]["params"];
        assert_eq!(params["revision"], 1);
        assert_eq!(params["items"][0]["track"]["id"], "a");
        assert_eq!(params["items"][1]["track"]["id"], "c");
        let store = step(replace, "playlists.replace", json!({"id":7,"revision":2,"name":"Mix"}));
        let params = &store["$call"]["params"];
        assert_eq!(params["key"], "7");
        assert_eq!(params["value"]["revision"], 2);
        assert_eq!(step(store, "storage.set", json!({"revision":1})), json!({"id":7}));
    }

    #[test]
    fn an_external_edit_prevents_replacement() {
        let previous = json!({"revision":5,"value":{"revision":2,"groups":[]}});
        assert_eq!(step(start("load", json!(7)), "storage.get", previous.clone()), json!({"groups":[]}));
        let read = start("save", json!(7));
        assert!(resume(read["$call"]["state"].clone(), &previous).is_err());
        let checked = step(read, "storage.get", json!({"revision":5,"value":{"revision":3}}));
        let replace = step(checked, "library.tracks", page());
        assert_eq!(replace["$call"]["params"]["revision"], 3);
    }

    fn refresh(revision: u64, old: Value) -> Value {
        let params = json!({"interface":"honeyamp.playlist-rules","method":"refresh","params":{}});
        let list = handle(Request { method: "interface.call".into(), params }).unwrap();
        let lists = step(list, "storage.list", json!({"keys":["7","9"]}));
        let read = step(
            lists,
            "playlists.list",
            json!({
                "offset":0,"total":2,"playlists":[{"id":7,"revision":revision},{"id":8,"revision":1}]
            }),
        );
        assert_eq!(read["$call"]["params"]["key"], "7");
        let groups = start("preview", Value::Null)["$call"]["state"]["groups"].clone();
        step(read, "storage.get", json!({"revision":5,"value":{"revision":3,"ids":old,"groups":groups}}))
    }

    #[test]
    fn refresh_skips_unmanaged_deleted_unchanged_and_manually_reordered_lists() {
        let no_change = step(refresh(3, json!(["a", "c"])), "library.tracks", page());
        assert_eq!(no_change, json!({"updated":0}));
        let get = refresh(4, json!(["a", "c"]));
        let reordered = json!({
            "offset":0,"playlist":{"id":7,"revision":4,"entry_count":2},
            "entries":[{"track":{"source":"local","id":"c"}},{"track":{"source":"local","id":"a"}}]
        });
        assert_eq!(step(get, "playlists.get", reordered), json!({"updated":0}));
        let empty = json!({"offset":0,"total":0,"items":[]});
        assert_eq!(step(refresh(3, json!(["a"])), "library.tracks", empty), json!({"updated":0}));
    }

    #[test]
    fn refresh_after_a_rename_or_cover_change_keeps_the_current_name_and_checks_both_revisions() {
        let get = refresh(4, json!(["a"]));
        let summary = json!({"id":7,"revision":4,"entry_count":1,"name":"Renamed"});
        let current = json!({"offset":0,"playlist":summary,"entries":[{"track":{"source":"local","id":"a"}}]});
        let scan = step(get, "playlists.get", current);
        let replace = step(scan, "library.tracks", page());
        let params = &replace["$call"]["params"];
        assert_eq!(params["id"], 7);
        assert_eq!(params["revision"], 4);
        let write = step(replace, "playlists.replace", json!({"id":7,"revision":5,"name":"Renamed"}));
        assert_eq!(write["$call"]["params"]["if_revision"], 5);
        assert_eq!(write["$call"]["params"]["value"]["ids"], json!(["a", "c"]));
        assert_eq!(step(write, "storage.set", json!({"revision":6})), json!({"updated":1}));
    }

    fn catalog(output: Value, total: usize) -> Result<Value, String> {
        let mut next = output;
        for offset in (0..total).step_by(PAGE) {
            assert_eq!(next["$call"]["method"], "library.tracks");
            assert_eq!(next["$call"]["params"]["offset"], offset);
            assert!(serde_json::to_vec(&next).unwrap().len() < 1024 * 1024);
            let rows = (offset..(offset + PAGE).min(total))
                .map(|i| json!({"id":format!("h:{i:032x}"),"year":2008}))
                .collect::<Vec<_>>();
            let page = json!({"offset":offset,"total":total,"items":rows});
            next = resume(next["$call"]["state"].take(), &page)?;
        }
        Ok(next)
    }

    #[test]
    fn paged_scans_finish_in_one_invocation_and_fail_before_writing_an_oversized_list() {
        let preview = catalog(start("preview", Value::Null), 12001).unwrap();
        assert_eq!(preview["message"], "12001 matches in 12001 tracks");
        let create = catalog(start("save", Value::Null), 2054).unwrap();
        let replace = step(create, "playlists.create", json!({"id":9,"revision":1}));
        assert_eq!(replace["$call"]["params"]["items"].as_array().unwrap().len(), 2054);
        assert!(serde_json::to_vec(&replace).unwrap().len() < 1024 * 1024);
        assert!(catalog(start("save", Value::Null), MAX_MATCHES + 1).is_err());
    }

    #[test]
    fn a_changed_total_stops_the_scan_before_any_writes() {
        let mut first = page();
        first["total"] = json!(4);
        let next = step(start("save", Value::Null), "library.tracks", first);
        let changed = json!({"offset":3,"total":5,"items":[{"id":"d","year":2008}]});
        assert!(resume(next["$call"]["state"].clone(), &changed).is_err());
    }
}
