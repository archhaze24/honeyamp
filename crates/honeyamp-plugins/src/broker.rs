//! Effect requests go through the broker, never directly from one guest to another.

use std::{
    io::Write,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{MAX_MESSAGE, Package, Permission, Registry, Runtime, interfaces::Resolution, native, wasm};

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
    host: &'a mut dyn Host,
    remaining: usize,
    chain: Vec<(String, [u8; 32])>,
}

impl Session<'_> {
    fn call(&mut self, id: &str, method: &str, params: Value) -> Result<Value, String> {
        if self.chain.len() >= 8 || !params.is_object() || method.is_empty() || method.len() > 128 {
            return Err("invalid or excessively nested plugin call".into());
        }
        let package = self.registry.authorized(id).map_err(|e| e.to_string())?;
        self.chain.push((id.to_owned(), package.digest()));
        let mut request = json!({"api":1,"method":method,"params":params});
        loop {
            self.remaining = self.remaining.checked_sub(1).ok_or("plugin call budget exceeded")?;
            self.check(None)?;
            let bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
            if bytes.len() > MAX_MESSAGE {
                return Err("plugin input too large".into());
            }
            let reply = run(&package, &bytes, self.host.deadline())?;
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
                let target = self.routes.provider(id, &interface).ok_or("no authorized interface provider")?.to_owned();
                self.check(Some(&Permission::Interface(interface.clone())))?;
                self.call(&target, "interface.call", json!({"interface":interface,"method":method,"params":params}))?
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
        for (id, digest) in &self.chain {
            let current = self.registry.get(id).map_err(|e| e.to_string())?;
            if !current.enabled
                || current.digest != *digest
                || required.is_some_and(|p| !current.manifest.permissions.contains(p))
            {
                return Err("plugin permission denied".into());
            }
        }
        Ok(())
    }
}

impl Registry {
    /// Invoke on a worker thread. Every continuation and nested call shares
    /// the same execution budget and rechecks the original approvals.
    pub fn invoke(&self, id: &str, method: &str, params: Value, host: &mut dyn Host) -> Result<Value, String> {
        let routes = self.resolution().map_err(|e| e.to_string())?;
        Session { registry: self, routes, host, remaining: 16, chain: Vec::new() }.call(id, method, params)
    }
}
