//! Browser authorization for native clients using PKCE and an IPv4 loopback redirect.

use std::{
    collections::BTreeMap,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use sha2::{Digest, Sha256};

const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
const LOOPBACK_ERROR: &str = "Cannot listen for the browser response.";
const POLL: Duration = Duration::from_millis(50);

/// Derive a stable device identifier without sharing the local credential address.
pub fn device_id(key: &str) -> String {
    // Each approval has an independent random key. Set the UUID version and variant bits.
    let mut digest = Sha256::digest(format!("honeyamp/device/v1/{key}"));
    digest[6] = (digest[6] & 0x0f) | 0x40;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    let hex = format!("{digest:x}");
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// Pass the grant directly to the token exchange. Never log or persist these fields.
pub struct Grant {
    pub code: String,
    pub verifier: String,
    pub redirect_uri: String,
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Cannot generate a random value for sign-in.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The caller checks the HTTPS endpoint against the approved service before opening the browser.
pub fn authorize(
    endpoint: &str,
    client_id: &str,
    scope: &str,
    port: u16,
    open: impl FnOnce(String) -> Result<(), String>,
    allowed: impl Fn() -> bool,
) -> Result<Grant, String> {
    if !endpoint.starts_with("https://") || endpoint.contains(['?', '#']) || (1..1024).contains(&port) {
        return Err("Invalid sign-in configuration.".into());
    }
    let end = Instant::now() + Duration::from_secs(180);
    let check = || {
        if !allowed() {
            Err("Sign-in cancelled.")
        } else if Instant::now() >= end {
            Err("Sign-in timed out.")
        } else {
            Ok(())
        }
    };
    check()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|_| LOOPBACK_ERROR)?;
    listener.set_nonblocking(true).map_err(|_| LOOPBACK_ERROR)?;
    let host = listener.local_addr().map_err(|_| LOOPBACK_ERROR)?.to_string();
    let redirect_uri = format!("http://{host}/callback");
    let verifier = random_token()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_token()?;
    let mut url = format!("{endpoint}?response_type=code&code_challenge_method=S256&code_challenge={challenge}");
    for (name, value) in
        [("client_id", client_id), ("redirect_uri", &redirect_uri), ("state", &state), ("scope", scope)]
    {
        if !value.is_empty() {
            url.push_str(&format!("&{name}={}", utf8_percent_encode(value, COMPONENT)));
        }
    }
    check()?;
    open(url).map_err(|_| "Cannot open the browser.")?;
    loop {
        check()?;
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(POLL);
                continue;
            }
            Err(_) => return Err(LOOPBACK_ERROR.into()),
        };
        let response =
            read_request(&mut stream, || check().is_ok()).and_then(|request| callback(&request, &host, &state));
        check()?;
        let status = if response.is_some() { "200 OK" } else { "400 Bad Request" };
        if stream.set_write_timeout(Some(POLL)).is_ok() {
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Type: text/plain\r\n\r\nReturn to honeyamp."
            );
        }
        // Ignore unrelated browser traffic or an invalid state. Only the matching
        // authorization response can complete or deny this attempt.
        if let Some(result) = response {
            check()?;
            return Ok(Grant { code: result?, verifier, redirect_uri });
        }
    }
}

fn read_request(stream: &mut TcpStream, active: impl Fn() -> bool) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(POLL)).ok()?;
    let until = Instant::now() + Duration::from_secs(2);
    let mut bytes = [0; 16 * 1024];
    let mut used = 0;
    while active() && Instant::now() < until && used < bytes.len() {
        match stream.read(&mut bytes[used..]) {
            Ok(0) => break,
            Ok(n) => {
                used += n;
                if bytes[..used].ends_with(b"\r\n\r\n") {
                    return std::str::from_utf8(&bytes[..used]).ok().map(str::to_owned);
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => break,
        }
    }
    None
}

fn decode(value: &str) -> Option<String> {
    for (offset, _) in value.match_indices('%') {
        if !value.as_bytes().get(offset + 1..offset + 3)?.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
    }
    let decoded = percent_decode_str(&value.replace('+', " ")).decode_utf8().ok()?.into_owned();
    (!decoded.chars().any(char::is_control)).then_some(decoded)
}

fn callback(request: &str, host: &str, state: &str) -> Option<Result<String, &'static str>> {
    let mut lines = request.strip_suffix("\r\n\r\n")?.split("\r\n");
    let query = lines.next()?.strip_prefix("GET /callback?")?.strip_suffix(" HTTP/1.1")?;
    if query.contains([' ', '#', '\r', '\n']) {
        return None;
    }
    let mut found = false;
    for line in lines {
        let (key, value) = line.split_once(':')?;
        if key.trim() != key || line.contains(['\r', '\n']) {
            return None;
        }
        if key.eq_ignore_ascii_case("host") {
            if found || value.trim() != host {
                return None;
            }
            found = true;
        }
    }
    let mut fields = BTreeMap::new();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=')?;
        if fields.insert(decode(key)?, decode(value)?).is_some() {
            return None;
        }
    }
    if !found || fields.get("state")? != state {
        return None;
    }
    match (fields.remove("code"), fields.get("error")) {
        (Some(code), None) if !code.is_empty() => Some(Ok(code)),
        (None, Some(_)) => Some(Err("Sign-in denied.")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const ENDPOINT: &str = "https://example.org/authorize";

    fn parameter(url: &str, name: &str) -> String {
        let query = url.split_once('?').unwrap().1;
        let value = query.split('&').filter_map(|pair| pair.split_once('=')).find(|p| p.0 == name).unwrap().1;
        decode(value).unwrap()
    }

    fn address(url: &str) -> String {
        let uri = parameter(url, "redirect_uri");
        assert!(uri.starts_with("http://127.0.0.1:"));
        uri.strip_prefix("http://").unwrap().strip_suffix("/callback").unwrap().to_owned()
    }

    #[test]
    fn loopback_returns_the_code_and_the_matching_pkce_verifier() {
        let mut challenge = String::new();
        let mut redirect = String::new();
        let open = |url: String| {
            assert!(url.starts_with(ENDPOINT));
            assert!(parameter(&url, "client_id") == "app+&");
            assert!(parameter(&url, "scope") == "one two");
            assert!(parameter(&url, "code_challenge_method") == "S256");
            challenge = parameter(&url, "code_challenge");
            redirect = parameter(&url, "redirect_uri");
            let host = address(&url);
            let state = parameter(&url, "state");
            assert!(state.len() == 43);
            for token in ["wrong", &state] {
                let mut stream = TcpStream::connect(&host).unwrap();
                write!(stream, "GET /callback?code=a%2Bb&state={token} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            }
            Ok(())
        };
        let start = Instant::now();
        let grant =
            authorize(ENDPOINT, "app+&", "one two", 0, open, || start.elapsed() < Duration::from_secs(3)).unwrap();
        assert!(grant.code == "a+b");
        assert!(grant.redirect_uri == redirect);
        assert!(grant.verifier.len() == 43);
        assert!(URL_SAFE_NO_PAD.encode(Sha256::digest(grant.verifier.as_bytes())) == challenge);
    }

    #[test]
    fn rejects_invalid_hosts_ambiguous_responses_and_wrong_paths() {
        let host = "127.0.0.1:8001";
        let parse =
            |path, authority| callback(&format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\n\r\n"), host, "ok");
        let path = "/callback?state=ok&code=x";
        for authority in ["localhost:8001", "127.0.0.1", "127.0.0.1:8001\r\nHOST: 127.0.0.1:8001"] {
            assert!(parse(path, authority).is_none());
        }
        for invalid in [
            "/other?state=ok&code=x",
            "/callback?state=ok&code=x&error=denied",
            "/callback?state=ok&code=x&%63ode=y",
            "/callback?state=ok&state=ok&code=x",
            "/callback?state=ok&code=%zz",
            "/callback?state=ok&code=%00",
            "/callback?state=ok&code=",
            "/callback?code=x",
        ] {
            assert!(parse(invalid, host).is_none());
        }
        assert_eq!(parse("/callback?state=ok&error=private", host), Some(Err("Sign-in denied.")));
    }

    #[test]
    fn cancels_incomplete_requests_and_redacts_browser_errors() {
        let polls = Cell::new(0);
        let mut pending = None;
        let open = |url: String| {
            let mut stream = TcpStream::connect(address(&url)).unwrap();
            stream.write_all(b"GET /callback").unwrap();
            pending = Some(stream);
            Ok(())
        };
        let result = authorize(ENDPOINT, "app", "", 0, open, || {
            polls.set(polls.get() + 1);
            polls.get() < 6
        });
        assert_eq!(result.err().as_deref(), Some("Sign-in cancelled."));
        let result = authorize(ENDPOINT, "app", "", 0, Err, || true);
        assert_eq!(result.err().as_deref(), Some("Cannot open the browser."));
        assert!(authorize(ENDPOINT, "app", "", 80, |_| unreachable!(), || true).is_err());
    }
}
