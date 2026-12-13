//! Effect requests go through the broker, never directly from one guest to another.

use std::{
    io::Write,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    MAX_MESSAGE, Package, Permission, Registry, Runtime, interfaces::Resolution, native, registry::Error, wasm,
};

/// The host implements only the public operations allowed below. It checks
/// global settings (including offline mode) immediately before each effect.
pub trait Host {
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
}

fn run(package: &Package, request: &[u8], deadline: Option<Instant>) -> Result<Vec<u8>, String> {
    match package.manifest().runtime {
        Runtime::Wasm => wasm::invoke(package.payload(), request),
        Runtime::Native => {
            let mut file = tempfile::Builder::new()
                .prefix("honeyamp-")
                .suffix(std::env::consts::EXE_SUFFIX)
                .tempfile()
                .map_err(|e| e.to_string())?;
            file.write_all(package.payload()).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.as_file().set_permissions(std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
            }
            let path = file.into_temp_path();
            let max = Duration::from_secs(5);
            let timeout = deadline.map_or(max, |end| end.saturating_duration_since(Instant::now()).min(max));
            if timeout.is_zero() {
                return Err("plugin deadline exceeded".into());
            }
            native::invoke(&path, request, timeout)
        }
    }
}

fn permission(method: &str, params: &Value) -> Result<Permission, String> {
    Ok(match method {
        "player.state" | "events.read" | "queue.list" => Permission::PlayerRead,
        "library.tracks" | "library.albums" => Permission::LibraryRead,
        "playlists.get" | "playlists.list" => Permission::PlaylistRead,
        "playlists.create" | "playlists.rename" | "playlists.replace" | "playlists.splice" | "playlists.delete" => {
            Permission::PlaylistWrite
        }
        "playback.pause" | "playback.play" | "playback.next" | "playback.previous" | "playback.toggle" => {
            Permission::PlaybackControl
        }
        "http.get" => Permission::Network(params["host"].as_str().ok_or("missing network host")?.to_owned()),
        _ => return Err("unknown host method".into()),
    })
}

struct Session<'a> {
    registry: &'a Registry,
    routes: Resolution,
    selected: Option<(&'a str, &'a str)>,
    host: &'a mut dyn Host,
    remaining: usize,
    chain: Vec<(String, [u8; 32])>,
}

impl Session<'_> {
    fn call(&mut self, package: &Package, method: &str, params: Value) -> Result<Value, String> {
        if self.chain.len() >= 8 || !params.is_object() || method.is_empty() || method.len() > 128 {
            return Err("invalid or excessively nested plugin call".into());
        }
        let id = package.manifest().id.as_str();
        self.chain.push((id.to_owned(), package.digest()));
        let mut request = json!({"api":1,"method":method,"params":params});
        loop {
            self.remaining = self.remaining.checked_sub(1).ok_or("plugin call budget exceeded")?;
            self.check(None)?;
            let bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
            if bytes.len() > MAX_MESSAGE {
                return Err("plugin input too large".into());
            }
            let reply = run(package, &bytes, self.host.deadline())?;
            self.check(None)?;
            let value = match serde_json::from_slice::<Reply>(&reply).map_err(|e| e.to_string())? {
                Reply::Error(message) => return Err(message),
                Reply::Result(value) => value,
            };
            let Some(call) = value.get("$call") else {
                self.chain.pop();
                return Ok(value);
            };
            let Effect { method, params, interface, state } =
                serde_json::from_value(call.clone()).map_err(|e| e.to_string())?;
            if !params.is_object() {
                return Err("expected an object".into());
            }
            // Reserve one resume for each suspended caller before allowing side effects.
            if self.remaining < self.chain.len() + usize::from(interface.is_some()) {
                return Err("plugin call budget exceeded".into());
            }
            let result = if let Some(interface) = interface {
                let target = self.routes.provider(id, &interface).ok_or("no authorized interface provider")?;
                self.check(Some(&Permission::Interface(interface.clone())))?;
                let provider = self.registry.authorized(target).map_err(|e| e.to_string())?;
                self.call(&provider, "interface.call", json!({"interface":interface,"method":method,"params":params}))?
            } else if method == "settings.get" {
                if params != json!({}) {
                    return Err("settings.get takes no parameters".into());
                }
                let current = self.registry.get(id).map_err(|e| e.to_string())?;
                if !current.enabled || current.digest != package.digest() {
                    return Err("plugin permission denied".into());
                }
                json!(current.settings)
            } else {
                self.check(Some(&permission(&method, &params)?))?;
                self.host.call(&method, params)?
            };
            request = json!({"api":1,"method":"resume","params":{"state":state,"result":result}});
        }
    }

    // A provider cannot lend its own privileges to a less privileged caller.
    fn check(&self, required: Option<&Permission>) -> Result<(), String> {
        if self.host.deadline().is_some_and(|end| Instant::now() >= end) {
            return Err("plugin deadline exceeded".into());
        }
        if let Some((interface, provider)) = self.selected
            && self.registry.selections().map_err(|e| e.to_string())?.get(interface).map(String::as_str)
                != Some(provider)
        {
            return Err("plugin selection changed".into());
        }
        let mut routes = None;
        for (id, digest) in &self.chain {
            let current = self.registry.get(id).map_err(|e| e.to_string())?;
            if !current.enabled
                || current.digest != *digest
                || required.is_some_and(|p| !current.manifest.permissions.contains(p))
            {
                return Err("plugin permission denied".into());
            }
            if !current.manifest.requires.is_empty() {
                let active = match &routes {
                    Some(active) => active,
                    None => routes.insert(self.registry.resolution().map_err(|e| e.to_string())?),
                };
                for interface in current.manifest.requires.keys() {
                    if active.provider(id, interface) != self.routes.provider(id, interface) {
                        return Err("plugin dependency changed".into());
                    }
                }
            }
        }
        Ok(())
    }
}

impl Registry {
    fn session<'a>(&'a self, host: &'a mut dyn Host) -> Result<Session<'a>, String> {
        let routes = self.resolution().map_err(|e| e.to_string())?;
        Ok(Session { registry: self, routes, selected: None, host, remaining: 16, chain: Vec::new() })
    }

    /// Invoke on a worker thread. Every continuation and nested call shares
    /// the same execution budget and rechecks the original approvals.
    pub fn invoke(&self, id: &str, method: &str, params: Value, host: &mut dyn Host) -> Result<Value, String> {
        if method == "action.run" {
            return Err("use invoke_action for plugin actions".into());
        }
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        self.session(host)?.call(&package, method, params)
    }

    pub fn invoke_action(&self, id: &str, action: &str, host: &mut dyn Host) -> Result<Value, String> {
        let package = self.authorized(id).map_err(|e| e.to_string())?;
        if !package.manifest().actions.contains_key(action) {
            return Err("unknown plugin action".into());
        }
        self.session(host)?.call(&package, "action.run", json!({"action":action}))
    }

    pub fn invoke_selected(
        &self,
        interface: &str,
        method: &str,
        params: Value,
        host: &mut dyn Host,
    ) -> Result<Option<Value>, String> {
        let selections = self.selections().map_err(|e| e.to_string())?;
        let Some(id) = selections.get(interface) else {
            return Ok(None);
        };
        let package = match self.authorized(id) {
            Ok(package) => package,
            Err(Error::Disabled | Error::Missing) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let version = package.manifest().provides.get(interface);
        if !version.is_some_and(|v| v.major == 1 && v.pre.is_empty()) {
            return Ok(None);
        }
        if !params.is_object() || method.is_empty() || method.len() > 128 {
            return Err("invalid plugin interface call".into());
        }
        let mut session = self.session(host)?;
        session.selected = Some((interface, id));
        let request = json!({"interface":interface,"method":method,"params":params});
        session.call(&package, "interface.call", request).map(Some)
    }
}
