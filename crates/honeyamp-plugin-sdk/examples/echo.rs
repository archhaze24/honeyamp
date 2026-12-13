use honeyamp_plugin_sdk::{Request, Value, export};

fn handle(request: Request) -> Result<Value, String> {
    match request.method.as_str() {
        "echo" => Ok(request.params),
        _ => Err(format!("unknown method {}", request.method)),
    }
}

export!(handle);
