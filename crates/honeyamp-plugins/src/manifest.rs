//! The manifest describes what a package can do. It never grants access.

use std::collections::{BTreeMap, BTreeSet};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::settings::valid_text;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    Wasm,
    Native,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    PlayerRead,
    PlaybackControl,
    LibraryRead,
    PlaylistRead,
    PlaylistWrite,
    Network(String),
    Interface(String),
    NativeCode,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub version: VersionReq,
    #[serde(default)]
    pub optional: bool,
    /// Restrict which plugin may provide this interface.
    pub provider: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub api: u32,
    pub id: String,
    pub name: String,
    pub version: Version,
    pub runtime: Runtime,
    pub license: Option<String>,
    pub repository: Option<String>,
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    #[serde(default)]
    pub provides: BTreeMap<String, Version>,
    #[serde(default)]
    pub requires: BTreeMap<String, Dependency>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, crate::Setting>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub actions: BTreeMap<String, Action>,
}

pub(crate) fn identifier(name: &str) -> bool {
    (1..=96).contains(&name.len())
        && name.split('.').all(|segment| {
            segment.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && segment.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}

pub(crate) fn domain(name: &str) -> bool {
    name.len() <= 253
        && name.contains('.')
        && name.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
        && name.rsplit('.').next().is_some_and(|s| s.bytes().all(|c| c.is_ascii_lowercase()))
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 64 * 1024 || !bytes.trim_ascii_start().starts_with(b"{") {
            return Err("invalid plugin manifest".into());
        }
        let manifest: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.api != 1 {
            return Err("unsupported plugin API".into());
        }
        if !identifier(&self.id)
            || self.name.trim().is_empty()
            || self.name.len() > 128
            || self.name.chars().any(char::is_control)
        {
            return Err("invalid plugin identity".into());
        }
        if self.license.as_ref().is_some_and(|s| s.len() > 128 || s.chars().any(char::is_control)) {
            return Err("invalid license".into());
        }
        if self.repository.as_ref().is_some_and(|s| {
            !s.starts_with("https://")
                || s.len() > 512
                || !s
                    .strip_prefix("https://")
                    .is_some_and(|v| v.split_once('/').is_some_and(|(host, path)| domain(host) && !path.is_empty()))
                || s.contains(char::is_whitespace)
                || s.contains(char::is_control)
        }) {
            return Err("expected an HTTPS repository URL".into());
        }
        if (self.runtime == Runtime::Native) != self.permissions.contains(&Permission::NativeCode) {
            return Err("only native plugins must request native_code".into());
        }
        if self.provides.keys().chain(self.requires.keys()).any(|key| !identifier(key)) {
            return Err("invalid interface name".into());
        }
        if self.actions.len() > 64 {
            return Err("too many plugin actions".into());
        }
        for (key, action) in &self.actions {
            if !identifier(key) || !valid_text(&action.label, 128) || !valid_text(&action.description, 512) {
                return Err("invalid plugin action".into());
            }
        }
        if self.settings.len() > 64 {
            return Err("too many plugin settings".into());
        }
        for (key, setting) in &self.settings {
            if !identifier(key) {
                return Err("invalid plugin setting key".into());
            }
            if !setting.valid() {
                return Err(format!("invalid plugin setting: {key}"));
            }
        }
        for (key, dep) in &self.requires {
            if self.provides.contains_key(key)
                || dep.provider.as_ref().is_some_and(|id| !identifier(id) || id == &self.id)
                || !self.permissions.contains(&Permission::Interface(key.clone()))
            {
                return Err(format!("invalid dependency or missing interface permission: {key}"));
            }
        }
        for permission in &self.permissions {
            match permission {
                Permission::Network(host) if !domain(host) => {
                    return Err("expected an exact lowercase host name".into());
                }
                Permission::Interface(key) if !self.requires.contains_key(key) => {
                    return Err(format!("undeclared dependency: {key}"));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn actions_are_optional_and_bounded() {
        let mut m = json!({"api":1,"id":"example","version":"1.0.0","name":"Test","runtime":"wasm"});
        let parse = |m: &serde_json::Value| Manifest::parse(&serde_json::to_vec(m).unwrap());
        assert!(serde_json::to_value(parse(&m).unwrap()).unwrap().get("actions").is_none());
        let action = json!({"label":"Refresh","description":"Refresh the list"});
        for invalid in [
            json!({"Bad":action}),
            json!({"refresh":{"label":"Refresh"}}),
            json!({"refresh":{"description":"Refresh the list"}}),
            json!({"refresh":{"label":" ","description":"Refresh the list"}}),
            json!({"refresh":{"label":"Refresh","description":"one\ntwo"}}),
            json!({"refresh":{"label":"x".repeat(129),"description":"Refresh the list"}}),
            json!({"refresh":{"label":"Refresh","description":"x".repeat(513)}}),
        ] {
            m["actions"] = invalid;
            assert!(parse(&m).is_err());
        }
        m["actions"] = json!({});
        for i in 0..64 {
            m["actions"][format!("action{i}")] = action.clone();
        }
        assert!(parse(&m).is_ok());
        m["actions"]["extra"] = action;
        assert!(parse(&m).is_err());
    }

    #[test]
    fn refuses_implicit_native_access_and_ambiguous_scopes() {
        let mut m = json!({"api":1,"id":"example.test","version":"1.0.0","name":"Test","runtime":"native"});
        let parse = |m: &serde_json::Value| Manifest::parse(&serde_json::to_vec(m).unwrap());
        assert!(parse(&m).is_err());
        m["permissions"] = json!(["native_code"]);
        assert!(parse(&m).is_ok());
        m["runtime"] = json!("wasm");
        assert!(parse(&m).is_err());
        for host in
            ["*.example.org", "example.org:443", "example.org/path", "localhost", "127.0.0.1", "example.org@bad.org"]
        {
            m["permissions"] = json!([{"network":host}]);
            assert!(parse(&m).is_err());
        }
        m["permissions"] = json!([{"network":"api.example.org"}]);
        assert!(parse(&m).is_ok());
        for id in ["../other", "a..b", "Hello", "/tmp/test", "foo bar"] {
            m["id"] = json!(id);
            assert!(parse(&m).is_err());
        }
    }
}
