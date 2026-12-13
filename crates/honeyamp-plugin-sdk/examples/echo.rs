use honeyamp_plugin_sdk::{Request, Value, export};

fn handle(request: Request) -> Result<Value, String> {
    match request.method.as_str() {
        // The integration test opts into background notifications separately.
        "player.changed" if request.params["seq"].is_u64() => Ok(Value::Null),
        "echo" => Ok(request.params),
        "action.run" if request.params["action"] == "hello" => Ok(serde_json::json!({"message":"Hello!"})),
        "interface.call"
            if request.params["interface"] == "honeyamp.transport" && request.params["method"] == "resolve" =>
        {
            let command = match request.params["params"]["command"].as_str() {
                Some("next") => "next-album",
                Some("previous") => "previous-album",
                _ => return Err("unknown transport command".into()),
            };
            Ok(serde_json::json!({"command":command}))
        }
        "format" => {
            let text = request.params["text"].as_str().ok_or("missing text")?;
            Ok(serde_json::json!({"$call":{"method":"settings.get","params":{},"state":text}}))
        }
        "resume" => {
            let text = request.params["state"].as_str().ok_or("missing text")?;
            let result = match request.params["result"]["case"].as_str() {
                Some("Uppercase") => text.to_uppercase(),
                Some("Lowercase") => text.to_lowercase(),
                _ => text.to_owned(),
            };
            Ok(Value::String(result))
        }
        _ => Err(format!("unknown method {}", request.method)),
    }
}

export!(handle);
