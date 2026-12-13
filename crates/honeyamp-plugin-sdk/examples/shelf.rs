use honeyamp_plugin_sdk::{Request, Value, export};
use serde::Deserialize;
use serde_json::json;

const LIMIT: usize = 30;

#[derive(Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "lowercase", deny_unknown_fields)]
enum Call {
    Describe {},
    Browse { tab: String, cursor: Option<String> },
    Search { query: String, cursor: Option<String> },
    Resolve { id: String },
    Metadata { ids: Vec<String> },
}

fn handle(request: Request) -> Result<Value, String> {
    let mut input = request.params;
    if request.method == "resume" {
        return page(&input["result"]);
    }
    if request.method != "interface.call" || !input["params"].is_object() {
        return Err("expected an interface call".into());
    }
    let fields = input.as_object_mut().ok_or("expected an object")?;
    let interface = fields.remove("interface").ok_or("missing interface")?;
    let call = serde_json::from_value(input).map_err(|_| "invalid interface parameters")?;
    match (interface.as_str(), call) {
        (Some("honeyamp.music-source"), Call::Describe {}) => Ok(json!({
            "name":"Shelf","icon":"disc","tabs":[{"id":"tracks","title":"Tracks"}],"search":true
        })),
        (Some("honeyamp.music-source"), Call::Browse { tab, cursor }) if tab == "tracks" => tracks(cursor, None),
        (Some("honeyamp.music-source"), Call::Search { query, cursor })
            if !query.trim().is_empty() && query.chars().count() <= 512 && !query.contains(char::is_control) =>
        {
            tracks(cursor, Some(query))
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

fn tracks(cursor: Option<String>, query: Option<String>) -> Result<Value, String> {
    let offset = match cursor {
        None => 0,
        Some(s) if s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<u32>().map_err(|_| "invalid cursor")?
        }
        _ => return Err("invalid cursor".into()),
    };
    let params = json!({"limit":LIMIT,"offset":offset,"query":query});
    Ok(json!({"$call":{"method":"library.tracks","params":params,"state":null}}))
}

fn page(result: &Value) -> Result<Value, String> {
    let offset = result["offset"].as_u64().ok_or("missing offset")?;
    let total = result["total"].as_u64().ok_or("missing total")?;
    let rows = result["items"].as_array().ok_or("missing tracks")?;
    if rows.len() > LIMIT {
        return Err("too many tracks".into());
    }
    let next = offset.checked_add(rows.len() as u64).ok_or("invalid offset")?;
    let cursor = (!rows.is_empty() && next < total).then(|| next.to_string());
    let items: Vec<_> = rows
        .iter()
        .map(|row| {
            json!({
                "id":row["id"],"kind":"track","title":row["title"],"subtitle":row["artist"],
                "duration_ms":row["duration_ms"],"open":false,"play":true
            })
        })
        .collect();
    Ok(json!({"items":items,"next_cursor":cursor}))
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
    fn rejects_invalid_requests() {
        let source = "honeyamp.music-source";
        assert!(call(source, "browse", json!({"tab":"albums"})).is_err());
        assert!(call(source, "search", json!({"query":" "})).is_err());
        assert!(call(source, "search", json!({"query":"Song","cursor":"-1"})).is_err());
        assert!(call(source, "resolve", json!({"id":"h:0123456789abcdef0123456789abcdef"})).is_err());
        assert!(call("honeyamp.playback", "resolve", json!({"id":"h:"})).is_err());
    }
}
