//! Device authorization with a short user code and a private polling code.
use super::{Client, DENIED, Result, Tokens, plugin_http};
use honeyamp_plugins::manifest::{
    Account,
    device::{CODE_FIELDS, DeviceFlow, Fields, TOKEN_FIELDS},
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::Value;
use std::time::{Duration, Instant};

const EXPIRED: &str = "Device code expired. Start sign-in again.";
const CLIENT: &str = "The service rejected the app credentials. Check the client ID and secret.";

#[derive(Deserialize)]
struct Codes {
    user_code: String,
    device_code: String,
    expires_in: Option<u64>,
    #[serde(default)]
    interval: Option<u64>,
}

const INVALID_CODE: &str = "The service returned an invalid device code.";
const UNAVAILABLE: &str = "Account service unavailable.";

struct Protocol<'a> {
    flow: &'a DeviceFlow,
    client: &'a Client,
    scope: &'a str,
    device_id: Option<String>,
}

#[derive(Clone, Copy)]
enum Stage<'a> {
    Request(Option<&'a str>),
    Poll(&'a str),
    Refresh(&'a str),
}

impl Protocol<'_> {
    fn form(&self, fields: &Fields, stage: Stage<'_>) -> Result<String> {
        let mut pairs = Vec::new();
        for (key, wire) in fields {
            let value = match (key.as_str(), stage) {
                ("client_id", _) => &self.client.id,
                ("device_id", _) => self.device_id.as_deref().ok_or(DENIED)?,
                ("device_name", _) => "honeyamp",
                ("scope", _) if self.scope.is_empty() => continue,
                ("scope", _) => self.scope,
                ("challenge", Stage::Request(Some(value))) => value,
                ("client_secret", Stage::Poll(_) | Stage::Refresh(_)) => {
                    let Some(secret) = &self.client.secret else { continue };
                    secret
                }
                ("device_code", Stage::Poll(code)) => code,
                ("refresh_token", Stage::Refresh(token)) => token,
                ("grant_type", Stage::Refresh(_)) => "refresh_token",
                ("grant_type", Stage::Poll(_)) => &self.flow.grant,
                _ => return Err(DENIED.into()),
            };
            pairs.push(format!("{wire}={}", encode(value)));
        }
        Ok(pairs.join("&"))
    }

    fn codes(&self, url: &str, mut send: impl FnMut(&str, &str) -> Result<(u16, Vec<u8>)>) -> Result<Codes> {
        let mut submit = |target: &str, body: String| {
            let (status, data) = send(target, &body)?;
            if status != 200 {
                return Err(failure(self.flow, status, &data));
            }
            serde_json::from_slice::<Value>(&data).map_err(|_| INVALID_CODE.to_owned())
        };
        let challenge = if let Some(step) = &self.flow.preflight {
            let host = plugin_http::domain(url)?;
            let target = format!("https://{host}{}", step.path);
            let data = submit(&target, self.form(&step.request, Stage::Request(None))?)?;
            let value = data[&step.field].as_str().filter(|s| (1..=4096).contains(&s.len())).ok_or(INVALID_CODE)?;
            Some(value.to_owned())
        } else {
            None
        };
        let data = submit(url, self.form(&self.flow.request, Stage::Request(challenge.as_deref()))?)?;
        // Never follow a verification URL from a response.
        serde_json::from_value(mapped(data, &self.flow.codes, CODE_FIELDS)).map_err(|_| {
            "The service did not return a sign-in code. Check the app's device authorization settings.".into()
        })
    }
}

fn mapped(mut data: Value, fields: &Fields, keys: &[&str]) -> Value {
    let mut out = serde_json::Map::new();
    for &key in keys {
        let wire = fields.get(key).map_or(key, String::as_str);
        if let Some(value) = data.get_mut(wire) {
            out.insert(key.into(), value.take());
        }
    }
    Value::Object(out)
}

pub(super) fn token_reply(flow: &DeviceFlow, data: &[u8], previous: Option<String>) -> Result<Tokens> {
    let reply = serde_json::from_slice(data).map_err(|_| super::INVALID)?;
    let fields = mapped(reply, &flow.tokens, TOKEN_FIELDS);
    super::validate_tokens(
        serde_json::from_value(fields).map_err(|_| super::INVALID)?,
        previous,
        super::super::unix_now(),
        true,
    )
}

pub(super) fn refresh_form(account: &Account, client: &Client, token: &str, fields: &Fields) -> Result<String> {
    let flow = account.device_flow.as_ref().ok_or(DENIED)?;
    Protocol { flow, client, scope: &account.scope, device_id: None }.form(fields, Stage::Refresh(token))
}

fn encode(s: &str) -> String {
    const ESCAPE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    utf8_percent_encode(s, ESCAPE).to_string()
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
        .map_err(|_| UNAVAILABLE)?;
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
    key: &str,
    show: impl FnOnce(String, String) -> Result<()>,
    allowed: &dyn Fn() -> bool,
) -> Result<Tokens> {
    let flow = account.device_flow.as_ref().ok_or("Update the plugin to sign in with a device code.")?;
    flow.validate()?;
    let protocol =
        Protocol { flow, client, scope: &account.scope, device_id: Some(honeyamp_plugins::oauth::device_id(key)) };
    let start = Instant::now();
    let codes = protocol.codes(url, |target, body| post(target, body, start + Duration::from_secs(15), allowed))?;
    run(
        codes,
        &protocol,
        start,
        |code| {
            if !allowed() {
                return Err(DENIED.into());
            }
            show(code, account.authorization.clone())
        },
        |until| wait(until, allowed),
        |body, end| post(&account.token_url, body, end, allowed),
    )
}

fn failure(flow: &DeviceFlow, status: u16, data: &[u8]) -> String {
    let error = serde_json::from_slice::<serde_json::Value>(data).unwrap_or_default();
    match error[flow.error.as_deref().unwrap_or("error")].as_str() {
        Some("invalid_client" | "unauthorized_client") => CLIENT.into(),
        Some("expired_token" | "invalid_grant") => EXPIRED.into(),
        Some("access_denied") => "Access denied by the service.".into(),
        _ => format!("Device sign-in failed (HTTP {status})."),
    }
}

fn run(
    codes: Codes,
    protocol: &Protocol<'_>,
    start: Instant,
    show: impl FnOnce(String) -> Result<()>,
    mut sleep: impl FnMut(Instant) -> Result<()>,
    mut poll: impl FnMut(&str, Instant) -> Result<(u16, Vec<u8>)>,
) -> Result<Tokens> {
    if !(1..=16).contains(&codes.user_code.len())
        || !codes.user_code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !(1..=4096).contains(&codes.device_code.len())
        || codes.user_code == codes.device_code
        || codes.expires_in == Some(0)
    {
        return Err(INVALID_CODE.into());
    }
    let end = start + Duration::from_secs(codes.expires_in.unwrap_or(300).min(1800));
    let mut interval = Duration::from_secs(codes.interval.unwrap_or(5).clamp(1, 1801));
    let flow = protocol.flow;
    let body = protocol.form(&flow.poll, Stage::Poll(&codes.device_code))?;
    let mut failures = 0;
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
        let (status, data) = match poll(&body, end) {
            Ok((s, _)) if (500..600).contains(&s) && failures < 2 => {
                failures += 1;
                continue;
            }
            Err(e) if e == UNAVAILABLE && failures < 2 => {
                failures += 1;
                continue;
            }
            outcome => outcome?,
        };
        failures = 0;
        if status == 200 {
            return token_reply(flow, &data, None);
        }
        if status == 400 {
            let error = serde_json::from_slice::<serde_json::Value>(&data).unwrap_or_default();
            match error[flow.error.as_deref().unwrap_or("error")].as_str() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    interval += Duration::from_secs(5);
                    continue;
                }
                _ => {}
            }
        }
        return Err(failure(flow, status, &data));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn codes() -> Codes {
        serde_json::from_str(r#"{"device_code":"a+b","user_code":"K9HE7J","verification_url":"https://login.example.org/device","interval":2,"expires_in":600}"#).unwrap()
    }
    fn client() -> Client {
        Client::new("listener".into(), "demo&".into()).unwrap()
    }
    fn flow() -> DeviceFlow {
        serde_json::from_value(serde_json::json!({
            "request":{"client_id":"client_id","device_id":"device_id","device_name":"device_name"},
            "poll":{"client_id":"client_id","client_secret":"client_secret","grant_type":"grant_type","device_code":"code"},
            "grant":"device_code"
        })).unwrap()
    }
    fn protocol<'a>(flow: &'a DeviceFlow, client: &'a Client, key: &'a str) -> Protocol<'a> {
        Protocol { flow, client, scope: "", device_id: Some(honeyamp_plugins::oauth::device_id(key)) }
    }
    #[test]
    fn device_form_uses_a_stable_id_and_never_sends_the_secret() {
        let flow = flow();
        flow.validate().unwrap();
        let request = |key| protocol(&flow, &client(), key).form(&flow.request, Stage::Request(None)).unwrap();
        let form = request("first");
        assert_eq!(form, request("first"));
        assert_ne!(form, request("second"));
        let id =
            form.strip_prefix("client_id=listener&device_id=").unwrap().strip_suffix("&device_name=honeyamp").unwrap();
        assert_eq!(id.split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
        assert_eq!(id.as_bytes()[14], b'4');
        assert!(matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
    }

    #[test]
    fn short_response_and_transient_errors_do_not_lose_the_grant() {
        let codes: Codes = serde_json::from_str(
            r#"{"device_code":"x","user_code":"ABC123","verification_url":"https://login.example.org/device"}"#,
        )
        .unwrap();
        let mut turns = 0;
        let result = run(
            codes,
            &protocol(&flow(), &client(), "key"),
            Instant::now(),
            |code| {
                assert_eq!(code, "ABC123");
                Ok(())
            },
            |_| Ok(()),
            |_, _| {
                turns += 1;
                match turns {
                    1 => Err(UNAVAILABLE.into()),
                    2 => Ok((503, Vec::new())),
                    _ => Ok((200, br#"{"access_token":"sample"}"#.to_vec())),
                }
            },
        )
        .unwrap();
        assert_eq!(result.expires_at, u64::MAX);
        assert_eq!(turns, 3);
        assert!(
            super::super::parse_tokens(br#"{"access_token":"sample","token_type":"Basic"}"#, None, 1, true).is_err()
        );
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
            &protocol(&flow(), &client(), "key"),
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
                assert_eq!(body, "client_id=listener&client_secret=demo%26&code=a%2Bb&grant_type=device_code");
                let (status, data) = responses.next().unwrap();
                Ok((status, data.as_bytes().to_vec()))
            },
        )
        .unwrap();
        assert_eq!(grant.access_token, "sample");
        assert_eq!(delays, [2, 2, 7]);
    }
    #[test]
    fn cancellation_and_expiry_never_poll() {
        let attempt = |c, start| {
            run(c, &protocol(&flow(), &client(), "key"), start, |_| Ok(()), |_| Err(DENIED.into()), |_, _| panic!())
                .err()
                .unwrap()
        };
        let now = Instant::now();
        assert_eq!(attempt(codes(), now), DENIED);
        assert_eq!(attempt(Codes { expires_in: Some(1), ..codes() }, now), EXPIRED);
        assert_eq!(attempt(Codes { user_code: "x\ny".into(), ..codes() }, now), INVALID_CODE);
    }
    #[test]
    fn denial_is_terminal_and_response_details_stay_private() {
        let mut count = 0;
        let error = run(
            codes(),
            &protocol(&flow(), &client(), "key"),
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

    #[test]
    fn custom_fields_keep_the_challenge_and_private_code_on_the_approved_origin() {
        let account: Account = serde_json::from_value(serde_json::json!({
            "authorization":"https://auth.example.org/authorize","token_url":"https://auth.example.org/token",
            "device_code_url":"https://auth.example.org/start","scope":"albums tracks","api_host":"music.example.org",
            "device_flow":{
                "preflight":{"path":"/challenge","request":{"client_id":"app"},"field":"nonce"},
                "request":{"client_id":"app","challenge":"ticket","scope":"rights"},
                "poll":{"client_id":"app","grant_type":"kind","device_code":"ticket"},
                "grant":"urn:sample:device",
                "codes":{"user_code":"pin","device_code":"private","interval":"delay","expires_in":"ttl"},
                "tokens":{"access_token":"access","refresh_token":"renew","expires_in":"ttl","token_type":"scheme"},
                "refresh":{"client_id":"app","refresh_token":"renew","grant_type":"kind"},
                "error":"state"
            }
        }))
        .unwrap();
        let flow = account.device_flow.as_ref().unwrap();
        flow.validate().unwrap();
        let client = client();
        let protocol = Protocol { flow, client: &client, device_id: None, scope: &account.scope };
        let mut steps = [
            ("https://auth.example.org/challenge", "app=listener", r#"{"nonce":"a&b"}"#),
            (
                "https://auth.example.org/start",
                "ticket=a%26b&app=listener&rights=albums%20tracks",
                r#"{"pin":"X12","private":"a+b","delay":3,"ttl":120,"verification_url":"https://other.example.org"}"#,
            ),
        ]
        .into_iter();
        let codes = protocol
            .codes(account.device_code_url.as_ref().unwrap(), |url, body| {
                let (endpoint, form, reply) = steps.next().unwrap();
                assert_eq!((url, body), (endpoint, form));
                Ok((200, reply.as_bytes().to_vec()))
            })
            .unwrap();
        assert_eq!(codes.interval, Some(3));
        assert_eq!(codes.expires_in, Some(120));
        let mut replies = [
            (400, r#"{"state":"authorization_pending"}"#),
            (200, r#"{"access":"sample","renew":"new+","scheme":"Bearer","ttl":600}"#),
        ]
        .into_iter();
        let grant = run(
            codes,
            &protocol,
            Instant::now(),
            |code| {
                assert_eq!(code, "X12");
                Ok(())
            },
            |_| Ok(()),
            |body, _| {
                assert_eq!(body, "app=listener&ticket=a%2Bb&kind=urn%3Asample%3Adevice");
                let (status, data) = replies.next().unwrap();
                Ok((status, data.as_bytes().to_vec()))
            },
        )
        .unwrap();
        assert_eq!(grant.access_token, "sample");
        let body =
            refresh_form(&account, &client, grant.refresh_token.as_deref().unwrap(), flow.refresh.as_ref().unwrap())
                .unwrap();
        assert_eq!(body, "app=listener&kind=refresh_token&renew=new%2B");
        let next = token_reply(flow, br#"{"access":"next"}"#, grant.refresh_token).unwrap();
        assert_eq!(next.refresh_token.as_deref(), Some("new+"));
        assert!(token_reply(flow, br#"{"access_token":"other"}"#, None).is_err());
        assert!(token_reply(flow, br#"{"access":"other","scheme":"Basic"}"#, None).is_err());
    }

    #[test]
    fn obsolete_packages_cannot_start_device_authorization() {
        let account: Account = serde_json::from_value(serde_json::json!({
            "authorization":"https://auth.example.org/authorize","token_url":"https://auth.example.org/token",
            "device_code_url":"https://auth.example.org/start","scope":"","api_host":"music.example.org"
        }))
        .unwrap();
        let result =
            authorize(&account, account.device_code_url.as_ref().unwrap(), &client(), "key", |_, _| panic!(), &|| {
                false
            });
        assert!(result.err().unwrap().starts_with("Update the plugin"));
    }
}
