use honeyamp_plugin_sdk::{Request, Value, export};

fn handle(request: Request) -> Result<Value, String> {
    match request.method.as_str() {
        "echo" => Ok(request.params),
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
