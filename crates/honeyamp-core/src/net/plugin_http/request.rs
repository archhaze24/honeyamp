//! One plugin request to an approved host. Only headers, cookies and form fields
//! can refer to saved secrets. JSON bodies and URLs are always literal.

use std::collections::BTreeMap;
use std::time::Instant;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};
use ureq::Body;
use ureq::http::{HeaderMap, HeaderName, HeaderValue, Request, Response};

use super::{DENIED, PrivateServer, agent_for, finish, target};
use crate::net::{account::SIGN_IN, retry_delay, unix_now};

const INVALID: &str = "invalid HTTPS request";
const MAX_BODY: usize = 512 * 1024;
const MAX_HEADER: usize = 16 * 1024;
const MAX_NAME: usize = 128;
const MAX_COOKIES: usize = 32;

type Fields = BTreeMap<String, Value>;
type Secrets = BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    host: String,
    path: String,
    #[serde(default, deserialize_with = "present")]
    method: Option<String>,
    #[serde(default)]
    headers: Fields,
    #[serde(default, deserialize_with = "present")]
    cookies: Option<Fields>,
    #[serde(default, deserialize_with = "present")]
    form: Option<Fields>,
    #[serde(default, deserialize_with = "present")]
    body: Option<Value>,
}

// An explicit null is a JSON body. It is invalid for the other optional fields.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(input: D) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding<'a> {
    secret: &'a str,
    #[serde(default)]
    prefix: &'a str,
    #[serde(default)]
    suffix: &'a str,
}

fn binding(value: &Value) -> Option<Binding<'_>> {
    if !value.is_object() {
        return None;
    }
    let binding = Binding::deserialize(value).ok()?;
    let key = binding.secret;
    (!key.is_empty() && key.len() <= MAX_NAME && !key.chars().any(char::is_control)).then_some(binding)
}

pub(super) fn uses_secrets(params: &Value) -> bool {
    ["headers", "cookies", "form"]
        .into_iter()
        .filter_map(|key| params[key].as_object())
        .any(|fields| fields.values().any(|value| binding(value).is_some()))
}

fn bind(value: Value, secrets: &Secrets, limit: usize) -> Result<String, String> {
    if let Value::String(text) = value {
        return (text.len() <= limit).then_some(text).ok_or_else(|| INVALID.into());
    }
    let Binding { secret, prefix, suffix } = binding(&value).ok_or(INVALID)?;
    let text = secrets.get(secret).ok_or(SIGN_IN)?;
    if prefix.len() + text.len() + suffix.len() > limit {
        return Err(INVALID.into());
    }
    Ok(format!("{prefix}{text}{suffix}"))
}

fn allowed_header(name: &str) -> bool {
    if matches!(name, "user-agent" | "referer" | "origin" | "accept" | "authorization" | "cookie") {
        return true;
    }
    let Some(custom) = name.strip_prefix("x-") else { return false };
    // Keep service headers such as X-Api-Key, but reject routing and method
    // overrides, including spellings that differ only by a separator.
    if !custom.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return false;
    }
    let compact = custom.replace('-', "");
    let routing = ["forward", "proxy", "original", "rewrite", "host", "upstream", "url", "requesturi", "destination"];
    let proxy = ["realip", "clientip", "remoteip", "originatingip", "envoy", "accel", "sendfile"];
    let protocol = ["method", "override", "contentlength", "transferencoding", "connection"];
    !routing.into_iter().chain(proxy).chain(protocol).any(|reserved| compact.contains(reserved))
}

fn valid_cookie(name: &str, value: &str) -> bool {
    name.len() <= MAX_NAME
        && HeaderName::from_bytes(name.as_bytes()).is_ok()
        && value.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\'))
}

fn cookie_header(cookies: Fields, secrets: &Secrets) -> Result<String, String> {
    if cookies.len() > MAX_COOKIES {
        return Err(INVALID.into());
    }
    let mut result = String::new();
    for (name, value) in cookies {
        let value = bind(value, secrets, MAX_HEADER)?;
        if !valid_cookie(&name, &value) {
            return Err(INVALID.into());
        }
        if !result.is_empty() {
            result.push_str("; ");
        }
        result.push_str(&name);
        result.push('=');
        result.push_str(&value);
        if result.len() > MAX_HEADER {
            return Err(INVALID.into());
        }
    }
    Ok(result)
}

fn headers(mut fields: Fields, cookies: Option<Fields>, secrets: &Secrets) -> Result<HeaderMap, String> {
    if let Some(cookies) = cookies {
        if fields.keys().any(|name| name.eq_ignore_ascii_case("cookie")) {
            return Err(INVALID.into());
        }
        if !cookies.is_empty() {
            fields.insert("cookie".into(), Value::String(cookie_header(cookies, secrets)?));
        }
    }
    if fields.len() > 32 {
        return Err(INVALID.into());
    }
    let mut result = HeaderMap::new();
    let mut bytes = 0;
    for (name, value) in fields {
        if name.len() > MAX_NAME {
            return Err(INVALID.into());
        }
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| INVALID)?;
        if !allowed_header(name.as_str()) || result.contains_key(&name) {
            return Err(INVALID.into());
        }
        let text = bind(value, secrets, MAX_HEADER)?;
        bytes += name.as_str().len() + text.len() + 4;
        if bytes > 32 * 1024 || text.is_empty() || !text.is_ascii() || text.trim() != text || text.contains('\t') {
            return Err(INVALID.into());
        }
        if name == "cookie" {
            for (index, pair) in text.split(';').enumerate() {
                let (key, value) = pair.trim_start_matches(' ').split_once('=').ok_or(INVALID)?;
                if index >= MAX_COOKIES || !valid_cookie(key, value) {
                    return Err(INVALID.into());
                }
            }
        }
        let mut value = HeaderValue::try_from(text).map_err(|_| INVALID)?;
        value.set_sensitive(true);
        result.insert(name, value);
    }
    Ok(result)
}

fn form_body(fields: Fields, secrets: &Secrets) -> Result<String, String> {
    if fields.len() > 128 {
        return Err(INVALID.into());
    }
    let mut body = String::new();
    for (name, value) in fields {
        if name.is_empty() || name.len() > MAX_NAME || name.chars().any(char::is_control) {
            return Err(INVALID.into());
        }
        let value = bind(value, secrets, MAX_BODY)?;
        if !body.is_empty() {
            body.push('&');
        }
        body.extend(utf8_percent_encode(&name, NON_ALPHANUMERIC));
        body.push('=');
        body.extend(utf8_percent_encode(&value, NON_ALPHANUMERIC));
        if body.len() > MAX_BODY {
            return Err(INVALID.into());
        }
    }
    Ok(body)
}

fn prepare(host: &str, params: Value, secrets: &Secrets) -> Result<Request<String>, String> {
    if !params.is_object() {
        return Err(INVALID.into());
    }
    let input: Params = serde_json::from_value(params).map_err(|_| INVALID)?;
    let path = &input.path;
    if input.host != host || !path.starts_with('/') || path.starts_with("//") || path.len() > 8192 {
        return Err(INVALID.into());
    }
    let (uri, name) = target(&format!("https://{host}{path}"))?;
    if name != host || uri.path_and_query().map(|p| p.as_str()) != Some(path.as_str()) {
        return Err(INVALID.into());
    }
    let mut headers = headers(input.headers, input.cookies, secrets)?;
    let (builder, body) = match (input.method.as_deref().unwrap_or("GET"), input.form, input.body) {
        ("GET", None, None) => (Request::get(uri), String::new()),
        ("POST", None, None) => (Request::post(uri), String::new()),
        ("POST", Some(fields), None) => {
            headers.insert("content-type", HeaderValue::from_static("application/x-www-form-urlencoded"));
            (Request::post(uri), form_body(fields, secrets)?)
        }
        ("POST", None, Some(json)) => {
            headers.insert("content-type", HeaderValue::from_static("application/json"));
            (Request::post(uri), json.to_string())
        }
        _ => return Err(INVALID.into()),
    };
    if body.len() > MAX_BODY {
        return Err(INVALID.into());
    }
    let mut request = builder.body(body).map_err(|_| INVALID)?;
    *request.headers_mut() = headers;
    Ok(request)
}

pub(super) fn send(
    host: &str,
    params: Value,
    secrets: &BTreeMap<String, String>,
    end: Instant,
    allowed: impl Fn() -> bool,
    server: Option<&PrivateServer>,
) -> Result<Value, String> {
    let allowed = || allowed() && Instant::now() < end;
    if !allowed() {
        return Err(DENIED.into());
    }
    let request = prepare(host, params, secrets)?;
    let agent = agent_for(end.saturating_duration_since(Instant::now()), server);
    if !allowed() {
        return Err(DENIED.into());
    }
    let response = if request.method() == "GET" { agent.run(request.map(|_| ())) } else { agent.run(request) };
    reply(response.map_err(|_| if allowed() { "HTTPS request failed" } else { DENIED })?, allowed)
}

fn reply(response: Response<Body>, allowed: impl Fn() -> bool) -> Result<Value, String> {
    let status = response.status().as_u16();
    let delay = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| retry_delay(value, unix_now()));
    let (response, retry) = finish(status, delay, response.into_body().into_reader(), super::MAX_RESPONSE, allowed)?;
    let mut result = json!({"status":status});
    if (200..300).contains(&status) {
        result["text"] = Value::String(String::from_utf8(response.body).map_err(|_| "expected a UTF-8 response")?);
    }
    if let Some(delay) = retry {
        result["retry_after_seconds"] = json!(delay.as_secs());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, time::Duration};

    const HOST: &str = "music.example.org";

    fn params(extra: Value) -> Value {
        let mut input = json!({"host":HOST, "path":"/tracks?q=one%20two"});
        input.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        input
    }

    #[test]
    fn get_binds_and_redacts_headers_and_cookies() {
        let input = params(json!({
            "headers":{
                "User-Agent":"Example/1", "Referer":"https://example.org/", "Origin":"https://example.org",
                "Accept":"application/json", "X-Api-Key":{"secret":"id"},
                "Authorization":{"secret":"id","prefix":"Bearer ","suffix":".1"}
            },
            "cookies":{"id":{"secret":"id"},"locale":"en"}
        }));
        let secrets = Secrets::from([("id".into(), "fixture==".into())]);
        let request = prepare(HOST, input, &secrets).unwrap();
        assert_eq!(request.method(), "GET");
        assert_eq!(request.uri(), "https://music.example.org/tracks?q=one%20two");
        assert_eq!(request.headers()["authorization"], "Bearer fixture==.1");
        assert_eq!(request.headers()["x-api-key"], "fixture==");
        assert_eq!(request.headers()["cookie"], "id=fixture==; locale=en");
        assert!(request.headers().values().all(HeaderValue::is_sensitive));
        assert!(request.body().is_empty());
    }

    #[test]
    fn post_encodes_form_names_and_bound_values_but_keeps_json_literal() {
        let input = params(json!({
            "method":"POST", "headers":{"Cookie":"a=1; id=two=="},
            "form":{"a&b":"a b", "track-ids":{"secret":"id","prefix":"=","suffix":"?"}}
        }));
        let secrets = Secrets::from([("id".into(), "one+&两".into())]);
        let request = prepare(HOST, input, &secrets).unwrap();
        assert_eq!(request.method(), "POST");
        assert_eq!(request.headers()["content-type"], "application/x-www-form-urlencoded");
        assert_eq!(request.headers()["cookie"], "a=1; id=two==");
        assert_eq!(request.body(), "a%26b=a%20b&track%2Dids=%3Done%2B%26%E4%B8%A4%3F");

        for body in [Value::Null, json!({"secret":"id"}), json!(["text", 9])] {
            let input = params(json!({"method":"POST", "body":body}));
            assert!(!uses_secrets(&input));
            let request = prepare(HOST, input, &secrets).unwrap();
            assert_eq!(request.headers()["content-type"], "application/json");
            assert_eq!(request.body(), &body.to_string());
        }
        let empty = prepare(HOST, params(json!({"method":"POST"})), &secrets).unwrap();
        assert!(empty.body().is_empty());
    }

    #[test]
    fn only_direct_bindings_use_saved_values_and_missing_keys_prompt_sign_in() {
        for field in ["headers", "cookies", "form"] {
            let input = params(json!({"method":"POST", (field):{"X-Id":{"secret":"missing"}}}));
            assert!(uses_secrets(&input));
            assert_eq!(prepare(HOST, input, &Secrets::new()).unwrap_err(), SIGN_IN);
        }
        for bad in [
            json!(1),
            json!(null),
            json!(["id"]),
            json!({"secret":1}),
            json!({"secret":"id","prefix":null}),
            json!({"secret":"id","unknown":"bad"}),
            json!({"secret":""}),
        ] {
            let input = params(json!({"headers":{"X-Id":bad}}));
            assert!(!uses_secrets(&input));
            assert_eq!(prepare(HOST, input, &Secrets::from([("id".into(), "fixture".into())])).unwrap_err(), INVALID);
        }
        let input = params(json!({"headers":{"X-Id":{"secret":"id","suffix":"\r\nHost: bad"}}}));
        assert_eq!(prepare(HOST, input, &Secrets::from([("id".into(), "fixture".into())])).unwrap_err(), INVALID);
        let input = params(json!({"headers":{"X-Id":{"secret":"id"}}}));
        let secrets = Secrets::from([("id".into(), "fixture\r\nHost: bad".into())]);
        assert_eq!(prepare(HOST, input, &secrets).unwrap_err(), INVALID);
    }

    #[test]
    fn rejects_other_targets_and_ambiguous_request_parameters() {
        let empty = Secrets::new();
        for host in ["localhost", "127.0.0.1", "user@example.org", "example.org/path", "example.org:443"] {
            assert!(prepare(host, params(json!({"host":host})), &empty).is_err());
        }
        for path in ["", "http://example.org", "//example.org", "/\\example.org", "/foo#bar", "/a\r\nb"] {
            assert!(prepare(HOST, params(json!({"path":path})), &empty).is_err());
        }
        for bad in [
            json!({"host":"cdn.music.example.org"}),
            json!({"method":"PUT"}),
            json!({"method":null}),
            json!({"method":"get"}),
            json!({"form":{}}),
            json!({"body":null}),
            json!({"method":"POST","form":{},"body":null}),
            json!({"method":"POST","form":null}),
            json!({"headers":[]}),
            json!({"cookies":null}),
            json!({"retry":true}),
        ] {
            assert!(prepare(HOST, params(bad), &empty).is_err());
        }
    }

    #[test]
    fn refuses_framing_routing_duplicates_and_cookie_injection() {
        let empty = Secrets::new();
        let framing = ["Host", "Content-Length", "Transfer-Encoding", "Content-Type", "Connection", "Upgrade", "TE"];
        let routing = ["Forwarded", "Proxy-Authorization", "X-Forwarded-For", "X-Original-URL", "X-Real-IP", "X-Proxy"];
        let other = ["X-HTTP-Method-Override", "X_Method_Override", "X-Test\r\nHost", "X-Invalid Name", "X-"];
        for name in framing.into_iter().chain(routing).chain(other) {
            assert!(prepare(HOST, params(json!({"headers":{(name):"x"}})), &empty).is_err(), "{name}");
        }
        for bad in [
            json!({"headers":{"X-A":"1", "x-a":"2"}}),
            json!({"headers":{"Accept":"text\r\nBad: header"}}),
            json!({"headers":{"Cookie":"bad name=x"}}),
            json!({"headers":{"Cookie":"name=x; extra"}}),
            json!({"headers":{"cOoKiE":"id=1"}, "cookies":{}}),
            json!({"cookies":{"bad name":"a"}}),
            json!({"cookies":{"id":"a; other=b"}}),
            json!({"cookies":{"id":"a,b"}}),
            json!({"cookies":{"id":"a b"}}),
            json!({"cookies":{"id":"a\r\nb"}}),
        ] {
            assert!(prepare(HOST, params(bad), &empty).is_err());
        }
        let input = params(json!({"cookies":{"id":{"secret":"id"}}}));
        let secrets = Secrets::from([("id".into(), "fixture; other=b".into())]);
        assert_eq!(prepare(HOST, input, &secrets).unwrap_err(), INVALID);
    }

    #[test]
    fn bounds_counts_and_final_encoded_sizes() {
        let fields = |n| (0..n).map(|i| (format!("X-{i}"), json!("a"))).collect::<Fields>();
        for bad in [
            json!({"path":format!("/{}", "p".repeat(8192))}),
            json!({"headers":fields(33)}),
            json!({"cookies":fields(33)}),
            json!({"method":"POST", "form":fields(129)}),
            json!({"headers":{"X-A":"a".repeat(MAX_HEADER + 1)}}),
            json!({"headers":{"X-A":"a".repeat(MAX_HEADER), "X-B":"b".repeat(MAX_HEADER)}}),
            json!({"method":"POST", "form":{"id":"&".repeat(MAX_BODY / 2)}}),
            json!({"method":"POST", "body":"a".repeat(MAX_BODY)}),
        ] {
            assert!(prepare(HOST, params(bad), &Secrets::new()).is_err());
        }
    }

    #[test]
    fn expired_or_revoked_requests_stop_before_sending() {
        let input = params(json!({"method":"POST"}));
        let end = Instant::now() + Duration::from_secs(5);
        let granted = Cell::new(true);
        let empty = Secrets::new();
        assert_eq!(send(HOST, input.clone(), &empty, Instant::now(), || true, None).unwrap_err(), DENIED);
        assert_eq!(send(HOST, input, &empty, end, || granted.replace(false), None).unwrap_err(), DENIED);
    }

    #[test]
    fn withholds_error_bodies_and_response_headers_and_honors_revocation() {
        let response = |status, bytes: Vec<u8>| {
            Response::builder()
                .status(status)
                .header("set-cookie", "id=fixture")
                .header("retry-after", "17")
                .body(Body::builder().data(bytes))
                .unwrap()
        };
        let answer = |status| reply(response(status, b"example".to_vec()), || true);
        assert_eq!(answer(200).unwrap(), json!({"status":200,"text":"example"}));
        assert!(answer(307).is_err());
        assert_eq!(answer(403).unwrap(), json!({"status":403}));
        assert_eq!(answer(429).unwrap(), json!({"status":429,"retry_after_seconds":17}));
        assert!(reply(response(200, vec![255]), || true).is_err());
        let limit = super::super::MAX_RESPONSE;
        let page = reply(response(200, vec![b'a'; limit]), || true).unwrap();
        assert_eq!(page["text"].as_str().unwrap().len(), limit);
        for size in [limit + 1, 612_938] {
            let error = reply(response(200, vec![b'a'; size]), || true).unwrap_err();
            assert_eq!(error, honeyamp_plugins::broker::RESPONSE_TOO_LARGE);
            assert_eq!(reply(response(403, vec![b'a'; size]), || true).unwrap(), json!({"status":403}));
        }
        let granted = Cell::new(true);
        assert_eq!(reply(response(200, vec![1]), || granted.replace(false)).unwrap_err(), DENIED);
    }
}
