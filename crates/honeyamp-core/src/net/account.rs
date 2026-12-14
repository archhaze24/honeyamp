//! The player owns OAuth tokens. Plugins can only address the approved API host.
use super::plugin_http;
use honeyamp_plugins::{
    manifest::{Account, ApiAuth},
    oauth,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};

/// Implemented by the UI using the system credential store.
pub enum Credential {
    Read,
    Write(Vec<u8>),
    Delete,
}

type Result<T> = std::result::Result<T, String>;
type Keychain = dyn Fn(String, Credential) -> Result<Option<Vec<u8>>> + Send + Sync;
static KEYCHAIN: OnceLock<Box<Keychain>> = OnceLock::new();
const SIGN_IN: &str = "Sign in to this music service.";
const DENIED: &str = "Account access cancelled.";
const INVALID: &str = "The service returned an invalid token response.";

pub fn install(keychain: impl Fn(String, Credential) -> Result<Option<Vec<u8>>> + Send + Sync + 'static) {
    let _ = KEYCHAIN.set(Box::new(keychain));
}

fn keychain(key: &str, op: Credential) -> Result<Option<Vec<u8>>> {
    if key.len() != 48 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DENIED.into());
    }
    KEYCHAIN.get().ok_or("System credential storage unavailable.")?(
        format!("https://{key}.accounts.honeyamp.invalid"),
        op,
    )
}

// Serialize refreshes for one grant, never unrelated services or profiles.
fn lock(key: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Weak<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    locks.retain(|_, v| v.strong_count() > 0);
    if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(key.into(), Arc::downgrade(&lock));
    lock
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: u64,
}

impl Tokens {
    fn needs_refresh(&self, now: u64) -> Result<bool> {
        // Without a refresh grant the last seconds of access are still usable.
        if self.refresh_token.is_some() {
            Ok(self.expires_at <= now.saturating_add(15))
        } else if self.expires_at <= now {
            Err(SIGN_IN.into())
        } else {
            Ok(false)
        }
    }

    fn authorization(&self, scheme: ApiAuth) -> String {
        let prefix = match scheme {
            ApiAuth::Bearer => "Bearer",
            ApiAuth::OAuth => "OAuth",
        };
        format!("{prefix} {}", self.access_token)
    }
}

fn tokens(bytes: &[u8], previous: Option<String>, now: u64) -> Result<Tokens> {
    #[derive(Deserialize)]
    struct Response {
        access_token: String,
        refresh_token: Option<String>,
        token_type: String,
        expires_in: Option<u64>,
    }
    let reply: Response = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let valid = |s: &str| !s.is_empty() && s.len() <= 8192 && s.bytes().all(|b| b.is_ascii_graphic());
    if !reply.token_type.eq_ignore_ascii_case("bearer")
        || !valid(&reply.access_token)
        || reply.refresh_token.as_deref().is_some_and(|s| !valid(s))
        || reply.expires_in == Some(0)
    {
        return Err(INVALID.into());
    }
    Ok(Tokens {
        access_token: reply.access_token,
        refresh_token: reply.refresh_token.or(previous),
        expires_at: now.saturating_add(reply.expires_in.unwrap_or(3600)),
    })
}

fn exchange_form(client_id: &str, grant: Option<oauth::Grant>, refresh: Option<&str>) -> Result<String> {
    let encode = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let mut body = format!("client_id={}", encode(client_id));
    if let Some(grant) = grant {
        body.push_str(&format!(
            "&grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
            encode(&grant.code),
            encode(&grant.redirect_uri),
            encode(&grant.verifier)
        ));
    } else {
        body.push_str(&format!("&grant_type=refresh_token&refresh_token={}", encode(refresh.ok_or(SIGN_IN)?)));
    }
    Ok(body)
}

fn exchange(
    account: &Account,
    grant: Option<oauth::Grant>,
    refresh: Option<String>,
    end: Instant,
    allowed: &dyn Fn() -> bool,
) -> Result<Tokens> {
    let body = exchange_form(&account.client_id, grant, refresh.as_deref())?;
    let (uri, _) = plugin_http::target(&account.token_url)?;
    if !allowed() || Instant::now() >= end {
        return Err(DENIED.into());
    }
    let response = plugin_http::agent(end.saturating_duration_since(Instant::now()))
        .post(uri)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body.as_bytes())
        .map_err(|_| "Account service unavailable.")?;
    if !response.status().is_success() {
        return Err(SIGN_IN.into());
    }
    let bytes = plugin_http::read_body(response.into_body().into_reader(), 32 * 1024, allowed)?;
    tokens(&bytes, refresh, super::unix_now())
}

fn store(key: &str, tokens: &Tokens, allowed: &dyn Fn() -> bool) -> Result<()> {
    if !allowed() {
        return Err(DENIED.into());
    }
    let bytes = serde_json::to_vec(tokens).map_err(|_| INVALID)?;
    keychain(key, Credential::Write(bytes))?;
    if !allowed() {
        let _ = keychain(key, Credential::Delete);
        return Err(DENIED.into());
    }
    Ok(())
}

pub fn login(
    account: &Account,
    key: &str,
    open: impl FnOnce(String) -> Result<()>,
    allowed: impl Fn() -> bool,
) -> Result<()> {
    plugin_http::target(&account.authorization)?;
    plugin_http::target(&account.token_url)?;
    let grant =
        oauth::authorize(&account.authorization, &account.client_id, &account.scope, account.port, open, &allowed)?;
    let lock = lock(key);
    let _guard = lock.lock().map_err(|_| DENIED)?;
    let tokens = exchange(account, Some(grant), None, Instant::now() + Duration::from_secs(15), &allowed)?;
    store(key, &tokens, &allowed)
}

pub fn logout(key: &str) -> Result<()> {
    let lock = lock(key);
    let _guard = lock.lock().map_err(|_| DENIED)?;
    keychain(key, Credential::Delete).map(|_| ())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    path: String,
    method: Option<String>,
    body: Option<Value>,
}

impl Request {
    fn parse(value: Value, read_only: bool) -> Result<Self> {
        let request: Self = serde_json::from_value(value).map_err(|_| "Invalid account request.")?;
        let method = request.method.as_deref().unwrap_or("GET");
        if !request.path.starts_with('/')
            || request.path.starts_with("//")
            || request.path.len() > 8192
            || request.path.contains(['#', '\\'])
            || (read_only && method != "GET")
            || (method == "GET" && request.body.is_some())
            || !matches!(method, "GET" | "POST" | "PUT")
        {
            return Err("Invalid account request.".into());
        }
        Ok(request)
    }
}

pub fn request(
    account: &Account,
    key: &str,
    params: Value,
    read_only: bool,
    end: Instant,
    allowed: impl Fn() -> bool,
) -> Result<Value> {
    let request = Request::parse(params, read_only)?;
    let (uri, host) = plugin_http::target(&format!("https://{}{}", account.api_host, request.path))?;
    let allowed = || allowed() && Instant::now() < end;
    if host != account.api_host || !allowed() {
        return Err(DENIED.into());
    }
    let lock = lock(key);
    let _guard = lock.lock().map_err(|_| DENIED)?;
    if !allowed() {
        return Err(DENIED.into());
    }
    let bytes = keychain(key, Credential::Read)?.ok_or(SIGN_IN)?;
    let mut current: Tokens = serde_json::from_slice(&bytes).map_err(|_| SIGN_IN)?;
    let mut refreshed = false;
    loop {
        if !allowed() {
            return Err(DENIED.into());
        }
        if !refreshed && current.needs_refresh(super::unix_now())? {
            current = exchange(account, None, current.refresh_token, end, &allowed)?;
            store(key, &current, &allowed)?;
            refreshed = true;
        }
        if !allowed() {
            return Err(DENIED.into());
        }
        let agent = plugin_http::agent(end.saturating_duration_since(Instant::now()));
        let authorization = current.authorization(account.api_auth);
        let response = match request.method.as_deref() {
            Some(method @ ("POST" | "PUT")) => {
                let builder = if method == "POST" { agent.post(uri.clone()) } else { agent.put(uri.clone()) };
                let body = request.body.as_ref().map(Value::to_string).unwrap_or_default();
                builder
                    .header("Authorization", authorization)
                    .header("Content-Type", "application/json")
                    .send(body.as_bytes())
            }
            _ => agent.get(uri.clone()).header("Authorization", authorization).call(),
        }
        .map_err(|_| "Account request failed.")?;
        let status = response.status().as_u16();
        if status == 401 && !refreshed && current.refresh_token.is_some() {
            current.expires_at = 0;
            continue;
        }
        if !allowed() {
            return Err(DENIED.into());
        }
        let mut reply = json!({"status":status});
        if response.status().is_success() {
            let bytes = plugin_http::read_body(response.into_body().into_reader(), 512 * 1024, allowed)?;
            let text = String::from_utf8(bytes).map_err(|_| "Expected UTF-8.")?;
            if text.contains(&current.access_token) || current.refresh_token.as_ref().is_some_and(|s| text.contains(s))
            {
                return Err("Account response withheld.".into());
            }
            reply["text"] = text.into();
        } else if status == 429 {
            if let Some(delay) = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| super::retry_delay(s, super::unix_now()))
            {
                reply["retry_after_seconds"] = delay.as_secs().into();
            }
        } else if !(400..600).contains(&status) {
            return Err("Account redirect refused.".into());
        }
        return Ok(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_client_forms_encode_pkce_and_refresh_without_a_secret() {
        let grant = oauth::Grant {
            code: "a+b".into(),
            redirect_uri: "http://127.0.0.1:8391/callback".into(),
            verifier: "v_2".into(),
        };
        assert_eq!(
            exchange_form("a&b", Some(grant), None).unwrap(),
            concat!(
                "client_id=a%26b&grant_type=authorization_code&code=a%2Bb",
                "&redirect_uri=http%3A%2F%2F127%2E0%2E0%2E1%3A8391%2Fcallback&code_verifier=v%5F2"
            )
        );
        assert_eq!(
            exchange_form("app", None, Some("r+1")).unwrap(),
            "client_id=app&grant_type=refresh_token&refresh_token=r%2B1"
        );
        assert_eq!(exchange_form("app", None, None).unwrap_err(), SIGN_IN);
    }

    #[test]
    fn a_short_grant_only_refreshes_early_if_possible() {
        let mut grant = Tokens { access_token: "sample".into(), refresh_token: None, expires_at: 20 };
        assert!(!grant.needs_refresh(19).unwrap());
        assert_eq!(grant.needs_refresh(20).unwrap_err(), SIGN_IN);
        grant.refresh_token = Some("prior".into());
        assert!(!grant.needs_refresh(4).unwrap());
        assert!(grant.needs_refresh(5).unwrap());
        assert!(grant.needs_refresh(20).unwrap());
    }

    #[test]
    fn token_exchange_and_api_scheme_are_independent() {
        let reply = json!({"access_token":"sample","token_type":"bearer","expires_in":60});
        let grant = tokens(&serde_json::to_vec(&reply).unwrap(), None, 10).unwrap();
        assert_eq!(grant.authorization(ApiAuth::default()), "Bearer sample");
        assert_eq!(grant.authorization(ApiAuth::OAuth), "OAuth sample");
        for bad in ["", "a b", "a\r\nb"] {
            let reply = json!({"access_token":bad,"token_type":"bearer"});
            assert!(tokens(&serde_json::to_vec(&reply).unwrap(), None, 10).is_err());
        }
    }

    #[test]
    fn refresh_preserves_or_rotates_the_previous_grant() {
        let data = json!({"access_token":"sample","token_type":"Bearer","expires_in":30});
        let t = tokens(&serde_json::to_vec(&data).unwrap(), Some("prior".into()), 70).unwrap();
        assert_eq!(t.expires_at, 100);
        assert_eq!(t.refresh_token.as_deref(), Some("prior"));
        let mut next = data;
        next["refresh_token"] = "new".into();
        assert_eq!(
            tokens(&serde_json::to_vec(&next).unwrap(), t.refresh_token, 70).unwrap().refresh_token.as_deref(),
            Some("new")
        );
        next["token_type"] = "Basic".into();
        assert!(tokens(&serde_json::to_vec(&next).unwrap(), None, 70).is_err());
    }
    #[test]
    fn no_guest_headers_or_mutations_while_browsing() {
        for value in [
            json!({"path":"//other.example"}),
            json!({"path":"/","headers":{}}),
            json!({"path":"/","api_auth":"oauth"}),
            json!({"path":"/","method":"POST"}),
            json!({"path":"/","body":{}}),
        ] {
            assert!(Request::parse(value, true).is_err());
        }
        assert!(Request::parse(json!({"path":"/music?q=1"}), true).is_ok());
        assert!(Request::parse(json!({"path":"/play","method":"PUT","body":{}}), false).is_ok());
    }
}
