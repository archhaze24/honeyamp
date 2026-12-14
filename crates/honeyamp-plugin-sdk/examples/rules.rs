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
// The broker limits messages to 1 MiB and rule values to 512 KiB. Only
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
    if state["op"] == "refresh" && (total == 0 || state["ids"] == state["old"]) {
        return Ok(json!({}));
    }
    state["old"] = Value::Null;
    stage(state, 0)
}

// Nothing is visible until the host receives the final result. Keep only the
// current batch of playlist items alongside the compact list of track IDs.
fn stage(mut state: Value, offset: usize) -> Result<Value, String> {
    let ids = state["ids"].as_array().ok_or("Missing scanned IDs.")?;
    if offset == ids.len() {
        let count = ids.len();
        let value = json!({"groups":state["groups"].take(),"ids":state["ids"].take()});
        return Ok(json!({"commit":{"count":count,"value":value}}));
    }
    let items = ids
        .get(offset..)
        .ok_or("Invalid playlist offset.")?
        .iter()
        .take(250)
        .map(|id| {
            let entry = &state["entries"][id.as_str().unwrap_or_default()];
            if entry.is_i64() { json!({"entry_id":entry}) } else { json!({"track":{"source":"local","id":id}}) }
        })
        .collect::<Vec<_>>();
    state["staged"] = json!(offset + items.len());
    Ok(call("playlists.stage", json!({"offset":offset,"items":items}), state, "staged"))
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
        return Err("The playlist changed outside the rule editor.".into());
    }
    for row in rows {
        let id = row["track"]["id"].as_str().ok_or("Missing track ID.")?;
        state["entries"][id] = row["entry_id"].clone();
    }
    if end < list["entry_count"].as_u64().ok_or("Missing count.")? as usize {
        return Ok(current(state, end));
    }
    Ok(tracks(state))
}

fn resume(mut state: Value, result: &Value) -> Result<Value, String> {
    match state["next"].as_str() {
        Some("read") if result["revision"] == 0 && state["op"] != "refresh" => {
            // A 1.1 rule moves into the playlist on the next explicit save.
            let key = state["playlist_id"].as_i64().ok_or("Missing playlist ID.")?.to_string();
            Ok(call("storage.get", json!({"area":"data","key":key}), state, "legacy"))
        }
        Some("legacy" | "read") => {
            let saved = &result["value"];
            if state["op"] == "load" {
                return Ok(if result["revision"] == 0 { json!({}) } else { json!({"groups":saved["groups"]}) });
            }
            if result["revision"] == 0 {
                return Err("This playlist has no saved rule.".into());
            }
            if state["op"] == "refresh" {
                state["groups"] = saved["groups"].clone();
            }
            state["old"] = saved["ids"].clone();
            if !state["old"].is_array() {
                return Err("Missing saved order.".into());
            }
            Ok(current(state, 0))
        }
        Some("compare") => compare(state, result),
        Some("tracks") => scan(state, result),
        Some("staged") if result["count"] == state["staged"] => {
            let offset = result["count"].as_u64().ok_or("Missing playlist offset.")? as usize;
            stage(state, offset)
        }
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
    let state = input["params"].take();
    if state["op"] != input["method"] {
        return Err("Invalid operation.".into());
    }
    let id = state["playlist_id"].as_i64();
    match input["method"].as_str() {
        Some("preview") => Ok(tracks(state)),
        Some("save") if state["playlist_id"].is_null() => Ok(tracks(state)),
        Some("save" | "load" | "refresh") => {
            let read = json!({"id":id.ok_or("Missing playlist ID.")?});
            Ok(call("playlists.rule", read, state, "read"))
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
    fn preview_reads_only_and_save_stages_before_commit() {
        let preview = step(start("preview", Value::Null), "library.tracks", page());
        assert_eq!(preview["message"], "2 matches in 3 tracks");
        let draft = step(start("save", Value::Null), "library.tracks", page());
        let params = &draft["$call"]["params"];
        assert_eq!(params["offset"], 0);
        assert_eq!(params["items"][0]["track"]["id"], "a");
        assert_eq!(params["items"][1]["track"]["id"], "c");
        let result = step(draft, "playlists.stage", json!({"count":2}));
        assert_eq!(result["commit"]["count"], 2);
        assert_eq!(result["commit"]["value"]["ids"], json!(["a", "c"]));
    }

    #[test]
    fn legacy_rules_load_and_manual_changes_prevent_replacement() {
        let legacy = step(start("load", json!(7)), "playlists.rule", json!({"revision":0,"value":null}));
        let previous = json!({"revision":5,"value":{"revision":2,"groups":[],"ids":["a"]}});
        assert_eq!(step(legacy, "storage.get", previous.clone()), json!({"groups":[]}));
        let read = step(start("save", json!(7)), "playlists.rule", previous);
        let empty = json!({"playlist":{"id":7,"revision":3,"entry_count":0},"offset":0,"entries":[]});
        assert!(resume(read["$call"]["state"].clone(), &empty).is_err());
    }

    fn refresh(old: Value) -> Value {
        let groups = start("preview", Value::Null)["$call"]["state"]["groups"].clone();
        let get = step(
            start("refresh", json!(7)),
            "playlists.rule",
            json!({"revision":2,"value":{"ids":old,"groups":groups}}),
        );
        let entries = old
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, id)| json!({"entry_id":i+1,"track":{"source":"local","id":id}}))
            .collect::<Vec<_>>();
        let summary = json!({"id":7,"revision":3,"entry_count":entries.len(),"name":"Renamed"});
        step(get, "playlists.get", json!({"offset":0,"playlist":summary,"entries":entries}))
    }

    #[test]
    fn refresh_skips_unchanged_lists_and_empty_libraries_and_preserves_retained_occurrences() {
        assert_eq!(step(refresh(json!(["a", "c"])), "library.tracks", page()), json!({}));
        let empty = json!({"offset":0,"total":0,"items":[]});
        assert_eq!(step(refresh(json!(["a"])), "library.tracks", empty), json!({}));
        let draft = step(refresh(json!(["a"])), "library.tracks", page());
        assert_eq!(draft["$call"]["params"]["items"][0], json!({"entry_id":1}));
        assert_eq!(draft["$call"]["params"]["items"][1]["track"]["id"], "c");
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
        let mut output = catalog(start("save", Value::Null), MAX_MATCHES).unwrap();
        for offset in (0..MAX_MATCHES).step_by(250) {
            assert_eq!(output["$call"]["params"]["offset"], offset);
            assert!(serde_json::to_vec(&output).unwrap().len() < 1024 * 1024);
            output = step(output, "playlists.stage", json!({"count":offset+250}));
        }
        assert_eq!(output["commit"]["count"], MAX_MATCHES);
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
