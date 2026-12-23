use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{App, Context, Global, PathPromptOptions};
use honeyamp_core::{
    command::Command,
    config::{NetworkConfig, Preference, SettingValue, edit_settings, replace_library_roots},
    net::plugin_http::PrivateServer,
    player::{PlayerOptions, PlayerState},
    store::{SetupStatus, UserStore},
};

use super::{
    MainWindow,
    welcome::{Action, Welcome},
};
use crate::app;

/// Workers keep the token for one period of uninterrupted network consent.
#[derive(Clone, Default)]
pub(crate) struct Online {
    token: Arc<AtomicBool>,
    server: Option<Arc<PrivateServer>>,
}
impl Online {
    pub(crate) fn allowed(&self) -> bool {
        self.token.load(Ordering::Acquire)
    }

    pub(crate) fn server(&self, plugin: &str) -> Option<&PrivateServer> {
        self.server.as_deref().filter(|s| s.plugin() == plugin)
    }

    fn configure(&mut self, network: &NetworkConfig) {
        let changed = self.server.as_deref() != network.private_server.as_ref();
        if changed || !network.enabled {
            let resume = network.enabled && self.allowed();
            self.set(false);
            self.server = network.private_server.clone().map(Arc::new);
            self.set(resume);
        }
    }

    fn set(&mut self, allow: bool) {
        if allow && !self.allowed() {
            self.token = Arc::new(AtomicBool::new(true))
        }
        if !allow {
            self.token.store(false, Ordering::Release)
        }
    }
}

pub(crate) fn plugin_network(cx: &App) -> Online {
    cx.try_global::<Setup>().map(|s| s.online.clone()).unwrap_or_default()
}

struct Setup {
    online: Online,
    path: PathBuf,
    status: Option<SetupStatus>,
    preview: Option<honeyamp_i18n::Language>,
}

impl Global for Setup {}

pub(crate) fn initialize(options: &PlayerOptions, cx: &mut App) {
    let mut online = Online::default();
    online.configure(&options.config.network);
    cx.set_global(Setup { online, path: options.user_store.clone(), status: None, preview: None });
}

pub(super) fn loading(cx: &App) -> bool {
    cx.try_global::<Setup>().is_some_and(|s| s.status.is_none())
}

pub(crate) fn network_changed(network: &NetworkConfig, cx: &mut App) {
    if cx.has_global::<Setup>() {
        cx.global_mut::<Setup>().online.configure(network);
    }
}

fn set_online(enabled: bool, cx: &mut App) {
    let online = &mut cx.global_mut::<Setup>().online;
    let reconnect = enabled && !online.allowed();
    online.set(enabled);
    if reconnect {
        cx.defer(|cx| {
            if plugin_network(cx).allowed()
                && let Some(main) = app::main_window(cx)
            {
                let _ = main.update(cx, |main, _, cx| main.resume_source_read(cx));
            }
        });
    }
}

pub(crate) fn sync(state: &PlayerState, cx: &mut App) -> (bool, bool) {
    let setup = cx.global_mut::<Setup>();
    let first = setup.status.is_none() && state.setup.is_some();
    if first || matches!(state.setup, Some(SetupStatus::Complete { .. })) {
        setup.status = state.setup;
    }
    let enabled = state.ui.network && matches!(setup.status, Some(SetupStatus::Complete { .. }));
    let language = setup.preview.unwrap_or(state.ui.language);
    set_online(enabled, cx);
    let config = &mut cx.global_mut::<app::AppState>().config;
    config.appearance.language = state.ui.language;
    config.network.enabled = state.ui.network;
    (first, honeyamp_i18n::select(language))
}

impl MainWindow {
    pub(super) fn initial_setup(cx: &App) -> Option<Welcome> {
        let status = cx.try_global::<Setup>()?.status?;
        if matches!(status, SetupStatus::Complete { .. }) {
            return None;
        }
        let config = &app::state(cx).config;
        let upgrade = status == SetupStatus::Upgrade || !config.library.roots.is_empty();
        Some(Self::setup_dialog(upgrade, cx))
    }

    pub(crate) fn show_initial_setup(&mut self, cx: &mut Context<Self>) {
        if self.welcome.is_none() {
            self.welcome = Self::initial_setup(cx);
            cx.notify();
        }
    }

    pub(super) fn setup_dialog(permissions_only: bool, cx: &App) -> Welcome {
        let config = &app::state(cx).config;
        let grants = match cx.global::<Setup>().status {
            Some(SetupStatus::Complete { lyrics, pictures }) => [lyrics, pictures],
            _ => [false; 2],
        };
        let search = config.hotkeys.bindings().find_map(|(key, command)| {
            (*command == Command::ToggleSearchPopup).then(|| super::key_sheet::chord_text(key).to_string())
        });
        let network = config.network.enabled && (permissions_only || app::config_path(cx).is_some_and(|p| p.exists()));
        Welcome::new(
            config.appearance.language,
            config.library.resolved_roots(),
            network,
            grants,
            permissions_only,
            search,
        )
    }

    pub(super) fn welcome_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(state) = self.welcome.as_mut() else { return };
        if state.closing.is_some() {
            return;
        }
        match action {
            Action::SaveFolders => {
                state.error = None;
                let old = app::state(cx).config.library.resolved_roots();
                if old != state.folders {
                    let result = app::config_path(cx)
                        .ok_or_else(|| "No config path".to_owned())
                        .and_then(|path| replace_library_roots(&path, &old, &state.folders).map_err(|e| e.to_string()));
                    match result {
                        Ok(_) => cx.defer(|cx| {
                            if let Err(error) = app::reload_config(true, cx) {
                                app::notify_main_window(error.to_string(), cx);
                            }
                        }),
                        Err(error) => {
                            state.folders = old;
                            state.folder_error(error);
                        }
                    }
                }
            }
            Action::PickFolders => {
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: Some(honeyamp_i18n::tr("platform-add-to-library").into()),
                });
                cx.spawn(async move |this, cx| {
                    let Ok(result) = picked.await else { return };
                    this.update(cx, |this, cx| {
                        let Some(state) = this.welcome.as_mut() else { return };
                        match result {
                            Ok(Some(paths)) => {
                                if let Some(action) = state.add_folders(paths) {
                                    this.welcome_action(action, cx);
                                }
                            }
                            Ok(None) => return,
                            Err(error) => state.error = Some(error.to_string()),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Action::Language(language) => {
                cx.global_mut::<Setup>().preview = Some(language);
                honeyamp_i18n::select(language);
            }
            Action::Skip | Action::Finish => {
                let skip = action == Action::Skip;
                if let Err(error) = finish(state, skip, cx) {
                    if !skip {
                        state.error = Some(error);
                        cx.notify();
                        return;
                    }
                    crate::log::warn(error);
                }
                state.closing = Some(honeyamp_ui::motion::now(cx));
                if skip {
                    cancel_preview(cx);
                } else {
                    cx.global_mut::<Setup>().preview = None;
                    cx.defer(|cx| {
                        app::refresh_language(cx);
                        if let Err(error) = app::reload_config(true, cx) {
                            app::notify_main_window(error.to_string(), cx);
                        }
                    });
                }
            }
        }
        cx.notify();
    }
}

pub(super) fn grants(cx: &App) -> [bool; 2] {
    match cx.try_global::<Setup>().and_then(|setup| setup.status) {
        Some(SetupStatus::Complete { lyrics, pictures }) => [lyrics, pictures],
        _ => [false; 2],
    }
}

pub(super) fn set_grant(index: usize, allow: bool, cx: &mut App) -> Result<(), String> {
    let setup = cx.try_global::<Setup>().ok_or("No local profile")?;
    let store = UserStore::open_with_patience(&setup.path, Duration::from_millis(100)).map_err(|e| e.to_string())?;
    let mut permissions = match store.setup_status().map_err(|e| e.to_string())? {
        SetupStatus::Complete { lyrics, pictures } => [lyrics, pictures],
        _ => [false; 2],
    };
    permissions[index] = allow;
    let [lyrics, pictures] = permissions;
    store.finish_setup(lyrics, pictures).map_err(|e| e.to_string())?;
    cx.global_mut::<Setup>().status = Some(SetupStatus::Complete { lyrics, pictures });
    crate::player::with(cx, |player, _| player.permissions_changed());
    Ok(())
}

pub(crate) fn cancel_preview(cx: &mut App) {
    if cx.has_global::<Setup>() && cx.global_mut::<Setup>().preview.take().is_some() {
        honeyamp_i18n::select(app::state(cx).config.appearance.language);
        app::refresh_language(cx);
    }
}

fn finish(state: &Welcome, skip: bool, cx: &mut App) -> Result<(), String> {
    let setup = cx.global::<Setup>();
    let store = UserStore::open_with_patience(&setup.path, Duration::from_millis(100)).map_err(|e| e.to_string())?;
    let [lyrics, pictures] = if skip {
        if matches!(store.setup_status().map_err(|e| e.to_string())?, SetupStatus::Complete { .. }) {
            return Ok(());
        }
        [false, false]
    } else {
        let path = app::config_path(cx).ok_or("No config path")?;
        let config = &app::state(cx).config;
        let mut edits = Vec::new();
        if state.language != config.appearance.language {
            edits.push(Preference::Language.edit(SettingValue::Text(state.language.code().into()))?);
        }
        if state.network != config.network.enabled {
            edits.push(Preference::Network.edit(SettingValue::Bool(state.network))?);
        }
        edit_settings(&path, &edits).map_err(|e| e.to_string())?;
        state.grants.map(|grant| grant && state.network)
    };
    store.finish_setup(lyrics, pictures).map_err(|e| e.to_string())?;
    cx.global_mut::<Setup>().status = Some(SetupStatus::Complete { lyrics, pictures });
    let enabled = app::state(cx).config.network.enabled;
    set_online(enabled, cx);
    crate::player::with(cx, |player, _| player.permissions_changed());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_access_follows_the_plugin_and_revokes_old_workers_on_reload() {
        let mut network = NetworkConfig::default();
        let mut online = Online::default();
        online.set(true);
        for address in ["10.0.0.1", "10.0.0.2"] {
            let old = online.clone();
            network.private_server = Some(
                serde_json::from_value(serde_json::json!({
                    "plugin":"music.source","host":"music.example.org","address":address
                }))
                .unwrap(),
            );
            online.configure(&network);
            assert!(!old.allowed());
            assert!(online.allowed());
            assert!(online.server("music.source").is_some());
            assert!(online.server("other.source").is_none());
            let current = online.clone();
            online.configure(&network);
            assert!(current.allowed());
        }
        let old = online.clone();
        online.configure(&NetworkConfig::default());
        assert!(!old.allowed());
        assert!(online.allowed());
        assert!(online.server("music.source").is_none());
    }

    #[test]
    fn permission_tokens_do_not_revive_after_going_offline() {
        let mut current = Online::default();
        let startup = current.clone();
        current.set(true);
        assert!(!startup.allowed());
        let job = current.clone();
        current.set(true);
        assert!(job.allowed());
        current.set(false);
        current.set(true);
        assert!(!job.allowed());
        assert!(current.allowed());
    }
}
