//! Device authorization with a short user code and a private polling code.
use super::{Client, DENIED, INVALID, Result, Tokens, plugin_http, tokens};
use honeyamp_plugins::manifest::Account;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use std::time::{Duration, Instant};

const EXPIRED: &str = "Device code expired. Start sign-in again.";
const CLIENT: &str = "The service rejected the app credentials. Check the client ID and secret.";

#[derive(Deserialize)]
struct Codes {
    user_code: String,
    device_code: String,
    verification_url: String,
    expires_in: u64,
    #[serde(default)]
    interval: Option<u64>,
}

fn encode(s: &str) -> String {
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

fn post(url: &str, form: &str, end: Instant, allowed: &dyn Fn() -> bool) -> Result<(u16, Vec<u8>)> {
    let (uri, _) = plugin_http::target(url)?;
    let timeout = end.saturating_duration_since(Instant::now()).min(Duration::from_secs(15));
    if timeout.is_zero() || !allowed() {
        return Err(DENIED.into());
    }
    let response = plugin_http::agent(timeout)
        .post(uri)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(form.as_bytes())
        .map_err(|_| "Account service unavailable.")?;
    let status = response.status().as_u16();
    let data = plugin_http::read_body(response.into_body().into_reader(), 32 * 1024, allowed)?;
    Ok((status, data))
}

fn wait(until: Instant, allowed: &dyn Fn() -> bool) -> Result<()> {
    while Instant::now() < until {
        if !allowed() {
            return Err(DENIED.into());
        }
        std::thread::sleep(until.saturating_duration_since(Instant::now()).min(Duration::from_millis(200)));
    }
    Ok(())
}

pub(super) fn authorize(
    account: &Account,
    url: &str,
    client: &Client,
    open: impl FnOnce(String) -> Result<()>,
    show: impl FnOnce(String) -> Result<()>,
    allowed: &dyn Fn() -> bool,
) -> Result<Tokens> {
    let start = Instant::now();
    let (status, data) =
        post(url, &format!("client_id={}", encode(&client.id)), start + Duration::from_secs(15), allowed)?;
    if status != 200 {
        return Err(failure(status, &data));
    }
    let codes: Codes = serde_json::from_slice(&data).map_err(|_| INVALID)?;
    run(
        codes,
        &account.authorization,
        client,
        start,
        |code| {
            if !allowed() {
                return Err(DENIED.into());
            }
            show(code)?;
            open(account.authorization.clone())
        },
        |until| wait(until, allowed),
        |body, end| post(&account.token_url, body, end, allowed),
    )
}

fn failure(status: u16, data: &[u8]) -> String {
    let error = serde_json::from_slice::<serde_json::Value>(data).unwrap_or_default();
    match error["error"].as_str() {
        Some("invalid_client" | "unauthorized_client") => CLIENT.into(),
        Some("expired_token" | "invalid_grant") => EXPIRED.into(),
        Some("access_denied") => "Access denied by the service.".into(),
        _ => format!("Device sign-in failed (HTTP {status})."),
    }
}

fn run(
    codes: Codes,
    verification: &str,
    client: &Client,
    start: Instant,
    show: impl FnOnce(String) -> Result<()>,
    mut sleep: impl FnMut(Instant) -> Result<()>,
    mut poll: impl FnMut(&str, Instant) -> Result<(u16, Vec<u8>)>,
) -> Result<Tokens> {
    if codes.verification_url != verification
        || !(1..=16).contains(&codes.user_code.len())
        || !codes.user_code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !(1..=4096).contains(&codes.device_code.len())
        || codes.expires_in == 0
    {
        return Err(INVALID.into());
    }
    let end = start + Duration::from_secs(codes.expires_in.min(900));
    let mut interval = Duration::from_secs(codes.interval.unwrap_or(5).clamp(1, 901));
    let mut body =
        format!("grant_type=device_code&code={}&client_id={}", encode(&codes.device_code), encode(&client.id));
    if let Some(secret) = &client.secret {
        body.push_str("&client_secret=");
        body.push_str(&encode(secret));
    }
    show(codes.user_code)?;
    loop {
        let next = Instant::now() + interval;
        if next >= end {
            return Err(EXPIRED.into());
        }
        sleep(next)?;
        if Instant::now() >= end {
            return Err(EXPIRED.into());
        }
        let (status, data) = poll(&body, end)?;
        if status == 200 {
            return tokens(&data, None, super::super::unix_now());
        }
        if status == 400 {
            let error = serde_json::from_slice::<serde_json::Value>(&data).unwrap_or_default();
            match error["error"].as_str() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    interval += Duration::from_secs(5);
                    continue;
                }
                _ => {}
            }
        }
        return Err(failure(status, &data));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: &str = "https://login.example.org/device";
    fn codes() -> Codes {
        serde_json::from_str(r#"{"device_code":"a+b","user_code":"K9HE7J","verification_url":"https://login.example.org/device","interval":2,"expires_in":600}"#).unwrap()
    }
    fn client() -> Client {
        Client::new("listener".into(), "demo&".into()).unwrap()
    }
    #[test]
    fn pending_and_slow_down_respect_server_interval() {
        let start = Instant::now();
        let mut delays = Vec::new();
        let mut responses = [
            (400, r#"{"error":"authorization_pending"}"#),
            (400, r#"{"error":"slow_down"}"#),
            (200, r#"{"access_token":"sample","token_type":"bearer","expires_in":3600}"#),
        ]
        .into_iter();
        let grant = run(
            codes(),
            PAGE,
            &client(),
            start,
            |code| {
                assert_eq!(code, "K9HE7J");
                Ok(())
            },
            |next| {
                delays.push(next.duration_since(start).as_secs());
                Ok(())
            },
            |body, _| {
                assert_eq!(body, "grant_type=device_code&code=a%2Bb&client_id=listener&client_secret=demo%26");
                let (status, data) = responses.next().unwrap();
                Ok((status, data.as_bytes().to_vec()))
            },
        )
        .unwrap();
        assert_eq!(grant.access_token, "sample");
        assert_eq!(delays, [2, 2, 7]);
    }
    #[test]
    fn invalid_destination_cancellation_and_expiry_never_poll() {
        let attempt = |c, page, start| {
            run(c, page, &client(), start, |_| Ok(()), |_| Err(DENIED.into()), |_, _| panic!()).err().unwrap()
        };
        let now = Instant::now();
        assert_eq!(attempt(codes(), "https://other.example.org/device", now), INVALID);
        assert_eq!(attempt(codes(), PAGE, now), DENIED);
        assert_eq!(attempt(Codes { expires_in: 1, ..codes() }, PAGE, now), EXPIRED);
        assert_eq!(attempt(Codes { user_code: "x\ny".into(), ..codes() }, PAGE, now), INVALID);
    }
    #[test]
    fn denial_is_terminal_and_response_details_stay_private() {
        let mut count = 0;
        let error = run(
            codes(),
            PAGE,
            &client(),
            Instant::now(),
            |_| Ok(()),
            |_| Ok(()),
            |_, _| {
                count += 1;
                assert_eq!(count, 1);
                Ok((400, br#"{"error":"access_denied","error_description":"private"}"#.to_vec()))
            },
        )
        .err()
        .unwrap();
        assert_eq!(error, "Access denied by the service.");
    }
}
