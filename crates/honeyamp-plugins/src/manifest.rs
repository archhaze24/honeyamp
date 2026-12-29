//! The manifest describes what a package can do. It never grants access.

use std::collections::{BTreeMap, BTreeSet};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::settings::valid_text;

pub mod device;
mod session;
pub use session::SessionField;
pub mod translations;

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
    PlayerEvents,
    PlaybackControl,
    Panel,
    OpenUrl(String),
    Input,
    LibraryRead,
    HistoryRead,
    PlaylistRead,
    PlaylistWrite,
    Network(String),
    WebRequest(String),
    Session(Vec<SessionField>),
    ReadSession,
    AudioRedirect(String),
    Interface(String),
    NativeCode,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum EventTopic {
    #[default]
    Player,
    Library,
    Playlists,
}

impl EventTopic {
    pub const ALL: [Self; 3] = [Self::Player, Self::Library, Self::Playlists];

    pub fn method(self) -> &'static str {
        match self {
            Self::Player => "player.changed",
            Self::Library => "library.changed",
            Self::Playlists => "playlists.changed",
        }
    }

    pub(crate) fn read_permission(self) -> Permission {
        match self {
            Self::Player => Permission::PlayerRead,
            Self::Library => Permission::LibraryRead,
            Self::Playlists => Permission::PlaylistRead,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ActionMode>,
    /// Optional short command in the command palette.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Boolean setting that controls startup after approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_when: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub targets: BTreeSet<ActionTarget>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum ActionTarget {
    Album,
    Track,
    Item,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ActionMode {
    Job,
    Service,
    Login,
    Logout,
}

/// How the service expects an access token on requests to its API.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ApiAuth {
    #[default]
    Bearer,
    OAuth,
}

impl ApiAuth {
    fn is_default(&self) -> bool {
        *self == Self::Bearer
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Account {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    pub authorization: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_code_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_flow: Option<device::DeviceFlow>,
    pub token_url: String,
    pub api_host: String,
    /// Applies to the API host only. Independent of the sign-in flow.
    #[serde(default, skip_serializing_if = "ApiAuth::is_default")]
    pub api_auth: ApiAuth,
    pub scope: String,
    /// Explicit paths where an active radio queue may request another page.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub radio_post: BTreeSet<String>,
    #[serde(default)]
    pub port: u16,
}

impl Account {
    /// A template may have a single opaque session ID between literal segments.
    pub fn allows_radio_post(&self, path: &str) -> bool {
        self.radio_post.iter().any(|pattern| {
            let mut parts = path.split('/');
            pattern.split('/').all(|segment| {
                parts.next().is_some_and(|part| {
                    if segment == "{session}" {
                        (1..=256).contains(&part.len())
                            && part.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                    } else {
                        segment == part
                    }
                })
            }) && parts.next().is_none()
        })
    }

    fn valid(&self, permissions: &BTreeSet<Permission>) -> bool {
        let network = |host: &str| permissions.contains(&Permission::Network(host.to_owned()));
        let endpoint = |url: &str| {
            url.strip_prefix("https://").and_then(|s| s.split_once('/')).is_some_and(|(host, path)| {
                network(host)
                    && !path.is_empty()
                    && path.len() <= 1024
                    && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
            })
        };
        endpoint(&self.authorization)
            && endpoint(&self.token_url)
            && (self.device_flow.is_none() || self.device_code_url.is_some())
            && self.device_code_url.as_ref().is_none_or(|url| {
                let origin = |url: &str| url.split('/').nth(2).map(str::to_owned);
                self.port == 0
                    && (self.scope.is_empty()
                        || self.device_flow.as_ref().is_some_and(|flow| flow.request.contains_key("scope")))
                    && endpoint(url)
                    && origin(url) == origin(&self.authorization)
                    && origin(url) == origin(&self.token_url)
            })
            && network(&self.api_host)
            && self.radio_post.len() <= 4
            && self.radio_post.iter().all(|path| {
                path.len() <= 128
                    && path.starts_with('/')
                    && path.matches("{session}").count() <= 1
                    && path[1..].split('/').all(|s| {
                        s == "{session}"
                            || (!s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)))
                    })
            })
            && (self.port == 0 || self.port >= 1024)
            && self.client_id.as_ref().is_none_or(|id| valid_text(id, 256) && id.is_ascii())
            && (valid_text(&self.scope, 512)
                || ((self.client_id.is_none() || self.device_code_url.is_some()) && self.scope.is_empty()))
            && self.scope.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, translations::Translation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mp3_export_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    pub api: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub version: Version,
    pub runtime: Runtime,
    pub license: Option<String>,
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_link: Option<String>,
    #[serde(default)]
    pub permissions: BTreeSet<Permission>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub subscriptions: BTreeSet<EventTopic>,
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

fn profile_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    url.len() <= 1024
        && domain(host)
        && !url.contains(['\\', '"', '<', '>'])
        && !url.contains(char::is_whitespace)
        && !url.contains(char::is_control)
}

impl Manifest {
    /// Player events predate explicit subscriptions and carry no track metadata.
    pub fn subscribes(&self, topic: EventTopic) -> bool {
        self.permissions.contains(&Permission::PlayerEvents)
            && (topic == EventTopic::Player
                || self.subscriptions.contains(&topic) && self.permissions.contains(&topic.read_permission()))
    }

    pub fn allows_link(&self, url: &str) -> bool {
        profile_url(url)
            && url.is_ascii()
            && url
                .strip_prefix("https://")
                .and_then(|s| s.split_once('/'))
                .is_some_and(|(host, _)| self.permissions.contains(&Permission::OpenUrl(host.into())))
    }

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
        if self.description.as_ref().is_some_and(|s| !valid_text(s, 512)) {
            return Err("invalid plugin description".into());
        }
        if self.author.as_ref().is_some_and(|s| {
            !valid_text(s, 128)
                || s.trim() != s
                || s.contains([
                    '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}',
                    '\u{2069}',
                ])
        }) {
            return Err("invalid plugin author".into());
        }
        if self.author_link.as_deref().is_some_and(|url| self.author.is_none() || !profile_url(url)) {
            return Err("an author link requires an author and an HTTPS URL".into());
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
        if self.subscriptions.iter().any(|&topic| !self.subscribes(topic)) {
            return Err("subscriptions require player_events and read access to the requested data".into());
        }
        if self.provides.keys().chain(self.requires.keys()).any(|key| !identifier(key)) {
            return Err("invalid interface name".into());
        }
        if self.actions.len() > 64 {
            return Err("too many plugin actions".into());
        }
        self.validate_translations()?;
        if let Some(flow) = self.account.as_ref().and_then(|a| a.device_flow.as_ref()) {
            flow.validate()?;
        }
        if let Some(folder) = &self.mp3_export_folder {
            let upper = folder.to_ascii_uppercase();
            let reserved = matches!(upper.as_str(), "CON" | "NUL" | "PRN" | "AUX")
                || matches!(upper.as_bytes(), [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']);
            if reserved
                || folder.is_empty()
                || folder.len() > 80
                || folder.trim() != folder
                || !folder.bytes().all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b))
                || [crate::source::SOURCE, crate::source::PLAYBACK]
                    .iter()
                    .any(|key| self.provides.get(*key).is_none_or(|v| v.major != 1 || !v.pre.is_empty()))
            {
                return Err("MP3 export requires a music source, playback and a portable folder name".into());
            }
        }
        self.validate_web()?;
        if self.account.as_ref().is_some_and(|account| {
            !account.valid(&self.permissions)
                || (!account.radio_post.is_empty() && !self.provides.contains_key(crate::source::RADIO))
        }) || self.has_account()
            && ![ActionMode::Login, ActionMode::Logout]
                .iter()
                .all(|mode| self.actions.values().any(|a| a.mode == Some(*mode)))
        {
            return Err("invalid account settings or missing login and logout actions".into());
        }
        for (key, action) in &self.actions {
            if action.command.as_ref().is_some_and(|s| !identifier(s) || s.contains('.') || s.len() > 48) {
                return Err("invalid plugin command".into());
            }
            if let Some(setting) = &action.start_when
                && (action.mode != Some(ActionMode::Service)
                    || !action.targets.is_empty()
                    || self.settings.get(setting).is_none_or(|s| !s.default.is_boolean()))
            {
                return Err("service startup requires a boolean setting".into());
            }
            let resident = matches!(action.mode, Some(ActionMode::Job | ActionMode::Service));
            if matches!(action.mode, Some(ActionMode::Login | ActionMode::Logout)) && !self.has_account() {
                return Err("login actions require account settings".into());
            }
            if action.targets.contains(&ActionTarget::Item) {
                if action.targets.len() != 1
                    || action.mode.is_some()
                    || self.provides.get(crate::source::SOURCE).is_none_or(|v| v.major != 1 || !v.pre.is_empty())
                {
                    return Err("item actions require a short action on a music source".into());
                }
            } else if !action.targets.is_empty() && (!resident || !self.permissions.contains(&Permission::LibraryRead))
            {
                return Err("context menu actions require a resident action and library_read".into());
            }
            if resident && self.runtime != Runtime::Native {
                return Err("only native actions can keep a process running".into());
            }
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
                Permission::Panel if self.runtime != Runtime::Native => {
                    return Err("only native jobs can present panels".into());
                }
                Permission::OpenUrl(host) if !domain(host) => return Err("invalid website domain".into()),
                Permission::Input if self.runtime != Runtime::Native => {
                    return Err("only native plugins can send input".into());
                }
                Permission::AudioRedirect(parent)
                    if !domain(parent) || !self.provides.contains_key(crate::source::PLAYBACK) =>
                {
                    return Err("audio redirects require a playback provider and a lowercase parent domain".into());
                }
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
    fn event_subscriptions_require_explicit_topics_and_permissions() {
        let mut m = json!({"api":1,"id":"example","version":"1.0.0","name":"Test","runtime":"wasm",
            "permissions":["player_events","library_read","playlist_read"]});
        let parse = |v: &serde_json::Value| Manifest::parse(&serde_json::to_vec(v).unwrap());
        let old = parse(&m).unwrap();
        assert!(old.subscribes(EventTopic::Player));
        assert!(!old.subscribes(EventTopic::Library));
        assert!(!old.subscribes(EventTopic::Playlists));
        assert!(serde_json::to_value(old).unwrap().get("subscriptions").is_none());

        m["subscriptions"] = json!(["focus"]);
        assert!(parse(&m).is_err());
        m["subscriptions"] = json!(["library", "playlists"]);
        let subscribed = parse(&m).unwrap();
        assert!(EventTopic::ALL.into_iter().all(|topic| subscribed.subscribes(topic)));
        for missing in [Permission::PlayerEvents, Permission::LibraryRead, Permission::PlaylistRead] {
            let mut denied = subscribed.clone();
            denied.permissions.remove(&missing);
            assert!(denied.validate().is_err());
        }
    }

    #[test]
    fn audio_redirects_are_separate_from_network_grants() {
        let mut m = Manifest::parse(include_bytes!("../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        m.permissions.insert(Permission::AudioRedirect("cdn.example.org".into()));
        assert!(m.validate().is_err());
        m.provides.insert(crate::source::PLAYBACK.into(), Version::new(1, 0, 0));
        m.validate().unwrap();
        assert!(!m.permissions.contains(&Permission::Network("one.cdn.example.org".into())));
        for bad in ["org", "*.example.org", "A.example.org", "a.example.org:443", "127.0.0.1"] {
            let mut invalid = m.clone();
            invalid.permissions.insert(Permission::AudioRedirect(bad.into()));
            assert!(invalid.validate().is_err());
        }
    }

    #[test]
    fn export_requires_playable_music_and_one_portable_directory() {
        let mut m = Manifest::parse(include_bytes!("../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        m.mp3_export_folder = Some("Orbit Music".into());
        assert!(m.validate().is_err());
        for interface in [crate::source::SOURCE, crate::source::PLAYBACK] {
            m.provides.insert(interface.into(), Version::new(1, 0, 0));
        }
        m.validate().unwrap();
        for folder in ["", " ", ".", "../x", "/tmp", "C:\\bad", "A/B", "cOn", "lpt9", "music "] {
            m.mp3_export_folder = Some(folder.into());
            assert!(m.validate().is_err());
        }
    }

    #[test]
    fn plugin_description_is_optional_and_single_line() {
        let mut m = Manifest::parse(include_bytes!("../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        assert!(m.description.is_none());
        assert!(serde_json::to_value(&m).unwrap().get("description").is_none());
        m.description = Some("曲".repeat(512));
        let parsed = Manifest::parse(&serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(parsed.description, m.description);
        for invalid in [" ".into(), "one\ntwo".into(), "x".repeat(513)] {
            m.description = Some(invalid);
            assert!(m.validate().is_err());
        }
    }

    #[test]
    fn device_endpoints_must_share_an_approved_origin() {
        let mut account: Account = serde_json::from_value(json!({
            "authorization":"https://auth.example.org/device","token_url":"https://auth.example.org/token",
            "device_code_url":"https://auth.example.org/device/code","scope":"","api_host":"music.example.org"
        }))
        .unwrap();
        let perms =
            ["auth.example.org", "music.example.org"].into_iter().map(|h| Permission::Network(h.to_owned())).collect();
        assert!(account.valid(&perms));
        account.port = 8391;
        assert!(!account.valid(&perms));
        account.port = 0;
        account.device_code_url = Some("https://music.example.org/device/code".to_owned());
        assert!(!account.valid(&perms));
    }

    #[test]
    fn service_startup_requires_a_boolean_setting() {
        let mut m = json!({"api":1,"id":"example","version":"1.0.0","name":"Test","runtime":"native",
            "permissions":["native_code"],"actions":{"watch":{"label":"Watch","description":"Watch","mode":"service","start_when":"auto"}}});
        let parse = |v: &serde_json::Value| Manifest::parse(&serde_json::to_vec(v).unwrap());
        assert!(parse(&m).is_err());
        m["settings"] = json!({"auto":{"label":"Run at startup","description":"Start watching","kind":{"type":"bool"},"default":true}});
        assert!(parse(&m).is_ok());
        m["settings"]["auto"]["default"] = json!(false);
        assert!(parse(&m).is_ok());
        for invalid in ["play music", "a.b", "-a", "", &"a".repeat(49)] {
            m["actions"]["watch"]["command"] = json!(invalid);
            assert!(parse(&m).is_err());
        }
        m["actions"]["watch"]["command"] = json!("toggle-watch");
        assert!(parse(&m).is_ok());
        m["actions"]["watch"]["mode"] = json!("job");
        assert!(parse(&m).is_err());
    }

    #[test]
    fn browser_links_require_exact_permission() {
        let mut m = json!({"api":1,"id":"example","version":"1.0.0","name":"Test","runtime":"wasm"});
        let parse = |m: &serde_json::Value| Manifest::parse(&serde_json::to_vec(m).unwrap()).unwrap();
        let link = "https://music.example.org/song/42";
        assert!(!parse(&m).allows_link(link));
        m["permissions"] = json!([{"open_url":"music.example.org"}]);
        let manifest = parse(&m);
        assert!(manifest.allows_link(link));
        for url in [
            "http://music.example.org/",
            "https://music.example.org:443/",
            "https://music.example.org.other.org/",
            "https://music.example.org@other.org/",
            "https://music.example.org/\\evil",
            "https://music.example.org/\n",
        ] {
            assert!(!manifest.allows_link(url));
        }
    }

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
    fn author_is_optional_and_links_require_an_https_destination() {
        let mut m = json!({"api":1,"id":"example","name":"Example","version":"1.0.0","runtime":"wasm"});
        let read = |v: &serde_json::Value| Manifest::parse(&serde_json::to_vec(v).unwrap());
        let old = serde_json::to_value(read(&m).unwrap()).unwrap();
        assert!(old.get("author").is_none() && old.get("author_link").is_none());
        m["author_link"] = json!("https://example.org");
        assert!(read(&m).is_err());
        m["author"] = json!("Мария");
        assert!(read(&m).is_ok());
        m["author_link"] = json!(null);
        assert!(read(&m).is_ok());
        for url in [
            "file:///etc",
            "http://example.org",
            "https://user@example.org",
            "https://example.org\\other",
            "https://example.org/\n",
            "https://127.0.0.1",
        ] {
            m["author_link"] = json!(url);
            assert!(read(&m).is_err());
        }
        m["author_link"] = json!("https://example.org/users/me");
        for name in ["", "  ", "A\nB", "A\u{202e}B", &"a".repeat(129)] {
            m["author"] = json!(name);
            assert!(read(&m).is_err());
        }
    }

    #[test]
    fn radio_posts_match_only_declared_paths_and_single_session_segments() {
        let mut account: Account = serde_json::from_value(json!({
            "client_id":"test", "scope":"read", "authorization":"https://music.example.org/login",
            "token_url":"https://music.example.org/exchange", "api_host":"music.example.org",
            "radio_post":["/station/{session}/tracks","/more"]
        }))
        .unwrap();
        let grants = BTreeSet::from([Permission::Network(account.api_host.clone())]);
        assert!(account.valid(&grants));
        assert!(account.allows_radio_post("/station/ABC-1_2/tracks"));
        assert!(account.allows_radio_post("/more"));
        for path in [
            "/station/../tracks",
            "/station/a/b/tracks",
            "/station/%2f/tracks",
            "/station//tracks",
            "/station/a/tracks?q",
            "/more/extra",
            "/more?",
            "/delete",
        ] {
            assert!(!account.allows_radio_post(path), "{path}");
        }
        for path in ["", "/", "/..", "/a//b", "/a/{session}/{session}", "/a/*", "//host"] {
            account.radio_post = BTreeSet::from([path.to_owned()]);
            assert!(!account.valid(&grants), "{path}");
        }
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
