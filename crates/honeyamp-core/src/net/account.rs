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

mod device;
mod limits;
pub mod web;
pub use limits::{invalidate_reads, revision};

/// Implemented by the UI using the system credential store.
pub enum Credential {
    /// A user is checking their account, signing in or signing out.
    Read,
    /// Reading for a service call must respect its original deadline.
    ReadForRequest(Instant),
    Write(Vec<u8>),
    Delete,
}

type Result<T> = std::result::Result<T, String>;
type Keychain = dyn Fn(String, Credential) -> Result<Option<Vec<u8>>> + Send + Sync;
static KEYCHAIN: OnceLock<Box<Keychain>> = OnceLock::new();
/// Source requests can offer the provider's approved sign-in action for this failure.
pub const SIGN_IN: &str = "Sign in to this music service.";
/// A personal client has not been registered. A keychain failure is a separate error.
pub const NEED_CLIENT: &str = "Set up the OAuth client in plugin settings first.";
// A hint for optional personalized metadata. Never use it to authorize a request.
static ACTIVE: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

pub fn has_session(key: &str) -> bool {
    ACTIVE.lock().is_ok_and(|set| set.contains(key))
}

fn remember_session(key: &str, active: bool) {
    if let Ok(mut set) = ACTIVE.lock() {
        if active {
            set.insert(key.to_owned());
        } else {
            set.remove(key);
        }
    }
}
const DENIED: &str = "Account access cancelled.";
const INVALID: &str = "The service returned an invalid token response.";

fn access_error(error: honeyamp_plugins::registry::Error) -> &'static str {
    match error {
        honeyamp_plugins::registry::Error::Database(_) => honeyamp_i18n::tr("plugins-database-unavailable"),
        _ => DENIED,
    }
}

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

// A system prompt may keep a grant busy longer than a service request is allowed to wait.
type GrantLock = parking_lot::Mutex<()>;

fn lock(key: &str) -> Arc<GrantLock> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Weak<GrantLock>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    locks.retain(|_, v| v.strong_count() > 0);
    if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(GrantLock::new(()));
    locks.insert(key.into(), Arc::downgrade(&lock));
    lock
}

#[derive(Serialize, Deserialize, PartialEq)]
pub struct Client {
    id: String,
    secret: Option<String>,
}

impl Client {
    pub fn has_secret(&self) -> bool {
        self.secret.is_some()
    }

    pub fn new(id: String, secret: String) -> Option<Self> {
        let client = Self { id, secret: (!secret.is_empty()).then_some(secret) };
        client.valid().then_some(client)
    }

    fn valid(&self) -> bool {
        let secret = self.secret.as_deref().unwrap_or_default();
        !self.id.is_empty()
            && self.id.len() <= 256
            && secret.len() <= 1024
            && self.id.bytes().chain(secret.bytes()).all(|b| b.is_ascii_graphic())
    }

    fn load(account: &Account, key: &str) -> Result<Self> {
        if let Some(id) = &account.client_id {
            return Ok(Self { id: id.clone(), secret: None });
        }
        let bytes = keychain(key, Credential::Read)?.ok_or(NEED_CLIENT)?;
        let saved: Personal = serde_json::from_slice(&bytes).map_err(|_| SIGN_IN)?;
        Ok(saved.client)
    }
}

#[derive(Serialize, Deserialize)]
struct Personal<C = Client, T = Tokens> {
    client: C,
    tokens: Option<T>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedStatus {
    NeedsClient,
    SignedOut,
    SignedIn,
}

/// Read on a worker thread. A saved refresh grant counts as signed in until
/// the next request can check it with the service.
pub fn saved_status(key: &str, personal: bool) -> Result<SavedStatus> {
    let lock = lock(key);
    let _guard = lock.lock();
    let bytes = keychain(key, Credential::Read)?;
    SavedStatus::decode(bytes.as_deref(), personal, super::unix_now())
}

impl SavedStatus {
    fn decode(bytes: Option<&[u8]>, personal: bool, now: u64) -> Result<Self> {
        const CORRUPT: &str = "The saved OAuth credentials are invalid.";
        let Some(bytes) = bytes else {
            return Ok(if personal { Self::NeedsClient } else { Self::SignedOut });
        };
        let tokens = if personal {
            let saved: Personal = serde_json::from_slice(bytes).map_err(|_| CORRUPT)?;
            if !saved.client.valid() {
                return Err(CORRUPT.into());
            }
            let Some(tokens) = saved.tokens else { return Ok(Self::SignedOut) };
            tokens
        } else {
            serde_json::from_slice(bytes).map_err(|_| CORRUPT)?
        };
        if !valid_token(&tokens.access_token) || tokens.refresh_token.as_deref().is_some_and(|t| !valid_token(t)) {
            return Err(CORRUPT.into());
        }
        Ok(if tokens.needs_refresh(now).is_ok() { Self::SignedIn } else { Self::SignedOut })
    }
}

/// An approved address can outlive a sign-in. Invalidate cached media when
/// replacing credentials, but keep the same scope on ordinary token refresh.
pub struct Binding<'a> {
    registry: &'a honeyamp_plugins::Registry,
    id: &'a str,
    digest: [u8; 32],
    key: String,
}

impl<'a> Binding<'a> {
    pub fn new(registry: &'a honeyamp_plugins::Registry, id: &'a str, digest: [u8; 32]) -> Result<Self> {
        let key = registry.account_key(id, digest).map_err(access_error)?;
        Ok(Self { registry, id, digest, key })
    }

    fn current(&self) -> bool {
        self.registry.account_key(self.id, self.digest).is_ok_and(|key| key == self.key)
    }

    fn replace(&self, save: impl FnOnce() -> Result<()>) -> Result<()> {
        self.registry
            .replace_session(self.id, self.digest, &self.key, || {
                save()?;
                // The credential store has changed even if the final database update fails.
                limits::changed(&self.key);
                remember_session(&self.key, false);
                Ok(())
            })
            .map_err(access_error)?
    }

    /// A resident that observed a session switch must not restart while the
    /// credential store is still writing the replacement. Worker threads only.
    pub fn wait_for_replacement(&self) {
        drop(lock(&self.key).lock());
    }

    pub fn configure(&self, client: Client) -> Result<()> {
        let installed = self.registry.get(self.id).map_err(access_error)?;
        if !installed.enabled
            || installed.digest != self.digest
            || !installed.manifest.account.is_some_and(|a| a.client_id.is_none())
        {
            return Err(DENIED.into());
        }
        let lock = lock(&self.key);
        let _guard = lock.lock();
        self.replace(|| store(&self.key, &Personal { client, tokens: None::<Tokens> }, &|| self.current()))
    }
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
    parse_tokens(bytes, previous, now, false)
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    token_type: Option<String>,
    expires_in: Option<u64>,
}

fn parse_tokens(bytes: &[u8], previous: Option<String>, now: u64, device: bool) -> Result<Tokens> {
    validate_tokens(serde_json::from_slice(bytes).map_err(|_| INVALID)?, previous, now, device)
}

fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 8192 && s.bytes().all(|b| b.is_ascii_graphic())
}

fn validate_tokens(reply: TokenResponse, previous: Option<String>, now: u64, device: bool) -> Result<Tokens> {
    if !reply.token_type.as_deref().map_or(device, |kind| kind.eq_ignore_ascii_case("bearer"))
        || !valid_token(&reply.access_token)
        || reply.refresh_token.as_deref().is_some_and(|s| !valid_token(s))
        || reply.expires_in == Some(0)
    {
        return Err(INVALID.into());
    }
    Ok(Tokens {
        access_token: reply.access_token,
        refresh_token: reply.refresh_token.or(previous),
        expires_at: now.saturating_add(reply.expires_in.unwrap_or(if device { u64::MAX } else { 3600 })),
    })
}

fn exchange_form(client: &Client, grant: Option<oauth::Grant>, refresh: Option<&str>) -> Result<String> {
    let encode = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let mut body = format!("client_id={}", encode(&client.id));
    if let Some(secret) = &client.secret {
        body.push_str("&client_secret=");
        body.push_str(&encode(secret));
    }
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
    client: &Client,
    grant: Option<oauth::Grant>,
    refresh: Option<String>,
    end: Instant,
    allowed: &dyn Fn() -> bool,
) -> Result<Tokens> {
    let body = if let Some(fields) = account.device_flow.as_ref().and_then(|flow| flow.refresh.as_ref()) {
        device::refresh_form(account, client, refresh.as_deref().ok_or(SIGN_IN)?, fields)?
    } else {
        exchange_form(client, grant, refresh.as_deref())?
    };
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
    if let Some(flow) = &account.device_flow {
        device::token_reply(flow, &bytes, refresh)
    } else if account.device_code_url.is_some() {
        parse_tokens(&bytes, refresh, super::unix_now(), true)
    } else {
        tokens(&bytes, refresh, super::unix_now())
    }
}

fn save_session(key: &str, personal: bool, client: &Client, tokens: &Tokens, allowed: &dyn Fn() -> bool) -> Result<()> {
    if personal { store(key, &Personal { client, tokens: Some(tokens) }, allowed) } else { store(key, tokens, allowed) }
}

fn store(key: &str, tokens: &impl Serialize, allowed: &dyn Fn() -> bool) -> Result<()> {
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
    binding: &Binding<'_>,
    open: impl FnOnce(String) -> Result<()>,
    show_code: impl FnOnce(String, String) -> Result<()>,
    allowed: impl Fn() -> bool,
) -> Result<()> {
    let installed = binding.registry.get(binding.id).map_err(access_error)?;
    if !installed.enabled || installed.digest != binding.digest || installed.manifest.account.as_ref() != Some(account)
    {
        return Err(DENIED.into());
    }
    let key = binding.key.as_str();
    let allowed = || allowed() && binding.current();
    plugin_http::target(&account.authorization)?;
    plugin_http::target(&account.token_url)?;
    if !allowed() {
        return Err(DENIED.into());
    }
    let client = Client::load(account, key)?;
    enum Authorization {
        Tokens(Tokens),
        Grant(oauth::Grant),
    }
    let result = if let Some(url) = &account.device_code_url {
        Authorization::Tokens(device::authorize(account, url, &client, key, show_code, &allowed)?)
    } else {
        Authorization::Grant(oauth::authorize(
            &account.authorization,
            &client.id,
            &account.scope,
            account.port,
            open,
            allowed,
        )?)
    };
    let lock = lock(key);
    let _guard = lock.lock();
    if !allowed() || Client::load(account, key)? != client {
        return Err(DENIED.into());
    }
    let tokens = match result {
        Authorization::Tokens(tokens) => tokens,
        Authorization::Grant(grant) => {
            exchange(account, &client, Some(grant), None, Instant::now() + Duration::from_secs(15), &allowed)?
        }
    };
    binding.replace(|| save_session(key, account.client_id.is_none(), &client, &tokens, &allowed))?;
    remember_session(key, true);
    Ok(())
}

/// Copy the registration without the session before retiring the old grant.
pub fn sign_out(registry: &mut honeyamp_plugins::Registry, id: &str, digest: [u8; 32]) -> Result<()> {
    let session = registry.session_epoch(id, digest).map_err(access_error)?;
    sign_out_at(registry, id, digest, session, || Ok(()))
}

/// Bind a sign-out decision to the account that was on screen. Run cleanup
/// after rotation even when the system store later fails to erase the old key.
pub fn sign_out_at(
    registry: &mut honeyamp_plugins::Registry,
    id: &str,
    digest: [u8; 32],
    session: u64,
    retired: impl FnOnce() -> Result<()>,
) -> Result<()> {
    sign_out_if(registry, id, digest, session, None, |_| retired())
}

/// A slow credential prompt can outlast permission to keep downloads. Check at
/// the session change, then use that instant even if cache cleanup has to wait.
pub fn sign_out_with_copies(
    registry: &mut honeyamp_plugins::Registry,
    id: &str,
    digest: [u8; 32],
    session: u64,
    cache: &crate::media_cache::MediaCache,
    grant: &super::offline::Grant,
    keep: bool,
) -> Result<()> {
    if !grant.belongs_to(id, digest, session) {
        return Err(DENIED.into());
    }
    sign_out_if(registry, id, digest, session, keep.then(|| grant.rights()), |at| {
        cache.logout_offline_at(grant, keep, at).map_err(|error| {
            honeyamp_i18n::tr(match error {
                super::offline::Error::Database(_) => "plugins-database-unavailable",
                _ => "plugins-stream-unavailable",
            })
            .into()
        })
    })
}

fn sign_out_if(
    registry: &mut honeyamp_plugins::Registry,
    id: &str,
    digest: [u8; 32],
    session: u64,
    retention: Option<super::offline::Rights>,
    retired: impl FnOnce(u64) -> Result<()>,
) -> Result<()> {
    let old = registry.account_key(id, digest).map_err(access_error)?;
    let old_lock = lock(&old);
    let _guard = old_lock.lock();
    if registry.session_epoch(id, digest).map_err(access_error)? != session {
        return Err(DENIED.into());
    }
    let web = registry.get(id).map_err(access_error)?.manifest.session_fields().is_some();
    let bytes = if web { None } else { keychain(&old, Credential::Read)? };
    let personal = bytes
        .as_deref()
        .map(|b| {
            if let Ok(p) = serde_json::from_slice::<Personal>(b) {
                Ok(Some(p.client))
            } else {
                serde_json::from_slice::<Tokens>(b).map(|_| None).map_err(|_| INVALID)
            }
        })
        .transpose()?
        .flatten();
    let mut prepared = None;
    let mut saved = Ok(());
    let mut at = 0;
    let mut expired = false;
    let rotated = registry.rotate_account_if(
        id,
        digest,
        &old,
        |next| {
            if let Some(client) = personal {
                saved = store(next, &Personal { client, tokens: None::<Tokens> }, &|| true);
                if saved.is_ok() {
                    prepared = Some(next.to_owned());
                }
            }
            saved.is_ok()
        },
        || {
            at = super::unix_now();
            expired = retention.is_some_and(|rights| !rights.can_retain_at(at));
            !expired
        },
    );
    saved?;
    if let Err(error) = rotated {
        if let Some(key) = prepared {
            keychain(&key, Credential::Delete)?;
        }
        if expired {
            return Err(honeyamp_i18n::tr("plugins-logout-expired-info").into());
        }
        return Err(access_error(error).into());
    }
    let cleanup = retired(at);
    remove_credentials(&old)?;
    registry.account_removed(&old).map_err(access_error)?;
    cleanup
}

pub fn logout(key: &str) -> Result<()> {
    let lock = lock(key);
    let _guard = lock.lock();
    remove_credentials(key)
}

fn remove_credentials(key: &str) -> Result<()> {
    remember_session(key, false);
    limits::changed(key);
    keychain(key, Credential::Delete).map(|_| ())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    path: String,
    #[serde(default)]
    cache_read: bool,
    #[serde(default)]
    cache_disk: bool,
    method: Option<String>,
    body: Option<Value>,
    form: Option<std::collections::BTreeMap<String, String>>,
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
            || (request.cache_read && method != "GET")
            || (request.cache_disk && !request.cache_read)
            || (method == "GET" && request.body.is_some())
            || (request.form.is_some() && (method != "POST" || request.body.is_some()))
            || !matches!(method, "GET" | "POST" | "PUT")
        {
            return Err("Invalid account request.".into());
        }
        Ok(request)
    }

    fn payload(&self) -> (&'static str, String) {
        if let Some(fields) = &self.form {
            let encode = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
            let body = fields.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&");
            ("application/x-www-form-urlencoded", body)
        } else {
            ("application/json", self.body.as_ref().map(Value::to_string).unwrap_or_default())
        }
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
    send(account, key, Request::parse(params, read_only)?, false, end, allowed)
}

/// Speculative reads yield to foreground requests and never refresh credentials.
pub fn prefetch(
    account: &Account,
    key: &str,
    params: Value,
    end: Instant,
    allowed: impl Fn() -> bool,
) -> Result<Value> {
    send(account, key, Request::parse(params, true)?, true, end, allowed)
}

fn send(
    account: &Account,
    key: &str,
    request: Request,
    background: bool,
    end: Instant,
    allowed: impl Fn() -> bool,
) -> Result<Value> {
    let (uri, host) = plugin_http::target(&format!("https://{}{}", account.api_host, request.path))?;
    let allowed = || allowed() && Instant::now() < end;
    if host != account.api_host || !allowed() {
        return Err(DENIED.into());
    }
    let _permit = limits::admit(key, &request.path, request.cache_read, request.cache_disk, background, &allowed)?;
    let lock = lock(key);
    let mut guard = Some(if background { lock.try_lock() } else { lock.try_lock_until(end) }.ok_or(DENIED)?);
    if !allowed() {
        return Err(DENIED.into());
    }
    let revision = limits::revision(key);
    if request.cache_read
        && let Some(reply) = limits::lookup(key, &request.path)
    {
        return Ok(reply);
    }
    if let Some(seconds) = limits::remaining(key) {
        return Ok(json!({"status":429,"retry_after_seconds":seconds}));
    }
    let bytes = keychain(key, Credential::ReadForRequest(end))?.ok_or_else(|| {
        remember_session(key, false);
        SIGN_IN
    })?;
    let (client, mut current) = if account.client_id.is_some() {
        (Client::load(account, key)?, serde_json::from_slice(&bytes).map_err(|_| SIGN_IN)?)
    } else {
        let saved: Personal = serde_json::from_slice(&bytes).map_err(|_| SIGN_IN)?;
        (saved.client, saved.tokens.ok_or(SIGN_IN)?)
    };
    let mut refreshed = false;
    loop {
        if !allowed() {
            return Err(DENIED.into());
        }
        if !refreshed && current.needs_refresh(super::unix_now())? {
            if background {
                return Err(DENIED.into());
            }
            current = exchange(account, &client, None, current.refresh_token, end, &allowed)?;
            save_session(key, account.client_id.is_none(), &client, &current, &allowed)?;
            refreshed = true;
        }
        if !allowed() {
            return Err(DENIED.into());
        }
        if background || (request.cache_read && current.refresh_token.is_none()) {
            drop(guard.take());
        }
        let timeout = end.saturating_duration_since(Instant::now());
        let authorization = current.authorization(account.api_auth);
        let response = match request.method.as_deref() {
            Some(method @ ("POST" | "PUT")) => {
                let agent = plugin_http::agent(timeout);
                let builder = if method == "POST" { agent.post(uri.clone()) } else { agent.put(uri.clone()) };
                let (content_type, body) = request.payload();
                builder
                    .header("Authorization", authorization)
                    .header("Content-Type", content_type)
                    .send(body.as_bytes())
            }
            _ => limits::reader(key)
                .get(uri.clone())
                .config()
                .timeout_global(Some(timeout.min(super::REQUEST_TIMEOUT)))
                .build()
                .header("Authorization", authorization)
                .call(),
        }
        .map_err(|_| "Account request failed.")?;
        let status = response.status().as_u16();
        if status == 401 && !background && !refreshed && current.refresh_token.is_some() {
            current.expires_at = 0;
            continue;
        }
        if status == 429 {
            let delay = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| super::retry_delay(s, super::unix_now()))
                .unwrap_or(Duration::from_secs(10));
            limits::defer(key, delay);
        }
        if response.status().is_success()
            && matches!(request.method.as_deref(), Some("POST" | "PUT"))
            && !account.allows_radio_post(&request.path)
        {
            limits::changed(key);
        }
        if !allowed() {
            return Err(DENIED.into());
        }
        let mut reply = json!({"status":status});
        if matches!(status, 502..=504) && response.headers().contains_key("retry-after") {
            reply["retry_after_seconds"] = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| super::retry_delay(s, super::unix_now()))
                .unwrap_or(Duration::from_secs(10))
                .as_secs()
                .into();
        }
        if response.status().is_success() {
            let bytes = plugin_http::read_body(response.into_body().into_reader(), plugin_http::MAX_RESPONSE, allowed)?;
            let text = String::from_utf8(bytes).map_err(|_| "Expected UTF-8.")?;
            if client.secret.as_ref().is_some_and(|s| text.contains(s))
                || text.contains(&current.access_token)
                || current.refresh_token.as_ref().is_some_and(|s| text.contains(s))
            {
                return Err("Account response withheld.".into());
            }
            reply["text"] = text.into();
        } else if status == 429 {
            reply["retry_after_seconds"] = limits::remaining(key).unwrap_or_default().into();
        } else if !(400..600).contains(&status) {
            return Err("Account redirect refused.".into());
        }
        // A metadata request can outlive its grant. Check again under the
        // account lock before changing the session hint or publishing its reply.
        let _recheck = if !background && guard.is_none() {
            let held = lock.try_lock_until(end).ok_or(DENIED)?;
            if limits::revision(key) != revision || !allowed() {
                return Err(DENIED.into());
            }
            Some(held)
        } else {
            None
        };
        // A forbidden resource (for example another user's playlist) says
        // nothing about the validity of the rest of the session.
        if !background && status == 401 {
            remember_session(key, false);
            limits::changed(key);
        }
        if (200..300).contains(&status) {
            if !background {
                remember_session(key, true);
            }
            if request.cache_read {
                limits::remember(key, revision, &request.path, &reply, request.cache_disk);
            }
        }
        return Ok(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_prompt_cannot_hold_a_service_request_past_its_deadline() {
        let key = "prompt-busy";
        let account: Account = serde_json::from_value(json!({
            "authorization":"https://auth.example.org/authorize","token_url":"https://auth.example.org/token",
            "scope":"","api_host":"music.example.org"
        }))
        .unwrap();
        let held = lock(key);
        let prompt = held.lock();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_millis(15);
            let result = request(&account, key, json!({"path":"/albums"}), true, end, || true);
            send.send(result).unwrap();
        });
        let result = receive.recv_timeout(Duration::from_secs(2));
        drop(prompt);
        worker.join().unwrap();
        assert_eq!(result.unwrap().unwrap_err(), DENIED);
    }

    #[test]
    fn cooldown_answers_before_credential_lookup_or_network_access() {
        let account: Account = serde_json::from_value(json!({
            "authorization":"https://auth.example.org/authorize","token_url":"https://auth.example.org/token",
            "scope":"","api_host":"music.example.org"
        }))
        .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        limits::defer("cooldown", Duration::from_secs(30));
        let params = json!({"path":"/albums"});
        let answer = request(&account, "cooldown", params.clone(), true, end, || true).unwrap();
        assert_eq!(answer, json!({"status":429,"retry_after_seconds":30}));
        assert_eq!(prefetch(&account, "cooldown", params, end, || true).unwrap(), answer);
    }

    #[test]
    fn saved_status_distinguishes_registration_expiry_and_refresh() {
        use SavedStatus::*;
        assert_eq!(SavedStatus::decode(None, true, 10), Ok(NeedsClient));
        assert_eq!(SavedStatus::decode(None, false, 10), Ok(SignedOut));
        let client = Client::new("listener".into(), String::new()).unwrap();
        for personal in [false, true] {
            let mut grant = Tokens { access_token: "sample".into(), refresh_token: None, expires_at: 10 };
            let status = |tokens: &Tokens, now| {
                let bytes = if personal {
                    serde_json::to_vec(&Personal { client: &client, tokens: Some(tokens) })
                } else {
                    serde_json::to_vec(tokens)
                };
                SavedStatus::decode(Some(&bytes.unwrap()), personal, now)
            };
            assert_eq!(status(&grant, 9), Ok(SignedIn));
            assert_eq!(status(&grant, 10), Ok(SignedOut));
            grant.refresh_token = Some("refresh".into());
            assert_eq!(status(&grant, 11), Ok(SignedIn));
        }
    }

    #[test]
    fn corrupt_credentials_do_not_look_like_a_missing_account() {
        for personal in [false, true] {
            assert!(SavedStatus::decode(Some(b"{"), personal, 10).is_err());
        }
        let invalid = br#"{"access_token":"","expires_at":20}"#;
        assert!(SavedStatus::decode(Some(invalid), false, 10).is_err());
        let invalid = br#"{"client":{"id":""},"tokens":null}"#;
        assert!(SavedStatus::decode(Some(invalid), true, 10).is_err());
    }

    fn install_music(registry: &mut honeyamp_plugins::Registry) -> (Account, honeyamp_plugins::Package) {
        let account: Account = serde_json::from_value(json!({
            "authorization":"https://auth.example.org/authorize","token_url":"https://auth.example.org/token",
            "scope":"","api_host":"music.example.org"
        }))
        .unwrap();
        let manifest = honeyamp_plugins::Manifest::parse(
            &serde_json::to_vec(&json!({
                "id":"music","api":1,"name":"Music","version":"1.0.0","runtime":"wasm",
                "permissions":[{"network":"auth.example.org"},{"network":"music.example.org"}],
                "account":account,
                "actions":{
                    "login":{"label":"Sign in","description":"Connect account","mode":"login"},
                    "logout":{"label":"Sign out","description":"Disconnect account","mode":"logout"}
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let pkg = honeyamp_plugins::Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
        registry.install(&pkg, "local").unwrap();
        registry.approve("music", pkg.digest()).unwrap();
        (account, pkg)
    }

    #[test]
    fn registration_distinguishes_database_failures_from_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("plugins.sqlite");
        let mut registry = honeyamp_plugins::Registry::open(&db).unwrap();
        let (_, pkg) = install_music(&mut registry);
        let binding = Binding::new(&registry, "music", pkg.digest()).unwrap();
        let key = &binding.key;
        let prior = revision(key);
        remember_session(key, true);
        limits::remember(key, prior, "/me", &json!({"status":200,"text":"old account"}), false);

        let other = rusqlite::Connection::open(&db).unwrap();
        let unavailable = honeyamp_i18n::tr("plugins-database-unavailable");
        other
            .execute_batch(
                "CREATE TRIGGER before_save BEFORE INSERT ON media_epochs
                 BEGIN SELECT RAISE(ABORT, 'internal database detail'); END;",
            )
            .unwrap();
        assert_eq!(binding.replace(|| unreachable!()).unwrap_err(), unavailable);
        assert!(has_session(key) && limits::lookup(key, "/me").is_some());

        other
            .execute_batch(
                "DROP TRIGGER before_save;
                 CREATE TRIGGER after_save BEFORE UPDATE OF changing ON media_epochs
                 BEGIN SELECT RAISE(ABORT, 'internal database detail'); END;",
            )
            .unwrap();
        let mut written = false;
        let result = binding.replace(|| {
            written = true;
            Ok(())
        });
        assert!(written);
        assert_eq!(result.unwrap_err(), unavailable);
        assert!(!has_session(key));
        limits::remember(key, prior, "/me", &json!({"status":200,"text":"late reply"}), false);
        assert!(limits::lookup(key, "/me").is_none());
        assert!(registry.cache_epoch("music", pkg.digest()).is_err());

        other.execute_batch("DROP TRIGGER after_save").unwrap();
        binding.replace(|| Ok(())).unwrap();
        assert!(registry.cache_epoch("music", pkg.digest()).is_ok());
        let mut other = honeyamp_plugins::Registry::open(&db).unwrap();
        other.revoke("music").unwrap();
        assert_eq!(binding.replace(|| unreachable!()).unwrap_err(), DENIED);
    }

    #[test]
    fn offline_logout_cannot_retire_a_new_login_in_the_same_credential_slot() {
        let mut registry = honeyamp_plugins::Registry::open(":memory:".as_ref()).unwrap();
        let (_, pkg) = install_music(&mut registry);
        let digest = pkg.digest();
        let original = registry.session_epoch("music", digest).unwrap();
        let slot = registry.account_key("music", digest).unwrap();
        registry.replace_session("music", digest, &slot, || ()).unwrap();
        let current = registry.session_epoch("music", digest).unwrap();
        assert_ne!(original, current);
        let logout = sign_out_at(&mut registry, "music", digest, original, || panic!("removed fresh copies"));
        assert_eq!(logout.unwrap_err(), DENIED);
        assert_eq!(registry.session_epoch("music", digest).unwrap(), current);
        assert!(registry.account_key("music", digest).unwrap() == slot);
    }

    #[test]
    fn personal_sign_in_keeps_the_secret_out_of_the_browser_and_replaces_the_grant() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let vault = Mutex::new(HashMap::new());
        let read_failure = Arc::new(AtomicBool::new(false));
        let write_failure = Arc::new(AtomicBool::new(false));
        let fail_read = read_failure.clone();
        let fail_write = write_failure.clone();
        install(move |key, op| {
            let mut rows = vault.lock().unwrap();
            match op {
                Credential::Read | Credential::ReadForRequest(_) if fail_read.load(Ordering::Relaxed) => {
                    return Err("Keyring locked.".into());
                }
                Credential::Read | Credential::ReadForRequest(_) => return Ok(rows.get(&key).cloned()),
                Credential::Write(bytes) => {
                    if fail_write.load(Ordering::Relaxed) {
                        return Err(DENIED.into());
                    }
                    rows.insert(key, bytes);
                }
                Credential::Delete => {
                    rows.remove(&key);
                }
            }
            Ok(None)
        });
        let mut registry = honeyamp_plugins::Registry::open(":memory:".as_ref()).unwrap();
        let (account, pkg) = install_music(&mut registry);
        let binding = Binding::new(&registry, "music", pkg.digest()).unwrap();
        let key = binding.key.clone();
        let epoch = || registry.cache_epoch("music", pkg.digest()).unwrap();
        let client = || Client::new("listener".into(), "synthetic".into()).unwrap();
        binding.configure(client()).unwrap();
        assert_eq!(saved_status(&key, true), Ok(SavedStatus::SignedOut));
        let initial = epoch();
        let check_login = |binding: &Binding<'_>| {
            let mut opened = false;
            let result = login(
                &account,
                binding,
                |url| {
                    opened = true;
                    assert!(url.contains("client_id=listener") && url.contains("code_challenge_method=S256"));
                    assert!(!url.contains("synthetic") && !url.contains("secret") && !url.contains("scope="));
                    Err("cancel".into())
                },
                |_, _| unreachable!(),
                || true,
            );
            assert!(opened && result.is_err());
        };
        check_login(&binding);
        assert_eq!(epoch(), initial);
        let grant = Tokens { access_token: "fake".into(), refresh_token: Some("test".into()), expires_at: 100 };
        save_session(&key, true, &client(), &grant, &|| true).unwrap();
        read_failure.store(true, Ordering::Relaxed);
        assert_eq!(saved_status(&key, true), Err("Keyring locked.".into()));
        read_failure.store(false, Ordering::Relaxed);
        assert_eq!(saved_status(&key, true), Ok(SavedStatus::SignedIn));
        assert!(!has_session(&key));
        let read =
            |key: &str| serde_json::from_slice::<Personal>(&keychain(key, Credential::Read).unwrap().unwrap()).unwrap();
        assert!(read(&key).tokens.is_some() && read(&key).client == client());
        assert_eq!(epoch(), initial);
        remember_session(&key, true);
        let prior = revision(&key);
        let reply = json!({"status":200,"text":"old account"});
        limits::remember(&key, prior, "/me", &reply, false);
        write_failure.store(true, Ordering::Relaxed);
        let session = registry.session_epoch("music", pkg.digest()).unwrap();
        let mut retired = false;
        let cleanup = || {
            retired = true;
            Ok(())
        };
        assert!(sign_out_at(&mut registry, "music", pkg.digest(), session, cleanup).is_err());
        assert!(!retired);
        assert!(registry.account_key("music", pkg.digest()).unwrap() == key);
        assert!(read(&key).client == client());
        write_failure.store(false, Ordering::Relaxed);
        let expired = super::super::offline::Rights {
            expires: super::super::unix_now(),
            pin: true,
            retain_on_logout: true,
            ..Default::default()
        };
        let cancelled = sign_out_if(&mut registry, "music", pkg.digest(), session, Some(expired), |_| {
            panic!("cleaned up downloads after consent expired")
        });
        assert_eq!(cancelled, Err(honeyamp_i18n::tr("plugins-logout-expired-info").into()));
        assert!(registry.account_key("music", pkg.digest()).unwrap() == key);
        assert!(registry.retired_accounts().unwrap().is_empty());
        assert!(read(&key).tokens.is_some());
        assert!(has_session(&key));
        sign_out(&mut registry, "music", pkg.digest()).unwrap();
        let signed_out = registry.cache_epoch("music", pkg.digest()).unwrap();
        assert_ne!(signed_out, initial);
        assert!(registry.rotate_account("music", pkg.digest(), &key, |_| true).is_err());
        assert!(!has_session(&key));
        limits::remember(&key, prior, "/me", &reply, false);
        assert!(limits::lookup(&key, "/me").is_none());
        assert!(keychain(&key, Credential::Read).unwrap().is_none());
        assert!(registry.retired_accounts().unwrap().is_empty());
        let binding = Binding::new(&registry, "music", pkg.digest()).unwrap();
        assert!(binding.key != key);
        assert_eq!(saved_status(&binding.key, true), Ok(SavedStatus::SignedOut));
        assert!(Client::load(&account, &binding.key).unwrap() == client());
        assert!(read(&binding.key).tokens.is_none());
        check_login(&binding);
        save_session(&binding.key, true, &client(), &grant, &|| true).unwrap();
        limits::remember(&binding.key, revision(&binding.key), "/me", &reply, false);
        assert!(limits::lookup(&binding.key, "/me").is_some());
        binding.configure(Client::new("next".into(), String::new()).unwrap()).unwrap();
        assert!(limits::lookup(&binding.key, "/me").is_none());
        assert_ne!(registry.cache_epoch("music", pkg.digest()).unwrap(), signed_out);
        let key = binding.key;
        assert!(read(&key).tokens.is_none() && read(&key).client.secret.is_none());
        registry.revoke("music").unwrap();
        logout(&key).unwrap();
        assert_eq!(saved_status(&key, true), Ok(SavedStatus::NeedsClient));
        assert!(Client::load(&account, &key).is_err());
    }

    #[test]
    fn personal_client_secret_is_encoded_only_in_token_forms() {
        assert!(Client::new("".into(), String::new()).is_none());
        assert!(Client::new("app".into(), "bad\n".into()).is_none());
        let client = Client::new("app".into(), "test&+".into()).unwrap();
        let body = exchange_form(&client, None, Some("r")).unwrap();
        assert!(body.starts_with("client_id=app&client_secret=test%26%2B&grant_type=refresh_token"));
        let grant = oauth::Grant { code: "code".into(), redirect_uri: "callback".into(), verifier: "v".into() };
        assert!(exchange_form(&client, Some(grant), None).unwrap().contains("&client_secret=test%26%2B&"));
    }

    #[test]
    fn public_client_forms_encode_pkce_and_refresh_without_a_secret() {
        let grant = oauth::Grant {
            code: "a+b".into(),
            redirect_uri: "http://127.0.0.1:8391/callback".into(),
            verifier: "v_2".into(),
        };
        assert_eq!(
            exchange_form(&Client::new("a&b".into(), String::new()).unwrap(), Some(grant), None).unwrap(),
            concat!(
                "client_id=a%26b&grant_type=authorization_code&code=a%2Bb",
                "&redirect_uri=http%3A%2F%2F127%2E0%2E0%2E1%3A8391%2Fcallback&code_verifier=v%5F2"
            )
        );
        assert_eq!(
            exchange_form(&Client::new("app".into(), String::new()).unwrap(), None, Some("r+1")).unwrap(),
            "client_id=app&grant_type=refresh_token&refresh_token=r%2B1"
        );
        assert_eq!(exchange_form(&Client::new("app".into(), String::new()).unwrap(), None, None).unwrap_err(), SIGN_IN);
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
    fn form_posts_encode_fields_and_require_write_access() {
        let post = json!({"method":"POST","path":"/likes","form":{"track-ids":"123&x=+","a":"a b"}});
        assert!(Request::parse(post.clone(), true).is_err());
        assert_eq!(
            Request::parse(post.clone(), false).unwrap().payload(),
            ("application/x-www-form-urlencoded", "a=a%20b&track%2Dids=123%26x%3D%2B".into())
        );
        for (key, value) in
            [("method", json!("GET")), ("method", json!("PUT")), ("body", json!({})), ("form", json!({"a":1}))]
        {
            let mut invalid = post.clone();
            invalid[key] = value;
            assert!(Request::parse(invalid, false).is_err());
        }
    }

    #[test]
    fn disk_cache_requires_an_explicit_cacheable_get() {
        let path = "/catalog/records";
        assert!(!Request::parse(json!({"path":path,"cache_read":true}), true).unwrap().cache_disk);
        assert!(Request::parse(json!({"path":path,"cache_disk":true}), true).is_err());
        let mut request = json!({"path":path,"cache_read":true,"cache_disk":true});
        assert!(Request::parse(request.clone(), true).unwrap().cache_disk);
        request["method"] = "POST".into();
        assert!(Request::parse(request, false).is_err());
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
