use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use honeyamp_core::net::{HttpResponse, plugin_http};
use serde::Deserialize;
use serde_json::{Value, json};

// Leave space for base64 or JSON escaping, the resume envelope and guest state.
const MAX_BODY: usize = 512 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    host: String,
    path: String,
    #[serde(default)]
    base64: bool,
    #[serde(default)]
    include_status: bool,
}

pub(super) fn get(params: Value, end: Instant, allowed: impl Fn() -> bool) -> Result<Value, String> {
    get_for_server(params, end, allowed, None)
}

pub(super) fn get_for_server(
    params: Value,
    end: Instant,
    allowed: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
) -> Result<Value, String> {
    let request: Get = serde_json::from_value(params).map_err(|_| "invalid HTTPS request")?;
    let path = &request.path;
    if !path.starts_with('/') || path.starts_with("//") || path.len() > 8192 {
        return Err("invalid request path".into());
    }
    let (response, retry_after) = plugin_http::fetch_status_for_server(
        &format!("https://{}{path}", request.host),
        &request.host,
        MAX_BODY,
        end.saturating_duration_since(Instant::now()),
        || allowed() && Instant::now() < end,
        server,
    )?;
    reply(response, retry_after, request.base64, request.include_status)
}

fn reply(
    HttpResponse { status, body }: HttpResponse,
    retry_after: Option<Duration>,
    base64: bool,
    include_status: bool,
) -> Result<Value, String> {
    let mut result = json!({});
    if include_status {
        result["status"] = json!(status);
    }
    if !(200..300).contains(&status) {
        if !include_status {
            return Err(format!("HTTP status {status}"));
        }
        if let Some(delay) = retry_after {
            result["retry_after_seconds"] = json!(delay.as_secs());
        }
    } else if base64 {
        result["base64"] = Value::String(STANDARD.encode(body));
    } else {
        result["text"] = Value::String(String::from_utf8(body).map_err(|_| "expected a UTF-8 response")?);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_is_optional_and_error_bodies_stay_private() {
        let response = |status| HttpResponse { status, body: b"data".to_vec() };
        assert_eq!(reply(response(200), None, false, false).unwrap(), json!({"text":"data"}));
        assert_eq!(reply(response(200), None, true, false).unwrap(), json!({"base64":"ZGF0YQ=="}));
        assert_eq!(reply(response(200), None, false, true).unwrap(), json!({"status":200,"text":"data"}));
        assert_eq!(reply(response(403), None, false, false).unwrap_err(), "HTTP status 403");
        assert_eq!(reply(response(403), None, false, true).unwrap(), json!({"status":403}));
        let delay = Some(Duration::from_secs(30));
        assert_eq!(reply(response(429), delay, true, true).unwrap(), json!({"status":429,"retry_after_seconds":30}));
    }

    #[test]
    fn catalog_and_binary_replies_fit_in_a_continuation() {
        let body = r#"{"title":"Музыка"}"#.repeat(16_384).into_bytes();
        assert!((321 * 1024..=MAX_BODY).contains(&body.len()));
        for (body, base64) in [(body, false), (vec![255; MAX_BODY], true)] {
            let result = reply(HttpResponse { status: 200, body }, None, base64, true).unwrap();
            let request = json!({"api":1,"method":"resume","params":{"state":7,"result":result}});
            assert!(serde_json::to_vec(&request).unwrap().len() <= honeyamp_plugins::MAX_MESSAGE);
        }
    }

    #[test]
    fn status_mode_respects_offline_deadlines_and_request_validation() {
        let request = json!({"host":"example.org","path":"/","include_status":true});
        let end = Instant::now() + Duration::from_secs(5);
        assert_eq!(get(request.clone(), end, || false).unwrap_err(), "network access denied");
        assert_eq!(get(request.clone(), Instant::now(), || true).unwrap_err(), "network access denied");
        let mut bad = request;
        bad["path"] = json!("//other.org");
        assert_eq!(get(bad.clone(), end, || false).unwrap_err(), "invalid request path");
        bad["headers"] = json!({});
        assert_eq!(get(bad, end, || false).unwrap_err(), "invalid HTTPS request");
    }
}
