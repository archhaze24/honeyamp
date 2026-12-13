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
use honeyamp_plugins::{Manifest, Package, Permission, Registry, Runtime, package::MAX_PACKAGE, registry::Installed};

use super::{MainWindow, Prompt, Settings};

pub(in crate::main_window) struct SettingEdit {
    pub(super) id: String,
    pub(super) digest: [u8; 32],
    pub(super) key: String,
    pub(super) value: Option<serde_json::Value>,
}

const DELAY: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) enum Operation {
    Install(Arc<Package>),
    Enable,
    Disable,
    Uninstall,
    Rollback,
}

#[derive(Clone)]
pub(in crate::main_window) struct Review {
    pub manifest: Manifest,
    pub digest: [u8; 32],
    operation: Operation,
    pub(super) source: String,
    pub(super) release: Option<honeyamp_plugins::catalog::Release>,
    pub update: bool,
    started: Instant,
}

impl Review {
    pub(super) fn install(package: Package, installed: &[Installed]) -> Self {
        let manifest = package.manifest().clone();
        let update = installed.iter().any(|entry| entry.manifest.id == manifest.id);
        Self {
            manifest,
            digest: package.digest(),
            source: "local".into(),
            release: None,
            operation: Operation::Install(Arc::new(package)),
            update,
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
            update: false,
            started: Instant::now(),
        }
    }

    pub fn remaining(&self) -> u64 {
        if !matches!(self.operation, Operation::Install(_)) {
            return 0;
        }
        DELAY.saturating_sub(self.started.elapsed()).as_secs_f32().ceil() as u64
    }

    pub fn label(&self) -> &'static str {
        match self.operation {
            Operation::Install(_) if self.update => "plugins-update",
            Operation::Install(_) => "plugins-install",
            Operation::Enable => "plugins-approve",
            Operation::Disable => "plugins-disable",
            Operation::Uninstall => "plugins-remove",
            Operation::Rollback => "plugins-rollback",
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let manifest = &self.manifest;
        let mut lines = vec![
            format!("{} · {} · {:?}", manifest.id, manifest.version, manifest.runtime),
            if self.source == "local" {
                tr("plugins-local").to_owned()
            } else {
                format!("{} · {}", tr("plugins-source-signed"), self.source)
            },
        ];
        if matches!(self.operation, Operation::Uninstall) {
            lines.push(tr("plugins-removed").into());
        }
        if matches!(self.operation, Operation::Disable | Operation::Uninstall | Operation::Rollback) || self.update {
            lines.push(tr("plugins-dependents").into());
        }
        if matches!(self.operation, Operation::Uninstall | Operation::Rollback) {
            return lines;
        }
        if manifest.runtime == Runtime::Native {
            lines.push(tr("plugins-native").into())
        }
        if manifest.repository.is_none() && !open_license(manifest.license.as_deref()) {
            lines.push(tr("plugins-closed").into())
        }
        lines.extend(manifest.license.iter().chain(&manifest.repository).cloned());
        if !manifest.actions.is_empty() {
            lines.push(format!(
                "{} · {}",
                tr("plugins-actions"),
                manifest.actions.values().map(|action| action.label.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        if manifest.permissions.is_empty() {
            lines.push(tr("plugins-none").into());
        }
        for permission in &manifest.permissions {
            let label = match permission {
                Permission::PlayerEvents => tr("plugins-player-events").to_owned(),
                Permission::PlayerRead => tr("plugins-player-read").to_owned(),
                Permission::PlaybackControl => tr("plugins-playback-control").to_owned(),
                Permission::LibraryRead => tr("plugins-library-read").to_owned(),
                Permission::PlaylistRead => tr("plugins-playlist-read").to_owned(),
                Permission::PlaylistWrite => tr("plugins-playlist-write").to_owned(),
                Permission::Network(host) => format!("{} {host}", tr("plugins-network")),
                Permission::Interface(name) => format!("{} {name}", tr("plugins-interface")),
                Permission::NativeCode => continue,
            };
            lines.push(format!("• {label}"));
        }
        lines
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

fn read_package(path: PathBuf) -> Result<Package, String> {
    if path.extension().is_none_or(|ext| ext != "hamp") || !path.is_file() {
        return Err(tr("plugins-type").into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_PACKAGE as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    Package::parse(bytes)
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
        Operation::Install(package) => match review.release {
            Some(release) => registry.install_release(&review.source, &release, &package, super::catalog::now()),
            None => registry.install(&package, "local"),
        },
        Operation::Enable => registry.approve(id, review.digest),
        Operation::Disable => registry.revoke(id),
        Operation::Uninstall => registry.uninstall(id),
        Operation::Rollback => {
            let previous = registry.previous(id).map_err(|e| e.to_string())?;
            registry.rollback(id, previous.digest())
        }
    }
    .map_err(|e| e.to_string())?;
    registry.list().map_err(|e| e.to_string())
}

impl Settings {
    pub fn review_plugin(&mut self, review: Review) {
        self.error = None;
        self.prompt(Prompt::Plugin(Box::new(review)), 0);
    }
}

impl MainWindow {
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
        let Some(view) = self.settings.as_mut() else { return };
        if view.working {
            return;
        }
        let handle = view.handle.clone();
        view.working = true;
        let selected = action.as_ref().map(|r| r.manifest.id.clone());
        let job = cx.background_spawn(async move {
            let mut registry = registry()?;
            if let Some((interface, provider)) = route {
                registry.select(&interface, provider.as_deref()).map_err(|e| e.to_string())?;
            }
            if let Some(edit) = setting {
                registry
                    .set_reviewed_setting(&edit.id, edit.digest, &edit.key, edit.value)
                    .map_err(|e| e.to_string())?;
            }
            let installed = match action {
                Some(review) => apply(&mut registry, *review)?,
                None => registry.list().map_err(|e| e.to_string())?,
            };
            let sources = registry.sources().map_err(|e| e.to_string())?;
            let selections = registry.selections().map_err(|e| e.to_string())?;
            Ok::<_, String>((installed, sources, selections))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            if let Ok((list, _, selections)) = &result {
                cx.update(|cx| crate::api::set_directory(list, selections, cx));
            }
            this.update(cx, |this, cx| {
                let Some(view) = this.settings.as_mut().filter(|v| v.handle == handle) else { return };
                view.working = false;
                match result {
                    Ok((list, sources, selections)) => {
                        view.rows.selections = selections;
                        view.rows.sources = sources;
                        view.rows.set_plugins(list);
                        if let Some(super::Dialog { prompt: Prompt::Plugin(review), .. }) = &mut view.dialog {
                            review.update = view.rows.installed.iter().any(|e| e.manifest.id == review.manifest.id);
                        }
                        view.reselect();
                        if let Some(id) = selected
                            && let Some(index) = view.visible.iter().position(
                                |item| matches!(item,super::Item::Plugin(i) if view.rows.installed[*i].manifest.id==id),
                            )
                        {
                            view.select(index);
                        }
                    }
                    Err(e) => view.error = Some(e),
                }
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
                view.error = Some(format!("{} · {} · {reason}", old.manifest.name, old.manifest.version));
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
        if self.settings.is_some() || self.welcome.is_some() {
            return false;
        }
        self.open_settings(window, cx);
        let Some(view) = self.settings.as_mut() else { return false };
        view.section = "plugins".into();
        view.update_list();
        view.sidebar.scroll_to_item(view.section_index());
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
                    Ok(package) => {
                        let review = Review::install(package, &view.rows.installed);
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
