//! Fictional streaming service. The tests supply all server replies.

use honeyamp_plugin_sdk::{Request, Value, export};
use serde_json::json;

const SOURCE: &str = "honeyamp.music-source";
const PLAYBACK: &str = "honeyamp.playback";
const SIGN_IN: &str = "Sign in to this music service.";
const INVALID: &str = "Invalid Web Music response.";

fn handle(request: Request) -> Result<Value, String> {
    let input = request.params;
    if request.method == "resume" {
        return resume(&input);
    }
    let params = &input["params"];
    if request.method != "interface.call" || !params.is_object() || !params["cursor"].is_null() {
        return Err("Expected a single page request.".into());
    }
    let body = match (input["interface"].as_str(), input["method"].as_str()) {
        (Some(SOURCE), Some("describe")) => {
            return Ok(json!({
                "name":"Web Music","icon":"cloud","search":true,
                "tabs":[{"id":"tracks","title":"Tracks"}]
            }));
        }
        (Some(SOURCE), Some("browse")) if params["tab"] == "tracks" => json!({"query":""}),
        (Some(SOURCE), Some("search")) => {
            let query = params["query"].as_str().filter(|q| !q.trim().is_empty()).ok_or("Missing query.")?;
            json!({"query":query})
        }
        (Some(PLAYBACK), Some("resolve")) if valid_id(&params["id"]) => json!({"id":params["id"]}),
        (Some(PLAYBACK), Some("metadata")) => {
            let ids = params["ids"].as_array().ok_or("Missing IDs.")?;
            if !(1..=100).contains(&ids.len()) || !ids.iter().all(valid_id) {
                return Err("Invalid track IDs.".into());
            }
            json!({"ids":ids})
        }
        _ => return Err("Unsupported interface call or parameters.".into()),
    };
    let lookup = json!({"body":body,"buffered_audio":params["buffered_audio"] == true});
    Ok(call("secrets.status", json!({}), json!({"step":"status","lookup":lookup})))
}

fn valid_id(id: &Value) -> bool {
    id.as_str().is_some_and(|s| (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
}

fn call(method: &str, params: Value, state: Value) -> Value {
    json!({"$call":{"method":method,"params":params,"state":state,"on_error":true}})
}

fn resume(input: &Value) -> Result<Value, String> {
    if let Some(error) = input.get("error") {
        return Err(match error["code"].as_str() {
            Some("sign_in_required") => SIGN_IN,
            Some("network_disabled") => "Turn on network access in Settings to use Web Music.",
            Some("credential_store_unavailable") => "Unlock the system credential store and try again.",
            Some("quota_exceeded") => "The saved session is too large. Sign out and check the values.",
            _ => "Web Music request failed.",
        }
        .into());
    }
    let state = &input["state"];
    let lookup = &state["lookup"];
    let result = &input["result"];
    match state["step"].as_str() {
        Some("status") => {
            if result["signed_in"] != true {
                return Err(SIGN_IN.into());
            }
            if result["keys"].as_array().ok_or(INVALID)?.iter().any(|key| key == "access") {
                return Ok(tracks(lookup));
            }
            let params = json!({
                "host":"login.example.org","path":"/exchange","method":"POST",
                "cookies":{"sid":{"secret":"session"}},
                "headers":{"Origin":"https://music.example.org","Referer":"https://music.example.org/",
                           "User-Agent":"WebMusic/1.0"},
                "form":{"scope":"listen"}
            });
            Ok(call("http.request", params, json!({"step":"exchange","lookup":lookup})))
        }
        Some("exchange") => {
            if result["status"] == 401 {
                return Err(SIGN_IN.into());
            }
            let body = response(result)?;
            // Only secrets.set receives the token. Never copy a server reply into state.
            let token = body["access_token"].as_str().filter(|s| !s.is_empty()).ok_or(INVALID)?;
            let params = json!({"key":"access","host":"api.example.org","value":token});
            Ok(call("secrets.set", params, json!({"step":"saved","lookup":lookup})))
        }
        Some("saved") => Ok(tracks(lookup)),
        Some("tracks") if result["status"] == 401 => {
            // Let the listener retry. A new request will exchange the cookie again.
            Ok(call("secrets.remove", json!({"key":"access"}), json!({"step":"removed"})))
        }
        Some("removed") => Err("Access expired. Try again.".into()),
        Some("tracks") => reply(&lookup["body"], &response(result)?, lookup["buffered_audio"] == true),
        Some("probe") => {
            let mut stream = state["stream"].clone();
            stream["url"] = json!(result["url"].as_str().ok_or(INVALID)?);
            stream_reply(stream, result, state["buffered_audio"] == true)
        }
        _ => Err("Unknown continuation.".into()),
    }
}

fn response(result: &Value) -> Result<Value, String> {
    if !matches!(result["status"].as_u64(), Some(200..=299)) {
        return Err("Web Music request failed.".into());
    }
    serde_json::from_str(result["text"].as_str().ok_or(INVALID)?).map_err(|_| INVALID.into())
}

fn tracks(lookup: &Value) -> Value {
    let params = json!({
        "host":"api.example.org","path":"/tracks","method":"POST","body":lookup["body"],
        "headers":{"Authorization":{"secret":"access","prefix":"Bearer "}}
    });
    call("http.request", params, json!({"step":"tracks","lookup":lookup}))
}

fn metadata(row: &Value) -> Value {
    json!({
        "title":row["title"],"artist":row["artist"],"album":row["album"],
        "duration_ms":row["duration_ms"],"extension":"mp3"
    })
}

fn stream_reply(mut stream: Value, source: &Value, buffered_audio: bool) -> Result<Value, String> {
    let seekable = source["seekable"].as_bool().ok_or(INVALID)?;
    // This service also offers every track as a complete MP3 in one GET.
    if !seekable && buffered_audio {
        stream["buffered"] = json!(true);
    } else {
        stream["sequential"] = json!(!seekable);
    }
    Ok(json!({"stream":stream}))
}

fn reply(lookup: &Value, body: &Value, buffered_audio: bool) -> Result<Value, String> {
    let rows = body["tracks"].as_array().ok_or(INVALID)?;
    if rows.len() > 100 || rows.iter().any(|row| !valid_id(&row["id"])) {
        return Err(INVALID.into());
    }
    let find = |id: &Value| rows.iter().find(|row| row["id"] == *id);
    if let Some(ids) = lookup["ids"].as_array() {
        // This service includes the delivery mode in batch replies. A service
        // that only learns it from the audio server can use playback 1.0.0.
        let items = ids.iter().map(|id| {
            let Some(row) = find(id) else { return Ok(Value::Null) };
            stream_reply(metadata(row), row, buffered_audio)
        });
        return items.collect::<Result<Vec<_>, _>>().map(Value::Array);
    }
    if let Some(id) = lookup.get("id") {
        let Some(row) = find(id) else { return Ok(json!({"unavailable":true})) };
        // The example service uses public numeric file IDs on a single audio host.
        let file = row["file"].as_u64().ok_or(INVALID)?;
        let url = format!("https://audio.example.org/{file}.mp3");
        let state = json!({"step":"probe","stream":metadata(row),"buffered_audio":buffered_audio});
        return Ok(call("http.probe_audio", json!({"url":url}), state));
    }
    let items: Vec<_> = rows
        .iter()
        .map(|row| {
            json!({
                "kind":"track","id":row["id"],"title":row["title"],"subtitle":row["artist"],
                "duration_ms":row["duration_ms"],"open":false,"play":true
            })
        })
        .collect();
    Ok(json!({"items":items}))
}

export!(handle);

#[cfg(test)]
mod tests {
    use super::*;

    fn start(interface: &str, method: &str, params: Value) -> Value {
        handle(Request {
            method: "interface.call".into(),
            params: json!({"interface":interface,"method":method,"params":params}),
        })
        .unwrap()
    }

    fn next(call: &Value, result: Value) -> Result<Value, String> {
        handle(Request { method: "resume".into(), params: json!({"state":call["$call"]["state"],"result":result}) })
    }

    fn signed_in(call: &Value) -> Value {
        next(call, json!({"signed_in":true,"keys":["session","access"]})).unwrap()
    }

    fn catalog(seekable: Value) -> Value {
        let track = json!({"id":"7","file":42,"title":"Test","artist":"Example","album":"Demo",
            "duration_ms":60000,"seekable":seekable});
        json!({"status":200,"text":json!({"tracks":[track]}).to_string()})
    }

    #[test]
    fn sign_in_and_host_errors_stop_the_request() {
        let status = start(SOURCE, "browse", json!({"tab":"tracks"}));
        assert_eq!(status["$call"]["method"], "secrets.status");
        assert_eq!(next(&status, json!({"signed_in":false,"keys":[]})).unwrap_err(), SIGN_IN);
        let exchange = next(&status, json!({"signed_in":true,"keys":["session"]})).unwrap();
        assert_eq!(exchange["$call"]["on_error"], true);
        assert_eq!(next(&exchange, json!({"status":401})).unwrap_err(), SIGN_IN);
        let params = json!({"state":exchange["$call"]["state"],"error":{"code":"sign_in_required"}});
        assert_eq!(handle(Request { method: "resume".into(), params }).unwrap_err(), SIGN_IN);
        for (code, hint) in [
            ("network_disabled", "network access"),
            ("credential_store_unavailable", "credential store"),
            ("quota_exceeded", "too large"),
        ] {
            let params = json!({"state":exchange["$call"]["state"],"error":{"code":code}});
            assert!(handle(Request { method: "resume".into(), params }).unwrap_err().contains(hint));
        }
        assert!(next(&exchange, json!({"status":200,"text":"{}"})).is_err());
    }

    #[test]
    fn an_expired_token_requires_an_explicit_retry() {
        assert_eq!(start(SOURCE, "describe", json!({}))["tabs"][0]["id"], "tracks");
        let search = || start(SOURCE, "search", json!({"query":"A & B"}));
        let expired = signed_in(&search());
        let remove = next(&expired, json!({"status":401})).unwrap();
        assert_eq!(remove["$call"]["method"], "secrets.remove");
        assert_eq!(remove["$call"]["params"], json!({"key":"access"}));
        assert_eq!(next(&remove, Value::Null).unwrap_err(), "Access expired. Try again.");

        let exchange = next(&search(), json!({"signed_in":true,"keys":["session"]})).unwrap();
        let login = &exchange["$call"]["params"];
        assert_eq!(login["host"], "login.example.org");
        assert_eq!(login["cookies"]["sid"], json!({"secret":"session"}));
        let save = next(&exchange, json!({"status":200,"text":r#"{"access_token":"test-only"}"#})).unwrap();
        assert_eq!(save["$call"]["method"], "secrets.set");
        assert_eq!(save["$call"]["params"], json!({"key":"access","host":"api.example.org","value":"test-only"}));
        assert!(!save["$call"]["state"].to_string().contains("test-only"));
        let request = next(&save, Value::Null).unwrap();
        let api = &request["$call"]["params"];
        assert_eq!(api["body"]["query"], "A & B");
        assert_eq!(api["headers"]["Authorization"], json!({"secret":"access","prefix":"Bearer "}));
        assert_eq!(next(&request, catalog(json!(true))).unwrap()["items"][0]["id"], "7");
    }

    #[test]
    fn metadata_preserves_order_and_only_resolve_probes_audio() {
        let request = signed_in(&start(PLAYBACK, "metadata", json!({"ids":["8","7","7"]})));
        let items = next(&request, catalog(json!(true))).unwrap();
        assert!(items[0].is_null());
        assert_eq!(items[1], items[2]);
        assert_eq!(items[1]["stream"]["title"], "Test");
        assert_eq!(items[1]["stream"]["sequential"], false);
        let linear = next(&request, catalog(json!(false))).unwrap();
        assert_eq!(linear[1]["stream"]["sequential"], true);
        assert!(linear[1]["stream"].get("buffered").is_none());
        assert_eq!(next(&request, catalog(Value::Null)).unwrap_err(), INVALID);
        assert!(items[1]["stream"].get("url").is_none());
        let request = signed_in(&start(PLAYBACK, "resolve", json!({"id":"7","stream_details":true})));
        assert!(next(&request, json!({"status":503})).is_err());
        let probe = next(&request, catalog(json!(true))).unwrap();
        assert_eq!(probe["$call"]["method"], "http.probe_audio");
        let url = "https://audio.example.org/42.mp3";
        assert_eq!(probe["$call"]["params"]["url"], url);
        assert!(!probe["$call"]["state"].to_string().contains(url));
        for seekable in [true, false] {
            let result = next(&probe, json!({"url":url,"seekable":seekable})).unwrap();
            assert_eq!(result["stream"]["url"], url);
            assert_eq!(result["stream"]["sequential"], !seekable);
            assert!(result["stream"].get("buffered").is_none());
        }
    }

    #[test]
    fn metadata_and_resolve_agree_on_buffering() {
        for (flag, seekable, field, enabled) in [
            (json!(true), false, "buffered", true),
            (json!(true), true, "sequential", false),
            (json!(false), false, "sequential", true),
            (json!("true"), false, "sequential", true),
        ] {
            let batch = signed_in(&start(PLAYBACK, "metadata", json!({"ids":["7"],"buffered_audio":flag})));
            assert_eq!(batch["$call"]["params"]["body"], json!({"ids":["7"]}));
            let items = next(&batch, catalog(json!(seekable))).unwrap();
            let mut expected = json!({"title":"Test","artist":"Example","album":"Demo","duration_ms":60000,
                "extension":"mp3"});
            expected[field] = json!(enabled);
            assert_eq!(items[0]["stream"], expected);

            let request = signed_in(&start(PLAYBACK, "resolve", json!({"id":"7","buffered_audio":flag})));
            assert_eq!(request["$call"]["params"]["body"], json!({"id":"7"}));
            let probe = next(&request, catalog(Value::Null)).unwrap();
            let url = "https://audio.example.org/42.mp3";
            assert_eq!(next(&probe, json!({"url":url})).unwrap_err(), INVALID);
            let result = next(&probe, json!({"url":url,"seekable":seekable})).unwrap();
            expected["url"] = json!(url);
            assert_eq!(result["stream"], expected);
        }
    }
}
