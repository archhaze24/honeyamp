use honeyamp_plugin_sdk::{Request, Value, export};
use serde::Deserialize;
use serde_json::json;

const LIMIT: usize = 30;

#[derive(Deserialize)]
// The host can advertise additional capabilities in params. Check the fields we use.
#[serde(tag = "method", content = "params", rename_all = "lowercase")]
enum Call {
    Describe {},
    Browse { tab: String, cursor: Option<String> },
    Detail { id: String, cursor: Option<String> },
    Search { query: String, cursor: Option<String> },
    Resolve { id: String },
    Metadata { ids: Vec<String> },
}

fn handle(request: Request) -> Result<Value, String> {
    let mut input = request.params;
    let bookmark = json!({"area":"data","key":"bookmark"});
    if request.method == "action.run" && input["action"] == "bookmark" {
        let mut params = bookmark;
        params["value"] = input["context"]["selection"].take();
        return Ok(json!({"$call":{"method":"storage.set","params":params,"state":"saved"}}));
    }
    if request.method == "resume" {
        if input["state"] == "saved" {
            return Ok(json!({"message":"Bookmark saved.","refresh_tabs":["bookmark"]}));
        }
        if input["state"] == "bookmark" {
            let row = input["result"]["value"].take();
            let items: Vec<_> = row.is_object().then_some(row).into_iter().collect();
            return Ok(json!({"items":items}));
        }
        return page(&input["result"], input["state"] == "albums");
    }
    if request.method != "interface.call" || !input["params"].is_object() {
        return Err("expected an interface call".into());
    }
    let fields = input.as_object_mut().ok_or("expected an object")?;
    let interface = fields.remove("interface").ok_or("missing interface")?;
    let call = serde_json::from_value(input).map_err(|_| "invalid interface parameters")?;
    match (interface.as_str(), call) {
        (Some("honeyamp.music-source"), Call::Describe {}) => Ok(json!({
            "name":"Shelf","icon":"disc","search":true,
            "tabs":[{"id":"tracks","title":"Tracks"},{"id":"albums","title":"Albums"},{"id":"bookmark","title":"Bookmark"}]
        })),
        (Some("honeyamp.music-source"), Call::Browse { tab, cursor: None }) if tab == "bookmark" => {
            Ok(json!({"$call":{"method":"storage.get","params":bookmark,"state":"bookmark"}}))
        }
        (Some("honeyamp.music-source"), Call::Browse { tab, cursor }) if tab == "tracks" => tracks(cursor, None, None),
        (Some("honeyamp.music-source"), Call::Browse { tab, cursor }) if tab == "albums" => {
            let params = json!({"limit":LIMIT,"offset":offset(cursor)?});
            Ok(json!({"$call":{"method":"library.albums","params":params,"state":"albums"}}))
        }
        (Some("honeyamp.music-source"), Call::Detail { id, cursor }) => {
            let key = id.strip_prefix("album:").filter(|key| local_key(key)).ok_or("invalid album")?;
            tracks(cursor, None, Some(key))
        }
        (Some("honeyamp.music-source"), Call::Search { query, cursor })
            if !query.trim().is_empty() && query.chars().count() <= 512 && !query.contains(char::is_control) =>
        {
            tracks(cursor, Some(query), None)
        }
        // The player validates the key against its library and decides whether to play it.
        (Some("honeyamp.playback"), Call::Resolve { id }) if local_key(&id) => Ok(json!({"track_key":id})),
        (Some("honeyamp.playback"), Call::Metadata { ids }) if (1..=100).contains(&ids.len()) => Ok(Value::Array(
            ids.into_iter().map(|id| if local_key(&id) { json!({"track_key":id}) } else { Value::Null }).collect(),
        )),
        _ => Err("unsupported interface call or parameters".into()),
    }
}

fn local_key(id: &str) -> bool {
    if let Some(hash) = id.strip_prefix("h:") {
        return hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    }
    id.strip_prefix("mb:").is_some_and(|uuid| {
        uuid.len() == 36
            && uuid != "00000000-0000-0000-0000-000000000000"
            && uuid.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    })
}

fn offset(cursor: Option<String>) -> Result<u32, String> {
    match cursor {
        None => Ok(0),
        Some(s) if s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<u32>().map_err(|_| "invalid cursor".into())
        }
        _ => Err("invalid cursor".into()),
    }
}

fn tracks(cursor: Option<String>, query: Option<String>, album: Option<&str>) -> Result<Value, String> {
    let mut params = json!({"limit":LIMIT,"offset":offset(cursor)?,"query":query});
    if let Some(key) = album {
        params["album_id"] = json!(key);
    }
    Ok(json!({"$call":{"method":"library.tracks","params":params,"state":null}}))
}

// Library tags can be empty or span several lines. A source label must fit one line.
fn label(tag: &Value) -> Option<String> {
    let line: String = tag
        .as_str()?
        .trim()
        .chars()
        .take(512)
        .map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .collect();
    (!line.trim().is_empty()).then_some(line)
}

fn page(result: &Value, albums: bool) -> Result<Value, String> {
    let offset = result["offset"].as_u64().ok_or("missing offset")?;
    let total = result["total"].as_u64().ok_or("missing total")?;
    let rows = result["items"].as_array().ok_or("missing items")?;
    if rows.len() > LIMIT {
        return Err("too many items".into());
    }
    let next = offset.checked_add(rows.len() as u64).ok_or("invalid offset")?;
    let cursor = (!rows.is_empty() && next < total).then(|| next.to_string());
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let id = row["id"].as_str().filter(|key| local_key(key)).ok_or("invalid library ID")?;
        let title = label(&row["title"]).unwrap_or_else(|| "Untitled".into());
        let subtitle = label(&row["artist"]);
        let item = if albums {
            json!({"id":format!("album:{id}"),"kind":"album","title":title,"subtitle":subtitle,"open":true})
        } else {
            json!({
                "id":id,"kind":"track","title":title,"subtitle":subtitle,
                "duration_ms":row["duration_ms"],"open":false,"play":true
            })
        };
        items.push(item);
    }
    let mut page = json!({"items":items,"next_cursor":cursor});
    if albums {
        page["layout"] = json!("grid");
    }
    Ok(page)
}

export!(handle);

#[cfg(test)]
mod tests {
    use super::*;

    fn call(interface: &str, method: &str, params: Value) -> Result<Value, String> {
        handle(Request {
            method: "interface.call".into(),
            params: json!({"interface":interface,"method":method,"params":params}),
        })
    }

    #[test]
    fn a_saved_bookmark_refreshes_only_its_tab() {
        let selection = json!({"kind":"album","id":"a","title":"Rain","open":true});
        let write = handle(Request {
            method: "action.run".into(),
            params: json!({"action":"bookmark","context":{"selection":selection}}),
        })
        .unwrap();
        assert_eq!(write["$call"]["params"]["value"], selection);
        let done =
            handle(Request { method: "resume".into(), params: json!({"state":write["$call"]["state"],"result":null}) })
                .unwrap();
        assert_eq!(done["refresh_tabs"], json!(["bookmark"]));
        let read = call("honeyamp.music-source", "browse", json!({"tab":"bookmark"})).unwrap();
        assert_eq!(read["$call"]["params"]["key"], write["$call"]["params"]["key"]);
        let page = handle(Request {
            method: "resume".into(),
            params: json!({"state":read["$call"]["state"],"result":{"value":selection}}),
        })
        .unwrap();
        assert_eq!(page["items"], json!([selection]));
    }

    #[test]
    fn capability_flags_do_not_change_library_requests() {
        let source = "honeyamp.music-source";
        let describe = json!({"locale":"en","item_actions":true,"external_service":true,
            "search_actions":true,"links":true,"playlist_add_for_recent":true,"collection_query":true,
            "collection_tracks":true,"roles":true,"release_separator":true});
        assert_eq!(call(source, "describe", describe).unwrap(), call(source, "describe", json!({})).unwrap());
        for (method, mut params) in [
            ("browse", json!({"tab":"albums"})),
            ("search", json!({"query":"Sky"})),
            ("detail", json!({"id":"album:h:0123456789abcdef0123456789abcdef"})),
        ] {
            let expected = call(source, method, params.clone()).unwrap();
            params["locale"] = json!("de");
            params["item_actions"] = json!(true);
            params["external_service"] = json!(true);
            params["track_columns"] = json!(true);
            if method != "search" {
                params["components"] = json!(true);
            }
            if method == "detail" {
                params["subject"] = json!(true);
            }
            assert_eq!(call(source, method, params).unwrap(), expected);
        }
    }

    #[test]
    fn browse_search_and_resolve_local_tracks() {
        let source = "honeyamp.music-source";
        assert_eq!(call(source, "describe", json!({})).unwrap()["tabs"][0]["id"], "tracks");
        let browse = call(source, "browse", json!({"tab":"tracks","cursor":null})).unwrap();
        assert_eq!(browse["$call"]["method"], "library.tracks");
        assert_eq!(browse["$call"]["params"]["offset"], 0);
        let id = "h:0123456789abcdef0123456789abcdef";
        let track = json!({"id":id,"title":"Song","artist":"Artist","duration_ms":9000});
        let result = json!({"offset":0,"total":31,"items":vec![track.clone(); 30]});
        let page = handle(Request { method: "resume".into(), params: json!({"result":result}) }).unwrap();
        assert_eq!(page["items"][0]["subtitle"], "Artist");
        assert_eq!(page["next_cursor"], "30");
        let search = call(source, "search", json!({"query":"Song","cursor":"30"})).unwrap();
        assert_eq!(search["$call"]["params"], json!({"query":"Song","limit":30,"offset":30}));
        let result = json!({"offset":30,"total":31,"items":[track]});
        let last = handle(Request { method: "resume".into(), params: json!({"result":result}) }).unwrap();
        assert!(last["next_cursor"].is_null());
        let resolved = call("honeyamp.playback", "resolve", json!({"id":id})).unwrap();
        assert_eq!(resolved, json!({"track_key":id}));
        let page = call("honeyamp.playback", "metadata", json!({"ids":[id,"missing",id]})).unwrap();
        assert_eq!(page, json!([resolved, null, resolved]));
    }

    #[test]
    fn albums_open_their_own_track_pages() {
        let source = "honeyamp.music-source";
        assert_eq!(call(source, "describe", json!({})).unwrap()["tabs"][1]["id"], "albums");
        let browse = call(source, "browse", json!({"tab":"albums","cursor":"30"})).unwrap();
        assert_eq!(browse["$call"]["method"], "library.albums");
        assert_eq!(browse["$call"]["params"], json!({"offset":30,"limit":30}));
        let id = "h:0123456789abcdef0123456789abcdef";
        let album = json!({"id":id,"title":"Moon","artist":"Sky"});
        let result = json!({"offset":30,"total":31,"items":[album]});
        let grid = handle(Request {
            method: "resume".into(),
            params: json!({"state":browse["$call"]["state"],"result":result}),
        })
        .unwrap();
        assert_eq!(grid["layout"], "grid");
        assert!(grid["next_cursor"].is_null());
        let card = &grid["items"][0];
        assert_eq!(card["kind"], "album");
        assert_eq!(card["open"], true);
        assert_eq!(card["title"], "Moon");
        assert_eq!(card["subtitle"], "Sky");
        let detail = call(source, "detail", json!({"id":card["id"],"cursor":"30"})).unwrap();
        assert_eq!(detail["$call"]["method"], "library.tracks");
        assert_eq!(detail["$call"]["params"], json!({"album_id":id,"limit":30,"offset":30,"query":null}));
        assert!(detail["$call"]["state"].is_null());
        assert!(call("honeyamp.playback", "resolve", json!({"id":card["id"]})).is_err());
    }

    #[test]
    fn blank_artists_and_multiline_titles_do_not_break_a_whole_page() {
        let id = "h:0123456789abcdef0123456789abcdef";
        let result = json!({"offset":0,"total":2,"items":[
            {"id":id,"title":"Side\nA","artist":"   "},
            {"id":id,"title":" ","artist":"É".repeat(513)}
        ]});
        for albums in [false, true] {
            let result = page(&result, albums).unwrap();
            let items = &result["items"];
            assert!(items[0]["subtitle"].is_null());
            assert_eq!(items[0]["title"], "Side A");
            assert_eq!(items[1]["title"], "Untitled");
            assert_eq!(items[1]["subtitle"].as_str().unwrap().chars().count(), 512);
        }
    }

    #[test]
    fn rejects_invalid_requests() {
        let source = "honeyamp.music-source";
        assert!(call(source, "browse", json!({"tab":"unknown"})).is_err());
        assert!(call(source, "detail", json!({"id":"album:invalid"})).is_err());
        assert!(call(source, "detail", json!({"id":"h:0123456789abcdef0123456789abcdef"})).is_err());
        assert!(call(source, "search", json!({"query":" "})).is_err());
        assert!(call(source, "search", json!({"query":"Song","cursor":"-1"})).is_err());
        assert!(call(source, "resolve", json!({"id":"h:0123456789abcdef0123456789abcdef"})).is_err());
        assert!(call("honeyamp.playback", "resolve", json!({"id":"h:"})).is_err());
    }
}
