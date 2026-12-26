//! Review the exact bytes that will be installed. No plugin code runs here.

use std::{
    io::Read,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{AppContext, Context, PathPromptOptions};
use honeyamp_core::paths;
use honeyamp_i18n::tr;
use honeyamp_plugins::registry::{AccountUpdate, RollbackTarget};
use honeyamp_plugins::{Manifest, Package, Registry, Runtime, package::MAX_PACKAGE, registry::Installed};

use super::{Action, Focus, MainWindow, Prompt, Settings};

fn picked_path(paths: Option<Vec<PathBuf>>) -> Result<Option<String>, &'static str> {
    let mut paths = paths.unwrap_or_default().into_iter();
    match (paths.next(), paths.next()) {
        (None, _) => Ok(None),
        (Some(path), None) => path.into_os_string().into_string().map(Some).map_err(|_| "settings-invalid"),
        _ => Err("settings-invalid"),
    }
}

// A file opened from Finder starts in the sidebar. Preserve that route, but
// don't move the cursor if the listener has since gone elsewhere.
fn follow_plugin(start: (u64, Focus), current: (u64, Focus)) -> bool {
    start == current && matches!(current.1, Focus::Row | Focus::Sidebar)
}

impl Settings {
    pub(super) fn has_path_picker(&self) -> bool {
        self.visible.get(self.index).and_then(|&item| self.rows.path_picker(item)).is_some()
    }

    pub(super) fn pick_path(&mut self, index: usize, cx: &mut Context<MainWindow>) {
        use honeyamp_plugins::PathPicker;

        let Some(&item) = self.visible.get(index) else { return };
        let Some(target) = self.rows.path_picker(item) else { return };
        self.select(index);
        if self.plugin_edit_busy(item) {
            return;
        }
        let generation = self.picker_generation;
        let handle = self.handle.clone();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: target.0 == PathPicker::File,
            directories: target.0 == PathPicker::Directory,
            multiple: false,
            prompt: Some(tr("ui-select").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = match picked.await {
                Ok(Ok(paths)) => picked_path(paths),
                _ => Err("app-unavailable"),
            };
            this.update(cx, |this, cx| {
                // A reload can put another plugin at the same row while the chooser is open.
                let Some(view) = this.settings.as_mut().filter(|v| {
                    v.handle == handle
                        && v.closing.is_none()
                        && v.picker_generation == generation
                        && v.focus == Focus::Row
                        && v.visible.get(v.index) == Some(&item)
                        && v.rows.path_picker(item) == Some(target)
                }) else {
                    return;
                };
                match result {
                    Ok(None) => return,
                    Ok(Some(path)) => {
                        if let Some(Action::PluginSetting(edit)) = view.change(Some(path)) {
                            this.update_plugins(None, Some(edit), None, cx);
                        }
                    }
                    Err(key) => view.error = Some(tr(key).into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

pub(in crate::main_window) enum SettingEdit {
    Session { id: String, digest: [u8; 32], values: Option<std::collections::BTreeMap<String, String>> },
    Client { id: String, digest: [u8; 32], client: honeyamp_core::net::account::Client },
    Value { id: String, digest: [u8; 32], key: String, value: Option<serde_json::Value> },
}

const DELAY: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) enum Operation {
    Details { enabled: bool, rollback: Option<RollbackTarget> },
    Install(Arc<Package>),
    Enable,
    Disable,
    Uninstall,
    Rollback(RollbackTarget),
}

#[derive(Clone)]
pub(in crate::main_window) struct Review {
    pub manifest: Manifest,
    pub digest: [u8; 32],
    operation: Operation,
    pub(super) source: String,
    pub(super) release: Option<honeyamp_plugins::catalog::Release>,
    pub update: bool,
    pub(super) affected: Vec<String>,
    pub(super) account_update: Option<AccountUpdate>,
    pub(super) keep_account: bool,
    enable_after_install: bool,
    started: Instant,
}

impl Review {
    pub(super) fn install(package: impl Into<Arc<Package>>, installed: &[Installed]) -> Self {
        let package = package.into();
        let manifest = package.manifest().clone();
        let update = installed.iter().any(|entry| entry.manifest.id == manifest.id);
        Self {
            manifest,
            digest: package.digest(),
            source: "local".into(),
            release: None,
            operation: Operation::Install(package),
            enable_after_install: !update,
            update,
            affected: Vec::new(),
            account_update: None,
            keep_account: false,
            started: Instant::now(),
        }
    }

    pub(super) fn installed(entry: &Installed, operation: Operation) -> Self {
        Self {
            manifest: entry.manifest.clone(),
            digest: entry.digest,
            source: entry.source.clone(),
            release: None,
            operation,
            enable_after_install: false,
            update: false,
            affected: Vec::new(),
            account_update: None,
            keep_account: false,
            started: Instant::now(),
        }
    }

    pub(super) fn details(entry: &Installed) -> Self {
        Self::installed(entry, Operation::Details { enabled: entry.enabled, rollback: entry.rollback.clone() })
    }

    pub(super) fn web_button(&self) -> bool {
        matches!(self.operation, Operation::Details { enabled: true, .. }) && self.manifest.session_fields().is_some()
    }

    pub(super) fn actions(&self) -> Option<Vec<(&'static str, Operation)>> {
        let Operation::Details { enabled, rollback } = &self.operation else { return None };
        let mut actions = vec![if *enabled {
            ("plugins-disable", Operation::Disable)
        } else {
            ("plugins-enable", Operation::Enable)
        }];
        if let Some(target) = rollback {
            actions.push(("plugins-rollback", Operation::Rollback(target.clone())));
        }
        actions.push(("plugins-remove", Operation::Uninstall));
        Some(actions)
    }

    pub(super) fn choose(&self, index: usize) -> Option<Self> {
        let (_, operation) = self.actions()?.into_iter().nth(index)?;
        Some(Self { operation, ..self.clone() })
    }

    pub(super) fn restoring(&self) -> bool {
        matches!(self.operation, Operation::Rollback(_))
    }

    pub fn remaining(&self) -> u64 {
        if !matches!(self.operation, Operation::Install(_)) {
            return 0;
        }
        DELAY.saturating_sub(self.started.elapsed()).as_secs_f32().ceil() as u64
    }

    pub fn label(&self) -> &'static str {
        match self.operation {
            Operation::Details { .. } => "ui-close",
            Operation::Install(_) if self.update => "plugins-update",
            Operation::Install(_) => "plugins-install",
            Operation::Enable => "plugins-approve",
            Operation::Disable => "plugins-disable",
            Operation::Uninstall => "plugins-remove",
            Operation::Rollback(_) => "plugins-rollback",
        }
    }

    pub fn version(&self) -> String {
        let manifest = &self.manifest;
        match &self.operation {
            Operation::Rollback(target) => format!("{} → {}", manifest.version, target.version),
            _ => manifest.version.to_string(),
        }
    }

    pub(super) fn is_details(&self) -> bool {
        matches!(self.operation, Operation::Details { .. })
    }

    pub(super) fn install_choice(&self) -> Option<(&'static str, bool)> {
        if self.account_update.is_some() {
            let label = if self.manifest.has_account() { "plugins-account-update" } else { "plugins-approve" };
            Some((label, self.keep_account))
        } else if matches!(self.operation, Operation::Install(_)) && !self.update {
            Some(("plugins-approve", self.enable_after_install))
        } else {
            None
        }
    }

    pub(super) fn toggle_install_choice(&mut self) {
        if self.account_update.is_some() {
            self.keep_account = !self.keep_account;
        } else {
            self.enable_after_install = !self.enable_after_install;
        }
    }

    pub fn shows_access(&self) -> bool {
        matches!(self.operation, Operation::Install(_) | Operation::Enable | Operation::Details { .. })
    }

    pub fn disabling(&self) -> bool {
        matches!(self.operation, Operation::Disable)
    }

    pub fn removing(&self) -> bool {
        matches!(self.operation, Operation::Uninstall)
    }

    pub fn warnings(&self) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        if self.shows_access() {
            if self.manifest.runtime == Runtime::Native {
                warnings.push(tr("plugins-native"));
            }
            if self.manifest.repository.is_none() && !open_license(self.manifest.license.as_deref()) {
                warnings.push(tr("plugins-closed"));
            }
        }
        warnings
    }

    fn refresh(&mut self, rows: &super::Rows) {
        self.update = matches!(self.operation, Operation::Install(_))
            && rows.installed.iter().any(|e| e.manifest.id == self.manifest.id);
        self.affected.clear();
        if self.shows_access() && !self.update {
            return;
        }
        // Mirror Registry's cascade, respecting optional dependencies and pinned providers.
        let mut enabled: Vec<_> = rows
            .installed
            .iter()
            .filter(|entry| entry.enabled && entry.manifest.id != self.manifest.id)
            .map(|entry| entry.manifest.clone())
            .collect();
        while let Err(honeyamp_plugins::interfaces::ResolveError::Missing { caller, .. }) =
            honeyamp_plugins::interfaces::resolve(&enabled, &rows.selections)
        {
            let Some(index) = enabled.iter().position(|m| m.id == caller) else { break };
            let plugin = enabled.remove(index);
            self.affected.push(match plugin.account {
                Some(account) => format!("{} · {} · {}", plugin.name, account.api_host, tr("plugins-sign-in-again")),
                None => plugin.name,
            });
        }
    }
}

fn open_license(license: Option<&str>) -> bool {
    matches!(
        license,
        Some(
            "GPL-3.0-or-later"
                | "GPL-3.0-only"
                | "GPL-2.0-only"
                | "GPL-2.0-or-later"
                | "LGPL-3.0-or-later"
                | "LGPL-3.0-only"
                | "AGPL-3.0-only"
                | "AGPL-3.0-or-later"
                | "MIT"
                | "ISC"
                | "BSD-2-Clause"
                | "BSD-3-Clause"
                | "Apache-2.0"
                | "MPL-2.0"
                | "Unlicense"
                | "CC0-1.0"
        )
    )
}

pub(super) fn registry() -> Result<Registry, String> {
    let dir = paths::data_dir().ok_or("no user profile")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Registry::open(&dir.join("plugins.sqlite")).map_err(|e| e.to_string())
}

fn read_package(path: PathBuf) -> Result<(Package, Option<AccountUpdate>), String> {
    if !crate::app::is_package(&path) || !path.is_file() {
        return Err(tr("plugins-type").into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_PACKAGE as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    let package = Package::parse(bytes)?;
    package.check_platform()?;
    let mut account_update = None;
    if package.manifest().account.is_some() {
        let registry = registry()?;
        match registry.get(&package.manifest().id) {
            Ok(old) => {
                account_update = registry.review_account_update(&package, old.digest).map_err(|e| e.to_string())?
            }
            Err(honeyamp_plugins::registry::Error::Missing) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok((package, account_update))
}

fn apply(registry: &mut Registry, review: Review) -> Result<Vec<Installed>, String> {
    let id = &review.manifest.id;
    if review.remaining() > 0 {
        return Err("installation timer is still active".into());
    }
    if !matches!(review.operation, Operation::Install(_))
        && registry.get(id).map_err(|e| e.to_string())?.digest != review.digest
    {
        return Err("package changed".into());
    }
    match review.operation {
        Operation::Details { .. } => return Err("Choose a plugin action first.".into()),
        Operation::Install(package) if review.keep_account => {
            let consent = review.account_update.ok_or("Approval unavailable.")?;
            if let Some(release) = &review.release {
                registry.install_catalog_update(&package, &review.source, release, super::catalog::now(), consent)
            } else {
                registry.install_with_account(&package, consent)
            }
        }
        Operation::Install(package) => registry.install_reviewed(
            &package,
            &review.source,
            review.release.as_ref().map(|release| (release, super::catalog::now())),
            !review.update && review.account_update.is_none() && review.enable_after_install,
        ),
        Operation::Enable => registry.approve(id, review.digest),
        Operation::Disable => registry.revoke(id),
        Operation::Uninstall => registry.uninstall(id),
        Operation::Rollback(target) => registry.rollback(id, target.digest),
    }
    .map_err(|e| e.to_string())?;
    registry.list().map_err(|e| e.to_string())
}

impl Settings {
    fn resume_login(&mut self, saved: (String, [u8; 32]), cx: &mut Context<MainWindow>) {
        let Some(Prompt::Client { id, digest, login: Some(login), .. }) = self.dialog.as_ref().map(|d| &d.prompt)
        else {
            return;
        };
        if self.closing.is_some() || *id != saved.0 || *digest != saved.1 {
            return;
        }
        if !self.rows.installed.iter().any(|p| p.enabled && p.manifest.id == *id && p.digest == *digest) {
            self.error = Some(honeyamp_i18n::tr("plugins-stream-unavailable").into());
            return;
        }
        // Starting a login refreshes the main window, so release its borrow first.
        let action = login.action.clone();
        cx.defer(move |cx| {
            if let Err(error) = crate::api::plugin_action(&saved.0, &action, cx) {
                crate::app::notify_main_window(error, cx);
            }
        });
        if login.close_settings {
            self.closing = Some(super::Clock::global(cx).now());
        }
        self.dismiss_dialog();
    }

    // Never hold the directory queue while the system credential store responds.
    fn check_saved_clients(&mut self, clients: Vec<(String, String, bool)>, cx: &mut Context<MainWindow>) {
        self.client_check += 1;
        let check = self.client_check;
        let handle = self.handle.clone();
        self.rows.saved_clients.retain(|field| clients.iter().any(|(name, _, web)| !web && name == field));
        self.web_sessions.retain(|id, _| clients.iter().any(|(name, _, web)| *web && id == name));
        if clients.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let (saved, sessions) = cx
                .background_spawn(async move {
                    let mut saved = std::collections::BTreeSet::new();
                    let mut sessions = std::collections::BTreeMap::new();
                    for (name, key, web) in clients {
                        if web {
                            sessions.insert(name, honeyamp_core::net::account::web::saved(&key));
                        } else if honeyamp_core::net::account::client_saved(&key) {
                            saved.insert(name);
                        }
                    }
                    (saved, sessions)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(view) = this.settings.as_mut().filter(|v| v.handle == handle && v.client_check == check) {
                    view.rows.saved_clients = saved;
                    view.web_sessions = sessions;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // Short registry reads and cached reviews should not flash a busy label.
    pub(super) fn plugin_job_started(&mut self, cx: &mut Context<MainWindow>) {
        let at = Instant::now() + Duration::from_millis(120);
        self.working = Some(at);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(at.saturating_duration_since(Instant::now())).await;
            this.update(cx, |this, cx| {
                if this.settings.as_ref().is_some_and(|s| s.working == Some(at)) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn show_busy(&self) -> bool {
        self.working.is_some_and(|at| Instant::now() >= at)
    }

    pub(super) fn plugin_job_finished(&mut self) {
        self.working = None;
        if self.error.as_deref() == Some(tr("plugins-busy")) {
            self.error = None;
        }
    }

    pub fn review_plugin(&mut self, mut review: Review) {
        review.refresh(&self.rows);
        self.error = None;
        self.prompt(Prompt::Plugin(Box::new(review)), 0);
    }
}

impl MainWindow {
    pub(crate) fn refresh_account_settings(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.settings {
            view.client_check += 1;
            view.rows.saved_clients.remove(&format!("plugin:{id}:oauth:client"));
            view.web_sessions.remove(id);
            self.reload_plugins(None, cx);
        }
    }

    pub(in crate::main_window) fn reload_plugins(&mut self, action: Option<Box<Review>>, cx: &mut Context<Self>) {
        self.update_plugins(action, None, None, cx);
    }

    pub(in crate::main_window) fn update_plugins(
        &mut self,
        action: Option<Box<Review>>,
        setting: Option<SettingEdit>,
        route: Option<(String, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        // A read after a catalog update also synchronizes global grants without a live view.
        let (handle, owns_busy) = match self.settings.as_mut() {
            Some(view) if view.working.is_none() && view.closing.is_none() => {
                view.plugin_job_started(cx);
                (Some(view.handle.clone()), true)
            }
            view if action.is_none() && setting.is_none() && route.is_none() => {
                (view.map(|view| view.handle.clone()), false)
            }
            _ => return,
        };
        let check_clients = handle.is_some();
        let saved_client = match &setting {
            Some(SettingEdit::Client { id, digest, .. }) => Some((id.clone(), *digest)),
            _ => None,
        };
        let saved_session = match &setting {
            Some(SettingEdit::Session { id, digest, values }) => Some((id.clone(), *digest, values.is_some())),
            _ => None,
        };
        let selected = action
            .as_ref()
            .zip(self.settings.as_ref())
            .map(|(review, view)| (review.manifest.id.clone(), (view.picker_generation, view.focus)));
        let turn = crate::api::directory_update(cx);
        let job = async move {
            let mut registry = registry()?;
            if let Some((interface, provider)) = route {
                registry.select(&interface, provider.as_deref()).map_err(|e| e.to_string())?;
            }
            if let Some(edit) = setting {
                match edit {
                    SettingEdit::Value { id, digest, key, value } => {
                        registry.set_reviewed_setting(&id, digest, &key, value).map_err(|e| e.to_string())?
                    }
                    SettingEdit::Session { id, digest, values } => {
                        if let Some(values) = values {
                            honeyamp_core::net::account::Binding::new(&registry, &id, digest)?.save_web(values)?;
                        } else {
                            honeyamp_core::net::account::sign_out(&mut registry, &id, digest)?;
                        }
                    }
                    SettingEdit::Client { id, digest, client } => {
                        let installed = registry.get(&id).map_err(|e| e.to_string())?;
                        if !installed.enabled
                            || installed.digest != digest
                            || !installed.manifest.account.is_some_and(|a| a.client_id.is_none())
                        {
                            return Err("Account unavailable.".into());
                        }
                        honeyamp_core::net::account::Binding::new(&registry, &id, digest)?.configure(client)?;
                    }
                }
            }
            let installed = match action {
                Some(review) => apply(&mut registry, *review)?,
                None => registry.list().map_err(|e| e.to_string())?,
            };
            let selections = registry.selections().map_err(|e| e.to_string())?;
            let sources = registry.sources().map_err(|e| e.to_string());
            let clients = installed
                .iter()
                .filter(|p| {
                    check_clients
                        && p.enabled
                        && (p.manifest.session_fields().is_some()
                            || p.manifest.account.as_ref().is_some_and(|a| a.client_id.is_none()))
                })
                .filter_map(|p| {
                    let key = registry.account_key(&p.manifest.id, p.digest).ok()?;
                    let web = p.manifest.session_fields().is_some();
                    let name =
                        if web { p.manifest.id.clone() } else { format!("plugin:{}:oauth:client", p.manifest.id) };
                    Some((name, key, web))
                })
                .collect::<Vec<_>>();
            Ok::<_, String>((installed, sources, selections, clients))
        };
        cx.spawn(async move |this, cx| {
            let _turn = turn.await;
            let result = cx.background_spawn(job).await;
            if let Ok((list, _, selections, _)) = &result {
                cx.update(|cx| crate::api::set_directory(list, selections, cx));
            } else if saved_client.is_some() || saved_session.is_some() {
                // A failed keychain write can still retire the old session.
                cx.update(crate::api::load_directory);
            }
            let Some(handle) = handle else { return };
            this.update(cx, |this, cx| {
                let Some(view) = this.settings.as_mut().filter(|v| v.handle == handle) else { return };
                if owns_busy {
                    view.plugin_job_finished();
                }
                match result {
                    Ok((list, sources, selections, clients)) => {
                        let old_index = view.index;
                        let cursor = view.rows.cursor(&view.visible, old_index);
                        view.rows.selections = selections;
                        match sources {
                            Ok(sources) => view.rows.sources = sources,
                            Err(e) => view.error = Some(e),
                        }
                        view.rows.set_plugins(list);
                        view.check_saved_clients(clients, cx);
                        if let Some(super::Dialog { prompt: Prompt::Plugin(review), .. }) = &mut view.dialog {
                            review.refresh(&view.rows);
                        }
                        let position = view.reselect_item(cursor);
                        if let Some((id, digest, signed_in)) = saved_session {
                            view.finish_session(&id, digest, signed_in, cx);
                        }
                        if let Some(saved) = saved_client {
                            view.resume_login(saved, cx);
                        }
                        if let Some((id, start)) = selected
                            && follow_plugin(start, (view.picker_generation, view.focus))
                            && view.dialog.is_none()
                            && view.menu.is_none()
                            && view.closing.is_none()
                            && let Some(index) = view.visible.iter().position(
                                |item| matches!(item,super::Item::Plugin(i) if view.rows.installed[*i].manifest.id==id),
                            )
                        {
                            view.select(index);
                            if old_index != index
                                && view.section == "plugins"
                                && view.query.trim().is_empty()
                                && position == Some(index)
                            {
                                view.scroll.preserve_row(old_index, index);
                            }
                        }
                    }
                    Err(e) => view.error = Some(e),
                }
                this.resume_setup_catalog(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn present_package(view: &mut Settings, review: Review, cx: &mut Context<Self>) {
        if let Some(old) = view.rows.installed.iter().find(|p| p.manifest.id == review.manifest.id) {
            let reason = if old.source != review.source {
                let origin = if old.source == "local" {
                    tr("plugins-add").to_owned()
                } else {
                    format!("{} → {}", old.source, tr("plugins-source-refresh"))
                };
                Some(format!("{} · {origin}", tr("plugins-other-source")))
            } else if review.manifest.version.cmp_precedence(&old.manifest.version).is_le() {
                Some(tr("plugins-already-installed").to_owned())
            } else {
                None
            };
            if let Some(reason) = reason {
                view.error = Some(format!(
                    "{} · {} · {reason}",
                    old.manifest.translated_name(honeyamp_i18n::locale()),
                    old.manifest.version
                ));
                cx.notify();
                return;
            }
        }
        let started = review.started;
        view.review_plugin(review);
        cx.spawn(async move |this, cx| {
            for second in 1..=DELAY.as_secs() {
                let at = started + Duration::from_secs(second);
                cx.background_executor().timer(at.saturating_duration_since(Instant::now())).await;
                if !this
                    .update(cx, |this, cx| {
                        let active = this
                            .settings
                            .as_ref()
                            .and_then(|v| v.dialog.as_ref())
                            .is_some_and(|d| matches!(&d.prompt,Prompt::Plugin(r) if r.started==started));
                        if active {
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn review_local_file(
        &mut self,
        path: PathBuf,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.welcome.is_some() || crate::main_window::setup::loading(cx) {
            if self.pending_package.is_some() {
                return false;
            }
            self.pending_package = Some(path);
            return true;
        }
        if self
            .settings
            .as_ref()
            .is_some_and(|v| v.working.is_some() || v.dialog.is_some() || v.menu.is_some() || v.closing.is_some())
        {
            return false;
        }
        self.open_settings(window, cx);
        let Some(view) = self.settings.as_mut() else { return false };
        // A file can arrive while a search field or another plugin tab is active.
        view.previous = None;
        view.before_search = None;
        view.query.clear();
        view.focus = Focus::Sidebar;
        window.focus(&view.handle, cx);
        view.rows.plugin_tab = super::PluginTab::Installed;
        view.section = "plugins".into();
        view.update_list();
        view.sidebar.follow(view.section_index());
        self.pick_plugin(Some(path), cx);
        true
    }

    pub(in crate::main_window) fn pick_plugin(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(view) = self.settings.as_mut() else { return };
        view.picker_generation += 1;
        let generation = view.picker_generation;
        let handle = view.handle.clone();
        let selection = file.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(tr("plugins-add").into()),
            })
        });
        cx.spawn(async move |this, cx| {
            let result = if let Some(selection) = selection {
                let Ok(result) = selection.await else { return };
                result
            } else {
                Ok(Some(file.into_iter().collect()))
            };
            let result = match result {
                Ok(Some(mut paths)) => {
                    let Some(path) = paths.pop() else { return };
                    cx.background_spawn(async move { read_package(path) }).await
                }
                Ok(None) => return,
                Err(e) => Err(e.to_string()),
            };
            this.update(cx, |this, cx| {
                let Some(view) = this.settings.as_mut().filter(|v| {
                    v.handle == handle
                        && v.closing.is_none()
                        && v.picker_generation == generation
                        && v.dialog.is_none()
                        && v.menu.is_none()
                }) else {
                    return;
                };
                match result {
                    Ok((package, account_update)) => {
                        let mut review = Review::install(package, &view.rows.installed);
                        review.account_update = account_update;
                        Self::present_package(view, review, cx);
                    }
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Config, Item, Pane, Rows, SearchOrigin};
    use super::*;

    fn installed(manifest: &Manifest) -> Registry {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let package = Package::build(manifest, b"\0asm\x01\0\0\0").unwrap();
        registry.install(&package, "local").unwrap();
        registry
    }

    #[test]
    fn leaving_search_restores_the_modified_field_after_resetting_an_earlier_result() {
        let manifest = Manifest::parse(
            br#"{
                "id":"example.sandbox","version":"1.0.0","name":"Sandbox","runtime":"wasm","api":1,
                "settings":{
                    "active":{"label":"Active","description":"Run","kind":{"type":"bool"},"default":false},
                    "count":{"label":"Count","description":"Limit","kind":{"type":"integer","min":1,"max":10},"default":5},
                    "label":{"label":"Label","description":"Text","kind":{"type":"string","max_length":16},"default":""}
                }
            }"#,
        )
        .unwrap();
        let mut registry = installed(&manifest);
        for (key, value) in [("active", true.into()), ("count", 7.into()), ("label", "test".into())] {
            registry.set_setting(&manifest.id, key, Some(value)).unwrap();
        }
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        rows.set_plugins(registry.list().unwrap());
        let modified = rows.visible("modified", "");
        let count = SearchOrigin::capture(&rows, &modified, 1, Focus::Row, &mut Pane::default());
        let active = SearchOrigin::capture(&rows, &modified, 0, Focus::Row, &mut Pane::default());
        let edit = |registry: &mut Registry, rows: &Rows, item, value| {
            let field = rows.get(item).unwrap();
            let Action::PluginSetting(SettingEdit::Value { id, digest, key, value }) =
                rows.change(field, value).unwrap()
            else {
                panic!("expected a plugin setting");
            };
            registry.set_reviewed_setting(&id, digest, &key, value).unwrap();
        };
        let results = rows.visible("modified", "example.sandbox:active");
        edit(&mut registry, &rows, results[0], None);
        rows.set_plugins(registry.list().unwrap());
        let modified = rows.visible("modified", "");
        assert!(active.restore(&rows, &modified, "modified").0 == Focus::Sidebar);
        let (focus, index, _) = count.restore(&rows, &modified, "modified");
        assert!(focus == Focus::Row);
        edit(&mut registry, &rows, modified[index], Some("8".into()));
        let settings = registry.get(&manifest.id).unwrap().settings;
        assert_eq!(settings["count"], 8);
        assert_eq!(settings["label"], "test");
    }

    #[test]
    fn leaving_search_keeps_the_installed_plugin_when_its_provider_appears_or_disappears() {
        let mut shelf = Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/shelf.json")).unwrap();
        shelf.author = Some("Workshop".into());
        let mut registry = installed(&shelf);
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        rows.set_plugins(registry.list().unwrap());
        for enabled in [true, false] {
            let installed = rows.visible("plugins", "");
            let index = installed.iter().position(|&i| i == Item::Plugin(0)).unwrap();
            let mut scroll = Pane::default();
            scroll.handle.set_offset(gpui::point(gpui::px(0.), gpui::px(-32.)));
            let row = SearchOrigin::capture(&rows, &installed, index, Focus::Row, &mut scroll);
            let sidebar = SearchOrigin::capture(&rows, &installed, index, Focus::Sidebar, &mut scroll);
            let results = rows.visible("plugins", "workshop");
            let Item::Plugin(i) = results[0] else { panic!("expected Shelf") };
            let review = Review::details(&rows.installed[i]).choose(0).unwrap();
            rows.set_plugins(apply(&mut registry, review).unwrap());
            let installed = rows.visible("plugins", "");
            assert_eq!(installed.contains(&Item::Provider(0)), enabled);
            assert_ne!(installed[index], Item::Plugin(0));
            for (origin, expected) in [(row, Focus::Row), (sidebar, Focus::Sidebar)] {
                let (focus, index, pane) = origin.restore(&rows, &installed, "plugins");
                assert!(focus == expected);
                assert_eq!(pane.handle.offset().y, gpui::px(-32.));
                assert_eq!(installed[index], Item::Plugin(0));
            }
        }
    }

    #[test]
    fn finished_plugin_jobs_do_not_take_focus_back_from_search_or_navigation() {
        let start = (4, Focus::Row);
        assert!(follow_plugin(start, start));
        assert!(follow_plugin((4, Focus::Sidebar), (4, Focus::Sidebar)));
        assert!(!follow_plugin(start, (5, Focus::Search)));
        assert!(!follow_plugin(start, (5, Focus::Row)));
        assert!(!follow_plugin(start, (4, Focus::Sidebar)));
        assert!(!follow_plugin((4, Focus::Edit), (4, Focus::Edit)));
    }

    #[test]
    fn path_picker_preserves_text_and_never_treats_cancel_as_a_reset() {
        assert_eq!(picked_path(None), Ok(None));
        assert_eq!(picked_path(Some(Vec::new())), Ok(None));
        let path = "/音楽/Мои альбомы ";
        assert_eq!(picked_path(Some(vec![path.into()])), Ok(Some(path.into())));
        assert!(picked_path(Some(vec!["one".into(), "two".into()])).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn path_picker_never_substitutes_invalid_bytes() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let path = OsString::from_vec(vec![0xff]);
        assert!(picked_path(Some(vec![path.into()])).is_err());
    }

    #[test]
    fn disabling_lists_only_enabled_dependents_that_lose_a_required_provider() {
        let mut rows = super::super::Rows::new(&honeyamp_core::config::Config::default(), Some([false; 2]), vec![]);
        let manifest = Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        let entry = Installed {
            manifest,
            enabled: true,
            settings: Default::default(),
            digest: [0; 32],
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
        };
        let mut review = Review::installed(&entry, Operation::Disable);
        let mut caller = entry.clone();
        caller.manifest.name = "Caller".into();
        caller.manifest.id = "example.caller".into();
        caller.manifest.provides.clear();
        let interface = "honeyamp.transport";
        caller.manifest.requires.insert(interface.into(), serde_json::from_str(r#"{"version":"^1"}"#).unwrap());
        caller.manifest.permissions.insert(honeyamp_plugins::Permission::Interface(interface.into()));
        rows.installed = vec![entry, caller];
        review.refresh(&rows);
        assert!(!review.shows_access());
        assert_eq!(review.affected, ["Caller"]);
        rows.installed[1].manifest.requires.get_mut(interface).unwrap().optional = true;
        review.refresh(&rows);
        assert!(review.affected.is_empty());
    }

    #[test]
    fn fresh_install_grants_reviewed_access_unless_unchecked_and_updates_need_new_approval() {
        for enable in [true, false] {
            let mut registry = Registry::open(":memory:".as_ref()).unwrap();
            let mut manifest =
                Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
            let package = |manifest: &Manifest| Package::build(manifest, b"\0asm\x01\0\0\0").unwrap();
            let mut review = Review::install(package(&manifest), &[]);
            assert_eq!(review.install_choice(), Some(("plugins-approve", true)));
            if !enable {
                review.toggle_install_choice();
            }
            assert!(apply(&mut registry, review.clone()).is_err());
            assert!(registry.list().unwrap().is_empty());
            review.started -= DELAY;
            let installed = apply(&mut registry, review).unwrap();
            assert_eq!(installed[0].enabled, enable);
            manifest.version.patch += 1;
            let mut stale = Review::install(package(&manifest), &[]);
            stale.started -= DELAY;
            assert!(apply(&mut registry, stale).is_err());
            assert_eq!(registry.get(&manifest.id).unwrap().digest, installed[0].digest);
            let mut update = Review::install(package(&manifest), &installed);
            assert_eq!(update.install_choice(), None);
            update.started -= DELAY;
            assert!(!apply(&mut registry, update).unwrap()[0].enabled);
        }
    }

    #[test]
    fn plugin_details_offer_only_available_actions_and_cannot_apply_changes() {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let manifest = Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        let package = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
        registry.install(&package, "local").unwrap();
        let details = Review::details(&registry.get(&manifest.id).unwrap());
        assert_eq!(details.choose(0).unwrap().label(), "plugins-approve");
        assert!(details.choose(1).unwrap().removing());
        assert!(details.choose(2).is_none());
        assert!(apply(&mut registry, details).is_err());
        registry.approve(&manifest.id, package.digest()).unwrap();
        assert!(Review::details(&registry.get(&manifest.id).unwrap()).choose(0).unwrap().disabling());
    }

    #[test]
    fn rollback_shows_and_applies_only_the_reviewed_version() {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let mut manifest =
            Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        let package = |manifest: &Manifest| Package::build(manifest, b"\0asm\x01\0\0\0").unwrap();
        let old = package(&manifest);
        manifest.version.patch += 1;
        let current = package(&manifest);
        registry.install(&old, "local").unwrap();
        registry.install(&current, "local").unwrap();
        let entry = registry.get(&manifest.id).unwrap();
        let review = Review::details(&entry).choose(1).unwrap();
        assert!(review.restoring());
        assert!(review.version().contains(&format!("{} → {}", manifest.version, old.manifest().version)));
        registry.uninstall(&manifest.id).unwrap();
        manifest.version = "0.1.0".parse().unwrap();
        registry.install(&package(&manifest), "local").unwrap();
        registry.install(&current, "local").unwrap();
        assert!(apply(&mut registry, review).is_err());
        assert_eq!(registry.get(&manifest.id).unwrap().digest, current.digest());
    }
}
