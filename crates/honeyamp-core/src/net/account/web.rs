//! User-supplied sign-in fields and tokens issued during a web session.
//! One credential per grant keeps replacement and removal atomic in the system store.

use super::{Binding, Credential, DENIED, Result, SIGN_IN, keychain, limits, lock, plugin_http, remember_session};
use honeyamp_plugins::{
    broker::{WebAccess, WebOperation},
    manifest::SessionField,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

const INVALID: &str = "Invalid sign-in details.";
const FULL: &str = "The session is too large for the credential store.";
// Keep each serialized entry within the Windows Credential Manager limit.
const MAX_SESSION: usize = 2560;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    form: BTreeMap<String, String>,
    tokens: BTreeMap<String, Token>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Token {
    host: String,
    value: String,
}

impl Session {
    fn new(fields: &[SessionField], mut values: BTreeMap<String, String>) -> Result<Self> {
        if values.keys().any(|key| !fields.iter().any(|field| field.key == *key)) {
            return Err(INVALID.into());
        }
        values.retain(|_, value| !value.is_empty());
        if values.values().any(|value| value.trim().is_empty() || value.chars().any(char::is_control))
            || fields.iter().any(|field| !field.optional && !values.contains_key(&field.key))
        {
            return Err(INVALID.into());
        }
        Ok(Self { form: values, tokens: BTreeMap::new() })
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|_| INVALID)?;
        if bytes.len() > MAX_SESSION || self.tokens.len() > 8 {
            return Err(FULL.into());
        }
        Ok(bytes)
    }

    fn for_host(self, fields: &[SessionField], host: &str) -> BTreeMap<String, String> {
        let mut values = self.form;
        values.retain(|key, _| fields.iter().any(|f| f.key == *key && f.host == host));
        for (key, token) in self.tokens {
            if token.host == host && fields.iter().all(|f| f.key != key) {
                values.insert(key, token.value);
            }
        }
        values
    }
}

#[test]
fn substitution_obeys_each_field_and_issued_token_destination() {
    let fields = [SessionField {
        key: "session".into(),
        label: "Session cookie".into(),
        host: "login.example.org".into(),
        optional: false,
    }];
    let session = || {
        let form = BTreeMap::from([("session".into(), "login-only".into())]);
        let mut session = Session::new(&fields, form).unwrap();
        let token = Token { host: "api.example.org".into(), value: "api-only".into() };
        session.tokens.insert("access".into(), token);
        session
    };
    assert_eq!(session().for_host(&fields, "login.example.org"), session().form);
    let access = BTreeMap::from([("access".into(), "api-only".into())]);
    assert_eq!(session().for_host(&fields, "api.example.org"), access);
    assert!(session().for_host(&fields, "sub.api.example.org").is_empty());
    assert!(session().for_host(&fields, "other.example.org").is_empty());
}

fn read(key: &str) -> Result<Option<Session>> {
    let saved = keychain(key, Credential::Read)?;
    let session = saved.map(|bytes| serde_json::from_slice::<Session>(&bytes).map_err(|_| INVALID)).transpose()?;
    remember_session(key, session.is_some());
    Ok(session)
}

impl Binding<'_> {
    /// Called only from the player's sign-in form after the user confirms.
    pub fn save_web(&self, values: BTreeMap<String, String>) -> Result<()> {
        let installed = self.registry.get(self.id).map_err(|_| DENIED)?;
        if !installed.enabled || installed.digest != self.digest {
            return Err(DENIED.into());
        }
        let fields = installed.manifest.session_fields().ok_or(DENIED)?;
        let bytes = Session::new(fields, values)?.encode()?;
        let lock = lock(&self.key);
        let _guard = lock.lock().map_err(|_| DENIED)?;
        self.replace(|| {
            keychain(&self.key, Credential::Write(bytes))?;
            if !self.current() {
                let _ = keychain(&self.key, Credential::Delete);
                return Err(DENIED.into());
            }
            Ok(())
        })?;
        limits::changed(&self.key);
        remember_session(&self.key, true);
        Ok(())
    }
}

/// Read only on a worker thread. The UI should not turn a locked keyring into
/// a signed-out state.
pub fn saved(key: &str) -> Result<bool> {
    let lock = lock(key);
    let _guard = lock.lock().map_err(|_| DENIED)?;
    Ok(read(key)?.is_some())
}

fn with_session<T>(
    access: &WebAccess<'_>,
    allowed: &dyn Fn() -> bool,
    operation: impl FnOnce(&str, Option<Session>) -> Result<T>,
) -> Result<T> {
    let key = access.session_key().ok_or(SIGN_IN)?;
    let lock = lock(key);
    let _guard = lock.lock().map_err(|_| DENIED)?;
    if !allowed() {
        return Err(DENIED.into());
    }
    let session = read(key)?;
    if !allowed() {
        return Err(DENIED.into());
    }
    operation(key, session)
}

/// The broker checks every grant before entry and discards late results.
/// Never hold the credential lock while performing a network request.
pub fn call(
    access: &WebAccess<'_>,
    op: WebOperation,
    end: Instant,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
) -> Result<Value> {
    let allowed = || Instant::now() < end && active() && access.current();
    if !allowed() {
        return Err(DENIED.into());
    }
    let server = server.filter(|s| s.plugin() == access.manifest.id);
    let result = match op {
        WebOperation::ProbeAudio { url } => {
            let seekable = plugin_http::probe_audio(access.manifest, &url, end, allowed, server)
                .map_err(|_| "Could not check audio seeking.")?;
            // Echo only the requested URL, never a redirect destination. This
            // keeps temporary playback links out of the guest's resume state.
            Ok(json!({"url":url,"seekable":seekable}))
        }
        WebOperation::Request { host, params } => {
            let fields = || {
                with_session(access, &allowed, |_, session| {
                    Ok(session.ok_or(SIGN_IN)?.for_host(access.manifest.session_fields().ok_or(DENIED)?, &host))
                })
            };
            plugin_http::send_web(&host, params, fields, end, allowed, server)
        }
        other => with_session(access, &allowed, |address, session| {
            if matches!(other, WebOperation::Status) {
                let mut keys = session.iter().flat_map(|s| s.form.keys().chain(s.tokens.keys())).collect::<Vec<_>>();
                keys.sort_unstable();
                return Ok(json!({"signed_in":session.is_some(),"keys":keys}));
            }
            let mut session = session.ok_or(SIGN_IN)?;
            match other {
                WebOperation::Read { key } => {
                    let value = session.form.get(&key).or_else(|| session.tokens.get(&key).map(|t| &t.value));
                    return Ok(json!({"value":value}));
                }
                WebOperation::Set { key, host, value } => {
                    session.tokens.insert(key, Token { host, value });
                }
                WebOperation::Remove { key } => {
                    if session.tokens.remove(&key).is_none() {
                        return Ok(Value::Null);
                    }
                }
                _ => return Err(DENIED.into()),
            }
            let bytes = session.encode()?;
            if !allowed() {
                return Err(DENIED.into());
            }
            keychain(address, Credential::Write(bytes))?;
            Ok(Value::Null)
        }),
    };
    if allowed() { result } else { Err(DENIED.into()) }
}
