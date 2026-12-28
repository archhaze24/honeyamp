//! User-supplied sign-in fields and tokens issued during a web session.
//! One credential per grant keeps replacement and removal atomic in the system store.

use super::{
    Binding, Credential, DENIED, Result, SIGN_IN, access_error, keychain, lock, plugin_http, remember_session,
};
use honeyamp_plugins::{
    broker::{WebAccess, WebOperation},
    manifest::SessionField,
};
use plugin_http::{AudioProbe, ProbeError};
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

fn read(key: &str, deadline: Option<Instant>) -> Result<Option<Session>> {
    let saved = keychain(key, deadline.map_or(Credential::Read, Credential::ReadForRequest))?;
    let session = saved.map(|bytes| serde_json::from_slice::<Session>(&bytes).map_err(|_| INVALID)).transpose()?;
    remember_session(key, session.is_some());
    Ok(session)
}

impl Binding<'_> {
    /// Called only from the player's sign-in form after the user confirms.
    pub fn save_web(&self, values: BTreeMap<String, String>) -> Result<()> {
        let installed = self.registry.get(self.id).map_err(access_error)?;
        if !installed.enabled || installed.digest != self.digest {
            return Err(DENIED.into());
        }
        let fields = installed.manifest.session_fields().ok_or(DENIED)?;
        let bytes = Session::new(fields, values)?.encode()?;
        let lock = lock(&self.key);
        let _guard = lock.lock();
        self.replace(|| {
            keychain(&self.key, Credential::Write(bytes))?;
            if !self.current() {
                let _ = keychain(&self.key, Credential::Delete);
                return Err(DENIED.into());
            }
            Ok(())
        })?;
        remember_session(&self.key, true);
        Ok(())
    }
}

/// Read only on a worker thread. The UI should not turn a locked keyring into
/// a signed-out state.
pub fn saved(key: &str) -> Result<bool> {
    let lock = lock(key);
    let _guard = lock.lock();
    Ok(read(key, None)?.is_some())
}

fn with_session<T>(
    access: &WebAccess<'_>,
    end: Instant,
    allowed: &dyn Fn() -> bool,
    operation: impl FnOnce(&str, Option<Session>) -> Result<T>,
) -> Result<T> {
    let key = access.session_key().ok_or(SIGN_IN)?;
    let lock = lock(key);
    let _guard = lock.try_lock_until(end).ok_or(DENIED)?;
    if !allowed() {
        return Err(DENIED.into());
    }
    let session = read(key, Some(end))?;
    if !allowed() {
        return Err(DENIED.into());
    }
    operation(key, session)
}

fn probe_reply(url: &str, result: std::result::Result<AudioProbe, ProbeError>) -> Result<Value> {
    let outcome = result.map_err(|error| match error {
        ProbeError::Http(status @ 400..=599) => format!("audio_http_{status}"),
        ProbeError::Framing(reason) => reason.code().into(),
        ProbeError::RedirectDenied => "audio_redirect_denied".into(),
        ProbeError::InvalidRedirect => "audio_redirect_invalid".into(),
        ProbeError::Timeout => "audio_timeout".into(),
        ProbeError::Network => "audio_network".into(),
        ProbeError::Denied | ProbeError::Http(_) | ProbeError::Other => "Could not check audio seeking.".into(),
    })?;
    let reason = match outcome {
        AudioProbe::Seekable => None,
        AudioProbe::RangeIgnored => Some("range_ignored"),
        AudioProbe::NoStrongEtag => Some("no_strong_etag"),
    };
    // Echo only the requested URL so temporary links can stay out of resume state.
    let mut reply = json!({"url":url,"seekable":reason.is_none()});
    if let Some(reason) = reason {
        reply["reason"] = json!(reason);
    }
    Ok(reply)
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
            probe_reply(&url, plugin_http::probe_audio(access.manifest, &url, end, allowed, server))
        }
        WebOperation::Request { host, params } => {
            let fields = || {
                with_session(access, end, &allowed, |_, session| {
                    Ok(session.ok_or(SIGN_IN)?.for_host(access.manifest.session_fields().ok_or(DENIED)?, &host))
                })
            };
            plugin_http::send_web(&host, params, fields, end, allowed, server)
        }
        other => with_session(access, end, &allowed, |address, session| {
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

#[test]
fn audio_probe_resumes_wasm_with_only_the_requested_url_or_a_safe_failure() {
    use crate::net::stream::Framing;
    use honeyamp_plugins::{Host, Manifest, Package, Registry};

    const URL: &str = "https://music.example.org/song?query=private";
    const FAILED: &str = "Could not check audio seeking.";
    struct Probe(Result<Value>);

    impl Host for Probe {
        fn web_request(&mut self, access: &WebAccess<'_>, op: WebOperation) -> Result<Value> {
            assert!(access.current());
            assert!(matches!(op, WebOperation::ProbeAudio { url } if url == URL));
            self.0.clone()
        }

        fn call(&mut self, _: &str, _: Value) -> Result<Value> {
            panic!("unexpected host method")
        }
    }

    let manifest = json!({
        "id":"music","api":1,"name":"Music","version":"1.0.0","runtime":"wasm",
        "permissions":[{"network":"music.example.org"}],
        "provides":{"honeyamp.music-source":"1.0.0","honeyamp.playback":"1.0.0"}
    });
    let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    // Echo params as the result on both "invoke" and "resume", which have equal lengths.
    let prefix = r#"{"result":"#;
    let wasm = wat::parse_str(format!(
        r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) {prefix:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const {size})
            (func (export "honeyamp_call") (param $ptr i32) (param $len i32) (result i64)
                local.get $len i32.const {skip} i32.sub local.set $len
                local.get $ptr local.get $ptr i32.const {skip} i32.add local.get $len memory.copy
                local.get $ptr local.get $len i32.add i64.extend_i32_u))"#,
        size = prefix.len(),
        skip = r#"{"api":1,"method":"invoke","params":"#.len(),
    ))
    .unwrap();
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    let package = Package::build(&manifest, &wasm).unwrap();
    db.install_reviewed(&package, "local", None, true).unwrap();
    let invoke = |url, on_error, reply| {
        let effect = json!({"$call":{"method":"http.probe_audio","params":{"url":url},"state":7,"on_error":on_error}});
        db.invoke("music", "invoke", effect, &mut Probe(reply))
    };
    for (outcome, result) in [
        (AudioProbe::Seekable, json!({"url":URL,"seekable":true})),
        (AudioProbe::RangeIgnored, json!({"url":URL,"seekable":false,"reason":"range_ignored"})),
        (AudioProbe::NoStrongEtag, json!({"url":URL,"seekable":false,"reason":"no_strong_etag"})),
    ] {
        assert_eq!(invoke(URL, true, probe_reply(URL, Ok(outcome))).unwrap(), json!({"state":7,"result":result}));
    }
    for (failure, code) in [
        (ProbeError::Http(403), "audio_http_403"),
        (ProbeError::Http(429), "audio_http_429"),
        (ProbeError::Http(503), "audio_http_503"),
        (ProbeError::Http(900), "host_error"),
        (ProbeError::Framing(Framing::Status), "audio_range_status"),
        (ProbeError::Framing(Framing::FullRange), "audio_200_content_range"),
        (ProbeError::Framing(Framing::FullEncoding), "audio_200_encoding"),
        (ProbeError::Framing(Framing::FullTransfer), "audio_200_transfer"),
        (ProbeError::Framing(Framing::FullConflict), "audio_200_transfer_length"),
        (ProbeError::Framing(Framing::FullLength), "audio_200_length"),
        (ProbeError::Framing(Framing::RangeEncoding), "audio_206_encoding"),
        (ProbeError::Framing(Framing::RangeTransfer), "audio_206_transfer"),
        (ProbeError::Framing(Framing::MissingRange), "audio_206_no_range"),
        (ProbeError::Framing(Framing::InvalidTotal), "audio_206_total"),
        (ProbeError::Framing(Framing::Bounds), "audio_206_bounds"),
        (ProbeError::Framing(Framing::MissingLength), "audio_206_no_length"),
        (ProbeError::Framing(Framing::RangeLength), "audio_206_length"),
        (ProbeError::Framing(Framing::Etag), "audio_206_etag"),
        (ProbeError::Framing(Framing::ShortBody), "audio_206_short_body"),
        (ProbeError::Framing(Framing::LongBody), "audio_206_long_body"),
        (ProbeError::Framing(Framing::DuplicateLength), "audio_duplicate_length"),
        (ProbeError::Framing(Framing::DuplicateRange), "audio_duplicate_range"),
        (ProbeError::Framing(Framing::DuplicateEncoding), "audio_duplicate_encoding"),
        (ProbeError::Framing(Framing::DuplicateTransfer), "audio_duplicate_transfer"),
        (ProbeError::Framing(Framing::DuplicateEtag), "audio_duplicate_etag"),
        (ProbeError::RedirectDenied, "audio_redirect_denied"),
        (ProbeError::InvalidRedirect, "audio_redirect_invalid"),
        (ProbeError::Timeout, "audio_timeout"),
        (ProbeError::Network, "audio_network"),
        (ProbeError::Other, "host_error"),
        (ProbeError::Denied, "host_error"),
    ] {
        let resume = invoke(URL, true, probe_reply(URL, Err(failure))).unwrap();
        assert_eq!(resume, json!({"state":7,"error":{"code":code,"message":FAILED}}));
    }
    assert_eq!(invoke(URL, false, probe_reply(URL, Err(ProbeError::Http(403)))).unwrap_err(), FAILED);
    for message in [
        URL,
        "audio_http_403?private",
        "audio_206_length?private",
        "audio_200_unrecognized",
        "audio_duplicate_token",
        "audio_network private",
        "private account details",
    ] {
        let resume = invoke(URL, true, Err(message.into())).unwrap();
        assert_eq!(resume, json!({"state":7,"error":{"code":"host_error","message":FAILED}}));
        assert_eq!(invoke(URL, false, Err(message.into())).unwrap_err(), FAILED);
    }
    let denied = "Network access denied.";
    let resume = invoke(URL, true, Err(denied.into())).unwrap();
    assert_eq!(resume, json!({"state":7,"error":{"code":"network_disabled","message":denied}}));
    let denied = invoke("https://denied.example.org/track", true, Ok(Value::Null));
    assert_eq!(denied.unwrap_err(), "plugin permission denied");
}
