//! Run guest code on a dedicated worker. Host calls return to the existing
//! event pump, which can still handle playback and UI while a guest waits.

mod background;
pub(crate) mod external;
mod history;
mod http;
mod live;
pub(crate) use live::cached_list;
pub(super) mod notifications;
pub(crate) mod offline;
mod playlist;
pub(super) mod radio;
mod rules;
mod service_playlists;
pub(crate) use background::{
    PluginInput, background_chip, context_action, context_actions, device, plugin_focus, source_login, start_account,
    stop_plugins,
};
use playlist::MetadataCache;
pub(crate) use playlist::{cached_playlist_tracks, collection_resolver, playlist_preview, playlist_resolver};
pub(crate) use rules::{library_changed, library_revision, playlists_changed, rule_job};
pub(crate) use service_playlists::ServiceTrack;

use std::{
    sync::mpsc::SyncSender,
    time::{Duration, Instant},
};

use gpui::{App, AppContext};
use honeyamp_core::{command::Command, net::playback::Remote};
use honeyamp_plugins::broker::{RESPONSE_TOO_LARGE, WebAccess, WebOperation};
use honeyamp_plugins::registry::Installed;
use honeyamp_plugins::{Host, Registry, source};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::{Answer, ApiError, params, reply};
use crate::{
    app::{self, AppEvent},
    instance::{Reply, Request},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: String,
    method: String,
    #[serde(default = "super::empty")]
    params: Value,
}

struct PlayerHost {
    page_failure: Option<&'static str>,
    prefetch: bool,
    locale: &'static str,
    scope: std::sync::Arc<std::sync::atomic::AtomicBool>,
    events: async_channel::Sender<AppEvent>,
    started: Instant,
    online: crate::main_window::setup::Online,
}

impl PlayerHost {
    fn web_for(
        &self,
        access: &WebAccess<'_>,
        operation: WebOperation,
        active: impl Fn() -> bool,
    ) -> Result<Value, String> {
        if self.prefetch {
            return Err("Web requests are unavailable during prefetch.".into());
        }
        let network = matches!(operation, WebOperation::Request { .. } | WebOperation::ProbeAudio { .. });
        if network && !self.online.allowed() {
            return Err("Network access denied.".into());
        }
        honeyamp_core::net::account::web::call(
            access,
            operation,
            self.started + Duration::from_secs(6),
            || active() && (!network || self.online.allowed()),
            self.online.server(&access.manifest.id),
        )
    }

    fn get_for(&self, plugin: &str, params: Value, active: impl Fn() -> bool) -> Result<Value, String> {
        http::get_for_server(
            params,
            self.started + Duration::from_secs(6),
            || active() && self.online.allowed(),
            self.online.server(plugin),
        )
    }

    fn new(cx: &App) -> Self {
        let scope = cx
            .try_global::<Directory>()
            .map(|d| d.changes.revisions.scope.lock().expect("library scope").clone())
            .unwrap_or_default();
        Self::with_scope(cx, scope)
    }

    fn with_scope(cx: &App, scope: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            page_failure: None,
            prefetch: false,
            locale: honeyamp_i18n::locale(),
            scope,
            online: crate::main_window::setup::plugin_network(cx),
            events: app::state(cx).events.clone(),
            started: Instant::now(),
        }
    }
}

impl Host for PlayerHost {
    fn web_request(&mut self, access: &WebAccess<'_>, operation: WebOperation) -> Result<Value, String> {
        self.web_for(access, operation, || true)
    }

    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        self.get_for(plugin, params, || true)
    }

    fn account_request(
        &mut self,
        account: &honeyamp_plugins::manifest::Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        honeyamp_core::net::account::request(account, key, params, false, self.started + Duration::from_secs(6), || {
            self.online.allowed() && current()
        })
    }

    fn deadline(&self) -> Option<Instant> {
        Some(self.started + Duration::from_secs(7))
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if self.started.elapsed() >= Duration::from_secs(6) {
            return Err("plugin deadline exceeded".into());
        }
        if method == "http.get" {
            // Delegated calls have no trusted plugin identity for a private server.
            return http::get(params, self.started + Duration::from_secs(6), || self.online.allowed());
        }
        if matches!(method, "history.read" | "history.counts") {
            return history::call(method, params);
        }
        let (method, params) = match method {
            "playback.command" => {
                let command = params["command"].as_str().ok_or("missing playback command")?;
                let parsed = honeyamp_core::command::parse(command).map_err(|e| e.to_string())?;
                if !matches!(
                    parsed,
                    Command::Play
                        | Command::Pause
                        | Command::PlayPause
                        | Command::Stop
                        | Command::Next
                        | Command::Previous
                        | Command::NextAlbum
                        | Command::PreviousAlbum
                        | Command::Volume(_)
                        | Command::Seek(_)
                        | Command::ToggleMute
                        | Command::Shuffle(_)
                        | Command::Repeat(_)
                ) {
                    return Err("not a playback command".into());
                }
                ("command.run", json!({"command":command}))
            }
            "player.state"
            | "events.read"
            | "queue.list"
            | "library.albums"
            | "library.tracks"
            | "playlists.list"
            | "playlists.get"
            | "playlists.create"
            | "playlists.rename"
            | "playlists.replace"
            | "playlists.splice"
            | "playlists.set_cover"
            | "playlists.delete" => (method, params),
            "playback.pause" | "playback.play" | "playback.next" | "playback.previous" | "playback.toggle" => {
                let command = match method {
                    "playback.pause" => "pause",
                    "playback.play" => "play",
                    "playback.next" => "next",
                    "playback.previous" => "previous",
                    _ => "play-pause",
                };
                ("command.run", json!({"command":command}))
            }
            _ => return Err("unsupported host method".into()),
        };
        let text = json!({"api":1,"method":method,"params":params}).to_string();
        let response = if method.starts_with("playlists.") {
            let (reply, rx) = std::sync::mpsc::sync_channel(1);
            self.events
                .try_send(AppEvent::PluginPlaylist { text, reply, scope: self.scope.clone() })
                .map_err(|_| "player unavailable")?;
            rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "playlist operation timed out")?
        } else {
            app::ask_app(&self.events, Request::Api(text))
        };
        match response {
            Reply::Ok(Some(text)) => {
                let mut value: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                if let Some(result) = value.get_mut("result") {
                    Ok(result.take())
                } else {
                    Err(value["error"]["message"].as_str().unwrap_or("host call failed").to_owned())
                }
            }
            _ => Err("player unavailable".into()),
        }
    }
}

pub(super) fn review(id: Value, input: Value, sender: SyncSender<Reply>, cx: &mut App) {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        path: std::path::PathBuf,
    }
    let file = match params::<File>(input) {
        Ok(file) if file.path.is_absolute() && app::is_package(&file.path) => file,
        result => {
            let error = result.err().unwrap_or_else(|| ApiError::invalid("Expected an absolute path to a .hamp file."));
            let _ = sender.send(reply(&id, Err(error)));
            return;
        }
    };
    app::with_main_window(true, cx, move |opened, cx| {
        let response = opened.map_err(|e| ApiError::new("unavailable", e)).and_then(|handle| {
            if handle.update(cx, |view, window, cx| view.review_local_file(file.path, window, cx)).unwrap_or(false) {
                Ok(json!({"accepted":true}))
            } else {
                Err(ApiError::new("busy", "Finish the current dialog before opening another package."))
            }
        });
        let _ = sender.send(reply(&id, response));
    });
}

pub(super) fn open_registry() -> Result<Registry, String> {
    let dir = honeyamp_core::paths::data_dir().ok_or("No user profile.")?;
    Registry::open(&dir.join("plugins.sqlite")).map_err(|_| honeyamp_i18n::tr("plugins-database-unavailable").into())
}

/// Browsing a source must never mutate playback or the user's library, even
/// when the plugin has broader permissions for explicit actions.
struct BrowseHost(PlayerHost);

impl BrowseHost {
    // A provider can recover with a second request. Only override its error when
    // the host still has a more specific reason for the failure.
    fn page_error(&self, message: String) -> String {
        self.0.page_failure.map_or(message, str::to_owned)
    }

    fn record_account_result(&mut self, result: &Result<Value, String>) {
        use honeyamp_core::net::account::SIGN_IN;
        self.0.page_failure = match result {
            Ok(reply) if reply["status"] == 401 || reply["signed_in"] == false => Some(SIGN_IN),
            Err(message) if message == SIGN_IN => Some(SIGN_IN),
            Err(message) if message == RESPONSE_TOO_LARGE => Some(RESPONSE_TOO_LARGE),
            _ => None,
        };
    }

    fn record_public_result(&mut self, result: &Result<Value, String>) {
        // A public endpoint cannot establish or invalidate an account session.
        if self.0.page_failure != Some(honeyamp_core::net::account::SIGN_IN) {
            self.0.page_failure = matches!(result, Err(e) if e == RESPONSE_TOO_LARGE).then_some(RESPONSE_TOO_LARGE);
        }
    }
}

impl Host for BrowseHost {
    fn web_request(&mut self, access: &WebAccess<'_>, operation: WebOperation) -> Result<Value, String> {
        let result = self.0.web_for(access, operation, || true);
        // A successful token removal after 401 lets the plugin offer a retry
        // using the original sign-in fields.
        self.record_account_result(&result);
        result
    }

    fn account_active(&self, key: &str) -> bool {
        honeyamp_core::net::account::has_session(key)
    }

    fn locale(&self) -> Option<&str> {
        Some(self.0.locale)
    }

    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        let result = self.0.http_get(plugin, params);
        self.record_public_result(&result);
        result
    }

    fn account_request(
        &mut self,
        account: &honeyamp_plugins::manifest::Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        if self.0.prefetch {
            return honeyamp_core::net::account::prefetch(
                account,
                key,
                params,
                self.0.started + Duration::from_secs(6),
                || self.0.online.allowed() && current(),
            );
        }
        let result = honeyamp_core::net::account::request(
            account,
            key,
            params,
            true,
            self.0.started + Duration::from_secs(6),
            || self.0.online.allowed() && current(),
        );
        self.record_account_result(&result);
        result
    }

    fn deadline(&self) -> Option<Instant> {
        self.0.deadline()
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "http.get" => {
                let result = self.0.call(method, params);
                self.record_public_result(&result);
                result
            }
            "library.tracks" | "library.albums" | "playlists.list" | "playlists.get" | "history.read"
            | "history.counts" => self.0.call(method, params),
            _ => Err("operation unavailable during source browsing".into()),
        }
    }
}

fn source_token(digest: [u8; 32], session: u64) -> String {
    let package = digest.iter().map(|b| format!("{b:02x}")).collect::<String>();
    format!("{package}.{session:016x}")
}

fn source_call(registry: &Registry, method: &str, input: Value, host: PlayerHost) -> Answer {
    let invalid = |e| ApiError::new("source_unavailable", e);
    let id = registry
        .selections()
        .map_err(|e| invalid(e.to_string()))?
        .remove(source::SOURCE)
        .ok_or_else(|| invalid("No music source selected.".to_owned()))?;
    let item = registry.get(&id).map_err(|e| invalid(e.to_string()))?;
    let session = item.session.ok_or_else(|| invalid(SOURCE_CHANGED.to_owned()))?;
    let token = source_token(item.digest, session);
    let req = if method == "describe" {
        super::no_params(input)?;
        source::Request::Describe
    } else {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            source: String,
            params: Value,
        }
        let input: Input = params(input)?;
        if input.source != token {
            return Err(invalid(SOURCE_CHANGED.to_owned()));
        }
        let interface = if method == "resolve" { source::PLAYBACK } else { source::SOURCE };
        source::Request::parse(interface, method, input.params).map_err(ApiError::invalid)?
    };
    let mut host = BrowseHost(host);
    let reply = registry
        .invoke_source_at(&id, item.digest, session, &req, &mut host)
        .map_err(|error| invalid(host.page_error(error)))?;
    Ok(json!({"source":token,"plugin":id,"result":reply}))
}

fn run(method: &str, input: Value, host: PlayerHost) -> Answer {
    let path = honeyamp_core::paths::data_dir()
        .ok_or_else(|| ApiError::new("unavailable", "No user profile."))?
        .join("plugins.sqlite");
    let registry = Registry::open(&path).map_err(|e| ApiError::new("plugin_error", e))?;
    dispatch(&registry, method, input, host)
}

fn dispatch(registry: &Registry, method: &str, input: Value, mut host: PlayerHost) -> Answer {
    if let Some(method) = method.strip_prefix("source.") {
        return source_call(registry, method, input, host);
    }
    if method == "plugins.list" {
        return super::queries::page(
            registry.list().map_err(|e| ApiError::new("plugin_error", e))?.into_iter(),
            input,
            |p, q| p.manifest.id.to_lowercase().contains(q) || p.manifest.name.to_lowercase().contains(q),
            |p| json!({"manifest":p.manifest,"enabled":p.enabled,"source":p.source,"rollback":p.rollback.is_some()}),
        );
    }
    let call: Call = params(input)?;
    registry.invoke(&call.id, &call.method, call.params, &mut host).map_err(|e| ApiError::new("plugin_error", e))
}

pub(super) fn answer(id: Value, method: String, input: Value, sender: SyncSender<Reply>, cx: &App) {
    let host = PlayerHost::new(cx);
    let worker = sender.clone();
    let request_id = id.clone();
    if let Err(error) = std::thread::Builder::new().name("ha-plugin".into()).spawn(move || {
        let _ = worker.send(reply(&request_id, run(&method, input, host)));
    }) {
        let _ = sender.send(reply(&id, Err(ApiError::new("unavailable", error))));
    }
}

/// Cache discovery metadata only. Every invocation checks live grants in the registry.
#[derive(Default)]
struct Directory {
    external_service: std::sync::Arc<std::sync::OnceLock<Option<String>>>,
    track_radio: std::sync::Arc<std::sync::OnceLock<bool>>,
    export_folders: BTreeMap<String, String>,
    loaded: bool,
    changes: rules::Changes,
    search_revision: u64,
    // A rescan invalidates edits based on old track IDs, but a notification
    // can still read the current playlists until the selected source changes.
    listener_scope: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rules: Option<SourceId>,
    local: bool,
    background: background::Actions,
    actions: Vec<(String, String, String)>,
    names: BTreeMap<String, String>,
    aliases: BTreeMap<String, String>,
    item_actions: BTreeMap<(String, String), String>,
    transport: Option<String>,
    sources: BTreeMap<String, String>,
    source: Option<SourceId>,
    resolver: bool,
    offline_provider: bool,
    source_settings: BTreeMap<String, Value>,
    approved: Approved,
    batched: BTreeSet<String>,
    metadata: MetadataCache,
    pages: std::sync::Arc<live::Pages>,
    warmer: Option<live::Warmer>,
    running: usize,
    pending: Option<TransportQueue>,
}
/// A package digest can stay the same across several sign-ins.
type Approved = BTreeMap<String, ([u8; 32], u64)>;

impl Directory {
    fn invalidate_source(&mut self) {
        self.search_revision = self.search_revision.wrapping_add(1);
        std::mem::take(&mut self.listener_scope).store(true, std::sync::atomic::Ordering::Release);
    }

    fn session(&self, id: &str, digest: [u8; 32]) -> Option<u64> {
        let &(build, session) = self.approved.get(id)?;
        (build == digest).then_some(session)
    }
}

impl gpui::Global for Directory {}

const TRANSPORT: &str = "honeyamp.transport";
const RULES: &str = "honeyamp.playlist-rules";

pub(crate) fn rule_provider(cx: &App) -> Option<SourceId> {
    if active_library(cx).is_some() {
        return None;
    }
    cx.try_global::<Directory>()?.rules.clone()
}

pub(crate) fn set_directory(list: &[Installed], selected: &BTreeMap<String, String>, cx: &mut App) {
    notifications::sync(list, cx);
    let grants = list
        .iter()
        .filter(|e| e.enabled)
        .filter_map(|e| {
            Some((
                e.manifest.id.clone(),
                honeyamp_core::player::StreamGrant {
                    digest: e.digest,
                    session: e.session?,
                    queue_predecessors: e.queue_predecessors.clone(),
                },
            ))
        })
        .collect();
    crate::player::with(cx, |p, _| p.source_request(honeyamp_core::player::Request::StreamGrants(grants)));
    let directory = cx.default_global::<Directory>();
    let start = directory.background.sync(list);
    let previous_session = directory.source.as_ref().and_then(|(id, digest)| directory.session(id, *digest));
    let approved: Approved = list
        .iter()
        .filter(|e| e.enabled)
        .filter_map(|e| Some((e.manifest.id.clone(), (e.digest, e.session?))))
        .collect();
    let retired: Vec<_> = directory
        .approved
        .iter()
        .filter(|(id, grant)| approved.get(*id) != Some(*grant))
        .map(|(id, _)| id.clone())
        .collect();
    let grants_changed = directory.approved != approved;
    if grants_changed {
        directory.metadata = MetadataCache::default();
        directory.approved = approved;
    }
    directory.batched.clear();
    directory.actions.clear();
    directory.names.clear();
    directory.export_folders.clear();
    let locale = honeyamp_i18n::locale();
    directory.sources.clear();
    directory.aliases.clear();
    directory.item_actions.clear();
    directory.transport = None;
    let previous_rules = directory.rules.take();
    directory.changes.automatic = false;
    let previous = directory.source.take();
    directory.resolver = false;
    directory.offline_provider = false;
    let previous_settings = std::mem::take(&mut directory.source_settings);
    for entry in list.iter().filter(|e| e.enabled) {
        let manifest = &entry.manifest;
        directory.names.insert(manifest.id.clone(), manifest.translated_name(locale).to_owned());
        if let Some(folder) = &manifest.mp3_export_folder {
            directory.export_folders.insert(manifest.id.clone(), folder.clone());
        }
        if selected.get(RULES) == Some(&manifest.id)
            && manifest.provides.get(RULES).is_some_and(|v| v.major == 1 && v.pre.is_empty())
        {
            directory.rules = Some((manifest.id.clone(), entry.digest));
            directory.changes.automatic = manifest.provides[RULES].minor >= 1;
        }
        let playback = manifest.provides.get(source::PLAYBACK).filter(|v| v.major == 1 && v.pre.is_empty());
        if playback.is_some_and(|v| v.minor >= 1) {
            directory.batched.insert(manifest.id.clone());
        }
        if manifest.provides.get(source::SOURCE).is_some_and(|v| v.major == 1 && v.pre.is_empty()) {
            directory.sources.insert(manifest.id.clone(), manifest.translated_name(locale).to_owned());
            if selected.get(source::SOURCE) == Some(&manifest.id) {
                directory.source = Some((manifest.id.clone(), entry.digest));
                directory.resolver = playback.is_some();
                directory.offline_provider = manifest.provides_offline();
                directory.source_settings.clone_from(&entry.settings);
            }
        }
        if selected.get(TRANSPORT) == Some(&manifest.id)
            && manifest.provides.get(TRANSPORT).is_some_and(|v| v.major == 1 && v.pre.is_empty())
        {
            directory.transport = Some(manifest.id.clone());
        }
        for (id, action) in &manifest.actions {
            if action.targets.contains(&honeyamp_plugins::manifest::ActionTarget::Item) {
                directory.item_actions.insert(
                    (manifest.id.clone(), id.clone()),
                    manifest.translated_action(locale, id, &action.label).to_owned(),
                );
                // The palette exposes a single toggle for these item actions.
                if matches!(id.as_str(), "like" | "unlike") || selected.get(source::SOURCE) != Some(&manifest.id) {
                    continue;
                }
            }
            if let Some(alias) = &action.command {
                directory.aliases.insert(format!("plugin {} {id}", manifest.id), alias.clone());
            }
            directory.actions.push((
                format!("plugin {} {id}", manifest.id),
                manifest.translated_action(locale, id, &action.label).to_owned(),
                if locale != "en" && manifest.translations.get(locale).is_some_and(|t| t.actions.contains_key(id)) {
                    String::new()
                } else {
                    action.description.clone()
                },
            ));
        }
    }
    let source_changed = directory.source != previous;
    let session = directory.source.as_ref().and_then(|(id, digest)| directory.session(id, *digest));
    let account_changed = !source_changed && previous_session != session;
    let settings_changed = directory.source_settings != previous_settings;
    if source_changed || settings_changed || account_changed {
        directory.invalidate_source();
        directory.external_service = Default::default();
        directory.track_radio = Default::default();
    }
    if source_changed || settings_changed || grants_changed {
        directory.invalidate_pages();
    }
    let rules_changed = previous_rules != directory.rules;
    let cleanup = grants_changed || !directory.loaded;
    directory.loaded = true;
    if source_changed || rules_changed {
        directory.changes.invalidate();
    }
    if source_changed {
        directory.local = false;
        super::interrupt_playlists(true, cx);
        super::queries::playlists_changed(cx);
    }
    for id in retired {
        radio::retire(&id, cx);
        external::retire(&id, cx);
    }
    if account_changed {
        session_changed(cx);
    }
    if cleanup {
        cx.background_spawn(async {
            if let Ok(registry) = open_registry()
                && let Ok(keys) = registry.retired_accounts()
            {
                for key in keys {
                    if honeyamp_core::net::account::logout(&key).is_ok() {
                        let _ = registry.account_removed(&key);
                    }
                }
            }
        })
        .detach();
    }
    cx.defer(move |cx| {
        if rules_changed || source_changed {
            rules::schedule(cx);
        }
        if source_changed || settings_changed {
            close_source_search(cx);
        }
        if let Some(window) = app::main_window(cx) {
            let _ = window.update(cx, |main, window, cx| {
                if grants_changed {
                    main.reset_playlist_metadata(cx);
                }
                if source_changed {
                    main.switch_playlist_library(cx);
                    main.sync_source(window, cx);
                } else if settings_changed && !account_changed {
                    main.refresh_source(cx);
                }
            });
        }
    });
    for (id, name) in start {
        if let Err(error) = background::toggle(&id, &name, None, cx) {
            app::notify_main_window(format!("{} · {error}", plugin_name(&id, cx)), cx);
        }
    }
}

pub(crate) type SourceId = (String, [u8; 32]);

pub(crate) fn approved_source(source: &SourceId, cx: &App) -> bool {
    active_session(source, cx).is_some()
}

/// Includes deselected providers that still own tracks in the queue.
pub(crate) fn active_session(source: &SourceId, cx: &App) -> Option<u64> {
    cx.try_global::<Directory>()?.session(&source.0, source.1)
}

pub(crate) fn batch_metadata(source: &SourceId, cx: &App) -> bool {
    cx.try_global::<Directory>().is_some_and(|d| d.batched.contains(&source.0))
}

/// A device owns playback and its queue. A source may also resolve tracks for saved playlists.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ServicePlayback {
    pub resolver: bool,
    pub external: bool,
    pub other_device: bool,
}

impl ServicePlayback {
    pub(crate) fn accepts(self, item: &source::Item, placement: Option<super::Placement>) -> bool {
        self.supports(
            item,
            &match placement {
                Some(super::Placement::Next) => Command::PlayNext,
                Some(super::Placement::End) => Command::QueueAdd,
                None => Command::Activate,
            },
        )
    }

    pub(crate) fn supports(self, item: &source::Item, command: &Command) -> bool {
        use source::Kind;
        if item.id.trim().is_empty() {
            return false;
        }
        let track = item.kind == Kind::Track && item.play;
        let collection = item.open && matches!(item.kind, Kind::Album | Kind::Playlist);
        if self.other_device {
            return false;
        }
        let playable = if self.external {
            track || collection
        } else {
            self.resolver && (track || collection || item.kind == Kind::Artist && item.open)
        };
        match command {
            Command::Activate | Command::PlayAlbum | Command::PlaySelection => playable,
            Command::QueueAdd => playable && (!self.external || track),
            Command::PlayNext => playable && !self.external,
            _ => false,
        }
    }
}

impl Directory {
    fn playback(&self, source: &SourceId, owner: Option<&external::DeviceOwner>) -> ServicePlayback {
        if self.local || self.source.as_ref() != Some(source) {
            return ServicePlayback::default();
        }
        let Some(session) = self.session(&source.0, source.1) else { return ServicePlayback::default() };
        let external = self.external_service.get().is_some_and(Option::is_some);
        let other_device = owner.is_some_and(|o| !external || &o.source != source || o.session != session);
        ServicePlayback { resolver: self.resolver, external, other_device }
    }
}

pub(crate) fn service_playback(source: &SourceId, cx: &App) -> ServicePlayback {
    cx.try_global::<Directory>().map(|d| d.playback(source, external::requested_owner(cx))).unwrap_or_default()
}

pub(crate) fn current_stream(remote: &Remote, cx: &App) -> bool {
    remote.session.is_some()
        && cx.try_global::<Directory>().and_then(|d| d.session(&remote.provider, remote.digest)) == remote.session
}

pub(crate) fn stream_available(item: &honeyamp_core::net::playback::Remote, cx: &App) -> bool {
    crate::main_window::setup::plugin_network(cx).allowed() && current_stream(item, cx)
}

pub(crate) fn mp3_export_folder(source: &SourceId, cx: &App) -> Option<String> {
    let directory = cx.try_global::<Directory>()?;
    if !approved_source(source, cx) {
        return None;
    }
    directory.export_folders.get(&source.0).cloned()
}

/// Opening the local library with :source clears the default service, not its grants.
pub(crate) fn playlist_export_source(provider: &str, cx: &App) -> Option<SourceId> {
    cx.try_global::<Directory>()?.playlist_export_source(provider)
}

impl Directory {
    fn playlist_export_source(&self, provider: &str) -> Option<SourceId> {
        self.export_folders.get(provider)?;
        let &(digest, _) = self.approved.get(provider)?;
        if self.source.as_ref().is_some_and(|(id, hash)| id != provider || *hash != digest) {
            return None;
        }
        Some((provider.to_owned(), digest))
    }
}

#[test]
fn local_playlist_export_requires_the_same_enabled_package_and_an_export_grant() {
    let source = ("music".to_owned(), [1; 32]);
    let mut directory = Directory::default();
    directory.approved.insert(source.0.clone(), (source.1, 7));
    assert_eq!(directory.playlist_export_source("music"), None);
    directory.export_folders.insert(source.0.clone(), "Music".into());
    assert_eq!(directory.playlist_export_source("music").as_ref(), Some(&source));
    directory.source = Some(source.clone());
    assert_eq!(directory.playlist_export_source("music").as_ref(), Some(&source));
    directory.source = Some(("other".to_owned(), source.1));
    assert_eq!(directory.playlist_export_source("music"), None);
    directory.source = Some(("music".to_owned(), [2; 32]));
    assert_eq!(directory.playlist_export_source("music"), None);
    directory.source = None;
    directory.approved.clear();
    assert_eq!(directory.playlist_export_source("music"), None);
}

pub(crate) fn music_sources(cx: &App) -> BTreeMap<String, String> {
    let Some(directory) = cx.try_global::<Directory>() else { return BTreeMap::new() };
    directory.sources.clone()
}

impl Directory {
    fn returning_to_service(&self, requested: Option<&str>) -> bool {
        self.local && self.source.as_ref().is_some_and(|(id, _)| Some(id.as_str()) == requested)
    }
}

#[test]
fn rescanning_keeps_playlist_listeners_live_but_switching_sources_cancels_them() {
    use std::sync::atomic::Ordering;
    let mut directory = Directory::default();
    let reader = directory.listener_scope.clone();
    let writer = directory.changes.revisions.scope.lock().unwrap().clone();
    directory.changes.invalidate();
    assert!(writer.load(Ordering::Acquire));
    assert!(!reader.load(Ordering::Acquire));
    directory.invalidate_source();
    assert!(reader.load(Ordering::Acquire));
    assert!(!directory.listener_scope.load(Ordering::Acquire));
    assert_eq!(directory.search_revision, 1);
}

#[test]
fn selecting_the_playback_service_again_leaves_local_browsing() {
    let mut directory = Directory { local: true, source: Some(("music".into(), [1; 32])), ..Default::default() };
    assert!(directory.returning_to_service(Some("music")));
    assert!(!directory.returning_to_service(None));
    assert!(!directory.returning_to_service(Some("other")));
    directory.local = false;
    assert!(!directory.returning_to_service(Some("music")));
}

pub(crate) fn select_source(id: Option<String>, cx: &mut App) {
    // A local jump leaves the service selected for playback. Selecting it
    // again does not change the registry, so no directory event will reopen it.
    select_source_then(id.clone(), cx, move |cx| {
        if cx.try_global::<Directory>().is_some_and(|d| d.returning_to_service(id.as_deref()))
            && let Some(handle) = app::main_window(cx)
        {
            let _ = handle.update(cx, |main, window, cx| main.return_to_service(window, cx));
        }
    });
}

pub(crate) fn select_source_then(id: Option<String>, cx: &mut App, after: impl FnOnce(&mut App) + 'static) {
    let turn = directory_update(cx);
    cx.spawn(async move |cx| {
        let _turn = turn.await;
        let result = cx
            .background_spawn(async move {
                let mut registry = open_registry()?;
                registry.select(source::SOURCE, id.as_deref()).map_err(|e| e.to_string())?;
                Ok::<_, String>((
                    registry.list().map_err(|e| e.to_string())?,
                    registry.selections().map_err(|e| e.to_string())?,
                ))
            })
            .await;
        cx.update(|cx| match result {
            Ok((list, selections)) => {
                set_directory(&list, &selections, cx);
                cx.defer(after);
            }
            Err(error) => app::notify_main_window(error, cx),
        });
    })
    .detach();
}

pub(crate) fn selected_source(cx: &App) -> Option<SourceId> {
    cx.try_global::<Directory>()?.source.clone()
}

/// A login or a change of client can replace a session without changing
/// either the selected provider or the approved package.
fn session_changed(cx: &mut App) {
    cx.defer(close_source_search);
    if let Some(window) = app::main_window(cx) {
        let _ = window.update(cx, |main, _, cx| main.account_changed(cx));
    }
}

/// Changes whenever a pending query could reach a different library or account.
pub(crate) fn search_revision(cx: &App) -> u64 {
    cx.try_global::<Directory>().map_or(0, |d| d.search_revision)
}

pub(crate) fn active_library(cx: &App) -> Option<SourceId> {
    let d = cx.try_global::<Directory>()?;
    if d.local { None } else { d.source.clone() }
}

pub(crate) fn browse_local(local: bool, cx: &mut App) {
    let directory = cx.default_global::<Directory>();
    if directory.local != local {
        directory.invalidate_pages();
        directory.local = local;
        directory.invalidate_source();
        directory.changes.invalidate();
        super::interrupt_playlists(true, cx);
        super::queries::playlists_changed(cx);
        cx.defer(close_source_search);
        if local {
            cx.defer(rules::schedule);
        }
    }
}

fn close_source_search(cx: &mut App) {
    if let Some(window) = app::popup_handle(cx) {
        let _ = window.update(cx, |popup, window, cx| popup.hide(window, cx));
    }
    if let Some(window) = app::main_window(cx) {
        let _ = window.update(cx, |main, window, cx| main.close_search(window, cx));
    }
}

pub(crate) fn invalidate_collection(
    (id, digest): SourceId,
    cx: &mut App,
) -> impl FnOnce() -> Result<(), String> + Send + 'static {
    cx.default_global::<Directory>().invalidate_pages();
    move || {
        let registry = open_registry()?;
        if let Ok(key) = registry.account_key(&id, digest) {
            honeyamp_core::net::account::invalidate_reads(&key);
        }
        Ok(())
    }
}

pub(crate) fn external_item(source: &SourceId, item: &source::Item, placement: Option<super::Placement>, cx: &mut App) {
    let playback = service_playback(source, cx);
    if playback.external && playback.accepts(item, placement) {
        external_selection(source, item.kind, &item.id, item.event_context.as_deref(), placement, None, cx);
    }
}

pub(crate) fn external_selection(
    source: &SourceId,
    kind: source::Kind,
    id: &str,
    context: Option<&str>,
    placement: Option<super::Placement>,
    mut selection: Option<external::Selection>,
    cx: &mut App,
) {
    if id.trim().is_empty()
        || !matches!(kind, source::Kind::Track | source::Kind::Album | source::Kind::Playlist)
        || placement == Some(super::Placement::Next)
        || placement.is_some() && kind != source::Kind::Track
    {
        return;
    }
    let directory = cx.default_global::<Directory>();
    let action =
        directory.source.as_ref().filter(|s| *s == source).and_then(|_| directory.external_service.get()?.clone());
    if let Some(list) = &mut selection
        && context.is_none()
    {
        // A context-free selection sends a bounded list to the device.
        list.rows.truncate(list.index.saturating_add(100));
    }
    let following = selection
        .as_ref()
        .filter(|_| context.is_none() && kind == source::Kind::Track && placement.is_none())
        .map(|s| s.rows.iter().skip(s.index + 1).take(99).map(|row| row.id.clone()).collect())
        .unwrap_or_default();
    let result =
        background::select_item(source, action.as_deref(), kind, (id, context, following), placement.is_some(), cx);
    match result {
        Err(message) => crate::app::notify_main_window(message, cx),
        Ok(chip) if placement.is_none() => external::set_pending(chip, source, selection, cx),
        Ok(_) => {}
    }
}

pub(crate) const SOURCE_CHANGED: &str = "Music source changed.";

pub(crate) fn source_job(
    (id, digest): SourceId,
    req: source::Request,
    preview: impl Into<Option<async_channel::Sender<source::Page>>>,
    cx: &mut App,
) -> impl FnOnce() -> Result<source::Reply, String> + Send + 'static {
    let mut host = BrowseHost(PlayerHost::new(cx));
    let locale = host.0.locale;
    let preview = preview.into();
    let media = preview.as_ref().and_then(|_| crate::player::with(cx, |p, _| p.media_cache()));
    let pages = cx.default_global::<Directory>().pages.clone();
    let directory = cx.default_global::<Directory>();
    let session = directory.session(&id, digest);
    let service = directory
        .source
        .as_ref()
        .filter(|(name, hash)| name == &id && hash == &digest)
        .map(|_| (directory.external_service.clone(), directory.track_radio.clone()));
    let warm = live::warmer(cx);
    move || {
        let session = session.ok_or(SOURCE_CHANGED)?;
        let registry = open_registry()?.with_module_cache(&pages.modules);
        if registry.session_epoch(&id, digest).ok() != Some(session) {
            return Err(SOURCE_CHANGED.into());
        }
        let online = host.0.online.clone();
        let scope = host.0.scope.clone();
        let active = || {
            online.allowed() && locale == honeyamp_i18n::locale() && !scope.load(std::sync::atomic::Ordering::Acquire)
        };
        let live = (live::eligible(&req) && active() && online.server(&id).is_none())
            .then(|| live::Scope::new(&registry, (id.clone(), digest), session, locale))
            .flatten();
        let Some(live) = live else {
            drop(preview);
            let reply =
                registry.invoke_source_at(&id, digest, session, &req, &mut host).map_err(|e| host.page_error(e))?;
            if let (Some((external, radio)), source::Reply::Descriptor(descriptor)) = (service, &reply) {
                let _ = external.set(descriptor.external_service.clone());
                let _ = radio.set(descriptor.track_radio);
            }
            return Ok(reply);
        };
        let current =
            || active() && !pages.retired.load(std::sync::atomic::Ordering::Acquire) && live.current(&registry);
        if !current() {
            return Err(SOURCE_CHANGED.into());
        }
        let reply = pages.cache.load((live.clone(), req.clone()), || {
            let cache = media
                .as_ref()
                .and_then(|media| honeyamp_core::media_cache::SourceCache::new(&registry, &id, digest, media, locale));
            if let Some(preview) = &preview
                && let Some(page) = cache.as_ref().and_then(|cache| cache.preview(&req))
                && current()
            {
                let _ = preview.try_send(page);
            }
            drop(preview);
            let reply =
                registry.invoke_source_at(&id, digest, session, &req, &mut host).map_err(|e| host.page_error(e))?;
            if let (Some(cache), source::Reply::Page(page)) = (cache, &reply)
                && current()
            {
                cache.save_preview(&req, page);
            }
            Ok(reply)
        })?;
        if !current() {
            return Err(SOURCE_CHANGED.into());
        }
        if let source::Reply::Page(page) = &reply {
            warm(live, page);
        }
        Ok(reply)
    }
}

#[derive(Default)]
struct DirectoryUpdates(Option<async_channel::Receiver<()>>);
impl gpui::Global for DirectoryUpdates {}

/// Take snapshots and publish them in order across Settings window lifetimes.
/// Only registry work uses this queue. Catalog downloads run independently.
pub(crate) fn directory_update(cx: &mut App) -> impl Future<Output = async_channel::Sender<()>> + use<> {
    let (done, next) = async_channel::bounded(1);
    let previous = cx.default_global::<DirectoryUpdates>().0.replace(next);
    async move {
        if let Some(previous) = previous {
            let _ = previous.recv().await;
        }
        done
    }
}

async fn read_directory(cx: &mut gpui::AsyncApp) {
    let job = cx.background_spawn(async move {
        let registry = open_registry().ok()?;
        Some((registry.list().ok()?, registry.selections().ok()?))
    });
    if let Some((list, selections)) = job.await {
        cx.update(|cx| set_directory(&list, &selections, cx));
    }
}

pub(crate) fn load_directory(cx: &mut App) {
    let turn = directory_update(cx);
    cx.spawn(async move |cx| {
        let _turn = turn.await;
        read_directory(cx).await;
    })
    .detach();
}

pub(crate) fn supports_likes(cx: &App) -> bool {
    cx.try_global::<Directory>().is_some_and(|d| !d.local && like_actions(d).is_some())
}

// Local browsing leaves the selected service in charge of its queued tracks.
fn like_actions(directory: &Directory) -> Option<impl Fn(&Remote) -> Option<&'static str> + '_> {
    let (id, digest) = directory.source.as_ref()?;
    let declared = |action: &str| directory.item_actions.contains_key(&(id.clone(), action.into()));
    let like = declared("like");
    let unlike = declared("unlike");
    (like || unlike).then_some(move |remote: &Remote| {
        if remote.provider != *id
            || remote.digest != *digest
            || remote.session.is_none()
            || remote.session != directory.session(id, *digest)
        {
            return None;
        }
        match remote.like_action()? {
            "like" if like => Some("like"),
            "unlike" if unlike => Some("unlike"),
            _ => None,
        }
    })
}

pub(crate) fn stream_like_actions(cx: &App) -> Option<impl Fn(&Remote) -> Option<&'static str> + '_> {
    like_actions(cx.try_global::<Directory>()?)
}

pub(crate) fn supports_playing_like(cx: &mut App) -> bool {
    if selected_source(cx).is_none() {
        return false;
    }
    crate::player::with(cx, |p, cx| {
        let snapshot = p.snapshot()?;
        let remote = snapshot.state.now_playing.as_ref()?.remote.as_deref()?;
        stream_like_actions(cx)?(remote)
    })
    .is_some()
}

pub(crate) fn stream_like(remote: &Remote, item: source::Item, cx: &mut App) -> Result<bool, String> {
    let Some(action) = stream_like_actions(cx).and_then(|actions| actions(remote)) else { return Ok(false) };
    if item.kind != source::Kind::Track || item.id != remote.id || !item.allows_action(action) {
        return Ok(false);
    }
    run_action(&remote.provider, action, Some((remote.digest, item)), cx)?;
    Ok(true)
}

#[test]
fn local_stream_likes_require_the_selected_package_and_both_action_declarations() {
    let mut directory = Directory { local: true, source: Some(("music".into(), [1; 32])), ..Default::default() };
    directory.approved.insert("music".into(), ([1; 32], 8));
    directory.item_actions.insert(("music".into(), "like".into()), "Like".into());
    let mut remote: Remote = serde_json::from_value(json!({
        "provider":"music", "digest":vec![1; 32], "id":"a", "title":"A",
        "artist":"B", "album":"C", "duration_ms":1000, "extension":"mp3"
    }))
    .unwrap();
    let action = like_actions(&directory).unwrap();
    assert_eq!(action(&remote), None);
    remote.actions = Some(vec!["like".into(), "unlike".into()]);
    assert_eq!(action(&remote), None);
    remote.session = Some(7);
    assert_eq!(action(&remote), None);
    remote.session = Some(8);
    assert_eq!(action(&remote), Some("like"));
    remote.liked = Some(true);
    assert_eq!(action(&remote), None);
    remote.liked = Some(false);
    remote.digest = [2; 32];
    assert_eq!(action(&remote), None);
    remote.digest = [1; 32];
    remote.provider = "other".into();
    assert_eq!(action(&remote), None);
}

pub(crate) fn item_actions(source: &SourceId, cx: &App) -> Vec<(String, String)> {
    let Some(directory) = cx.try_global::<Directory>() else { return Vec::new() };
    if active_library(cx).as_ref() != Some(source) {
        return Vec::new();
    }
    directory
        .item_actions
        .iter()
        .filter(|((id, _), _)| id == &source.0)
        .map(|((_, name), label)| (name.clone(), label.clone()))
        .collect()
}

pub(crate) fn plugin_name(id: &str, cx: &App) -> String {
    cx.try_global::<Directory>().and_then(|d| d.names.get(id)).cloned().unwrap_or_else(|| id.to_owned())
}

pub(crate) fn plugin_aliases(cx: &App) -> BTreeMap<String, String> {
    cx.try_global::<Directory>().map(|d| d.aliases.clone()).unwrap_or_default()
}

pub(crate) fn plugin_actions(cx: &App) -> Vec<(String, String, String)> {
    let Some(directory) = cx.try_global::<Directory>() else { return Vec::new() };
    let mut actions = directory.actions.clone();

    directory.background.label_running(&mut actions);
    actions
}

pub(crate) fn plugin_action(id: &str, action: &str, cx: &mut App) -> Result<(), String> {
    if background::handles(id, action, cx) {
        return background::toggle(id, action, None, cx);
    }
    let selected =
        if cx.try_global::<Directory>().is_some_and(|d| d.item_actions.contains_key(&(id.into(), action.into()))) {
            let source = active_library(cx).filter(|s| s.0 == id).ok_or_else(|| honeyamp_i18n::tr("app-none"))?;
            let row = app::main_window(cx)
                .and_then(|main| main.read(cx).ok()?.selected_source_item(&source, cx))
                .ok_or_else(|| honeyamp_i18n::tr("app-none"))?;
            Some((source.1, row))
        } else {
            None
        };
    run_action(id, action, selected, cx)
}

pub(crate) fn subject_action(source: &SourceId, item: source::Item, action: &str, cx: &mut App) -> Result<(), String> {
    if !item.allows_action(action) || !item_actions(source, cx).iter().any(|(id, _)| id == action) {
        return Err(honeyamp_i18n::tr("app-none").into());
    }
    run_action(&source.0, action, Some((source.1, item)), cx)
}

fn run_action(id: &str, action: &str, selected: Option<([u8; 32], source::Item)>, cx: &mut App) -> Result<(), String> {
    let mut host = PlayerHost::new(cx);
    let directory = cx.default_global::<Directory>();
    if directory.running + directory.background.count() >= 8 {
        return Err("Too many plugin actions in progress.".into());
    }
    let selected = match selected {
        Some((digest, item)) => Some((digest, directory.session(id, digest).ok_or(SOURCE_CHANGED)?, item)),
        None => None,
    };
    let session = selected.as_ref().map(|(_, session, _)| *session);
    directory.running += 1;
    let (id, action) = (id.to_owned(), action.to_owned());
    let track_like = matches!(action.as_str(), "like" | "unlike")
        && selected.as_ref().is_some_and(|(_, _, item)| item.kind == source::Kind::Track);
    let label = directory.names.get(&id).cloned().unwrap_or_else(|| id.clone());
    let source = selected.as_ref().map(|(digest, _, item)| ((id.clone(), *digest), item.kind, item.id.clone()));
    let (tx, rx) = async_channel::bounded(1);
    if let Err(e) = std::thread::Builder::new().name("ha-action".into()).spawn(move || {
        let result = open_registry().and_then(|registry| match selected {
            Some((digest, session, item)) => {
                let value = registry.invoke_item_action_at(&id, digest, session, &action, &item, &mut host)?;
                if let Some(link) = value.get("open_url") {
                    let entry = registry.get(&id).map_err(|e| e.to_string())?;
                    if !entry.enabled
                        || entry.digest != digest
                        || !link.as_str().is_some_and(|url| entry.manifest.allows_link(url))
                    {
                        return Err("Website access denied.".into());
                    }
                }
                Ok(value)
            }
            None => registry.invoke_action(&id, &action, &mut host),
        });
        let _ = tx.try_send(result);
    }) {
        directory.running -= 1;
        return Err(e.to_string());
    }
    cx.spawn(async move |cx| {
        let result = rx.recv().await.unwrap_or_else(|_| Err("Plugin stopped.".into()));
        cx.update(|cx| {
            let directory = cx.default_global::<Directory>();
            directory.running -= 1;
            if let Some(((id, digest), _, _)) = &source
                && directory.session(id, *digest) != session
            {
                return;
            }
            if let Some((source, ..)) = &source
                && directory.source.as_ref() != Some(source)
            {
                // A source switch rejects the reply, even if the service has
                // already handled the action. Never replay it on return.
                if let Some(window) = app::main_window(cx) {
                    let _ = window.update(cx, |main, _, _| main.expire_source_page(source));
                }
                return;
            }
            let local = directory.local;
            if let (Some((source, kind, item)), Ok(value)) = (source, &result) {
                let active = !local || track_like;
                let state = if active { source::ItemState::parse(&value["item_state"]) } else { None };
                let tabs = source::refresh_tabs(&value["refresh_tabs"]);
                if state.is_none()
                    && let Some(tabs) = tabs.as_deref()
                {
                    directory.invalidate_tabs(tabs);
                } else if active {
                    directory.invalidate_pages();
                }
                if kind == source::Kind::Track && state.is_some() {
                    directory.metadata.lock().expect("playlist metadata").remove(&(source.0.clone(), item.clone()));
                }
                if !local && let Some(url) = value["open_url"].as_str() {
                    cx.open_url(url);
                }
                if (state.is_some() || tabs.is_some())
                    && let Some(window) = app::main_window(cx)
                {
                    let _ = window.update(cx, |main, _, cx| {
                        if let Some(state) = state {
                            main.update_source_item(&source, kind, &item, &state, cx);
                        }
                        if let Some(tabs) = tabs {
                            main.refresh_source_collections(&source, &tabs, cx);
                        }
                    });
                }
            }
            if let Some(window) = app::main_window(cx) {
                let _ = window.update(cx, |main, w, cx| {
                    let message = match &result {
                        Ok(v) => v["message"].as_str(),
                        Err(e) => Some(e.as_str()),
                    };
                    if let Some(message) = message {
                        let text = message.chars().filter(|c| !c.is_control()).take(180).collect::<String>();
                        let text = format!("{label} · {text}");
                        if result.is_err() { main.notify_error(text, cx) } else { main.notify_user(text, w, cx) }
                    }
                });
            }
        });
    })
    .detach();
    Ok(())
}

// The guest proposes one replacement. It cannot change playback itself here,
// so failures (including timeouts) cannot cause a second skip.
struct Transport(Instant);
impl Host for Transport {
    fn deadline(&self) -> Option<Instant> {
        Some(self.0)
    }
    fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
        Err("Transport decisions cannot call the player.".into())
    }
}

fn replacement(value: &Value) -> Option<Command> {
    Some(match value.get("command")?.as_str()? {
        "next" => Command::Next,
        "previous" => Command::Previous,
        "next-album" => Command::NextAlbum,
        "previous-album" => Command::PreviousAlbum,
        _ => return None,
    })
}

struct TransportQueue {
    choice: super::PlaybackChoice,
    waiting: std::collections::VecDeque<(Command, Instant)>,
}

fn transport_decision(
    pending: &mut Option<TransportQueue>,
    choice: &super::PlaybackChoice,
    original: Command,
    proposed: Option<Command>,
) -> Option<(Command, TransportQueue)> {
    // A new skip may already have its own queue after a Stop or Play.
    let queue = pending.take_if(|q| q.choice.serial == choice.serial)?;
    (!choice.superseded()).then_some((proposed.unwrap_or(original), queue))
}

pub(crate) fn intercept_transport(command: &Command, origin: crate::dispatch::Origin, cx: &mut App) -> bool {
    if origin == crate::dispatch::Origin::Remote
        || !matches!(command, Command::Next | Command::Previous)
        || cx.try_global::<Directory>().is_none_or(|d| d.transport.is_none())
    {
        return false;
    }
    let until = Instant::now() + Duration::from_millis(350);
    if let Some(queue) = cx.default_global::<Directory>().pending.as_mut().filter(|q| !q.choice.superseded()) {
        queue.waiting.push_back((command.clone(), until));
    } else {
        decide_transport(command.clone(), until, Default::default(), cx);
    }
    true
}

fn decide_transport(
    command: Command,
    until: Instant,
    waiting: std::collections::VecDeque<(Command, Instant)>,
    cx: &mut App,
) {
    let choice = super::PlaybackChoice::begin(None, cx);
    let dir = cx.default_global::<Directory>();
    dir.pending = Some(TransportQueue { choice: choice.clone(), waiting });
    let name = command.name();
    let selected = dir.transport.clone();
    let timer = cx.background_executor().timer(until.saturating_duration_since(Instant::now()));
    let job = cx.background_spawn(async move {
        if Instant::now() >= until {
            return None;
        }
        let registry = open_registry().ok()?;
        let reply =
            registry.invoke_selected(TRANSPORT, "resolve", json!({"command":name}), &mut Transport(until)).ok()??;
        replacement(&reply)
    });
    cx.spawn(async move |cx| {
        let proposed = match futures_util::future::select(job, timer).await {
            futures_util::future::Either::Left((result, _)) => result,
            _ => None,
        };
        cx.update(|cx| {
            let directory = cx.default_global::<Directory>();
            let proposed =
                proposed.filter(|_| selected.is_some() && selected == directory.transport && Instant::now() < until);
            let Some((chosen, mut pending)) = transport_decision(&mut directory.pending, &choice, command, proposed)
            else {
                return;
            };
            if let Ok(command) = crate::player::PlayerCommand::new(chosen) {
                let result = crate::player::with(cx, |p, cx| p.run(command, cx));
                if let Err(e) = result
                    && let Some(window) = app::main_window(cx)
                {
                    let _ = window.update(cx, |main, _, cx| main.notify_error(e.to_string(), cx));
                }
            }
            if let Some((next, until)) = pending.waiting.pop_front() {
                decide_transport(next, until, pending.waiting, cx);
            }
        })
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_playback_requires_a_grant_and_never_resolves_playlist_edits() {
        let source = ("music".to_owned(), [1; 32]);
        let track: source::Item = serde_json::from_value(json!({
            "kind":"track", "id":"song", "title":"Song", "open":true, "play":true
        }))
        .unwrap();
        let mut directory = Directory { source: Some(source.clone()), resolver: true, ..Default::default() };
        assert!(!directory.playback(&source, None).supports(&track, &Command::Activate));
        directory.approved.insert(source.0.clone(), (source.1, 7));
        // A 1.0 resolver uses individual lookups, without batched metadata support.
        let local = directory.playback(&source, None);
        assert!(local.supports(&track, &Command::PlayNext));
        directory.external_service.set(Some("desk".into())).unwrap();
        let owner = external::DeviceOwner { source: source.clone(), session: 7, chip: 2 };
        let hybrid = directory.playback(&source, Some(&owner));
        assert!(hybrid.supports(&track, &Command::QueueAdd));
        assert!(!hybrid.supports(&track, &Command::PlayNext));
        let other = external::DeviceOwner { source: ("other".to_owned(), [2; 32]), ..owner };
        let blocked = directory.playback(&source, Some(&other));
        assert!(!blocked.supports(&track, &Command::Activate));
        assert!(!blocked.supports(&track, &Command::QueueAdd));
        directory.resolver = false;
        let external = directory.playback(&source, None);
        for mode in [local, hybrid, blocked, external] {
            assert!(!mode.supports(&track, &Command::AddToPlaylist));
        }
        let mut locked = track.clone();
        locked.play = false;
        let mut missing = track.clone();
        missing.id.clear();
        for mode in [local, hybrid, external] {
            for command in [Command::PlayAlbum, Command::PlayNext, Command::QueueAdd, Command::AddToPlaylist] {
                assert!(!mode.supports(&locked, &command));
                assert!(!mode.supports(&missing, &command));
            }
        }
        directory.approved.clear();
        assert!(!directory.playback(&source, None).supports(&track, &Command::Activate));
    }

    #[test]
    fn playback_order_ignores_late_transport_replies_and_timeouts_after_stop_or_play() {
        let mut order = super::super::PlaylistOrder::default();
        for reply in [Some(Command::NextAlbum), None] {
            let skip = order.begin(None);
            let mut queue = Some(TransportQueue { choice: skip.clone(), waiting: Default::default() });
            order.interrupt(false);
            assert!(transport_decision(&mut queue, &skip, Command::Next, reply.clone()).is_none());
            assert!(queue.is_none());

            let fresh = order.begin(None);
            let waiting = [(Command::Previous, Instant::now())].into();
            let mut queue = Some(TransportQueue { choice: fresh.clone(), waiting });
            assert!(transport_decision(&mut queue, &skip, Command::Next, reply.clone()).is_none());
            let (chosen, mut pending) = transport_decision(&mut queue, &fresh, Command::Next, reply.clone()).unwrap();
            assert_eq!(chosen, reply.unwrap_or(Command::Next));
            assert_eq!(pending.waiting.pop_front().unwrap().0, Command::Previous);
            let _play = order.begin(None);
            assert!(transport_decision(&mut Some(pending), &fresh, Command::Previous, None).is_none());
        }
    }

    pub(super) fn host() -> PlayerHost {
        PlayerHost {
            page_failure: None,
            prefetch: false,
            locale: honeyamp_i18n::locale(),
            scope: Default::default(),
            events: async_channel::bounded(1).0,
            started: Instant::now(),
            online: Default::default(),
        }
    }

    #[test]
    fn browsing_keeps_login_action_only_for_a_failed_session() {
        use honeyamp_core::net::account::SIGN_IN;
        let mut browse = BrowseHost(host());
        browse.record_account_result(&Err(SIGN_IN.into()));
        assert_eq!(browse.page_error("translated".into()), SIGN_IN);
        browse.record_account_result(&Ok(json!({"signed_in":false,"keys":[]})));
        assert_eq!(browse.page_error("translated".into()), SIGN_IN);
        browse.record_account_result(&Ok(json!({"signed_in":true,"keys":["session"]})));
        assert_eq!(browse.page_error("catalog".into()), "catalog");
        browse.record_account_result(&Ok(json!({"status":401})));
        browse.record_account_result(&Ok(Value::Null));
        assert_eq!(browse.page_error("retry".into()), "retry");
        for status in [401, 403, 429, 200] {
            browse.record_account_result(&Ok(json!({"status":status})));
            assert_eq!(browse.page_error("translated".into()), if status == 401 { SIGN_IN } else { "translated" });
        }
    }

    #[test]
    fn public_page_failures_never_ask_for_account_access() {
        let mut browse = BrowseHost(host());
        browse.record_public_result(&Err(RESPONSE_TOO_LARGE.into()));
        assert_eq!(browse.page_error("Check the network".into()), RESPONSE_TOO_LARGE);
        browse.record_public_result(&Ok(json!({"status":401})));
        assert_eq!(browse.page_error("public".into()), "public");
        browse.record_account_result(&Ok(json!({"status":401})));
        browse.record_public_result(&Ok(json!({"status":200})));
        assert_eq!(browse.page_error("translated".into()), honeyamp_core::net::account::SIGN_IN);
    }

    #[test]
    fn oversized_account_pages_keep_the_host_error_until_the_provider_recovers() {
        let mut browse = BrowseHost(host());
        let large = "HTTPS response too large";
        browse.record_account_result(&Err(large.into()));
        assert_eq!(browse.page_error("Check the network".into()), large);
        browse.record_account_result(&Ok(json!({"status":200})));
        assert_eq!(browse.page_error("next page".into()), "next page");
        browse.record_account_result(&Err(large.into()));
        browse.record_account_result(&Ok(json!({"status":401})));
        assert_eq!(browse.page_error("translated".into()), honeyamp_core::net::account::SIGN_IN);
    }

    #[test]
    fn browsing_cannot_change_playback_or_playlists_even_with_a_live_player() {
        let (events, rx) = async_channel::bounded(1);
        let mut browse = BrowseHost(PlayerHost { events, ..host() });
        for method in ["playback.next", "playlists.delete", "playlists.set_cover", "command.run", "plugins.call"] {
            assert_eq!(browse.call(method, json!({})).unwrap_err(), "operation unavailable during source browsing");
        }
        assert!(rx.is_empty());
        assert!(browse.call("http.get", json!({"host":"example.org","path":"//other"})).is_err());
        assert!(browse.call("http.get", json!({"host":"example.org","path":"/"})).is_err());
        browse.0.started -= Duration::from_secs(8);
        assert!(browse.deadline().unwrap() < Instant::now());
        assert_eq!(browse.call("library.tracks", json!({})).unwrap_err(), "plugin deadline exceeded");
    }

    #[test]
    fn transport_calls_use_fixed_commands_and_forward_player_errors() {
        let (events, rx) = async_channel::bounded(1);
        let mut player = PlayerHost { events, ..host() };
        let worker = std::thread::spawn(move || {
            for command in ["pause", "play", "next", "previous", "play-pause"] {
                let AppEvent::Remote { request: Request::Api(text), reply } = rx.recv_blocking().unwrap() else {
                    panic!()
                };
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap(),
                    json!({"api":1,"method":"command.run","params":{"command":command}})
                );
                let response =
                    if command == "next" { json!({"error":{"message":"empty queue"}}) } else { json!({"result":true}) };
                reply.send(Reply::Ok(Some(response.to_string()))).unwrap();
            }
        });
        assert!(player.call("command.run", json!({})).is_err());
        for method in ["pause", "play", "next", "previous", "toggle"] {
            let result = player.call(&format!("playback.{method}"), json!({"command":"quit"}));
            if method == "next" {
                assert_eq!(result.unwrap_err(), "empty queue")
            } else {
                assert_eq!(result.unwrap(), true)
            }
        }
        worker.join().unwrap();
        assert_eq!(player.call("player.state", json!({})).unwrap_err(), "player unavailable");
    }

    pub(super) fn music_package(version: &str, result: Value) -> honeyamp_plugins::Package {
        use honeyamp_plugins::{Manifest, Package};
        let reply = json!({"result":result}).to_string();
        let wasm = wat::parse_str(format!(
            r#"(module (memory (export "memory") 1)
            (data (i32.const 0) {reply:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const {0})
            (func (export "honeyamp_call") (param i32 i32) (result i64) i64.const {0}))"#,
            reply.len()
        ))
        .unwrap();
        let manifest = json!({"api":1,"id":"music","name":"Music","version":"1.0.0","runtime":"wasm",
            "provides":{"honeyamp.music-source":"1.0.0","honeyamp.playback":version},
            "permissions":[{"network":"audio.example.org"}]});
        Package::build(&Manifest::parse(manifest.to_string().as_bytes()).unwrap(), &wasm).unwrap()
    }

    #[test]
    fn music_api_checks_selection_and_session_and_omits_temporary_urls() {
        let mut db = Registry::open(":memory:".as_ref()).unwrap();
        let package = music_package(
            "1.0.0",
            json!({"stream":{"url":"https://audio.example.org/song.wav?temporary=1",
            "title":"Day","artist":"Sky","album":"Blue","duration_ms":1000,"extension":"wav"}}),
        );
        db.install(&package, "local").unwrap();
        let list = dispatch(&db, "plugins.list", json!({"query":"MUS"}), host()).unwrap();
        assert_eq!(list["items"][0]["enabled"], false);
        assert!(dispatch(&db, "plugins.call", json!({"id":"music","method":"test"}), host()).is_err());
        assert!(dispatch(&db, "source.describe", json!({}), host()).is_err());
        db.approve("music", package.digest()).unwrap();
        db.select(source::SOURCE, Some("music")).unwrap();
        let session = db.session_epoch("music", package.digest()).unwrap();
        let mut input = json!({"source":"stale","params":{"id":"song"}});
        assert_eq!(dispatch(&db, "source.resolve", input.clone(), host()).unwrap_err().code, "source_unavailable");
        input["source"] = json!(source_token(package.digest(), session.wrapping_add(1)));
        assert_eq!(dispatch(&db, "source.resolve", input.clone(), host()).unwrap_err().code, "source_unavailable");
        input["source"] = json!(source_token(package.digest(), session));
        let result = dispatch(&db, "source.resolve", input.clone(), host()).unwrap();
        assert_eq!(result["result"]["stream"]["title"], "Day");
        assert!(result["result"]["stream"].get("url").is_none());
        assert!(!result.to_string().contains("temporary"));
        db.revoke("music").unwrap();
        assert!(dispatch(&db, "source.resolve", input, host()).is_err());
    }

    #[test]
    fn overrides_are_limited_to_track_and_album_navigation() {
        assert_eq!(replacement(&json!({"command":"next-album"})), Some(Command::NextAlbum));
        for other in ["quit", "plugin test run", "delete", "network on", "pause"] {
            assert!(replacement(&json!({"command":other})).is_none());
        }
    }
}
