//! Resident native actions share the short-call broker, with a new deadline per turn.
pub(crate) mod device;
mod input;
pub(crate) use input::PluginInput;

use super::{Directory, PlayerHost, open_registry};
use crate::{app, player};
use gpui::App;
use honeyamp_core::{media_cache::MediaCache, net::offline, paths, store::PlaylistTrack};
use honeyamp_plugins::{
    Host, Permission,
    manifest::{ActionMode, ActionTarget},
    native::ActionStop,
    registry::Installed,
};
use honeyamp_ui::task_chip::TaskChip;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

type Key = (String, String);

#[derive(Clone)]
struct Spec {
    client_endpoint: Option<String>,
    web_login: Option<Arc<honeyamp_plugins::Manifest>>,
    device_login: bool,
    auto: bool,
    panel: bool,
    plugin_name: String,
    external: bool,
    input: bool,
    playlists: bool,
    events: bool,
    digest: [u8; 32],
    session: u64,
    mode: ActionMode,
    label: String,
    library: bool,
    targets: BTreeSet<ActionTarget>,
}

struct Running {
    controls: Arc<std::sync::Mutex<super::external::Controls>>,
    chip: u64,
    stop: Arc<ActionStop>,
    digest: [u8; 32],
    session: u64,
    progress: Option<Progress>,
    device: Option<device::Code>,
    worker: std::thread::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct Actions {
    serial: u64,
    specs: BTreeMap<Key, Spec>,
    running: BTreeMap<Key, Running>,
    manually_stopped: BTreeSet<Key>,
    focused: Arc<AtomicBool>,
    shutting_down: bool,
}

impl Actions {
    fn account_action(&self, source: &super::SourceId, mode: ActionMode) -> Option<&Key> {
        self.specs.iter().find_map(|(key, spec)| {
            (key.0 == source.0 && spec.digest == source.1 && spec.mode == mode && spec.web_login.is_none())
                .then_some(key)
        })
    }

    pub(super) fn count(&self) -> usize {
        self.running.len()
    }
    pub(super) fn sync(&mut self, list: &[Installed]) -> Vec<Key> {
        if self.shutting_down {
            return Vec::new();
        }
        let old = std::mem::take(&mut self.specs);
        for entry in list.iter().filter(|e| e.enabled) {
            let Some(session) = entry.session else { continue };
            for (name, action) in &entry.manifest.actions {
                if let Some(mode) = action.mode {
                    self.specs.insert(
                        (entry.manifest.id.clone(), name.clone()),
                        Spec {
                            web_login: (mode == ActionMode::Login && entry.manifest.session_fields().is_some())
                                .then(|| Arc::new(entry.manifest.clone())),
                            device_login: mode == ActionMode::Login
                                && entry.manifest.account.as_ref().is_some_and(|a| a.device_code_url.is_some()),
                            client_endpoint: entry
                                .manifest
                                .account
                                .as_ref()
                                .filter(|a| a.client_id.is_none())
                                .map(|a| a.token_url.clone()),
                            auto: action
                                .start_when
                                .as_ref()
                                .is_some_and(|s| entry.settings.get(s) == Some(&Value::Bool(true))),
                            plugin_name: entry.manifest.translated_name(honeyamp_i18n::locale()).to_owned(),
                            panel: action.mode == Some(ActionMode::Job)
                                && action.start_when.is_none()
                                && entry.manifest.permissions.contains(&Permission::Panel),
                            external: action.mode == Some(ActionMode::Service)
                                && action.start_when.is_none()
                                && entry.manifest.permissions.contains(&Permission::PlaybackControl),
                            input: entry.manifest.permissions.contains(&Permission::Input),
                            playlists: entry.manifest.permissions.contains(&Permission::PlaylistRead),
                            events: entry.manifest.permissions.contains(&Permission::PlayerEvents),
                            digest: entry.digest,
                            session,
                            mode,
                            label: entry
                                .manifest
                                .translated_action(honeyamp_i18n::locale(), name, &action.label)
                                .to_owned(),
                            targets: action.targets.clone(),
                            library: entry.manifest.permissions.contains(&Permission::LibraryRead),
                        },
                    );
                }
            }
        }
        self.manually_stopped.retain(|key| self.specs.get(key).is_some_and(|s| s.auto));
        for (key, run) in &self.running {
            if self.specs.get(key).is_none_or(|s| {
                let resident = matches!(s.mode, ActionMode::Job | ActionMode::Service);
                s.digest != run.digest
                    || (resident && s.session != run.session)
                    || (!s.auto && old.get(key).is_some_and(|o| o.auto))
            }) {
                run.stop.cancel();
            }
        }
        self.specs
            .iter()
            .filter(|(key, s)| {
                s.auto
                    && !self.running.contains_key(*key)
                    && !self.manually_stopped.contains(*key)
                    && old.get(*key).is_none_or(|o| !o.auto || o.digest != s.digest || o.session != s.session)
            })
            .map(|(k, _)| k.clone())
            .collect()
    }

    fn should_restart(&self, key: &Key, run: &Running) -> bool {
        // A replacement or a quick off/on can leave a cancelled worker in the slot.
        // A normal exit or a crash must never trigger another start.
        run.stop.cancelled()
            && !self.shutting_down
            && !self.running.contains_key(key)
            && !self.manually_stopped.contains(key)
            && self.specs.get(key).is_some_and(|s| s.auto)
    }

    fn cancel(&mut self, chip: u64) {
        if let Some((key, run)) = self.running.iter().find(|(_, run)| run.chip == chip) {
            if self.specs.get(key).is_some_and(|s| s.auto) {
                self.manually_stopped.insert(key.clone());
            }
            run.stop.cancel();
        }
    }

    pub(super) fn label_running(&self, actions: &mut [(String, String, String)]) {
        for (id, name) in self.running.keys() {
            let cmd = format!("plugin {id} {name}");
            if let Some((_, label, _)) = actions.iter_mut().find(|a| a.0 == cmd) {
                *label = honeyamp_i18n::format("plugins-stop-action", &[("action", label.clone().into())]);
            }
        }
    }
}

pub(crate) fn plugin_focus(active: bool, cx: &mut App) {
    cx.default_global::<Directory>().background.focused.store(active, Ordering::Release);
}

pub(crate) fn stop_plugins(cx: &mut App) {
    let external = super::external::shutdown(cx);
    let actions = &mut cx.default_global::<Directory>().background;
    actions.shutting_down = true;
    for run in actions.running.values() {
        if Some(run.chip) == external {
            continue;
        }
        run.stop.cancel();
    }
    // Never join a worker waiting for the UI thread.
    let start = Instant::now();
    let grace = Duration::from_millis(if external.is_some() { 500 } else { 220 });
    while actions.running.values().any(|r| !r.worker.is_finished()) && start.elapsed() < grace {
        std::thread::sleep(Duration::from_millis(5));
    }
    for run in actions.running.values() {
        run.stop.cancel();
    }
}

pub(crate) fn source_login(source: &super::SourceId, cx: &App) -> Option<(String, String)> {
    let actions = &cx.try_global::<Directory>()?.background;
    actions.specs.iter().find_map(|((id, action), spec)| {
        (id == &source.0 && spec.digest == source.1 && spec.mode == ActionMode::Login)
            .then(|| (action.clone(), spec.label.clone()))
    })
}

/// Settings has explicit account buttons. A second activation must never
/// toggle a sign-in off, or start a different action after an update.
pub(crate) fn start_account(source: &super::SourceId, sign_in: bool, cx: &mut App) -> Result<u64, String> {
    let unavailable = honeyamp_i18n::tr("plugins-stream-unavailable");
    let actions = &cx.try_global::<Directory>().ok_or(unavailable)?.background;
    let mode = if sign_in { ActionMode::Login } else { ActionMode::Logout };
    let key = actions.account_action(source, mode).ok_or(unavailable)?.clone();
    if actions.running.keys().any(|k| {
        k.0 == key.0 && actions.specs.get(k).is_some_and(|s| matches!(s.mode, ActionMode::Login | ActionMode::Logout))
    }) {
        return Err(honeyamp_i18n::tr("plugins-busy").into());
    }
    start(&key.0, &key.1, None, true, cx)?;
    cx.default_global::<Directory>().background.running.get(&key).map(|r| r.chip).ok_or_else(|| unavailable.into())
}

pub(super) fn handles(id: &str, action: &str, cx: &App) -> bool {
    cx.try_global::<Directory>().is_some_and(|d| d.background.specs.contains_key(&(id.into(), action.into())))
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Progress {
    #[serde(default)]
    done: u64,
    total: Option<u64>,
    message: Option<String>,
}

impl Progress {
    fn message(&self) -> Option<&str> {
        self.message.as_deref().map(str::trim).filter(|text| !text.is_empty())
    }

    fn detail(&self, mode: ActionMode, fraction: Option<f32>) -> String {
        if mode == ActionMode::Login {
            return String::new();
        }
        if let Some(value) = fraction {
            return format!("{}%", (value * 100.) as u32);
        }
        if (mode == ActionMode::Job || self.done == 0)
            && let Some(message) = self.message()
        {
            return message.to_owned();
        }
        if mode == ActionMode::Job && self.done == 0 { String::new() } else { self.done.to_string() }
    }

    // A compact player bar can only show a percentage. A job waiting for
    // input must still be able to tell the listener what to do.
    fn prompt(&self, mode: ActionMode, previous: Option<&Self>) -> Option<&str> {
        if mode != ActionMode::Job || self.total.is_some() {
            return None;
        }
        let message = self.message()?;
        (!previous.is_some_and(|p| p.total.is_none() && p.message() == Some(message))).then_some(message)
    }
}

enum Update {
    DeviceCode(String, String),
    Logout(std::sync::mpsc::Sender<bool>, Option<offline::Rights>),
    LogoutExpired,
    Progress(Progress),
}

// This worker holds neither a credential lock nor a database transaction while
// the listener decides. Closing the dialog drops the only sender.
fn keep_copies(
    stop: &ActionStop,
    tx: &async_channel::Sender<Update>,
    retention: Option<offline::Rights>,
) -> Option<bool> {
    let (reply, choice) = std::sync::mpsc::channel();
    tx.try_send(Update::Logout(reply, retention)).ok()?;
    let mut warned = false;
    while !stop.cancelled() {
        // Use the existing cancellation check. The first update may still be in the channel.
        if !warned && retention.is_some_and(|rights| !rights.can_retain()) {
            warned = tx.try_send(Update::LogoutExpired).is_ok();
        }
        match choice.recv_timeout(Duration::from_millis(100)) {
            Ok(keep) => return Some(keep),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    None
}

// Device login has its own dialog. A chip while fetching the code would briefly shrink the waveform.
fn initial_progress(mode: ActionMode, device_login: bool) -> Option<Progress> {
    (mode != ActionMode::Service && !device_login).then(Progress::default)
}

fn notify(text: String, error: bool, cx: &mut App) {
    if let Some(window) = app::main_window(cx) {
        let _ = window.update(cx, |main, _, cx| main.notify_plugin(text, error, cx));
    }
}

fn notify_completion(label: &str, message: &str, error: bool, cx: &mut App) {
    let text: String = message.chars().filter(|c| !c.is_control()).take(180).collect();
    notify(format!("{label} · {text}"), error, cx);
}

fn completion_message(result: &Result<Value, String>, stopped: bool, device_login: bool) -> Option<&str> {
    match result {
        _ if stopped && device_login => None,
        _ if stopped => Some(honeyamp_i18n::tr("plugins-action-stopped")),
        Ok(v) => v["message"].as_str(),
        Err(e) => Some(e.as_str()),
    }
}

pub(crate) fn background_chip(cx: &App) -> Option<TaskChip> {
    let actions = &cx.try_global::<Directory>()?.background;
    let (key, run) = actions
        .running
        .iter()
        .filter(|(k, r)| {
            r.device.is_none() && r.progress.is_some() && !r.stop.cancelled() && actions.specs.contains_key(*k)
        })
        .min_by_key(|(k, _)| match actions.specs[*k].mode {
            ActionMode::Login => 0,
            ActionMode::Service => 2,
            _ => 1,
        })?;
    let spec = actions.specs.get(key)?;
    let progress = run.progress.as_ref()?;
    let fraction =
        progress.total.filter(|&t| t > 0).map(|total| (progress.done.min(total) as f32 / total as f32).min(0.99));
    let detail = progress.detail(spec.mode, fraction);
    let chip = run.chip;
    let label = spec.label.as_str();
    let tooltip = format!("{} · {}", progress.message().unwrap_or(label), honeyamp_i18n::tr("plugins-task-stop"));
    Some(TaskChip {
        key: run.chip,
        label: label.to_owned().into(),
        detail: detail.into(),
        fraction,
        tooltip: tooltip.into(),
        on_click: Some(Rc::new(move |_, cx| {
            if !super::external::stop(chip, cx) {
                cx.default_global::<Directory>().background.cancel(chip);
            }
        })),
    })
}

struct Worker {
    external: super::external::Worker,
    panel: crate::panels::Worker,
    input: input::Session,
    changes: Arc<super::rules::Revisions>,
    player: PlayerHost,
    stop: Arc<ActionStop>,
    focused: Arc<AtomicBool>,
}

impl Host for Worker {
    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        self.player.get_for(plugin, params, || !self.cancelled())
    }

    fn account_request(
        &mut self,
        account: &honeyamp_plugins::manifest::Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        honeyamp_core::net::account::request(
            account,
            key,
            params,
            false,
            self.player.started + Duration::from_secs(6),
            || !self.cancelled() && self.player.online.allowed() && current(),
        )
    }

    fn deadline(&self) -> Option<Instant> {
        self.player.deadline()
    }
    fn cancelled(&self) -> bool {
        self.stop.cancelled()
    }
    fn call(&mut self, method: &str, mut params: Value) -> Result<Value, String> {
        if method == "playback.command" {
            self.transport_hints(&mut params);
        }
        if matches!(method, "input.key" | "input.text") {
            return self.send_input(method, params);
        }
        if method == "http.get" {
            return super::http::get(params, self.player.started + Duration::from_secs(6), || {
                !self.cancelled() && self.player.online.allowed()
            });
        }
        self.player.call(method, params)
    }
}

fn keystroke(params: Value) -> Result<gpui::Keystroke, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Key {
        key: Option<String>,
        text: Option<String>,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        control: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        platform: bool,
    }
    let input: Key = serde_json::from_value(params).map_err(|_| "invalid input")?;
    match (input.key, input.text) {
        (Some(key), None) if !key.is_empty() && key.len() <= 64 && !key.contains(char::is_control) => {
            Ok(gpui::Keystroke {
                key,
                key_char: None,
                modifiers: gpui::Modifiers {
                    shift: input.shift,
                    control: input.control,
                    alt: input.alt,
                    platform: input.platform,
                    ..Default::default()
                },
            })
        }
        (None, Some(text)) if text.chars().count() == 1 && !text.contains(char::is_control) => {
            Ok(gpui::Keystroke { key: text.clone(), key_char: Some(text), modifiers: Default::default() })
        }
        _ => Err("expected one key or character".into()),
    }
}

fn selection(pick: Option<player::Pick>, cx: &mut App) -> Option<Value> {
    let pick = pick.or_else(|| app::main_window(cx)?.update(cx, |view, w, cx| view.plugin_pick(w, cx)).ok()?)?;
    player::with(cx, |p, _| {
        let snapshot = p.snapshot()?;
        let tracks = p.playlist_tracks(vec![pick])?;
        let items: Option<Vec<_>> = tracks
            .into_iter()
            .map(|t| {
                let PlaylistTrack::Local(key) = t else { return None };
                let id = snapshot.catalog.track(key)?;
                let path = snapshot.catalog.library().track_path(id)?;
                if !snapshot.catalog.is_reachable(&path) {
                    return None;
                }
                Some(json!({"id":key.to_string(),"path":path.to_str()?}))
            })
            .collect();
        let kind = if matches!(pick, player::Pick::AlbumTrack { .. }) { "track" } else { "album" };
        Some(json!({"kind":kind,"tracks":items?}))
    })
}

fn folder(root: Option<std::path::PathBuf>, id: &str) -> Result<std::path::PathBuf, String> {
    let path = root.ok_or("No profile folder.")?.join("plugins").join(format!("plugin-{id}"));
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

impl Worker {
    fn logout(
        &self,
        registry: &mut honeyamp_plugins::Registry,
        id: &str,
        spec: &Spec,
        cache: Option<&MediaCache>,
        tx: &async_channel::Sender<Update>,
    ) -> Result<bool, String> {
        let failure = |error: offline::Error| match error {
            offline::Error::Database(_) => honeyamp_i18n::tr("plugins-database-unavailable"),
            _ => honeyamp_i18n::tr("plugins-stream-unavailable"),
        };
        let mut copies = None;
        if let Some(cache) = cache {
            let current = || cache.logout_grant(registry, id, spec.digest, spec.session).map_err(failure);
            if let Some((mut grant, has_pins)) = current()? {
                let mut keep = false;
                if has_pins {
                    let rights = grant.rights();
                    let retention = rights.can_retain().then_some(rights);
                    let Some(choice) = keep_copies(&self.stop, tx, retention) else { return Ok(false) };
                    // The service may have withdrawn retention during the prompt.
                    (grant, _) = current()?.ok_or(honeyamp_i18n::tr("plugins-stream-unavailable"))?;
                    if choice && !grant.rights().can_retain() {
                        return Err(honeyamp_i18n::tr("plugins-logout-expired-info").into());
                    }
                    keep = choice;
                }
                copies = Some((cache, grant, keep));
            }
        }
        if self.cancelled() {
            return Ok(false);
        }
        if let Some((cache, grant, keep)) = copies {
            honeyamp_core::net::account::sign_out_with_copies(
                registry,
                id,
                spec.digest,
                spec.session,
                cache,
                &grant,
                keep,
            )?;
        } else {
            honeyamp_core::net::account::sign_out_at(registry, id, spec.digest, spec.session, || Ok(()))?;
        }
        Ok(true)
    }

    fn run(
        &mut self,
        key: &Key,
        spec: &Spec,
        selection: Value,
        cache: Option<MediaCache>,
        tx: &async_channel::Sender<Update>,
    ) -> Result<Value, String> {
        let mut registry = open_registry()?;
        if matches!(spec.mode, ActionMode::Login | ActionMode::Logout) {
            let installed = registry.get(&key.0).map_err(|e| e.to_string())?;
            let message = if spec.mode == ActionMode::Logout {
                let cache = if installed.manifest.provides_offline() {
                    Some(cache.as_ref().ok_or(honeyamp_i18n::tr("plugins-database-unavailable"))?)
                } else {
                    None
                };
                if !self.logout(&mut registry, &key.0, spec, cache, tx)? {
                    return Ok(Value::Null);
                }
                honeyamp_i18n::tr("plugins-signed-out")
            } else {
                if !self.player.online.allowed() {
                    return Err("Network access denied.".into());
                }
                let account = installed.manifest.account.as_ref().ok_or("Account unavailable.")?;
                honeyamp_core::net::account::login(
                    account,
                    &honeyamp_core::net::account::Binding::new(&registry, &key.0, spec.digest)?,
                    |url| crate::app::open_account_browser(url, self.cancelled()),
                    |code, url| tx.try_send(Update::DeviceCode(code, url)).map_err(|_| "Sign-in cancelled.".to_owned()),
                    || !self.cancelled() && self.player.online.allowed(),
                )?;
                honeyamp_i18n::tr("plugins-signed-in")
            };
            return Ok(json!({"message":message}));
        }
        let mut action = registry.resident_at(&key.0, spec.digest, spec.session, &key.1)?;
        action.watch_cancel(self.stop.clone())?;
        let mut context = json!({"data_dir":folder(paths::data_dir(),&key.0)?,
            "cache_dir":folder(paths::cache_dir(),&key.0)?,"selection":selection});
        loop {
            self.player.started = Instant::now();
            if spec.mode == ActionMode::Service {
                self.player.scope = self.changes.scope.lock().expect("library scope").clone();
            }
            if spec.library {
                context["library_revision"] = self.changes.library.load(Ordering::Acquire).into();
            }
            if spec.playlists {
                context["playlist_revision"] = self.changes.playlists.load(Ordering::Acquire).into();
            }
            if spec.events {
                context["player_revision"] = self.changes.player.load(Ordering::Acquire).into();
            }
            context["network_allowed"] = self.player.online.allowed().into();
            context["focused"] = self.focused.load(Ordering::Acquire).into();
            if spec.input {
                self.input_context(&mut context);
            }
            if spec.external {
                context["external_artwork"] = true.into();
                context["external_modes"] = true.into();
            }
            self.external.context(&mut context);
            self.panel.context(&mut context);
            let start = Instant::now();
            let reply = action.step(context, self).inspect_err(|_| {
                if action.session_changed() {
                    // A resident can hold private data across ticks. Retire this
                    // process and let the normal automatic startup policy decide.
                    self.stop.cancel();
                    if spec.auto
                        && let Ok(binding) = honeyamp_core::net::account::Binding::new(&registry, &key.0, spec.digest)
                    {
                        binding.wait_for_replacement();
                    }
                }
            })?;
            self.external.report(&reply, spec.external)?;
            self.panel.present(&reply, action.take_frame(), spec.panel, &self.player.events)?;
            if let Some(progress) = reply.get("progress") {
                let progress: Progress =
                    serde_json::from_value(progress.clone()).map_err(|_| "invalid action progress")?;
                if progress.message.as_ref().is_some_and(|m| m.len() > 256 || m.chars().any(char::is_control))
                    || progress.total.is_some_and(|t| progress.done > t)
                {
                    return Err("invalid action progress".into());
                }
                // The worker may change the prompt only once. If the UI is
                // busy, replace the pending status so it receives the latest.
                let _ = tx.force_send(Update::Progress(progress));
            }
            let Some(delay) = reply.get("next_ms") else { return Ok(reply) };
            let delay = delay.as_u64().ok_or("invalid action interval")?.clamp(16, 1000);
            let until = if self.panel.active() { start } else { Instant::now() } + Duration::from_millis(delay);
            self.stop.wait_until(until)?;
            context = json!({});
        }
    }
}

pub(crate) fn context_actions(pick: player::Pick, cx: &App) -> Vec<(String, String, String, [u8; 32])> {
    let target = match pick {
        player::Pick::AlbumTrack { .. } => ActionTarget::Track,
        player::Pick::Album { .. } => ActionTarget::Album,
        _ => return Vec::new(),
    };
    let Some(directory) = cx.try_global::<Directory>() else { return Vec::new() };
    directory
        .background
        .specs
        .iter()
        .filter(|(k, s)| s.targets.contains(&target) && !directory.background.running.contains_key(*k))
        .map(|((id, name), s)| (id.clone(), name.clone(), s.label.clone(), s.digest))
        .collect()
}

pub(crate) fn context_action(
    id: &str,
    action: &str,
    digest: [u8; 32],
    pick: player::Pick,
    cx: &mut App,
) -> Result<(), String> {
    if !context_actions(pick, cx).iter().any(|(i, a, _, d)| i == id && a == action && *d == digest) {
        return Err("Plugin action changed.".into());
    }
    toggle(id, action, Some(pick), cx)
}

impl Actions {
    // The listener may have started a different service action for this source.
    // A queue selection must stay on that device, even after changing library tabs.
    fn device_key(
        &self,
        source: &super::SourceId,
        session: u64,
        action: Option<&str>,
        owner: Option<&super::external::DeviceOwner>,
    ) -> Result<Key, String> {
        let key = if let Some(owner) = owner {
            if &owner.source != source || owner.session != session {
                return Err(honeyamp_i18n::tr("external-stop-first").into());
            }
            self.running
                .iter()
                .find(|((id, _), r)| id == &source.0 && r.chip == owner.chip)
                .map(|(key, _)| key.clone())
                .ok_or(honeyamp_i18n::tr("external-unavailable"))?
        } else {
            (source.0.clone(), action.ok_or(honeyamp_i18n::tr("external-unavailable"))?.to_owned())
        };
        if !self
            .specs
            .get(&key)
            .is_some_and(|s| s.external && s.digest == source.1 && s.session == session && s.targets.is_empty())
        {
            return Err(honeyamp_i18n::tr("external-unavailable").into());
        }
        Ok(key)
    }
}

pub(super) fn select_item(
    source: &super::SourceId,
    action: Option<&str>,
    kind: honeyamp_plugins::source::Kind,
    (id, context, following): (&str, Option<&str>, Vec<String>),
    queue: bool,
    cx: &mut App,
) -> Result<u64, String> {
    let session = super::active_session(source, cx).ok_or(honeyamp_i18n::tr("external-unavailable"))?;
    let actions = &cx.global::<Directory>().background;
    let key = actions.device_key(source, session, action, super::external::requested_owner(cx))?;
    let running = actions.running.contains_key(&key);
    if !PlayerHost::new(cx).online.allowed() {
        return Err(honeyamp_i18n::tr("plugins-source-offline").into());
    }
    if !running {
        toggle(&source.0, &key.1, None, cx)?;
    }
    let run = cx
        .default_global::<Directory>()
        .background
        .running
        .get(&key)
        .filter(|r| r.digest == source.1 && r.session == session && !r.stop.cancelled())
        .ok_or(honeyamp_i18n::tr("external-unavailable"))?;
    run.controls.lock().expect("external controls").select(kind, id, context, queue, following)?;
    Ok(run.chip)
}

pub(super) fn toggle(id: &str, action: &str, pick: Option<player::Pick>, cx: &mut App) -> Result<(), String> {
    start(id, action, pick, false, cx)
}

fn start(id: &str, action: &str, pick: Option<player::Pick>, from_settings: bool, cx: &mut App) -> Result<(), String> {
    let key = (id.to_owned(), action.to_owned());
    let directory = cx.default_global::<Directory>();
    let actions = &mut directory.background;
    if let Some(run) = actions.running.get(&key) {
        let chip = run.chip;
        if !super::external::stop(chip, cx) {
            cx.default_global::<Directory>().background.cancel(chip);
        }
        return Ok(());
    }
    if directory.running + actions.running.len() >= 8 {
        return Err("Too many plugin actions in progress.".into());
    }
    let spec = actions.specs.get(&key).ok_or("Plugin action unavailable.")?.clone();
    if let Some(manifest) = spec.web_login {
        let digest = spec.digest;
        // A palette command can arrive while the main window is borrowed.
        cx.defer(move |cx| {
            let current =
                cx.default_global::<Directory>().background.specs.get(&key).is_some_and(|s| s.digest == digest);
            if !current {
                return;
            }
            app::with_main_window(true, cx, move |opened, cx| {
                // A package can be disabled or replaced while its window opens.
                if !cx.default_global::<Directory>().background.specs.get(&key).is_some_and(|s| s.digest == digest) {
                    return;
                }
                if let Ok(window) = opened
                    && !window
                        .update(cx, |main, w, cx| main.prompt_web_session(&manifest, digest, w, cx))
                        .unwrap_or(false)
                {
                    app::notify_main_window(honeyamp_i18n::tr("plugins-busy").into(), cx);
                }
            });
        });
        return Ok(());
    }
    if spec.mode == ActionMode::Logout {
        for (other, run) in &actions.running {
            if other.0 == id && actions.specs.get(other).is_some_and(|s| s.mode == ActionMode::Login) {
                run.stop.cancel();
            }
        }
    }
    let stop = Arc::new(ActionStop::default());
    actions.serial += 1;
    let chip = u64::MAX - actions.serial;
    let focused = actions.focused.clone();
    let changes = directory.changes.revisions.clone();
    let mut worker = Worker {
        external: super::external::start(
            chip,
            (id.to_owned(), spec.digest),
            spec.plugin_name.clone(),
            stop.clone(),
            cx,
        ),
        panel: crate::panels::Worker::new(chip, stop.clone(), &spec.plugin_name, cx),
        input: input::Session::default(),
        stop: stop.clone(),
        focused,
        changes,
        player: PlayerHost::new(cx),
    };
    let selection = if !spec.targets.is_empty() { selection(pick, cx).unwrap_or_default() } else { Value::Null };
    if !spec.targets.is_empty() {
        let target = match selection["kind"].as_str() {
            Some("album") => ActionTarget::Album,
            Some("track") => ActionTarget::Track,
            _ => return Err(honeyamp_i18n::tr("app-none").into()),
        };
        if !spec.targets.contains(&target) {
            return Err(honeyamp_i18n::tr("app-none").into());
        }
    }
    let (tx, rx) = async_channel::bounded(1);
    let (done, result) = async_channel::bounded(1);
    let job = key.clone();
    let digest = spec.digest;
    let session = spec.session;
    let display = spec.plugin_name.clone();
    let stopped_label = spec.label.clone();
    let logout = spec.mode == ActionMode::Logout;
    let cache = if logout { player::with(cx, |p, _| p.media_cache()) } else { None };
    let mode = spec.mode;
    let may_rescan = spec.library && mode == ActionMode::Job;
    let device_login = spec.device_login;
    let progress = initial_progress(spec.mode, device_login);
    let controls = worker.external.controls();
    let handle = std::thread::Builder::new()
        .name("ha-resident".into())
        .spawn(move || {
            let _ = done.try_send(worker.run(&job, &spec, selection, cache, &tx));
        })
        .map_err(|e| e.to_string())?;
    let actions = &mut cx.default_global::<Directory>().background;
    actions.manually_stopped.remove(&key);
    actions
        .running
        .insert(key.clone(), Running { controls, chip, stop, digest, session, progress, device: None, worker: handle });
    refresh(cx);
    cx.spawn(async move |cx| {
        while let Ok(update) = rx.recv().await {
            cx.update(|cx| {
                let actions = &mut cx.default_global::<Directory>().background;
                let Some(run) = actions.running.get_mut(&key).filter(|r| !r.stop.cancelled()) else {
                    return;
                };
                match update {
                    Update::LogoutExpired => {
                        if let Some(window) = app::main_window(cx) {
                            let _ = window.update(cx, |main, _, cx| main.expire_offline_logout(chip, cx));
                        }
                        return;
                    }
                    Update::Logout(reply, retention) => {
                        let source = (key.0.clone(), digest);
                        let name = display.clone();
                        let stop = run.stop.clone();
                        if from_settings && app::main_window(cx).is_none() {
                            return;
                        }
                        return app::with_main_window(true, cx, move |opened, cx| {
                            if stop.cancelled() || super::active_session(&source, cx) != Some(session) {
                                return;
                            }
                            if retention.is_some_and(|rights| !rights.can_retain()) {
                                app::notify_main_window(honeyamp_i18n::tr("plugins-logout-expired-info").into(), cx);
                                return;
                            }
                            let shown = opened.is_ok_and(|window| {
                                window
                                    .update(cx, |main, w, cx| {
                                        let choice =
                                            super::offline::LogoutChoice { can_keep: retention.is_some(), reply };
                                        main.prompt_offline_logout(name, chip, from_settings, choice, w, cx)
                                    })
                                    .unwrap_or(false)
                            });
                            if !shown && !from_settings {
                                app::notify_main_window(honeyamp_i18n::tr("plugins-busy").into(), cx);
                            }
                        });
                    }
                    Update::DeviceCode(code, url) => {
                        run.device = Some(device::Code::new(code, display.clone(), url));
                        return app::with_main_window(true, cx, |_, cx| refresh(cx));
                    }
                    Update::Progress(p) if !device_login && run.progress.as_ref() != Some(&p) => {
                        let prompt = p.prompt(mode, run.progress.as_ref()).map(|text| format!("{display} · {text}"));
                        run.progress = Some(p);
                        if let Some(text) = prompt {
                            notify(text, false, cx);
                        }
                    }
                    Update::Progress(_) => return,
                }
                refresh(cx);
            });
        }
        let result = result.recv().await.unwrap_or_else(|_| Err("Plugin stopped.".into()));
        if mode == ActionMode::Login || logout {
            // Publish the new session before reporting completion, including
            // when Settings is closed or the prior account has been retired.
            let _turn = cx.update(super::directory_update).await;
            super::read_directory(cx).await;
        }
        cx.update(|cx| {
            let actions = &mut cx.default_global::<Directory>().background;
            let Some(run) = actions.running.remove(&key) else { return };
            let stopped = run.stop.cancelled();
            let current = actions.specs.get(&key).is_some_and(|s| s.digest == digest);
            // Stopping the progress indicator after the keychain write cannot undo a login.
            let registration = actions
                .specs
                .get(&key)
                .filter(|s| !stopped && s.mode == ActionMode::Login)
                .and_then(|s| s.client_endpoint.clone());
            super::external::finish(chip, cx);
            crate::controller::finish(&run.stop, cx);
            crate::panels::finish(chip, cx);
            refresh(cx);
            if cx.default_global::<Directory>().background.should_restart(&key, &run) {
                if let Err(error) = toggle(&key.0, &key.1, None, cx) {
                    notify(format!("{} · {error}", super::plugin_name(&key.0, cx)), true, cx);
                }
                return;
            }
            if (mode == ActionMode::Login || logout)
                && let Some(window) = app::main_window(cx)
            {
                let error = result.as_ref().err().filter(|_| current && !stopped).cloned();
                let _ = window.update(cx, |main, _, cx| main.refresh_account_settings(&key.0, chip, logout, error, cx));
            }
            if !current {
                return;
            }
            if !from_settings
                && result.as_ref().is_err_and(|e| e == honeyamp_core::net::account::NEED_CLIENT)
                && let Some(endpoint) = registration
            {
                app::with_main_window(true, cx, move |opened, cx| {
                    let actions = &cx.default_global::<Directory>().background;
                    if !actions.specs.get(&key).is_some_and(|s| s.digest == digest)
                        || actions.running.contains_key(&key)
                    {
                        return;
                    }
                    if let Ok(window) = opened
                        && window
                            .update(cx, |main, w, cx| main.prompt_login_client(key.0, digest, endpoint, key.1, w, cx))
                            .unwrap_or(false)
                    {
                        return;
                    }
                    if let Some(message) = completion_message(&result, stopped, device_login) {
                        notify_completion(&display, message, true, cx);
                    }
                });
                return;
            }
            if !stopped && may_rescan && result.as_ref().is_ok_and(|v| v["rescan"] == true) {
                player::with(cx, |p, _| p.source_request(honeyamp_core::player::Request::Rescan));
            }
            if let Some(message) = completion_message(&result, stopped, device_login) {
                let label = if stopped { &stopped_label } else { &display };
                notify_completion(label, message, !stopped && result.is_err(), cx);
            }
        });
    })
    .detach();
    Ok(())
}

fn refresh(cx: &mut App) {
    if let Some(window) = app::main_window(cx) {
        let _ = window.update(cx, |main, _, cx| {
            main.refresh_task(cx);
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_logout_warns_once_and_leaves_the_choice_open_until_dismissed() {
        let (send, receive) = async_channel::bounded(2);
        let worker =
            std::thread::spawn(move || keep_copies(&ActionStop::default(), &send, Some(offline::Rights::default())));
        let Update::Logout(reply, _) = receive.recv_blocking().unwrap() else { unreachable!() };
        assert!(matches!(receive.recv_blocking(), Ok(Update::LogoutExpired)));
        drop(reply);
        assert!(worker.join().unwrap().is_none());
        assert!(receive.is_empty());
    }

    #[test]
    fn offline_logout_cancels_when_the_prompt_disappears_or_the_worker_stops() {
        let rights = offline::Rights { expires: u64::MAX, pin: true, retain_on_logout: true, ..Default::default() };
        for choice in [None, Some(true), Some(false)] {
            let (send, receive) = async_channel::bounded(1);
            let worker = std::thread::spawn(move || keep_copies(&ActionStop::default(), &send, Some(rights)));
            let Update::Logout(reply, _) = receive.recv_blocking().unwrap() else { unreachable!() };
            if let Some(keep) = choice {
                reply.send(keep).unwrap();
            }
            drop(reply);
            assert_eq!(worker.join().unwrap(), choice);
        }
        let stop = ActionStop::default();
        stop.cancel();
        let (send, _receive) = async_channel::bounded(1);
        assert_eq!(keep_copies(&stop, &send, None), None);
    }

    #[test]
    fn a_job_can_ask_for_input_even_when_the_chip_only_shows_a_percentage() {
        assert!(Progress::default().detail(ActionMode::Job, None).is_empty());
        let release = Progress { done: 1, total: None, message: Some("Release all controls".into()) };
        let press = Progress { done: 1, total: None, message: Some("  Press a control ".into()) };
        assert_eq!(release.detail(ActionMode::Job, None), "Release all controls");
        assert_eq!(press.prompt(ActionMode::Job, Some(&release)), Some("Press a control"));
        let next = Progress { done: 2, total: None, message: Some("Press a control".into()) };
        assert_eq!(next.prompt(ActionMode::Job, Some(&press)), None);
        assert_eq!(next.prompt(ActionMode::Service, None), None);
        assert_eq!(next.detail(ActionMode::Service, None), "2");
        assert_eq!(next.detail(ActionMode::Login, None), "");
        let counted = Progress { total: Some(4), ..next };
        assert_eq!(counted.prompt(ActionMode::Job, None), None);
        assert_eq!(counted.detail(ActionMode::Job, Some(0.5)), "50%");
        let empty = Progress { done: 7, total: None, message: Some(" ".into()) };
        assert_eq!(empty.prompt(ActionMode::Job, None), None);
        assert_eq!(empty.detail(ActionMode::Job, None), "7");
    }

    #[test]
    fn device_login_skips_the_chip_and_only_silences_cancellation() {
        assert!(initial_progress(ActionMode::Login, true).is_none());
        assert!(initial_progress(ActionMode::Login, false).is_some());
        let error = Err("Expired".to_owned());
        assert_eq!(completion_message(&error, true, true), None);
        assert!(completion_message(&error, true, false).is_some());
        assert_eq!(completion_message(&error, false, true), Some("Expired"));
        let success = Ok(json!({"message":"Connected"}));
        assert_eq!(completion_message(&success, false, true), Some("Connected"));
    }

    #[test]
    fn input_is_one_key_or_one_printable_character() {
        let key = keystroke(json!({"key":"right","shift":true})).unwrap();
        assert!(key.modifiers.shift);
        assert!(key.key_char.is_none());
        assert_eq!(keystroke(json!({"text":"я"})).unwrap().key_char.as_deref(), Some("я"));
        for bad in [
            json!({"key":"a","text":"a"}),
            json!({"key":""}),
            json!({"text":"ab"}),
            json!({"text":"\n"}),
            json!({"command":"quit"}),
        ] {
            assert!(keystroke(bad).is_err());
        }
    }

    fn counter() -> Installed {
        let manifest =
            honeyamp_plugins::Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/counter.json"))
                .unwrap();
        Installed {
            manifest,
            settings: Default::default(),
            digest: [1; 32],
            enabled: true,
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
        }
    }

    fn watching() -> (Actions, Installed, Key) {
        let mut installed = counter();
        installed.settings.insert("watch".into(), json!(true));
        let mut actions = Actions::default();
        let key = actions.sync(std::slice::from_ref(&installed)).pop().unwrap();
        actions.running.insert(
            key.clone(),
            Running {
                controls: Default::default(),
                chip: 1,
                stop: Arc::default(),
                digest: installed.digest,
                session: installed.session.unwrap(),
                progress: None,
                device: None,
                worker: std::thread::spawn(|| {}),
            },
        );
        (actions, installed, key)
    }

    #[test]
    fn service_playback_uses_the_current_receiver_and_never_redirects_a_stale_session() {
        let (mut actions, installed, key) = watching();
        let active = super::super::external::DeviceOwner {
            source: (key.0.clone(), installed.digest),
            session: installed.session.unwrap(),
            chip: actions.running[&key].chip,
        };
        let fallback = (key.0.clone(), "default".to_owned());
        actions.specs.get_mut(&key).unwrap().external = true;
        actions.specs.insert(fallback.clone(), actions.specs[&key].clone());
        let target = |owner| actions.device_key(&active.source, active.session, Some("default"), owner);
        assert_eq!(target(None), Ok(fallback));
        assert_eq!(target(Some(&active)), Ok(key.clone()));
        assert_eq!(actions.device_key(&active.source, active.session, None, Some(&active)), Ok(key.clone()));
        let stale_session = super::super::external::DeviceOwner { session: active.session + 1, ..active.clone() };
        assert!(target(Some(&stale_session)).is_err());
        let stale_chip = super::super::external::DeviceOwner { chip: active.chip + 1, ..active.clone() };
        assert!(target(Some(&stale_chip)).is_err());
        actions.specs.remove(&key);
        assert!(actions.device_key(&active.source, active.session, Some("default"), Some(&active)).is_err());
    }

    #[test]
    fn signing_in_again_retires_the_resident_without_reusing_its_controls() {
        let (mut actions, mut installed, key) = watching();
        assert!(actions.sync(std::slice::from_ref(&installed)).is_empty());
        assert!(!actions.running[&key].stop.cancelled());
        installed.session = Some(2);
        assert!(actions.sync(&[installed]).is_empty());
        let old = actions.running.remove(&key).unwrap();
        assert!(old.stop.cancelled());
        assert!(actions.should_restart(&key, &old));
        assert_eq!(actions.specs[&key].session, 2);
    }

    #[test]
    fn automatic_service_waits_for_the_previous_build_to_exit() {
        let (mut actions, mut installed, key) = watching();
        for digest in [[2; 32], [2; 32], [3; 32]] {
            installed.digest = digest;
            assert!(actions.sync(std::slice::from_ref(&installed)).is_empty());
            let run = &actions.running[&key];
            assert!(run.stop.cancelled());
            assert!(!actions.should_restart(&key, run));
        }
        let old = actions.running.remove(&key).unwrap();
        assert!(actions.should_restart(&key, &old));
        assert_eq!(actions.specs[&key].digest, [3; 32]);
        assert!(actions.sync(&[installed]).is_empty());
        let (active, _, _) = watching();
        assert!(!active.should_restart(&key, &old));
    }

    #[test]
    fn turning_startup_back_on_during_cancellation_restarts_the_service() {
        let (mut actions, mut installed, key) = watching();
        installed.settings.insert("watch".into(), json!(false));
        assert!(actions.sync(std::slice::from_ref(&installed)).is_empty());
        assert!(actions.running[&key].stop.cancelled());
        installed.settings.insert("watch".into(), json!(true));
        assert!(actions.sync(&[installed]).is_empty());
        let old = actions.running.remove(&key).unwrap();
        assert!(actions.should_restart(&key, &old));
    }

    #[test]
    fn pending_restart_respects_manual_stop_shutdown_and_revocation() {
        for reason in ["stop", "shutdown", "revoke", "disable startup"] {
            let (mut actions, mut installed, key) = watching();
            installed.digest = [2; 32];
            assert!(actions.sync(std::slice::from_ref(&installed)).is_empty());
            assert!(actions.running[&key].stop.cancelled());
            match reason {
                "stop" => actions.cancel(1),
                "shutdown" => actions.shutting_down = true,
                "revoke" => installed.enabled = false,
                _ => {
                    installed.settings.insert("watch".into(), json!(false));
                }
            }
            assert!(actions.sync(&[installed]).is_empty());
            let old = actions.running.remove(&key).unwrap();
            assert!(!actions.should_restart(&key, &old), "{reason}");
        }
    }

    #[test]
    fn update_after_worker_exit_preserves_manual_stop_until_startup_is_toggled() {
        for manual in [true, false] {
            let (mut actions, mut installed, key) = watching();
            if manual {
                actions.cancel(1);
            }
            actions.running.remove(&key);
            installed.digest = [2; 32];
            let starts = actions.sync(std::slice::from_ref(&installed));
            if !manual {
                assert_eq!(starts, [key]);
                continue;
            }
            assert!(starts.is_empty());
            installed.settings.insert("watch".into(), json!(false));
            assert!(actions.sync(std::slice::from_ref(&installed)).is_empty());
            installed.settings.insert("watch".into(), json!(true));
            assert_eq!(actions.sync(&[installed]), [key]);
        }
    }

    #[test]
    fn unexpected_exit_does_not_schedule_a_restart() {
        let (mut actions, installed, key) = watching();
        let old = actions.running.remove(&key).unwrap();
        assert!(!actions.should_restart(&key, &old));
        assert!(actions.sync(&[installed]).is_empty());
    }

    #[test]
    fn unrelated_settings_do_not_restart_a_stopped_service() {
        let mut installed = counter();
        let mut actions = Actions::default();
        assert!(actions.sync(std::slice::from_ref(&installed)).is_empty());
        installed.settings.insert("watch".into(), json!(true));
        let watch = ("example.counter".to_owned(), "watch".to_owned());
        assert_eq!(actions.sync(std::slice::from_ref(&installed)), std::slice::from_ref(&watch));
        assert!(actions.sync(std::slice::from_ref(&installed)).is_empty());
        assert!(actions.sync(&[]).is_empty());
        assert_eq!(actions.sync(&[installed]), [watch]);
    }
}
