//! Settings and first-run setup share the config editor and local permission store.

use gpui::{App, Context, PathPromptOptions, Window};
use honeyamp_core::{
    command::Switch,
    config::{self, Config, Preference, PreferenceKind, SettingValue},
};

use super::{
    MainWindow,
    settings::{Action, Extra, Settings},
    setup,
    welcome::Catalog,
};
use crate::{
    app,
    dispatch::Outcome,
    platform::{login, window_actions},
};

fn extras(config: &Config, cx: &App) -> Vec<Extra> {
    let mut rows = Vec::new();
    if setup::grants(cx).is_some() {
        rows.push(Extra {
            category: "general",
            key: "launch-at-login".into(),
            kind: PreferenceKind::Toggle,
            value: SettingValue::Bool(login::state().is_set()),
            default: SettingValue::Bool(false),
        });
    }
    rows.extend(config::advanced_settings(config).into_iter().map(|row| Extra {
        key: row.key,
        category: row.category,
        kind: row.kind,
        value: row.value,
        default: row.default,
    }));
    rows
}

fn current(cx: &App) -> Result<Config, String> {
    let path = app::config_path(cx).ok_or("No config path")?;
    Config::load(&path).map(|file| file.config).map_err(|error| error.to_string())
}

// A repaired file can default to online before reload or before setup is complete.
fn displayed(mut config: Config, setup_pending: bool, live: Option<&Config>) -> Config {
    config.network.enabled = !setup_pending && live.unwrap_or(&config).network.enabled;
    config
}

impl MainWindow {
    /// External commands and portal responses can arrive while a different
    /// field is being edited. Refresh only the login row and its check mark.
    pub(crate) fn launch_at_login_updated(
        &mut self,
        on: bool,
        outcome: Option<Outcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(settings) = &mut self.settings {
            settings.set_launch_at_login(on);
            if let Some(outcome) = outcome
                && settings.error.as_ref().is_none_or(|s| s.starts_with(honeyamp_i18n::tr("error-login")))
            {
                settings.error = outcome.err().map(|error| error.to_string());
            }
        } else if let Some(outcome) = outcome
            && (!self.command_open || self.command.read(cx).text().is_empty())
        {
            self.show_reload_result(outcome, window, cx);
        } else if self.command_open {
            self.show_palette(cx);
        }
        cx.notify();
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open() || setup::loading(cx) {
            return;
        }
        self.create_settings(None, window, cx);
    }

    pub(super) fn open_setup_plugins(&mut self, catalog: Option<Catalog>, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || !self.welcome.as_ref().is_some_and(|state| state.closing.is_some()) {
            return;
        }
        // Keep the backdrop over the library while setup hands off to
        // Settings. An explicit package takes priority over catalog discovery.
        if let Some(path) = self.pending_package.take() {
            self.create_settings(None, window, cx);
            self.review_file_in_settings(path, true, window, cx);
        } else if catalog.is_some() {
            self.create_settings(catalog, window, cx);
        }
    }

    fn create_settings(&mut self, catalog: Option<Catalog>, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_modal(cx);
        self.set_about(false, cx);
        self.cache_card = Default::default();
        self.history_card = None;
        let (config, error) = match current(cx) {
            Ok(config) => (config, None),
            Err(error) => (app::state(cx).config.clone(), Some(error)),
        };
        let config = displayed(config, setup::pending(cx), Some(&app::state(cx).config));
        let mut settings = Settings::new(&config, setup::grants(cx), extras(&config, cx), window, cx);
        settings.previous_exit = self.settings_exit.take();
        if let Some(choice) = catalog {
            settings.discover_plugins(choice, window, cx);
        }
        settings.error = error;
        settings.update_cache(None, cx);
        self.settings = Some(settings);
        self.reload_plugins(None, cx);
        cx.notify();
    }

    pub(super) fn settings_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Close => self.settings = None,
            Action::OpenService(id) => {
                self.prepare_navigation(window, cx);
                self.leave_lyrics_fullscreen(window, cx);
                self.end_takeover(window, cx);
                if let Some(view) = &mut self.settings {
                    view.close_for_service(cx);
                }
                crate::api::select_source(Some(id), cx);
            }
            Action::ClearCache(kind) => {
                if let Some(view) = &mut self.settings {
                    view.update_cache(Some(kind), cx);
                }
            }
            Action::Setup => {
                if let Some(mut setup) = Self::setup_dialog(false, cx)
                    && let Some(settings) = &mut self.settings
                {
                    let now = honeyamp_ui::motion::now(cx);
                    settings.closing = Some(now);
                    setup.reopen(now);
                    self.welcome = Some(setup);
                }
            }
            Action::Catalog(job) => self.catalog_job(*job, cx),
            Action::ReloadPlugins => self.reload_plugins(None, cx),
            Action::PluginSetting(edit) => self.update_plugins(None, Some(edit), None, cx),
            Action::Route(interface, provider) => self.update_plugins(None, None, Some((interface, provider)), cx),
            Action::PickPlugin => self.pick_plugin(None, cx),
            Action::Plugin(action) => self.reload_plugins(Some(action), cx),
            Action::Extra(key, value) if key == "launch-at-login" => {
                let switch = if value.as_deref() == Some("true") { Switch::On } else { Switch::Off };
                if let Err(error) = app::set_launch_at_login(switch, cx)
                    && let Some(view) = &mut self.settings
                {
                    view.error = Some(error.to_string());
                }
            }
            Action::OpenConfig => {
                if let Err(error) = window_actions::open_config(cx)
                    && let Some(view) = &mut self.settings
                {
                    view.error = Some(error.to_string());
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
                        let Some(view) = &mut this.settings else { return };
                        match result {
                            Ok(Some(paths)) => view.add_folders(paths),
                            Ok(None) => return,
                            Err(error) => view.error = Some(error.to_string()),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            edit => {
                if let Some(view) = &mut self.settings {
                    let reload = !matches!(edit, Action::Permission(..));
                    let result = save(edit, &view.original, cx);
                    match result {
                        Ok(config) => {
                            let config = displayed(config, setup::pending(cx), None);
                            view.refresh(&config, setup::grants(cx), extras(&config, cx));
                            if !reload {
                                cx.notify();
                                return;
                            }
                            cx.defer(|cx| {
                                if let Err(error) = app::reload_config(true, cx) {
                                    app::notify_main_window(error.to_string(), cx);
                                }
                            });
                        }
                        Err(error) => view.error = Some(error),
                    }
                }
            }
        }
        cx.notify();
    }
}

fn save(action: Action, original: &Config, cx: &mut App) -> Result<Config, String> {
    let path = app::config_path(cx).ok_or("No config path")?;
    let loaded = match action {
        Action::Edit(edit) => {
            if setup::pending(cx) && edit == Preference::Network.edit(SettingValue::Bool(true))? {
                return Err(setup::finish_setup_hint());
            }
            config::edit_settings(&path, &[edit])
        }
        Action::Folders(folders) => config::replace_library_roots(&path, &original.library.resolved_roots(), &folders),
        Action::Permission(index, allow) => {
            setup::set_grant(index, allow, cx)?;
            return Ok(original.clone());
        }
        Action::Extra(key, value) => config::edit_advanced_checked(&path, original, &key, value.as_deref()),
        Action::ResetAll => {
            let edits: Vec<_> =
                Preference::ALL.iter().filter(|&&pref| pref != Preference::Network).map(|pref| pref.reset()).collect();
            config::edit_settings(&path, &edits)
        }
        _ => unreachable!("only edits are saved"),
    };
    loaded.map(|file| file.config).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_stays_off_in_settings_until_setup_is_saved() {
        let mut config = Config::default();
        assert!(config.network.enabled);
        assert!(!displayed(config.clone(), true, Some(&config)).network.enabled);
        assert!(!displayed(config.clone(), true, None).network.enabled);
        assert!(displayed(config.clone(), false, None).network.enabled);
        config.network.enabled = false;
        assert!(!displayed(Config::default(), false, Some(&config)).network.enabled);
        assert!(!displayed(config, false, None).network.enabled);
    }
}
