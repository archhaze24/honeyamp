//! Resident native actions share the short-call broker, with a new deadline per turn.
pub(crate) mod device;
mod input;
pub(crate) use input::PluginInput;

use super::{Directory, PlayerHost, open_registry};
use crate::{app, player};
use gpui::App;
use honeyamp_core::{paths, store::PlaylistTrack};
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
    collections::BTreeMap,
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
    device_login: bool,
    auto: bool,
    panel: bool,
    plugin_name: String,
    external: bool,
    input: bool,
    playlists: bool,
    events: bool,
    digest: [u8; 32],
    mode: ActionMode,
    label: String,
    library: bool,
    targets: std::collections::BTreeSet<ActionTarget>,
}

struct Running {
    controls: Arc<std::sync::Mutex<super::external::Controls>>,
    chip: u64,
    stop: Arc<ActionStop>,
    digest: [u8; 32],
    progress: Option<Progress>,
    device: Option<device::Code>,
    worker: std::thread::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct Actions {
    serial: u64,
    specs: BTreeMap<Key, Spec>,
    running: BTreeMap<Key, Running>,
    focused: Arc<AtomicBool>,
}

impl Actions {
    pub(super) fn count(&self) -> usize {
        self.running.len()
    }
    pub(super) fn sync(&mut self, list: &[Installed]) -> Vec<Key> {
        let old = std::mem::take(&mut self.specs);
        for entry in list.iter().filter(|e| e.enabled) {
            for (name, action) in &entry.manifest.actions {
                if let Some(mode) = action.mode {
                    self.specs.insert(
                        (entry.manifest.id.clone(), name.clone()),
                        Spec {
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
        for (key, run) in &self.running {
            if self
                .specs
                .get(key)
                .is_none_or(|s| s.digest != run.digest || (!s.auto && old.get(key).is_some_and(|o| o.auto)))
            {
                run.stop.cancel();
            }
        }
        self.specs
            .iter()
            .filter(|(key, s)| {
                s.auto
                    && !self.running.contains_key(*key)
                    && old.get(*key).is_none_or(|o| !o.auto || o.digest != s.digest)
            })
            .map(|(k, _)| k.clone())
            .collect()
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

enum Update {
    DeviceCode(String, String),
    Progress(Progress),
}

// Device login has its own dialog. A chip while fetching the code would briefly shrink the waveform.
fn initial_progress(mode: ActionMode, device_login: bool) -> Option<Progress> {
    (mode != ActionMode::Service && !device_login).then(Progress::default)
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
    let detail = if spec.mode == ActionMode::Login {
        String::new()
    } else {
        fraction.map(|f| format!("{}%", (f * 100.) as u32)).unwrap_or_else(|| progress.done.to_string())
    };
    let stop = run.stop.clone();
    let chip = run.chip;
    let label = spec.label.as_str();
    let message = progress.message.as_deref().unwrap_or(label);
    Some(TaskChip {
        key: run.chip,
        label: label.to_owned().into(),
        detail: detail.into(),
        fraction,
        tooltip: honeyamp_i18n::format("card-stop", &[("progress", message.to_owned().into())]).into(),
        on_click: Some(Rc::new(move |_, cx| {
            if !super::external::stop(chip, cx) {
                stop.cancel();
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
    fn run(
        &mut self,
        key: &Key,
        spec: &Spec,
        selection: Value,
        tx: &async_channel::Sender<Update>,
    ) -> Result<Value, String> {
        let mut registry = open_registry()?;
        if matches!(spec.mode, ActionMode::Login | ActionMode::Logout) {
            let installed = registry.get(&key.0).map_err(|e| e.to_string())?;
            let account = installed.manifest.account.ok_or("Account unavailable.")?;
            let message = if spec.mode == ActionMode::Logout {
                honeyamp_core::net::account::sign_out(&mut registry, &key.0, spec.digest)?;
                honeyamp_i18n::tr("plugins-signed-out")
            } else {
                if !self.player.online.allowed() {
                    return Err("Network access denied.".into());
                }
                honeyamp_core::net::account::login(
                    &account,
                    &honeyamp_core::net::account::Binding::new(&registry, &key.0, spec.digest)?,
                    |url| crate::app::open_account_browser(url, self.cancelled()),
                    |code, url| tx.try_send(Update::DeviceCode(code, url)).map_err(|_| "Sign-in cancelled.".to_owned()),
                    || !self.cancelled() && self.player.online.allowed(),
                )?;
                honeyamp_i18n::tr("plugins-signed-in")
            };
            return Ok(json!({"message":message}));
        }
        let mut action = registry.resident(&key.0, spec.digest, &key.1)?;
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
            let reply = action.step(context, self)?;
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
                let _ = tx.try_send(Update::Progress(progress));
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

pub(super) fn select_item(
    source: &super::SourceId,
    action: &str,
    kind: honeyamp_plugins::source::Kind,
    (id, context, following): (&str, Option<&str>, Vec<String>),
    queue: bool,
    cx: &mut App,
) -> Result<(), String> {
    let key = (source.0.clone(), action.to_owned());
    let actions = &cx.default_global::<Directory>().background;
    if !actions.specs.get(&key).is_some_and(|s| s.external && s.digest == source.1 && s.targets.is_empty()) {
        return Err("External player unavailable.".into());
    }
    let running = actions.running.contains_key(&key);
    if !PlayerHost::new(cx).online.allowed() {
        return Err("Network access disabled.".into());
    }
    if !running {
        toggle(&source.0, action, None, cx)?;
    }
    let run = cx
        .default_global::<Directory>()
        .background
        .running
        .get(&key)
        .filter(|r| r.digest == source.1 && !r.stop.cancelled())
        .ok_or("External player unavailable.")?;
    run.controls.lock().expect("external controls").select(kind, id, context, queue, following)
}

pub(super) fn toggle(id: &str, action: &str, pick: Option<player::Pick>, cx: &mut App) -> Result<(), String> {
    let key = (id.to_owned(), action.to_owned());
    let directory = cx.default_global::<Directory>();
    let actions = &mut directory.background;
    if let Some(run) = actions.running.get(&key) {
        let (chip, stop) = (run.chip, run.stop.clone());
        if !super::external::stop(chip, cx) {
            stop.cancel();
        }
        return Ok(());
    }
    if directory.running + actions.running.len() >= 8 {
        return Err("Too many plugin actions in progress.".into());
    }
    let spec = actions.specs[&key].clone();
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
    let display = spec.plugin_name.clone();
    let stopped_label = spec.label.clone();
    let logout = spec.mode == ActionMode::Logout;
    let may_rescan = spec.library && spec.mode == ActionMode::Job;
    let device_login = spec.device_login;
    let progress = initial_progress(spec.mode, device_login);
    let controls = worker.external.controls();
    let handle = std::thread::Builder::new()
        .name("ha-resident".into())
        .spawn(move || {
            let _ = done.try_send(worker.run(&job, &spec, selection, &tx));
        })
        .map_err(|e| e.to_string())?;
    cx.default_global::<Directory>()
        .background
        .running
        .insert(key.clone(), Running { controls, chip, stop, digest, progress, device: None, worker: handle });
    refresh(cx);
    cx.spawn(async move |cx| {
        while let Ok(update) = rx.recv().await {
            cx.update(|cx| {
                let actions = &mut cx.default_global::<Directory>().background;
                let Some(run) = actions.running.get_mut(&key).filter(|r| !r.stop.cancelled()) else {
                    return;
                };
                match update {
                    Update::DeviceCode(code, url) => {
                        run.device = Some(device::Code::new(code, display.clone(), url));
                        let _ = app::show_main_window(cx);
                    }
                    Update::Progress(p) if !device_login && run.progress.as_ref() != Some(&p) => run.progress = Some(p),
                    Update::Progress(_) => return,
                }
                refresh(cx);
            });
        }
        let result = result.recv().await.unwrap_or_else(|_| Err("Plugin stopped.".into()));
        cx.update(|cx| {
            let actions = &mut cx.default_global::<Directory>().background;
            let Some(run) = actions.running.remove(&key) else { return };
            let stopped = run.stop.cancelled();
            let current = actions.specs.get(&key).is_some_and(|s| s.digest == digest);
            let signed_in = !stopped && current && result.is_ok() && actions.specs[&key].mode == ActionMode::Login;
            let registration = actions
                .specs
                .get(&key)
                .filter(|s| !stopped && s.mode == ActionMode::Login)
                .and_then(|s| s.client_endpoint.clone());
            super::external::finish(chip, cx);
            crate::controller::finish(&run.stop, cx);
            crate::panels::finish(chip, cx);
            refresh(cx);
            if !current {
                return;
            }
            if result.as_ref().is_err_and(|e| e == honeyamp_core::net::account::NEED_CLIENT)
                && let Some(endpoint) = registration
                && app::show_main_window(cx).is_ok()
                && let Some(window) = app::main_window(cx)
                && window
                    .update(cx, |main, w, cx| {
                        main.prompt_login_client(key.0.clone(), digest, endpoint, key.1.clone(), w, cx)
                    })
                    .unwrap_or(false)
            {
                return;
            }
            if (signed_in || logout) && super::selected_source(cx).is_some_and(|s| s.0 == key.0 && s.1 == digest) {
                cx.default_global::<Directory>().invalidate_pages();
                // A standalone search can outlive the main window. The provider
                // ID stays the same when its account changes.
                cx.defer(super::close_source_search);
                if signed_in && let Some(window) = app::main_window(cx) {
                    let _ = window.update(cx, |main, _, cx| main.account_changed(cx));
                }
            }
            if logout && let Some(window) = app::main_window(cx) {
                let _ = window.update(cx, |main, _, cx| main.account_signed_out(&key.0, cx));
            }
            if !stopped && may_rescan && result.as_ref().is_ok_and(|v| v["rescan"] == true) {
                player::with(cx, |p, _| p.source_request(honeyamp_core::player::Request::Rescan));
            }
            if let Some(message) = completion_message(&result, stopped, device_login)
                && let Some(window) = app::main_window(cx)
            {
                let text: String = message.chars().filter(|c| !c.is_control()).take(180).collect();
                let label = if stopped { &stopped_label } else { &display };
                let text = format!("{label} · {text}");
                let _ = window.update(cx, |main, w, cx| {
                    if !stopped && result.is_err() {
                        main.notify_error(text, cx)
                    } else {
                        main.notify_user(text, w, cx)
                    }
                });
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

    #[test]
    fn unrelated_settings_do_not_restart_a_stopped_service() {
        let manifest =
            honeyamp_plugins::Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/counter.json"))
                .unwrap();
        let mut installed = Installed {
            manifest,
            settings: Default::default(),
            digest: [1; 32],
            enabled: true,
            source: "local".into(),
            rollback: None,
            queue_predecessors: vec![],
        };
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
