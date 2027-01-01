//! Effect requests go through the broker, never directly from one guest to another.

use std::{
    cell::OnceCell,
    io::Write,
    time::{Duration, Instant},
};

mod offline;
mod web;
pub use web::{WebAccess, WebOperation};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::manifest::EventTopic;
use crate::{
    MAX_MESSAGE, Manifest, Package, Permission, Registry, Runtime, interfaces::Resolution, native, registry::Error,
    source, wasm,
};

const ACCOUNT_CHANGED: &str = "account approval changed";

/// The host stopped reading a successful HTTP response at its byte limit.
pub const RESPONSE_TOO_LARGE: &str = "HTTPS response too large";

/// The host implements only the public operations allowed below. It checks
/// global settings (including offline mode) immediately before each effect.
pub trait Host {
    fn account_active(&self, _key: &str) -> bool {
        false
    }

    fn locale(&self) -> Option<&str> {
        None
    }

    fn http_get(&mut self, _plugin: &str, params: Value) -> Result<Value, String> {
        self.call("http.get", params)
    }

    fn web_request(&mut self, _access: &WebAccess<'_>, _operation: WebOperation) -> Result<Value, String> {
        Err("web access unavailable".into())
    }

    fn account_request(
        &mut self,
        _account: &crate::manifest::Account,
        _key: &str,
        _params: Value,
        _current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        Err("account access unavailable".into())
    }

    fn cancelled(&self) -> bool {
        false
    }

    fn deadline(&self) -> Option<Instant> {
        None
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Reply {
    Result(Value),
    Error(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Effect {
    method: String,
    #[serde(default)]
    interface: Option<String>,
    params: Value,
    #[serde(default)]
    state: Value,
    #[serde(default)]
    on_error: bool,
}

fn operation_error(message: &str) -> Value {
    let code = match message {
        "the playlist has changed since it was opened" | "invalid plugin: storage revision changed" => "stale_revision",
        "playlist no longer exists" => "not_found",
        "invalid plugin: storage quota exceeded" | "The session is too large for the credential store." => {
            "quota_exceeded"
        }
        "Network access denied." => "network_disabled",
        RESPONSE_TOO_LARGE => "response_too_large",
        "Sign in to this music service." => "sign_in_required",
        "Credential store timed out." | "System credential storage unavailable." => "credential_store_unavailable",
        text if [
            "Could not read the plugin session.",
            "Could not save the plugin session.",
            "Could not remove the plugin session.",
        ]
        .iter()
        .any(|prefix| text.starts_with(prefix)) =>
        {
            "credential_store_unavailable"
        }
        _ => "host_error",
    };
    let message = if message.starts_with("plugin database:") { "Plugin storage unavailable." } else { message };
    json!({"code":code,"message":message})
}

fn executable(package: &Package) -> Result<tempfile::TempPath, String> {
    let executable = package.native_executable()?;
    let mut file = tempfile::Builder::new()
        .prefix("honeyamp-")
        .suffix(std::env::consts::EXE_SUFFIX)
        .tempfile()
        .map_err(|e| e.to_string())?;
    file.write_all(executable).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file().set_permissions(std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    Ok(file.into_temp_path())
}

fn run(
    package: &Package,
    request: &[u8],
    deadline: Option<Instant>,
    code: Option<&wasm::ModuleCache>,
    compiled: &mut Option<wasm::Program>,
) -> Result<Vec<u8>, String> {
    match package.manifest().runtime {
        Runtime::Wasm => {
            let program = match compiled {
                Some(program) => program,
                None => compiled.insert(match code {
                    Some(code) => code.program(package)?,
                    None => wasm::compile(package.payload())?,
                }),
            };
            program.invoke(request)
        }
        Runtime::Native => {
            let path = executable(package)?;
            let max = Duration::from_secs(5);
            let timeout = deadline.map_or(max, |end| end.saturating_duration_since(Instant::now()).min(max));
            if timeout.is_zero() {
                return Err("plugin deadline exceeded".into());
            }
            native::invoke(&path, request, timeout)
        }
    }
}

/// The broker and the player must interpret the requested topic identically.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReadEvents {
    pub topic: EventTopic,
    pub after: u64,
}

fn permission(method: &str, params: &Value) -> Result<Permission, String> {
    Ok(match method {
        "input.key" | "input.text" => Permission::Input,
        "playback.command" => Permission::PlaybackControl,
        "player.state" | "queue.list" => Permission::PlayerRead,
        "events.read" => ReadEvents::deserialize(params).map_err(|e| e.to_string())?.topic.read_permission(),
        "library.tracks" | "library.albums" => Permission::LibraryRead,
        "history.read" | "history.counts" => Permission::HistoryRead,
        "playlists.get" | "playlists.list" | "playlists.rule" => Permission::PlaylistRead,
        "playlists.create"
        | "playlists.stage"
        | "playlists.rename"
        | "playlists.replace"
        | "playlists.splice"
        | "playlists.set_cover"
        | "playlists.delete" => Permission::PlaylistWrite,
        "playback.pause" | "playback.play" | "playback.next" | "playback.previous" | "playback.toggle" => {
            Permission::PlaybackControl
        }
        "http.get" | "http.blob" => {
            Permission::Network(params["host"].as_str().ok_or("missing network host")?.to_owned())
        }
        _ => return Err("unknown host method".into()),
    })
}

#[test]
fn event_history_checks_only_the_requested_topic_and_rejects_unknown_topics() {
    let read = |params| permission("events.read", &params);
    assert_eq!(read(json!({"after":7})), Ok(Permission::PlayerRead));
    assert_eq!(read(json!({"topic":"player"})), Ok(Permission::PlayerRead));
    assert_eq!(read(json!({"topic":"library"})), Ok(Permission::LibraryRead));
    assert_eq!(read(json!({"topic":"playlists","after":0})), Ok(Permission::PlaylistRead));
    for bad in [json!({"topic":"focus"}), json!({"topic":null}), json!({"after":-1}), json!({"topics":[]})] {
        assert!(read(bad).is_err());
    }
}

#[test]
fn account_prompts_distinguish_store_errors_from_a_missing_session() {
    for message in [
        "Credential store timed out.",
        "System credential storage unavailable.",
        "Could not read the plugin session. Check access to the system credential store.",
        "Could not save the plugin session. Check that Secret Service is running and the keyring is unlocked.",
        "Could not remove the plugin session.",
    ] {
        assert_eq!(operation_error(message)["code"], "credential_store_unavailable");
    }
    assert_eq!(operation_error("Sign in to this music service.")["code"], "sign_in_required");
    assert_eq!(operation_error("Could not save playlist.")["code"], "host_error");
    assert_eq!(operation_error("Network access denied.")["code"], "network_disabled");
    assert_eq!(operation_error("HTTPS response too large")["code"], "response_too_large");
    assert_eq!(operation_error("failed to read HTTPS response")["code"], "host_error");
    assert_eq!(operation_error("The session is too large for the credential store.")["code"], "quota_exceeded");
}

#[test]
fn audio_probe_codes_are_scoped_to_the_probe_and_exact_http_errors() {
    for code in ["audio_http_400", "audio_http_403", "audio_http_599", "audio_network"] {
        assert_eq!(web::probe_error(code).0, code);
        assert_eq!(operation_error(code)["code"], "host_error");
    }
    for invalid in ["audio_http_399", "audio_http_600", "audio_http_0403", "audio_http_403?private", "audio_http_4xx"] {
        assert_eq!(web::probe_error(invalid), ("host_error", "Could not check audio seeking."));
    }
}

#[test]
fn setting_a_playlist_cover_requires_write_access() {
    assert_eq!(permission("playlists.set_cover", &json!({})), Ok(Permission::PlaylistWrite));
}

#[test]
fn rule_effects_require_playlist_access() {
    assert_eq!(permission("playlists.rule", &json!({})), Ok(Permission::PlaylistRead));
    assert_eq!(permission("playlists.stage", &json!({})), Ok(Permission::PlaylistWrite));
    assert_eq!(operation_error("playlist no longer exists")["code"], "not_found");
}

fn provides_v1(manifest: &Manifest, interface: &str) -> bool {
    manifest.provides.get(interface).is_some_and(|v| v.major == 1 && v.pre.is_empty())
}

// A raw reply can contain a signed URL. Only typed host calls may route
// these interfaces, even when both packages have user approval.
fn public_route(interface: &str) -> Result<(), String> {
    if interface == source::SOURCE || source::follows_stream(interface) {
        return Err("reserved music interface".into());
    }
    Ok(())
}

fn interface_request(interface: &str, method: &str, params: Value) -> Result<Value, String> {
    if !params.is_object() || method.is_empty() || method.len() > 128 {
        return Err("invalid plugin interface call".into());
    }
    Ok(json!({"interface":interface,"method":method,"params":params}))
}

/// Run a trusted, statically linked provider in this process. The caller grants
/// access to the provider and enforces cancellation and user consent through the host.
pub fn invoke_linked(
    manifest: &Manifest,
    invoke: fn(&[u8]) -> Vec<u8>,
    interface: &str,
    method: &str,
    params: Value,
    host: &mut dyn Host,
) -> Result<Value, String> {
    manifest.validate()?;
    if !manifest.requires.is_empty()
        || !manifest.settings.is_empty()
        || manifest.permissions.contains(&Permission::NativeCode)
    {
        return Err("unsupported linked plugin manifest".into());
    }
    if !provides_v1(manifest, interface) {
        return Err("unsupported plugin interface".into());
    }
    let request = interface_request(interface, method, params)?;
    Session::new(host).call(Guest::Linked { manifest, invoke }, "interface.call", request)
}

#[derive(Clone, Copy)]
enum Guest<'a> {
    Installed { registry: &'a Registry, routes: &'a Resolution, package: &'a Package, epoch: Option<u64> },
    Linked { manifest: &'a Manifest, invoke: fn(&[u8]) -> Vec<u8> },
}

struct Session<'a> {
    process: Option<&'a mut native::Process>,
    resident_manifest: Option<&'a OnceCell<Vec<u8>>>,
    selected: Option<(&'a str, &'a str)>,
    host: &'a mut dyn Host,
    remaining: usize,
    chain: Vec<(String, [u8; 32], Option<u64>)>,
}

impl<'a> Session<'a> {
    fn new(host: &'a mut dyn Host) -> Self {
        Self { selected: None, host, remaining: 16, chain: Vec::new(), process: None, resident_manifest: None }
    }

    fn call(&mut self, guest: Guest<'_>, method: &str, params: Value) -> Result<Value, String> {
        if self.chain.len() >= 8 || !params.is_object() || method.is_empty() || method.len() > 128 {
            return Err("invalid or excessively nested plugin call".into());
        }
        let depth = match guest {
            Guest::Installed { package, epoch, .. } => {
                self.chain.push((package.manifest().id.clone(), package.digest(), epoch));
                self.chain.len()
            }
            Guest::Linked { .. } => 1,
        };
        // A nested provider gets its own program and drops it when it returns.
        let mut compiled = None;
        let mut request = json!({"api":1,"method":method,"params":params});
        loop {
            self.remaining = self.remaining.checked_sub(1).ok_or("plugin call budget exceeded")?;
            self.check(guest, None)?;
            let bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
            if bytes.len() > MAX_MESSAGE {
                return Err("plugin input too large".into());
            }
            let reply = match (guest, self.process.as_deref_mut()) {
                (Guest::Installed { .. }, Some(process)) if depth == 1 => {
                    let max = Duration::from_secs(5);
                    let timeout =
                        self.host.deadline().map_or(max, |end| end.saturating_duration_since(Instant::now()).min(max));
                    process.exchange(&bytes, timeout, || self.host.cancelled())?
                }
                (Guest::Installed { registry, package, .. }, _) => {
                    let code = if depth == 1 { registry.module_cache() } else { None };
                    run(package, &bytes, self.host.deadline(), code, &mut compiled)?
                }
                (Guest::Linked { invoke, .. }, _) => invoke(&bytes),
            };
            self.check(guest, None)?;
            if reply.len() > MAX_MESSAGE {
                return Err("plugin output too large".into());
            }
            let value = match serde_json::from_slice::<Reply>(&reply).map_err(|e| e.to_string())? {
                Reply::Error(message) => return Err(message),
                Reply::Result(value) => value,
            };
            let Some(call) = value.get("$call") else {
                if matches!(guest, Guest::Installed { .. }) {
                    self.chain.pop();
                }
                return Ok(value);
            };
            let Effect { method, params, interface, state, on_error } =
                serde_json::from_value(call.clone()).map_err(|e| e.to_string())?;
            if !params.is_object() {
                return Err("expected an object".into());
            }
            // Reserve one resume for each suspended caller before allowing side effects.
            if self.remaining < depth + usize::from(interface.is_some()) {
                return Err("plugin call budget exceeded".into());
            }
            // Only operation errors may reach a continuation. Authorization, routing
            // and execution limits always terminate the call.
            let probe = interface.is_none() && method == "http.probe_audio";
            let result = if let Some(interface) = interface {
                public_route(&interface)?;
                let Guest::Installed { registry, routes, package, .. } = guest else {
                    return Err("no authorized interface provider".into());
                };
                let target =
                    routes.provider(&package.manifest().id, &interface).ok_or("no authorized interface provider")?;
                self.check(guest, Some(&Permission::Interface(interface.clone())))?;
                let provider = registry.authorized(target).map_err(|e| e.to_string())?;
                let epoch = registry.account_epoch(&provider)?;
                let next = Guest::Installed { registry, routes, package: &provider, epoch };
                Ok(self.call(next, "interface.call", interface_request(&interface, &method, params)?)?)
            } else if matches!(method.as_str(), "playlists.rule" | "playlists.stage") {
                if depth != 1 || !matches!(self.selected, Some(("honeyamp.playlist-rules", _))) {
                    return Err("playlist rules cannot be delegated".into());
                }
                self.check(guest, Some(&permission(&method, &params)?))?;
                self.host.call(&method, params)
            } else if matches!(
                method.as_str(),
                "http.request"
                    | "http.probe_audio"
                    | "secrets.status"
                    | "secrets.get"
                    | "secrets.set"
                    | "secrets.remove"
            ) {
                let (access, operation) = self.web_operation(guest, depth, &method, params)?;
                let result = self.host.web_request(&access, operation);
                if !access.current() {
                    return Err(ACCOUNT_CHANGED.into());
                }
                result
            } else if method == "account.request" {
                let Guest::Installed { registry, package, epoch: Some(epoch), .. } = guest else {
                    return Err("account unavailable".into());
                };
                if depth != 1 {
                    return Err("account access cannot be delegated".into());
                }
                let account = package.manifest().account.as_ref().ok_or("account unavailable")?;
                self.check(guest, Some(&Permission::Network(account.api_host.clone())))?;
                let address = || registry.account_key_at(&package.manifest().id, package.digest(), Some(epoch));
                let key = address().map_err(|_| ACCOUNT_CHANGED)?;
                let current = || address().is_ok_and(|k| k == key);
                let reply = self.host.account_request(account, &key, params, &current);
                if !current() {
                    return Err(ACCOUNT_CHANGED.into());
                }
                reply
            } else if matches!(method.as_str(), "storage.get" | "storage.set" | "storage.remove" | "storage.list") {
                let Guest::Installed { registry, package, epoch, .. } = guest else {
                    return Err("storage unavailable".into());
                };
                match registry.storage(&package.manifest().id, package.digest(), epoch, &method, params) {
                    Err(Error::Disabled) => return Err("plugin permission denied".into()),
                    Err(Error::Changed) => return Err(ACCOUNT_CHANGED.into()),
                    reply => reply.map_err(|e| e.to_string()),
                }
            } else if method == "settings.get" {
                if params != json!({}) {
                    return Err("settings.get takes no parameters".into());
                }
                let Guest::Installed { registry, package, .. } = guest else {
                    return Err("plugin settings unavailable".into());
                };
                Ok(json!(registry.plugin_settings(package).map_err(call_error)?))
            } else {
                self.check(guest, Some(&permission(&method, &params)?))?;
                if depth == 1
                    && method == "http.get"
                    && let Guest::Installed { package, .. } = guest
                {
                    self.host.http_get(&package.manifest().id, params)
                } else {
                    self.host.call(&method, params)
                }
            };
            let params = match result {
                Ok(value) => json!({"state":state,"result":value}),
                Err(message) if probe => {
                    let (code, message) = web::probe_error(&message);
                    if !on_error {
                        return Err(message.into());
                    }
                    json!({"state":state,"error":{"code":code,"message":message}})
                }
                Err(message) if on_error => json!({"state":state,"error":operation_error(&message)}),
                Err(message) => return Err(message),
            };
            request = json!({"api":1,"method":"resume","params":params});
        }
    }

    // A provider cannot lend its own privileges to a less privileged caller.
    fn check(&self, guest: Guest<'_>, required: Option<&Permission>) -> Result<(), String> {
        if self.host.cancelled() {
            return Err("plugin action cancelled".into());
        }
        if self.host.deadline().is_some_and(|end| Instant::now() >= end) {
            return Err("plugin deadline exceeded".into());
        }
        let (registry, original) = match guest {
            Guest::Installed { registry, routes, .. } => (registry, routes),
            Guest::Linked { manifest, .. } => {
                if required.is_some_and(|p| !manifest.permissions.contains(p)) {
                    return Err("plugin permission denied".into());
                }
                return Ok(());
            }
        };
        if let Some((interface, provider)) = self.selected
            && registry.selections().map_err(|e| e.to_string())?.get(interface).map(String::as_str) != Some(provider)
        {
            return Err("plugin selection changed".into());
        }
        // Only a direct call with no dependencies can use the resident's
        // checked manifest. Nested providers still need the entire chain.
        if self.chain.len() == 1
            && let Some(verified) = self.resident_manifest
            && let Guest::Installed { package, epoch, .. } = guest
            && package.manifest().requires.is_empty()
        {
            let session = registry.resident_session(package, verified).map_err(call_error)?;
            if required.is_some_and(|p| !package.manifest().permissions.contains(p)) {
                return Err("plugin permission denied".into());
            }
            if epoch != session {
                return Err(ACCOUNT_CHANGED.into());
            }
            return Ok(());
        }
        let mut routes = None;
        for (id, digest, epoch) in &self.chain {
            let current = registry.get(id).map_err(|e| e.to_string())?;
            if !current.enabled
                || current.digest != *digest
                || required.is_some_and(|p| !current.manifest.permissions.contains(p))
            {
                return Err("plugin permission denied".into());
            }
            if epoch.is_some_and(|expected| current.session != Some(expected)) {
                return Err(ACCOUNT_CHANGED.into());
            }
            if !current.manifest.requires.is_empty() {
                let active = match &routes {
                    Some(active) => active,
                    None => routes.insert(registry.resolution().map_err(|e| e.to_string())?),
                };
                for interface in current.manifest.requires.keys() {
                    if active.provider(id, interface) != original.provider(id, interface) {
                        return Err("plugin dependency changed".into());
                    }
                }
            }
        }
        Ok(())
    }
}

fn call_error(error: Error) -> String {
    match error {
        Error::Disabled => "plugin permission denied".into(),
        other => other.to_string(),
    }
}

/// A resident action keeps its executable and original grants across bounded turns.
/// Drop the child before removing its executable on Windows.
pub struct Resident<'a> {
    process: native::Process,
    verified: OnceCell<Vec<u8>>,
    path: Option<tempfile::TempPath>,
    package: Package,
    registry: &'a Registry,
    epoch: Option<u64>,
    routes: Resolution,
    action: String,
    started: bool,
}

impl Resident<'_> {
    /// A native process can keep account state between ticks. Only a fresh process
    /// may continue after the same approved package changes sessions.
    pub fn session_changed(&self) -> bool {
        let Some(epoch) = self.epoch else { return false };
        let id = &self.package.manifest().id;
        let digest = self.package.digest();
        match self.registry.session_epoch(id, digest) {
            Ok(current) => current != epoch,
            Err(Error::Disabled) => self.registry.account_key(id, digest).is_ok(),
            Err(_) => false,
        }
    }

    pub fn take_frame(&mut self) -> Option<Vec<u8>> {
        self.process.frame.lock().ok()?.take()
    }

    /// Stop the child even if a host request is still waiting for a response.
    pub fn watch_cancel(&mut self, stop: std::sync::Arc<native::ActionStop>) -> Result<(), String> {
        let path = self.path.take().ok_or("already watching cancellation")?;
        self.process.watch_cancel(stop, path)
    }

    pub fn step(&mut self, context: Value, host: &mut dyn Host) -> Result<Value, String> {
        let method = if self.started { "action.tick" } else { "action.run" };
        self.started = true;
        let mut session = Session::new(host);
        session.process = Some(&mut self.process);
        session.resident_manifest = Some(&self.verified);
        session.call(
            Guest::Installed {
                registry: self.registry,
                routes: &self.routes,
                package: &self.package,
                epoch: self.epoch,
            },
            method,
            json!({"action": self.action, "context":context}),
        )
    }
}

enum RadioCall<'a> {
    Next(&'a str),
    Start { track_id: &'a str, skip_seed: bool },
}

fn supports_track_radio(m: &Manifest) -> bool {
    provides_v1(m, source::SOURCE)
        && m.provides[source::SOURCE].minor >= 3
        && provides_v1(m, source::PLAYBACK)
        && provides_v1(m, source::RADIO)
        && m.provides[source::RADIO].minor >= 1
        && m.permissions.iter().any(|p| matches!(p, Permission::Network(_)))
}

impl Registry {
    fn account_epoch(&self, package: &Package) -> Result<Option<u64>, String> {
        let manifest = package.manifest();
        if !manifest.has_account() {
            return Ok(None);
        }
        self.session_epoch(&manifest.id, package.digest()).map(Some).map_err(|e| e.to_string())
    }

    pub fn resident(&self, id: &str, digest: [u8; 32], action: &str) -> Result<Resident<'_>, String> {
        let session = self.session_epoch(id, digest).map_err(|e| e.to_string())?;
        self.resident_at(id, digest, session, action)
    }

    /// The caller can queue a selection before the worker gets a turn.
    pub fn resident_at(&self, id: &str, digest: [u8; 32], session: u64, action: &str) -> Result<Resident<'_>, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        use crate::manifest::ActionMode;
        if package.digest() != digest
            || !matches!(
                package.manifest().actions.get(action).and_then(|a| a.mode),
                Some(ActionMode::Job | ActionMode::Service)
            )
        {
            return Err("unavailable background action".into());
        }
        let routes = self.resolution().map_err(|e| e.to_string())?;
        let verified = OnceCell::new();
        if self.resident_session(&package, &verified).map_err(call_error)? != Some(session) {
            return Err(ACCOUNT_CHANGED.into());
        }
        let epoch = Some(session);
        let path = executable(&package)?;
        let process = native::Process::start(&path)?;
        Ok(Resident {
            process,
            verified,
            path: Some(path),
            package,
            registry: self,
            epoch,
            routes,
            action: action.into(),
            started: false,
        })
    }

    fn invoke_package(
        &self,
        package: &Package,
        method: &str,
        params: Value,
        selected: Option<(&str, &str)>,
        host: &mut dyn Host,
    ) -> Result<Value, String> {
        self.invoke_package_at(package, self.account_epoch(package)?, method, params, selected, host)
    }

    fn invoke_package_at(
        &self,
        package: &Package,
        epoch: Option<u64>,
        method: &str,
        params: Value,
        selected: Option<(&str, &str)>,
        host: &mut dyn Host,
    ) -> Result<Value, String> {
        let routes = if package.manifest().requires.is_empty() {
            Resolution::default()
        } else {
            self.resolution().map_err(|e| e.to_string())?
        };
        let mut session = Session::new(host);
        session.selected = selected;
        if matches!(selected, Some(("honeyamp.playlist-rules", _))) {
            session.remaining = 256;
        }
        session.call(Guest::Installed { registry: self, routes: &routes, package, epoch }, method, params)
    }

    /// Invoke on a worker thread. Every continuation and nested call shares
    /// the same execution budget and rechecks the original approvals.
    pub fn invoke(&self, id: &str, method: &str, params: Value, host: &mut dyn Host) -> Result<Value, String> {
        if matches!(method, "resume" | "action.tick" | "action.cancel") {
            return Err("reserved plugin continuation".into());
        }
        if method == "interface.call" {
            return Err("reserved interface dispatch".into());
        }
        if EventTopic::ALL.into_iter().any(|topic| method == topic.method()) {
            return Err("reserved player event".into());
        }
        if method == "action.run" {
            return Err("use invoke_action for plugin actions".into());
        }
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        self.invoke_package(&package, method, params, None, host)
    }

    /// Deliver only to the same approved build that subscribed. A notification
    /// queued before an update must never reach the replacement package.
    pub fn notify_player(&self, id: &str, digest: [u8; 32], event: Value, host: &mut dyn Host) -> Result<(), String> {
        self.notify_event(id, digest, EventTopic::Player, event, host)
    }

    pub fn notify_event(
        &self,
        id: &str,
        digest: [u8; 32],
        topic: EventTopic,
        event: Value,
        host: &mut dyn Host,
    ) -> Result<(), String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        if package.digest() != digest
            || !package.manifest().subscribes(topic)
            || event.get("event").is_some_and(|name| name != topic.method())
        {
            return Err("unavailable event subscriber".into());
        }
        // A plugin without an account can also lose approval during a host read.
        let session = self.session_epoch(id, digest).map_err(|e| e.to_string())?;
        self.invoke_package_at(&package, Some(session), topic.method(), event, None, host).map(|_| ())
    }

    /// Only the session that started a stream can receive its occurrence and listening time.
    pub fn notify_stream(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        event: Value,
        host: &mut dyn Host,
    ) -> Result<(), String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        let manifest = package.manifest();
        if package.digest() != digest
            || !manifest.permissions.contains(&Permission::PlayerEvents)
            || !provides_v1(manifest, source::SOURCE)
            || !provides_v1(manifest, source::PLAYBACK)
            || !provides_v1(manifest, source::PLAYBACK_EVENTS)
        {
            return Err("unavailable stream subscriber".into());
        }
        let request = interface_request(source::PLAYBACK_EVENTS, "event", event)?;
        self.invoke_package_at(&package, Some(session), "interface.call", request, None, host).map(|_| ())
    }

    pub fn invoke_action(&self, id: &str, action: &str, host: &mut dyn Host) -> Result<Value, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        let Some(declared) = package.manifest().actions.get(action) else {
            return Err("unknown plugin action".into());
        };
        if declared.mode.is_some() {
            return Err("use resident for background actions".into());
        }
        if !declared.targets.is_empty() {
            return Err("select a source item".into());
        }
        self.invoke_package(&package, "action.run", json!({"action":action}), None, host)
    }

    /// Only the selected build may receive a row from its own page.
    pub fn invoke_item_action(
        &self,
        id: &str,
        digest: [u8; 32],
        action: &str,
        item: &source::Item,
        host: &mut dyn Host,
    ) -> Result<Value, String> {
        let session = self.session_epoch(id, digest).map_err(|e| e.to_string())?;
        self.invoke_item_action_at(id, digest, session, action, item, host)
    }

    /// Reject a pending action if the user signed in again after choosing it.
    pub fn invoke_item_action_at(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        action: &str,
        item: &source::Item,
        host: &mut dyn Host,
    ) -> Result<Value, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        if package.digest() != digest
            || !item.allows_action(action)
            || !package
                .manifest()
                .actions
                .get(action)
                .is_some_and(|a| a.targets.contains(&crate::manifest::ActionTarget::Item))
        {
            return Err("unavailable item action".into());
        }
        let params = json!({"action":action,"context":{"selection":item}});
        self.invoke_package_at(&package, Some(session), "action.run", params, Some((source::SOURCE, id)), host)
    }

    /// Pin the picker, its track and the eventual change to one account and build.
    /// No generic interface call or local playlist permission grants this operation.
    pub fn invoke_playlist_at(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        item: &source::Item,
        request: &source::playlist::Request,
        host: &mut dyn Host,
    ) -> Result<source::playlist::Reply, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        let manifest = package.manifest();
        if package.digest() != digest
            || !provides_v1(manifest, source::SOURCE)
            || manifest.provides[source::SOURCE].minor < 3
        {
            return Err("unavailable playlist provider".into());
        }
        let (method, input) = request.params(item, host.locale())?;
        let params = interface_request(source::SOURCE, method, input)?;
        let value = self.invoke_package_at(
            &package,
            Some(session),
            "interface.call",
            params,
            Some((source::SOURCE, id)),
            host,
        )?;
        request.reply(value)
    }

    /// Pin opaque IDs to the exact source the user selected. A separate playback
    /// capability is optional, but never send one provider's IDs to another.
    pub fn invoke_source(
        &self,
        id: &str,
        digest: [u8; 32],
        request: &source::Request,
        host: &mut dyn Host,
    ) -> Result<source::Reply, String> {
        let session = self.session_epoch(id, digest).map_err(|e| e.to_string())?;
        self.invoke_source_at(id, digest, session, request, host)
    }

    /// Browse only in the session that supplied this page's opaque IDs.
    pub fn invoke_source_at(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        request: &source::Request,
        host: &mut dyn Host,
    ) -> Result<source::Reply, String> {
        self.call_source(id, digest, session, request, Some((source::SOURCE, id)), host)
    }

    /// Queue entries stay bound to the approved provider even when browsing another source.
    pub fn resolve_queued(
        &self,
        id: &str,
        digest: [u8; 32],
        track: &str,
        host: &mut dyn Host,
    ) -> Result<source::Playback, String> {
        let session = self.session_epoch(id, digest).map_err(|e| e.to_string())?;
        self.resolve_queued_at(id, digest, session, track, host)
    }

    /// Resolve a track only in the session that supplied its ID.
    pub fn resolve_queued_at(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        track: &str,
        host: &mut dyn Host,
    ) -> Result<source::Playback, String> {
        let request = source::Request::Resolve { id: track.to_owned() };
        match self.call_source(id, digest, session, &request, None, host)? {
            source::Reply::Playback(playback) => Ok(playback),
            _ => Err("expected playback reply".into()),
        }
    }

    /// A station cursor belongs to the provider and session that issued it.
    pub fn radio_next(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        cursor: &str,
        host: &mut dyn Host,
    ) -> Result<source::RadioPage, String> {
        self.radio_call(id, digest, session, RadioCall::Next(cursor), host)
    }

    /// The initial request belongs to the currently selected service. Later pages
    /// belong to that queue even if the listener switches to a different library.
    pub fn start_track_radio(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        track_id: &str,
        skip_seed: bool,
        host: &mut dyn Host,
    ) -> Result<source::RadioPage, String> {
        self.radio_call(id, digest, session, RadioCall::Start { track_id, skip_seed }, host)
    }

    fn radio_call(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        call: RadioCall<'_>,
        host: &mut dyn Host,
    ) -> Result<source::RadioPage, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        let m = package.manifest();
        if package.digest() != digest
            || !provides_v1(m, source::SOURCE)
            || !provides_v1(m, source::PLAYBACK)
            || !provides_v1(m, source::RADIO)
            || !m.permissions.iter().any(|p| matches!(p, Permission::Network(_)))
        {
            return Err("unavailable radio capability".into());
        }
        let (method, mut input, selected, cursor) = match call {
            RadioCall::Next(cursor) => {
                if !crate::settings::valid_text(cursor, 1024) {
                    return Err("invalid radio cursor".into());
                }
                ("next", json!({"cursor":cursor}), None, cursor)
            }
            RadioCall::Start { track_id, skip_seed } => {
                if !supports_track_radio(m) || !crate::settings::valid_text(track_id, 256) {
                    return Err("unavailable track radio".into());
                }
                ("start", json!({"track_id":track_id,"skip_seed":skip_seed}), Some((source::SOURCE, id)), "")
            }
        };
        if m.provides[source::RADIO].minor >= 1 {
            input["cache_reads"] = json!(true);
            input["stream_details"] = json!(true);
            if m.provides[source::PLAYBACK].minor >= 2 {
                input["buffered_audio"] = json!(true);
            }
            input["item_actions"] = json!(true);
        }
        let params = interface_request(source::RADIO, method, input)?;
        let value = self.invoke_package_at(&package, Some(session), "interface.call", params, selected, host)?;
        source::radio_reply(value, cursor)
    }

    /// Playback 1.1 looks up a page without signing a URL per track.
    pub fn playlist_metadata(
        &self,
        id: &str,
        digest: [u8; 32],
        ids: &[String],
        host: &mut dyn Host,
    ) -> Result<Vec<Option<source::TrackMetadata>>, String> {
        self.batch_metadata(id, digest, ids, false, host)
    }

    /// The caller already has membership from this account's liked collection.
    pub fn batch_metadata(
        &self,
        id: &str,
        digest: [u8; 32],
        ids: &[String],
        known_liked: bool,
        host: &mut dyn Host,
    ) -> Result<Vec<Option<source::TrackMetadata>>, String> {
        let session = self.session_epoch(id, digest).map_err(|e| e.to_string())?;
        self.batch_metadata_at(id, digest, session, ids, known_liked, host)
    }

    /// Keep delayed metadata lookups and their like hints in the original session.
    pub fn batch_metadata_at(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        ids: &[String],
        known_liked: bool,
        host: &mut dyn Host,
    ) -> Result<Vec<Option<source::TrackMetadata>>, String> {
        if !(1..=source::MAX_ITEMS).contains(&ids.len()) || ids.iter().any(|key| !crate::settings::valid_text(key, 256))
        {
            return Err("invalid playlist track IDs".into());
        }
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        let m = package.manifest();
        if package.digest() != digest
            || !provides_v1(m, source::SOURCE)
            || !provides_v1(m, source::PLAYBACK)
            || m.provides[source::PLAYBACK].minor < 1
        {
            return Err("unavailable playlist metadata capability".into());
        }
        let mut input = json!({"ids":ids});
        if m.provides[source::PLAYBACK].minor >= 2 {
            input["cache_reads"] = json!(true);
            input["stream_details"] = json!(true);
            input["buffered_audio"] = json!(true);
            input["release_metadata"] = json!(true);
            input["download_metadata"] = json!(true);
            if known_liked {
                input["known_liked"] = json!(true);
            }
            input["item_actions"] = json!(true);
        }
        let params = interface_request(source::PLAYBACK, "metadata", input)?;
        let value = self.invoke_package_at(&package, Some(session), "interface.call", params, None, host)?;
        let rows = source::metadata_reply(value, ids.len())?;
        if rows.iter().flatten().any(|row| matches!(row, source::TrackMetadata::Remote { .. }))
            && !m.permissions.iter().any(|p| matches!(p, Permission::Network(_)))
        {
            return Err("no stream host allowed".into());
        }
        Ok(rows)
    }

    /// Recheck each transfer against the live approval without loading the executable.
    pub fn stream_allowed(&self, id: &str, digest: [u8; 32], domain: &str) -> bool {
        self.get(id).is_ok_and(|item| {
            item.enabled
                && item.digest == digest
                && provides_v1(&item.manifest, source::SOURCE)
                && provides_v1(&item.manifest, source::PLAYBACK)
                && item.manifest.permissions.contains(&Permission::Network(domain.to_owned()))
        })
    }

    fn call_source(
        &self,
        id: &str,
        digest: [u8; 32],
        session: u64,
        request: &source::Request,
        selected: Option<(&str, &str)>,
        host: &mut dyn Host,
    ) -> Result<source::Reply, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        if package.digest() != digest
            || !provides_v1(package.manifest(), source::SOURCE)
            || !provides_v1(package.manifest(), request.interface())
        {
            return Err("unavailable source or playback capability".into());
        }
        let epoch = Some(session);
        let m = package.manifest();
        let mut input = request.localized_params(m.provides[request.interface()].minor, host.locale())?;
        // Only offer the same single-GET modes as the eventual resolve call.
        if input.get("queue_metadata").is_some()
            && provides_v1(m, source::PLAYBACK)
            && m.provides[source::PLAYBACK].minor >= 2
        {
            input["buffered_audio"] = json!(true);
        }
        if input.get("action_labels").is_some()
            && m.has_account()
            && self.account_key_at(id, digest, epoch).is_ok_and(|key| host.account_active(&key))
        {
            input["likes"] = json!(true);
        }
        // Describe runs before the first authenticated read on cold start.
        // Negotiate support here. Each operation still checks the current session.
        let allow_recent = input["playlist_add_for_recent"] == true;
        let allow_track_radio = matches!(request, source::Request::Describe) && supports_track_radio(m);
        if allow_track_radio {
            input["track_radio"] = json!(true);
        }
        let search_actions = input["search_actions"] == true;
        let components = input["components"] == true;
        let params = interface_request(request.interface(), request.method(), input)?;
        let result = self.invoke_package_at(&package, epoch, "interface.call", params, selected, host)?;
        let mut reply = request.reply(result)?;
        match &mut reply {
            source::Reply::Descriptor(descriptor) if !search_actions => descriptor.search_actions.0.clear(),
            source::Reply::Descriptor(descriptor) => descriptor.retain_item_actions(|id| {
                m.actions.get(id).is_some_and(|action| action.targets.contains(&crate::manifest::ActionTarget::Item))
            }),
            source::Reply::Page(page) if !components => page.components = None,
            _ => {}
        }
        if let source::Reply::Descriptor(d) = &mut reply {
            d.track_radio &= allow_track_radio && d.external_service.is_none();
        }
        if matches!(&reply, source::Reply::Descriptor(d) if d.playlist_add_for_recent && !allow_recent) {
            return Err("unavailable playlist provider".into());
        }
        if m.provides[source::SOURCE].minor < 3
            && let source::Reply::Page(page) = &reply
            && (page.playlist_add_for_queue_ids
                || page.items.iter().chain(page.subject.as_deref()).any(|i| i.playlist_edit.is_some()))
        {
            return Err("unavailable playlist provider".into());
        }
        if let source::Reply::Descriptor(descriptor) = &reply
            && let Some(service) = &descriptor.external_service
        {
            let manifest = package.manifest();
            if manifest.runtime != Runtime::Native
                || !manifest.permissions.contains(&Permission::PlaybackControl)
                || !manifest.actions.get(service).is_some_and(|action| {
                    action.mode == Some(crate::manifest::ActionMode::Service)
                        && action.start_when.is_none()
                        && action.targets.is_empty()
                })
            {
                return Err("Invalid external playback service.".into());
            }
        }
        if let source::Reply::Playback(source::Playback::Remote { stream }) = &reply
            && !self.stream_allowed(id, digest, stream.host()?)
        {
            return Err("plugin permission denied".into());
        }
        Ok(reply)
    }

    pub fn invoke_selected(
        &self,
        interface: &str,
        method: &str,
        params: Value,
        host: &mut dyn Host,
    ) -> Result<Option<Value>, String> {
        self.invoke_selected_matching(interface, method, params, host, |_, _| true)
    }

    /// Check compatibility on the very package that will receive the request.
    /// The predicate runs after authorization and before exposing any parameters.
    pub fn invoke_selected_matching(
        &self,
        interface: &str,
        method: &str,
        params: Value,
        host: &mut dyn Host,
        accept: impl FnOnce(&Manifest, [u8; 32]) -> bool,
    ) -> Result<Option<Value>, String> {
        public_route(interface)?;
        let selections = self.selections().map_err(|e| e.to_string())?;
        let Some(id) = selections.get(interface) else {
            return Ok(None);
        };
        let package = match self.authorized(id) {
            Ok(package) => package,
            Err(Error::Disabled | Error::Missing) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        if !provides_v1(package.manifest(), interface) {
            return Ok(None);
        }
        let epoch = self.account_epoch(&package)?;
        if !accept(package.manifest(), package.digest()) {
            return Ok(None);
        }
        let request = interface_request(interface, method, params)?;
        self.invoke_package_at(&package, epoch, "interface.call", request, Some((interface, id)), host).map(Some)
    }
}
