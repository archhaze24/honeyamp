use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{App, Context, Global, PathPromptOptions, Window};
use honeyamp_core::{
    command::{CacheBuildAction, Command},
    config::{NetworkConfig, Preference, SettingValue, edit_settings, replace_library_roots},
    net::plugin_http::PrivateServer,
    player::{PlayerOptions, PlayerState},
    store::{SetupStatus, UserStore},
};

use super::{
    MainWindow,
    welcome::{Action, Shortcuts, Welcome},
};
use crate::app;

/// Workers keep the token for one period of uninterrupted network consent.
#[derive(Clone, Default)]
pub(crate) struct Online {
    token: Arc<AtomicBool>,
    saver: Arc<AtomicBool>,
    server: Option<Arc<PrivateServer>>,
}
impl Online {
    pub(crate) fn allowed(&self) -> bool {
        self.token.load(Ordering::Acquire)
    }

    pub(crate) fn server(&self, plugin: &str) -> Option<&PrivateServer> {
        self.server.as_deref().filter(|s| s.plugin() == plugin)
    }

    pub(crate) fn saving_data(&self) -> bool {
        self.saver.load(Ordering::Acquire)
    }

    fn configure(&mut self, network: &NetworkConfig) {
        self.saver.store(network.data_saver, Ordering::Release);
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
    offer_choices: bool,
    last_caches: Option<(bool, bool, bool)>,
}

impl Global for Setup {}

pub(crate) fn initialize(options: &PlayerOptions, cx: &mut App) {
    crate::updates::initialize(&options.cache_dir, cx);
    let mut online = Online::default();
    online.configure(&options.config.network);
    cx.set_global(Setup {
        online,
        path: options.user_store.clone(),
        status: None,
        preview: None,
        offer_choices: false,
        last_caches: None,
    });
    cx.observe_global::<honeyamp_ui::power::Power>(update_caches).detach();
}

/// Send a single policy to the worker after setup, on power changes and on a config reload.
pub(crate) fn update_caches(cx: &mut App) {
    use honeyamp_ui::power::{Power, Source};
    if !cx.has_global::<Setup>() || pending(cx) {
        return;
    }
    let config = &app::state(cx).config;
    let enabled = config.library.build_caches_automatically == Some(true);
    let on_battery = cx.try_global::<Power>().is_some_and(|p| p.source() == Source::Battery);
    let data_saver = config.network.data_saver;
    let policy = (enabled, on_battery, data_saver);
    if cx.global_mut::<Setup>().last_caches.replace(policy) != Some(policy) {
        let request = honeyamp_core::player::Request::AutomaticCaches { enabled, on_battery, data_saver };
        crate::player::with(cx, |p, _| p.source_request(request));
    }
}

/// Only show questions this profile has never answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Choices {
    pub(super) caches: Option<bool>,
    pub(super) updates: Option<bool>,
}

impl Choices {
    fn new(config: &honeyamp_core::config::Config) -> Option<Self> {
        let caches = config.library.build_caches_automatically.is_none().then_some(false);
        let updates = config.network.check_for_updates.is_none().then_some(config.network.enabled);
        (caches.is_some() || updates.is_some()).then_some(Self { caches, updates })
    }

    fn save(self, path: &std::path::Path, accepted: bool) -> Result<(), String> {
        let config = honeyamp_core::config::Config::load(path).map_err(|e| e.to_string())?.config;
        let mut edits = Vec::new();
        if let Some(on) = self.caches
            && config.library.build_caches_automatically.is_none()
        {
            edits.push(Preference::BuildCachesAutomatically.edit(SettingValue::Bool(accepted && on))?);
        }
        if let Some(on) = self.updates
            && config.network.check_for_updates.is_none()
        {
            edits.push(Preference::CheckForUpdates.edit(SettingValue::Bool(accepted && on && config.network.enabled))?);
        }
        if !edits.is_empty() {
            edit_settings(path, &edits).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

pub(super) fn take_offer(cx: &mut App) -> Option<Choices> {
    if !cx.try_global::<Setup>().is_some_and(|s| s.offer_choices) {
        return None;
    }
    cx.global_mut::<Setup>().offer_choices = false;
    Choices::new(&app::state(cx).config)
}

pub(super) fn answer_offer(choices: Choices, accepted: bool, cx: &mut App) {
    cx.defer(move |cx| {
        let result = (|| {
            let path = app::config_path(cx).ok_or("No config path")?;
            choices.save(&path, accepted)?;
            app::reload_config(true, cx).map_err(|e| e.to_string())
        })();
        if let Err(message) = result {
            app::notify_main_window(message, cx);
        }
    });
}

pub(super) fn loading(cx: &App) -> bool {
    cx.try_global::<Setup>().is_some_and(|s| s.status.is_none())
}

/// Skip can dismiss setup even when saving the offline choice failed.
pub(super) fn pending(cx: &App) -> bool {
    cx.try_global::<Setup>().is_some_and(|s| !matches!(s.status, Some(SetupStatus::Complete { .. })))
}

pub(super) fn finish_setup_hint() -> String {
    use honeyamp_i18n::tr;
    format!("{} {} → {}", tr("welcome-command-blocked"), tr("settings-section-general"), tr("settings-reopen"))
}

// The search popup can open its own command palette, including in another
// window. Neither palette should write over choices still shown in setup.
pub(crate) fn active(window: &Window, cx: &App) -> bool {
    if let Some(Some(root)) = window.root::<MainWindow>() {
        return root.read(cx).welcome.is_some();
    }
    visible(cx)
}

pub(crate) fn visible(cx: &App) -> bool {
    app::main_window(cx).is_some_and(|handle| handle.read(cx).is_ok_and(|main| main.welcome.is_some()))
}

pub(crate) fn conflicts_with_setup(command: &Command) -> bool {
    matches!(
        command,
        Command::Language(_)
            | Command::Network(_)
            | Command::Plugin { .. }
            | Command::HistorySync
            | Command::CacheBuild(CacheBuildAction::Ask)
    )
}

pub(crate) fn needs_setup_done(command: &Command) -> bool {
    crate::dispatch::route(command) == crate::dispatch::Route::Window || conflicts_with_setup(command)
}

pub(crate) fn network_changed(network: &NetworkConfig, cx: &mut App) {
    if cx.has_global::<Setup>() {
        cx.global_mut::<Setup>().online.configure(network);
    }
}

fn set_online(enabled: bool, cx: &mut App) {
    let online = &mut cx.global_mut::<Setup>().online;
    if enabled == online.allowed() {
        return;
    }
    let reconnect = enabled;
    online.set(enabled);
    cx.defer(crate::updates::sync);
    if reconnect {
        cx.defer(|cx| {
            if plugin_network(cx).allowed()
                && let Some(main) = app::main_window(cx)
            {
                let _ = main.update(cx, |main, _, cx| {
                    main.resume_setup_catalog(cx);
                    main.resume_source_read(cx);
                });
            }
        });
    }
}

pub(crate) fn sync(state: &PlayerState, cx: &mut App) -> (bool, bool) {
    let setup = cx.global_mut::<Setup>();
    let first = setup.status.is_none() && state.setup.is_some();
    let became_ready = !matches!(setup.status, Some(SetupStatus::Complete { .. }))
        && matches!(state.setup, Some(SetupStatus::Complete { .. }));
    if first && became_ready {
        setup.offer_choices = true;
    }
    if first || matches!(state.setup, Some(SetupStatus::Complete { .. })) {
        setup.status = state.setup;
    }
    // The player may still report the pre-setup network default while it applies the saved config.
    let enabled = state.ui.network && matches!(state.setup, Some(SetupStatus::Complete { .. }));
    let language = setup.preview.unwrap_or(state.ui.language);
    set_online(enabled, cx);
    let config = &mut cx.global_mut::<app::AppState>().config;
    config.appearance.language = state.ui.language;
    config.network.enabled = state.ui.network;
    if became_ready {
        cx.defer(update_caches);
    }
    (first, honeyamp_i18n::select(language))
}

impl MainWindow {
    pub(super) fn initial_setup(cx: &App) -> Option<Welcome> {
        let status = cx.try_global::<Setup>()?.status?;
        if matches!(status, SetupStatus::Complete { .. }) {
            return None;
        }
        // A new profile can already have folders after an interrupted first run.
        Self::setup_dialog(status == SetupStatus::Upgrade, cx)
    }

    pub(crate) fn show_initial_setup(&mut self, cx: &mut Context<Self>) {
        if self.welcome.is_none() {
            self.welcome = Self::initial_setup(cx);
            cx.notify();
        }
    }

    pub(super) fn setup_dialog(permissions_only: bool, cx: &App) -> Option<Welcome> {
        let config = &app::state(cx).config;
        let grants = grants(cx)?;
        // Adding a folder creates config.toml. Its existence says nothing about network consent.
        let network = config.network.enabled && !pending(cx);
        let mut welcome = Welcome::new(
            config.appearance.language,
            config.library.resolved_roots(),
            network,
            grants,
            permissions_only,
            Shortcuts::new(config),
        );
        welcome.check_for_updates = config.network.check_for_updates.unwrap_or(true);
        welcome.automatic_caches =
            config.library.build_caches_automatically.unwrap_or(!permissions_only && pending(cx));
        Some(welcome)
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
                            state.sync_folders(old);
                            state.folder_error(error);
                        }
                    }
                }
            }
            Action::PickFolders => {
                let Some(ticket) = state.begin_pick() else { return };
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: Some(honeyamp_i18n::tr("platform-add-to-library").into()),
                });
                cx.spawn(async move |this, cx| {
                    let result = picked.await;
                    this.update(cx, |this, cx| {
                        let Some(state) = this.welcome.as_mut() else { return };
                        if !state.finish_pick(&ticket) {
                            return;
                        }
                        let Ok(result) = result else { return };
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
                if honeyamp_i18n::select(language) {
                    self.refresh_language(cx);
                    cx.refresh_windows();
                }
            }
            Action::Close => {
                cancel_preview(cx);
                state.closing = Some(honeyamp_ui::motion::now(cx));
            }
            Action::Skip | Action::Finish(_) => {
                let skip = action == Action::Skip;
                match finish(state, skip, cx) {
                    Ok(true) => {
                        cx.global_mut::<Setup>().preview = None;
                        let pending = self.pending_package.is_some();
                        cx.defer(move |cx| {
                            let reload = app::reload_config(true, cx);
                            app::refresh_language(cx);
                            if let Err(error) = reload {
                                app::notify_main_window(error.to_string(), cx);
                                return;
                            }
                            let catalog = match action {
                                Action::Finish(choice) if app::state(cx).config.network.enabled => choice,
                                _ => None,
                            };
                            if (pending || catalog.is_some())
                                && let Some(main) = app::main_window(cx)
                            {
                                let _ =
                                    main.update(cx, |this, window, cx| this.open_setup_plugins(catalog, window, cx));
                            }
                        });
                    }
                    Ok(false) => cancel_preview(cx),
                    Err(error) if skip => {
                        // An unwritable profile must not trap the listener in setup.
                        cancel_preview(cx);
                        cx.defer(move |cx| app::notify_main_window(error, cx));
                    }
                    Err(error) => {
                        state.error = Some(error);
                        cx.notify();
                        return;
                    }
                }
                state.closing = Some(honeyamp_ui::motion::now(cx));
            }
        }
        cx.notify();
    }

    pub(super) fn finish_welcome_close(&mut self, cx: &mut Context<Self>) {
        if self.welcome.as_ref().is_some_and(|state| state.closing.is_some()) {
            self.welcome = None;
            cx.notify();
        }
    }
}

/// Demo playback has no permission store or first-run setup.
pub(super) fn grants(cx: &App) -> Option<[bool; 2]> {
    Some(match cx.try_global::<Setup>()?.status? {
        SetupStatus::Complete { lyrics, pictures } => [lyrics, pictures],
        _ => [false; 2],
    })
}

pub(super) fn set_grant(index: usize, allow: bool, cx: &mut App) -> Result<(), String> {
    let setup = cx.try_global::<Setup>().ok_or("No local profile")?;
    let store = UserStore::open_with_patience(&setup.path, Duration::from_millis(100)).map_err(|e| e.to_string())?;
    let status = save_grant(&store, index, allow)?;
    cx.global_mut::<Setup>().status = Some(status);
    crate::player::with(cx, |player, _| player.permissions_changed());
    Ok(())
}

fn save_grant(store: &UserStore, index: usize, allow: bool) -> Result<SetupStatus, String> {
    // A provider grant must never count as a decision about global network access.
    let mut permissions = match store.setup_status().map_err(|e| e.to_string())? {
        SetupStatus::Complete { lyrics, pictures } => [lyrics, pictures],
        SetupStatus::New | SetupStatus::Upgrade => return Err(finish_setup_hint()),
    };
    permissions[index] = allow;
    let [lyrics, pictures] = permissions;
    store.finish_setup(lyrics, pictures).map_err(|e| e.to_string())?;
    Ok(SetupStatus::Complete { lyrics, pictures })
}

pub(crate) fn cancel_preview(cx: &mut App) {
    if cx.has_global::<Setup>() && cx.global_mut::<Setup>().preview.take().is_some() {
        honeyamp_i18n::select(app::state(cx).config.appearance.language);
        app::refresh_language(cx);
    }
}

/// A stale first-run Skip must leave a completed profile alone.
fn finish(state: &Welcome, skip: bool, cx: &mut App) -> Result<bool, String> {
    let setup = cx.global::<Setup>();
    let store = UserStore::open_with_patience(&setup.path, Duration::from_millis(100)).map_err(|e| e.to_string())?;
    let previous = store.setup_status().map_err(|e| e.to_string())?;
    if skip && matches!(previous, SetupStatus::Complete { .. }) {
        return Ok(false);
    }
    let path = app::config_path(cx).ok_or("No config path")?;
    let first_run = !matches!(previous, SetupStatus::Complete { .. } | SetupStatus::Upgrade);
    let network = save_setup_config(&path, state, skip, app::state(cx).config.appearance.language, first_run)?;
    let [lyrics, pictures] = approved_grants(previous, network, state.grants);
    store.finish_setup(lyrics, pictures).map_err(|e| e.to_string())?;
    cx.global_mut::<Setup>().status = Some(SetupStatus::Complete { lyrics, pictures });
    if !network {
        set_online(false, cx);
    }
    // Reload config and grants together. ReloadPermissions alone could start a
    // worker while the player still has the old global network setting.
    Ok(true)
}

fn save_setup_config(
    path: &std::path::Path,
    state: &Welcome,
    skip: bool,
    language: honeyamp_i18n::Language,
    first_run: bool,
) -> Result<bool, String> {
    let mut edits = Vec::new();
    if first_run || state.caches_edited && !skip {
        edits.push(Preference::BuildCachesAutomatically.edit(SettingValue::Bool(!skip && state.automatic_caches))?);
    }
    if state.language != language {
        edits.push(Preference::Language.edit(SettingValue::Text(state.language.code().into()))?);
    }
    let network = !skip && state.network;
    let config = honeyamp_core::config::Config::load(path).map_err(|e| e.to_string())?.config;
    if config.network.check_for_updates.is_none() || state.updates_edited && !skip {
        let checked = network && state.check_for_updates && (config.network.enabled || state.requested_network());
        edits.push(Preference::CheckForUpdates.edit(SettingValue::Bool(checked))?);
    }
    // Persist an offline choice even if the previous save failed. Only an explicit
    // request can override a refusal that arrived while setup was open.
    if !network || state.requested_network() {
        edits.push(Preference::Network.edit(SettingValue::Bool(network))?);
    }
    let saved = edit_settings(path, &edits).map_err(|e| e.to_string())?;
    Ok(saved.config.network.enabled)
}

fn approved_grants(previous: SetupStatus, network: bool, selected: [bool; 2]) -> [bool; 2] {
    if network {
        return selected;
    }
    // An offline finish can revoke a previous grant but never add a hidden one.
    if let SetupStatus::Complete { lyrics, pictures } = previous {
        [lyrics && selected[0], pictures && selected[1]]
    } else {
        [false; 2]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_preserves_a_late_refusal_and_saves_offline_after_a_repair() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let language = honeyamp_i18n::Language::default();
        let mut state = Welcome::new(language, vec![], true, [false; 2], false, Shortcuts::default());
        let offline = Preference::Network.edit(SettingValue::Bool(false)).unwrap();
        edit_settings(&path, &[offline]).unwrap();
        assert!(!save_setup_config(&path, &state, false, language, false).unwrap());
        state.sync_network(false);
        edit_settings(&path, &[Preference::Network.reset()]).unwrap();
        assert!(!save_setup_config(&path, &state, false, language, false).unwrap());
        assert!(!honeyamp_core::config::Config::load(&path).unwrap().config.network.enabled);
    }

    #[test]
    fn new_setups_save_the_checkbox_but_reopening_setup_preserves_a_later_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let language = honeyamp_i18n::Language::default();
        let mut state = Welcome::new(language, vec![], false, [false; 2], false, Shortcuts::default());
        let read = || honeyamp_core::config::Config::load(&path).unwrap().config.library.build_caches_automatically;
        assert_eq!(read(), None);
        save_setup_config(&path, &state, false, language, true).unwrap();
        assert_eq!(read(), Some(true));
        save_setup_config(&path, &state, true, language, true).unwrap();
        assert_eq!(read(), Some(false));
        save_setup_config(&path, &state, false, language, false).unwrap();
        assert_eq!(read(), Some(false));
        state.caches_edited = true;
        save_setup_config(&path, &state, false, language, false).unwrap();
        assert_eq!(read(), Some(true));
    }

    #[test]
    fn setup_checks_for_updates_only_after_the_listener_accepts_network_access() {
        let language = honeyamp_i18n::Language::default();
        for (network, skip, enabled, expected) in [
            (true, false, true, true),
            (false, false, true, false),
            (true, true, true, false),
            (true, false, false, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            let mut state = Welcome::new(language, vec![], network, [false; 2], false, Shortcuts::default());
            state.check_for_updates = enabled;
            save_setup_config(&path, &state, skip, language, true).unwrap();
            let read = || honeyamp_core::config::Config::load(&path).unwrap().config.network.check_for_updates;
            assert_eq!(read(), Some(expected));
            state.check_for_updates = !expected;
            save_setup_config(&path, &state, false, language, false).unwrap();
            assert_eq!(read(), Some(expected));
        }
    }

    #[test]
    fn upgrade_offers_unanswered_choices_once_and_keeps_unrelated_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let read = || honeyamp_core::config::Config::load(&path).unwrap().config;
        let edit = |pref: Preference, value| {
            edit_settings(&path, &[pref.edit(SettingValue::Bool(value)).unwrap()]).unwrap();
        };
        edit(Preference::Network, true);
        let mut choices = Choices::new(&read()).unwrap();
        assert_eq!(choices, Choices { caches: Some(false), updates: Some(true) });
        choices.caches = Some(true);
        choices.updates = Some(false);
        choices.save(&path, true).unwrap();
        assert_eq!(read().library.build_caches_automatically, Some(true));
        assert_eq!(read().network.check_for_updates, Some(false));
        assert!(Choices::new(&read()).is_none());

        edit_settings(&path, &[Preference::CheckForUpdates.reset()]).unwrap();
        let updates_only = Choices::new(&read()).unwrap();
        assert_eq!(updates_only, Choices { caches: None, updates: Some(true) });
        edit(Preference::Network, false);
        updates_only.save(&path, true).unwrap();
        assert_eq!(read().network.check_for_updates, Some(false));
        assert_eq!(read().library.build_caches_automatically, Some(true));
        edit(Preference::CheckForUpdates, true);
        updates_only.save(&path, false).unwrap();
        assert_eq!(read().network.check_for_updates, Some(true));
    }

    #[test]
    fn declining_an_upgrade_does_not_opt_in_on_a_later_reconnect() {
        for online in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            let edit = Preference::Network.edit(SettingValue::Bool(online)).unwrap();
            let config = edit_settings(&path, &[edit]).unwrap().config;
            let offer = Choices::new(&config).unwrap();
            assert_eq!(offer.updates, Some(online));
            offer.save(&path, false).unwrap();
            let config = honeyamp_core::config::Config::load(&path).unwrap().config;
            assert_eq!(config.network.check_for_updates, Some(false));
            assert_eq!(config.library.build_caches_automatically, Some(false));
            assert!(Choices::new(&config).is_none());
        }
    }

    #[test]
    fn provider_grants_cannot_complete_unfinished_setup() {
        let store = UserStore::open(":memory:").unwrap();
        for expected in [SetupStatus::New, SetupStatus::Upgrade] {
            if expected == SetupStatus::Upgrade {
                store.set_setting("setup.v1", "unknown").unwrap();
            }
            for index in 0..2 {
                assert_eq!(save_grant(&store, index, true), Err(finish_setup_hint()));
                assert_eq!(store.setup_status().unwrap(), expected);
            }
        }
        store.finish_setup(false, true).unwrap();
        let both = SetupStatus::Complete { lyrics: true, pictures: true };
        assert_eq!(save_grant(&store, 0, true), Ok(both));
        assert_eq!(store.setup_status().unwrap(), both);
        save_grant(&store, 1, false).unwrap();
        assert_eq!(store.setup_status().unwrap(), SetupStatus::Complete { lyrics: true, pictures: false });
    }

    #[test]
    fn offline_setup_only_keeps_existing_permissions() {
        let existing = SetupStatus::Complete { lyrics: true, pictures: false };
        for profile in [SetupStatus::New, SetupStatus::Upgrade] {
            assert_eq!(approved_grants(profile, false, [true; 2]), [false; 2]);
            assert_eq!(approved_grants(profile, true, [false, true]), [false, true]);
        }
        assert_eq!(approved_grants(existing, false, [true; 2]), [true, false]);
        assert_eq!(approved_grants(existing, false, [false, true]), [false; 2]);
        assert_eq!(approved_grants(existing, true, [false, true]), [false, true]);
    }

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
    fn data_saver_reaches_existing_workers_without_revoking_manual_downloads() {
        let mut online = Online::default();
        online.set(true);
        let job = online.clone();
        let mut network = NetworkConfig { enabled: true, data_saver: false, ..Default::default() };
        online.configure(&network);
        assert!(job.allowed() && !job.saving_data());
        network.data_saver = true;
        online.configure(&network);
        assert!(job.allowed() && job.saving_data());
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
