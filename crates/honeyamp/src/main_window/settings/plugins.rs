//! Review the exact bytes that will be installed. No plugin code runs here.

use std::{
    io::Read,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{AppContext, Context, PathPromptOptions};
use honeyamp_core::{
    net::account::{self, SavedStatus},
    paths,
};
use honeyamp_i18n::tr;
use honeyamp_plugins::registry::{AccountUpdate, RollbackTarget};
use honeyamp_plugins::{Manifest, Package, Registry, Runtime, package::MAX_PACKAGE, registry::Installed};

use super::{Action, Focus, Item, MainWindow, Prompt, Settings};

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
    pub(super) fn has_permissions(&self) -> bool {
        matches!(self.visible.get(self.index), Some(Item::Bundled(_) | Item::Permission(_) | Item::BundledDetails(_)))
            || self.query.trim().is_empty() && self.rows.page_entry(&self.section).is_some()
    }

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

pub(super) fn runtime_label(runtime: Runtime) -> &'static str {
    tr(match runtime {
        Runtime::Wasm => "plugins-sandboxed",
        Runtime::Native => "plugins-external",
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Job {
    busy_at: Instant,
    review_started: Option<Instant>,
    signing_out: Option<[u8; 32]>,
}

#[derive(Clone)]
pub(super) enum Operation {
    Details,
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
    // Bind the dialog to the version shown when it opened. Changing from
    // Install to Update in place can move the default focus from Cancel to Update.
    expected: Option<[u8; 32]>,
    pub(super) affected: Vec<String>,
    pub(super) account_update: Option<AccountUpdate>,
    pub(super) keep_account: bool,
    enable_after_install: bool,
    started: Instant,
}

pub(super) fn sign_in_effect(manifest: &Manifest) -> Option<String> {
    if !manifest.has_account() {
        return None;
    }
    let info = tr("plugins-sign-in-again");
    Some(match &manifest.account {
        Some(account) => format!("{} · {info}", account.api_host),
        None => info.to_owned(),
    })
}

impl Review {
    pub(super) fn install(package: impl Into<Arc<Package>>, installed: &[Installed]) -> Self {
        let package = package.into();
        let manifest = package.manifest().clone();
        let expected = installed.iter().find(|entry| entry.manifest.id == manifest.id).map(|p| p.digest);
        Self {
            manifest,
            digest: package.digest(),
            source: "local".into(),
            release: None,
            operation: Operation::Install(package),
            enable_after_install: expected.is_none(),
            expected,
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
            expected: Some(entry.digest),
            affected: Vec::new(),
            account_update: None,
            keep_account: false,
            started: Instant::now(),
        }
    }

    pub(super) fn updating(&self) -> bool {
        matches!(self.operation, Operation::Install(_)) && self.expected.is_some()
    }

    fn current(&self, installed: &[Installed]) -> bool {
        installed.iter().find(|p| p.manifest.id == self.manifest.id).map(|p| p.digest) == self.expected
    }

    pub(super) fn restoring(&self) -> bool {
        matches!(self.operation, Operation::Rollback(_))
    }

    pub(super) fn delay_seconds(&self) -> u64 {
        match (&self.operation, self.manifest.runtime) {
            (Operation::Install(_), Runtime::Native) => 10,
            (Operation::Install(_), Runtime::Wasm) => 5,
            _ => 0,
        }
    }

    pub fn remaining(&self) -> u64 {
        self.delay_seconds().saturating_sub(self.started.elapsed().as_secs())
    }

    pub fn label(&self) -> &'static str {
        match self.operation {
            Operation::Details => "ui-close",
            Operation::Install(_) if self.updating() => "plugins-update",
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
        matches!(self.operation, Operation::Details)
    }

    pub(super) fn install_choice(&self) -> Option<(&'static str, bool)> {
        if self.account_update.is_some() {
            let label = if self.manifest.has_account() { "plugins-account-update" } else { "plugins-approve" };
            Some((label, self.keep_account))
        } else if matches!(self.operation, Operation::Install(_)) && self.expected.is_none() {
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
        matches!(self.operation, Operation::Install(_) | Operation::Enable | Operation::Details)
    }

    pub fn disabling(&self) -> bool {
        matches!(self.operation, Operation::Disable)
    }

    pub fn removing(&self) -> bool {
        matches!(self.operation, Operation::Uninstall)
    }

    pub(super) fn missing_source(&self) -> bool {
        self.shows_access() && self.manifest.repository.is_none() && !open_license(self.manifest.license.as_deref())
    }

    fn refresh(&mut self, rows: &super::Rows) {
        self.affected.clear();
        if self.shows_access() && !self.updating() {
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
            self.affected.push(match sign_in_effect(&plugin) {
                Some(effect) => format!("{} · {effect}", plugin.name),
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
    Registry::open(&dir.join("plugins.sqlite")).map_err(|_| tr("plugins-database-unavailable").into())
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
    let current = match registry.get(id) {
        Ok(installed) => Some(installed.digest),
        Err(honeyamp_plugins::registry::Error::Missing) => None,
        Err(error) => return Err(error.to_string()),
    };
    if current != review.expected {
        return Err(tr("plugins-review-changed").into());
    }
    match review.operation {
        Operation::Details => return Err("Choose a plugin action first.".into()),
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
            review.expected.is_none() && review.account_update.is_none() && review.enable_after_install,
        ),
        Operation::Enable => registry.approve(id, review.digest),
        Operation::Disable => registry.revoke(id),
        Operation::Uninstall => registry.uninstall(id),
        Operation::Rollback(target) => registry.rollback(id, target.digest),
    }
    .map_err(|e| e.to_string())?;
    registry.list().map_err(|e| e.to_string())
}

#[derive(Clone)]
pub(super) struct AccountRead {
    key: Result<String, String>,
    web: bool,
    personal: bool,
}

impl AccountRead {
    fn status(self) -> Result<SavedStatus, String> {
        let key = self.key?;
        if self.web {
            Ok(if account::web::saved(&key)? { SavedStatus::SignedIn } else { SavedStatus::SignedOut })
        } else {
            account::saved_status(&key, self.personal)
        }
    }
}

impl Settings {
    fn finish_client(&mut self, saved: (String, [u8; 32]), cx: &mut Context<MainWindow>) {
        let Some(Prompt::Client { id, digest, login, .. }) = self.dialog.as_ref().map(|d| &d.prompt) else {
            return;
        };
        if self.closing.is_some() || *id != saved.0 || *digest != saved.1 {
            return;
        }
        if !self.rows.installed.iter().any(|p| p.enabled && p.manifest.id == *id && p.digest == *digest) {
            self.error = Some(honeyamp_i18n::tr("plugins-stream-unavailable").into());
            return;
        }
        // A newly configured OAuth app has no tokens yet.
        self.rows.set_account(id.clone(), Ok(SavedStatus::SignedOut));
        let Some(login) = login else {
            self.dismiss_dialog();
            self.refresh_steps();
            return;
        };
        // Starting a login refreshes the main window, so release its borrow first.
        let action = login.action.clone();
        if login.close_settings {
            self.closing = Some(super::Clock::global(cx).now());
        }
        self.dismiss_dialog();
        if let Some(action) = action {
            cx.defer(move |cx| {
                if crate::api::active_session(&saved, cx).is_some()
                    && let Err(error) = crate::api::plugin_action(&saved.0, &action, cx)
                {
                    crate::app::notify_main_window(error, cx);
                }
            });
        } else {
            self.start_account(saved, true, cx);
        }
    }

    // Reading the keyring may prompt for a password. Do it only for the
    // account the listener opened, never while holding the directory queue.
    pub(super) fn check_account(&mut self, cx: &mut Context<MainWindow>) {
        let Some(id) = self.section.strip_prefix("plugin:") else { return };
        let Some(read) = self.account_reads.get(id).cloned() else { return };
        if self.rows.account(id).is_some() || self.account_jobs.contains_key(id) {
            return;
        }
        let id = id.to_owned();
        self.client_check += 1;
        let check = self.client_check;
        let handle = self.handle.clone();
        cx.spawn(async move |this, cx| {
            let status = cx.background_spawn(async move { read.status() }).await;
            this.update(cx, |this, cx| {
                if let Some(view) = this.settings.as_mut().filter(|v| v.handle == handle && v.client_check == check) {
                    view.rows.set_account(id, status);
                    view.refresh_steps();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // Short registry reads and cached reviews should not flash a busy label.
    pub(super) fn plugin_job_started(
        &mut self,
        review: Option<&Review>,
        signing_out: Option<[u8; 32]>,
        cx: &mut Context<MainWindow>,
    ) {
        let at = Instant::now() + Duration::from_millis(120);
        let job = Job { busy_at: at, review_started: review.map(|r| r.started), signing_out };
        self.working = Some(job);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(at.saturating_duration_since(Instant::now())).await;
            this.update(cx, |this, cx| {
                if this.settings.as_ref().is_some_and(|s| s.working == Some(job)) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn show_busy(&self) -> bool {
        self.working.is_some_and(|job| Instant::now() >= job.busy_at)
    }

    pub(super) fn signing_out(&self, digest: [u8; 32]) -> bool {
        self.show_busy() && self.working.and_then(|job| job.signing_out) == Some(digest)
    }

    // A fast install should reveal the new plugin page directly. Keep the
    // outgoing prompt over the catalog until the result or the busy label.
    pub(super) fn holding_review(&self) -> bool {
        let Some(started) = self.working.and_then(|job| job.review_started) else { return false };
        !self.show_busy()
            && self.closing.is_none()
            && matches!(self.fading_dialog.as_ref().map(|(d, _)| &d.prompt),
                Some(Prompt::Plugin(review)) if review.started == started)
    }

    pub(super) fn plugin_job_finished(&mut self) {
        self.working = None;
        if self.error.as_deref() == Some(tr("plugins-busy")) {
            self.error = None;
        }
    }

    pub fn review_plugin(&mut self, mut review: Review) -> Instant {
        review.refresh(&self.rows);
        // Time spent preparing the review doesn't count toward consent.
        let started = Instant::now();
        review.started = started;
        self.error = None;
        self.prompt(Prompt::Plugin(Box::new(review)), 0);
        started
    }
}

impl MainWindow {
    pub(crate) fn refresh_account_settings(
        &mut self,
        id: &str,
        chip: u64,
        logout: bool,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = &mut self.settings {
            if logout {
                if matches!(&view.dialog, Some(super::Dialog { prompt: Prompt::Logout(prompt), .. }) if prompt.chip == chip)
                {
                    view.finish_logout(super::session::Logout::CANCEL, cx);
                }
                view.update_cache(None, cx);
            }
            view.client_check += 1;
            view.rows.recheck_account(id);
            if view.account_jobs.get(id) == Some(&chip) {
                view.account_jobs.remove(id);
                if view.section.strip_prefix("plugin:") == Some(id) && view.query.is_empty() && view.dialog.is_none() {
                    view.error = error;
                }
            }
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
        let reload = action.is_none() && setting.is_none() && route.is_none();
        // A read after a catalog update also synchronizes global grants without a live view.
        let (handle, owns_busy) = match self.settings.as_mut() {
            Some(view) if view.working.is_none() && view.closing.is_none() => {
                let signing_out = match &setting {
                    Some(SettingEdit::Session { digest, values: None, .. }) => Some(*digest),
                    _ => None,
                };
                view.plugin_job_started(action.as_deref(), signing_out, cx);
                (Some(view.handle.clone()), true)
            }
            view if reload => (view.map(|view| view.handle.clone()), false),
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
        let job = move |session_ended: &mut bool| {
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
                            account::Binding::new(&registry, &id, digest)?.save_web(values)?;
                        } else {
                            let grant = registry.account_key(&id, digest).ok();
                            let result = account::sign_out(&mut registry, &id, digest);
                            // The grant changes before cleanup in the system store.
                            // Preserve Sign out for a retry only if the same grant is still active.
                            *session_ended =
                                result.is_ok() || grant.is_none() || registry.account_key(&id, digest).ok() != grant;
                            result?;
                        }
                    }
                    SettingEdit::Client { id, digest, client } => {
                        account::Binding::new(&registry, &id, digest)?.configure(client)?;
                    }
                }
            }
            let installed = match action {
                Some(review) => apply(&mut registry, *review)?,
                None => registry.list().map_err(|e| e.to_string())?,
            };
            let selections = registry.selections().map_err(|e| e.to_string())?;
            let sources = registry.sources().map_err(|e| e.to_string());
            let mut clients = std::collections::BTreeMap::new();
            let mut unavailable = std::collections::BTreeSet::new();
            if check_clients {
                for entry in &installed {
                    let id = &entry.manifest.id;
                    if entry.enabled && entry.manifest.has_account() {
                        clients.insert(
                            id.clone(),
                            AccountRead {
                                key: registry.account_key(id, entry.digest).map_err(|e| e.to_string()),
                                web: entry.manifest.session_fields().is_some(),
                                personal: entry.manifest.account.as_ref().is_some_and(|a| a.client_id.is_none()),
                            },
                        );
                    } else if !entry.enabled
                        && entry.source != "local"
                        && !registry.package_available(id, entry.digest).map_err(|e| e.to_string())?
                    {
                        unavailable.insert(id.clone());
                    }
                }
            }
            Ok::<_, String>((installed, sources, selections, clients, unavailable))
        };
        cx.spawn(async move |this, cx| {
            let _turn = turn.await;
            let (result, session_ended) = cx
                .background_spawn(async move {
                    let mut ended = false;
                    (job(&mut ended), ended)
                })
                .await;
            if let Ok((list, _, selections, _, _)) = &result {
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
                    Ok((list, sources, selections, clients, unavailable)) => {
                        let cursor = view.rows.cursor(&view.visible, view.index);
                        let follow = selected
                            .filter(|(id, start)| {
                                follow_plugin(*start, (view.picker_generation, view.focus))
                                    && view.dialog.is_none()
                                    && view.menu.is_none()
                                    && view.closing.is_none()
                                    && list.iter().any(|entry| entry.manifest.id == *id)
                            })
                            .map(|(id, _)| format!("plugin:{id}"));
                        let origin = follow
                            .as_ref()
                            .filter(|section| view.section != **section || view.before_search.is_some())
                            .map(|_| view.page_origin());
                        view.rows.selections = selections;
                        match sources {
                            Ok(sources) => view.rows.sources = sources,
                            Err(e) => view.error = Some(e),
                        }
                        view.rows.set_plugins(list);
                        view.rows.unavailable = unavailable;
                        view.account_reads = clients;
                        view.client_check += 1;
                        if let Some(super::Dialog { prompt: Prompt::Plugin(review), .. }) = &mut view.dialog {
                            if review.current(&view.rows.installed) {
                                review.refresh(&view.rows);
                            } else {
                                view.dismiss_dialog();
                                view.error = Some(tr("plugins-review-changed").into());
                            }
                        }
                        view.reselect_item(cursor);
                        if let Some((id, digest, signed_in)) = saved_session {
                            view.finish_session(&id, digest, signed_in, cx);
                        }
                        if let Some(saved) = saved_client {
                            view.finish_client(saved, cx);
                        }
                        if let Some(section) = follow {
                            if let Some(origin) = origin {
                                view.enter_page(section, origin, cx);
                            }
                            view.select(0);
                        }
                        view.check_account(cx);
                    }
                    Err(e) => {
                        if session_ended
                            && let Some((id, digest, false)) = saved_session
                            && view.rows.installed.iter().any(|entry| entry.manifest.id == id && entry.digest == digest)
                        {
                            view.rows.set_account(id, Err(e.clone()));
                            view.refresh_steps();
                        } else if reload {
                            view.rows.fail_account_checks(&e);
                            view.refresh_steps();
                        }
                        view.error = Some(e);
                    }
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
        let seconds = review.delay_seconds();
        let started = view.review_plugin(review);
        cx.spawn(async move |this, cx| {
            for second in 1..=seconds {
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
        self.review_file_in_settings(path, false, window, cx)
    }

    pub(in crate::main_window) fn review_file_in_settings(
        &mut self,
        path: PathBuf,
        from_setup: bool,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = self.settings.as_mut() else { return false };
        view.from_setup |= from_setup;
        // A file can arrive while a search field or another plugin tab is active.
        view.previous = None;
        view.history.clear();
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
            // Opening a file can also open Settings. Wait for its directory
            // read before deciding if this is an install or an update. Do
            // not hold the queue while waiting on the picker or reading bytes.
            let _turn = cx.update(crate::api::directory_update).await;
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
        assert!(active.restore(&rows, &modified, false).0 == Focus::Sidebar);
        let (focus, index, _) = count.restore(&rows, &modified, false);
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
            let review =
                Review::installed(&rows.installed[i], if enabled { Operation::Enable } else { Operation::Disable });
            rows.set_plugins(apply(&mut registry, review).unwrap());
            let installed = rows.visible("plugins", "");
            assert_eq!(installed.contains(&Item::Provider(0)), enabled);
            assert_ne!(installed[index], Item::Plugin(0));
            for (origin, expected) in [(row, Focus::Row), (sidebar, Focus::Sidebar)] {
                let (focus, index, pane) = origin.restore(&rows, &installed, true);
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
        let mut web =
            Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/web_music.json")).unwrap();
        web.requires.clone_from(&rows.installed[1].manifest.requires);
        web.permissions.insert(honeyamp_plugins::Permission::Interface(interface.into()));
        web.validate().unwrap();
        rows.installed[1].manifest = web;
        review.refresh(&rows);
        assert_eq!(review.affected, [format!("Web Music · {}", tr("plugins-sign-in-again"))]);
        rows.installed[1].manifest.requires.get_mut(interface).unwrap().optional = true;
        review.refresh(&rows);
        assert!(review.affected.is_empty());
    }

    #[test]
    fn installation_delay_follows_the_incoming_package_even_when_updating() {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let mut manifest =
            Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        let wasm = Arc::new(Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap());
        let first = Review::install(wasm.clone(), &[]);
        assert_eq!(first.remaining(), 5);
        registry.install(&wasm, "local").unwrap();
        let before = registry.list().unwrap();
        manifest.version.patch += 1;
        manifest.runtime = Runtime::Native;
        manifest.permissions.insert(honeyamp_plugins::Permission::NativeCode);
        let external = Arc::new(Package::build(&manifest, b"example").unwrap());
        for installed in [&[][..], before.as_slice()] {
            let mut review = Review::install(external.clone(), installed);
            assert_eq!(review.remaining(), 10);
            review.started -= Duration::from_secs(5);
            assert_eq!(review.remaining(), 5);
            assert_eq!(apply(&mut registry, review.clone()).unwrap_err(), "installation timer is still active");
            review.started -= Duration::from_millis(4100);
            assert_eq!(review.remaining(), 1);
            assert!(apply(&mut registry, review.clone()).is_err());
            assert_eq!(registry.get(&manifest.id).unwrap().digest, wasm.digest());
            review.started -= Duration::from_secs(1);
            assert_eq!(review.remaining(), 0);
        }
        let entry = Installed { manifest, digest: external.digest(), ..before.into_iter().next().unwrap() };
        for operation in [Operation::Enable, Operation::Details, Operation::Disable, Operation::Uninstall] {
            assert_eq!(Review::installed(&entry, operation).remaining(), 0);
        }
        let mut sandboxed = first.manifest.clone();
        sandboxed.version.patch += 2;
        let next = Package::build(&sandboxed, b"\0asm\x01\0\0\0").unwrap();
        assert_eq!(Review::install(next, &[entry]).remaining(), 5);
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
            review.started -= Duration::from_secs(5);
            let installed = apply(&mut registry, review).unwrap();
            assert_eq!(installed[0].enabled, enable);
            manifest.version.patch += 1;
            let mut stale = Review::install(package(&manifest), &[]);
            stale.started -= Duration::from_secs(5);
            stale.toggle_install_choice();
            assert!(!stale.current(&installed));
            assert!(apply(&mut registry, stale).is_err());
            assert_eq!(registry.get(&manifest.id).unwrap().digest, installed[0].digest);
            let mut update = Review::install(package(&manifest), &installed);
            assert_eq!(update.install_choice(), None);
            update.started -= Duration::from_secs(5);
            assert!(update.current(&installed));
            let outdated = update.clone();
            let installed = apply(&mut registry, update).unwrap();
            assert!(!installed[0].enabled);
            assert!(!outdated.current(&installed));
            assert!(apply(&mut registry, outdated).is_err());
        }
    }

    #[test]
    fn plugin_details_offer_only_available_actions_and_cannot_apply_changes() {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let manifest = Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        let package = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
        registry.install(&package, "local").unwrap();
        use super::super::{Item, Rows, page::Step};
        let entry = registry.get(&manifest.id).unwrap();
        let details = Review::installed(&entry, Operation::Details);
        let rows = Rows::new(&Default::default(), Some([false; 2]), vec![]);
        assert_eq!(
            rows.page_items(&entry),
            [Item::Step(Step::Enable), Item::Step(Step::Details), Item::Step(Step::Uninstall)]
        );
        assert!(apply(&mut registry, details).is_err());
        registry.approve(&manifest.id, package.digest()).unwrap();
        let entry = registry.get(&manifest.id).unwrap();
        assert_eq!(
            rows.page_items(&entry),
            [Item::Step(Step::Details), Item::Step(Step::Disable), Item::Step(Step::Uninstall)]
        );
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
        let review = Review::installed(&entry, Operation::Rollback(entry.rollback.clone().unwrap()));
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
