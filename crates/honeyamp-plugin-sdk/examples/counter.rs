//! Run with the native session protocol. The host schedules each turn.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::io::Result<()> {
    use serde_json::json;
    let mut count = 0;
    let mut field = None;
    honeyamp_plugin_sdk::run_session(move |request| {
        let p = request.params;
        match (request.method.as_str(), p["action"].as_str()) {
            ("action.cancel", _) => Ok(json!({})),
            ("action.run" | "action.tick", Some("watch")) => Ok(json!({
                "progress":{"done":p["context"]["library_revision"]},"next_ms":500
            })),
            ("action.run", Some("type")) => Ok(json!({"next_ms":1000})),
            ("action.tick", Some("type")) => {
                count += 1;
                if count == 1 {
                    return Ok(json!({"next_ms":1000}));
                }
                if let Some(ch) = "rain".chars().nth(count - 2) {
                    let id = p["context"]["focus_id"].as_u64().unwrap_or_default();
                    if id == 0 || *field.get_or_insert(id) != id {
                        return Err("Focus a text field and try again.".into());
                    }
                    Ok(json!({"$call":{"method":"input.text","params":{"text":ch,"focus_id":id},"state":"type"}}))
                } else {
                    Ok(json!({"message":"Typed rain."}))
                }
            }
            ("resume", _) if p["state"] == "type" && p["result"]["accepted"] == true => Ok(json!({"next_ms":70})),
            ("action.run", Some("inspect")) => {
                let tracks = p["context"]["selection"]["tracks"].as_array().ok_or("Select a track or album.")?;
                Ok(json!({"message":format!("Files selected: {}",tracks.len())}))
            }
            ("action.run" | "action.tick", Some("count")) => {
                count += 1;
                if count < 100 {
                    Ok(json!({"progress":{"done":count,"total":100},"next_ms":100}))
                } else {
                    Ok(json!({"message":"Finished counting."}))
                }
            }
            ("action.run", Some("move")) => Ok(json!({"next_ms":1000})),
            ("action.tick", Some("move")) if count == 0 => {
                count += 1;
                Ok(json!({"next_ms":1000}))
            }
            ("action.tick", Some("move")) => Ok(json!({"$call":{"method":"input.key","params":{"key":"right"}}})),
            ("resume", _) => {
                Ok(json!({"message":if p["result"]["accepted"]==true {"Sent Right."} else {"Input unavailable."}}))
            }
            _ => Err("Unknown action.".into()),
        }
    })
}

#[cfg(target_arch = "wasm32")]
fn main() {}
