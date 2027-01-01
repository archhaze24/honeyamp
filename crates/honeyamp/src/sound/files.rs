//! File dialogs and model requests do not change playback until the user applies a preset.

use super::{SoundWindow, external, view::Modal};
use gpui::{Context, PathPromptOptions};
use honeyamp_core::{
    net, paths,
    sound::{Preset, PresetScope, autoeq::Model},
};
use honeyamp_i18n::tr;
use std::path::Path;

/// Keep the profile intact even when a failed load disabled automatic saving.
/// A new file has no canonical path yet, but its parent can still be an alias.
fn same_destination(path: &Path, reserved: &Path) -> bool {
    if path == reserved {
        return true;
    }
    if let (Ok(path), Ok(reserved)) = (path.canonicalize(), reserved.canonicalize())
        && path == reserved
    {
        return true;
    }
    let (Some(name), Some(other)) = (path.file_name(), reserved.file_name()) else { return false };
    if !name.eq_ignore_ascii_case(other) {
        return false;
    }
    let (Some(parent), Some(profile)) = (path.parent(), reserved.parent()) else { return false };
    parent == profile || matches!((parent.canonicalize(), profile.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn export_preset(preset: &Preset, path: &Path) -> Result<String, String> {
    let protected = [
        super::library_path(),
        paths::config_file(),
        paths::user_store_file(),
        paths::data_dir().map(|dir| dir.join("plugins.sqlite")),
    ];
    if protected.iter().flatten().any(|file| same_destination(path, file)) {
        return Err(tr("sound-protected-file").into());
    }
    preset.export(path)?;
    Ok(paths::display(path))
}

impl SoundWindow {
    fn preview(&mut self, result: Result<Preset, String>, cx: &mut Context<Self>) {
        self.download = None;
        self.message = None;
        if external(cx) {
            cx.notify();
            return;
        }
        match result {
            Ok(preset) => {
                self.modal = Some(Modal::Preview(Box::new(preset)));
                self.choice_cursor = super::overlay::ChoiceCursor::new(0);
                self.enter(cx);
            }
            Err(error) => self.message = Some(error),
        }
        cx.notify();
    }

    pub fn download(&mut self, model: Model, cx: &mut Context<Self>) {
        let Some(dir) = paths::cache_dir().map(|dir| dir.join("autoeq")) else {
            self.message = Some(tr("app-unavailable").into());
            return;
        };
        let online = crate::main_window::setup::plugin_network(cx);
        self.message = Some(format!("AutoEq · {}…", model.name));
        self.download = Some(cx.spawn(async move |view, cx| {
            let access = online.clone();
            let result = cx
                .background_executor()
                .spawn(async move { model.load(&dir, net::default_client().as_ref(), &|| access.allowed()) })
                .await;
            let result =
                if result.is_err() && !online.allowed() { Err(tr("sound-offline").to_owned()) } else { result };
            let _ = view.update(cx, |v, cx| v.preview(result, cx));
        }));
    }

    pub fn import(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("sound-import").into()),
        });
        self.download = Some(cx.spawn(async move |view, cx| {
            let result = match picked.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    cx.background_executor().spawn(async move { Preset::read(&paths[0]) }).await
                }
                Ok(Ok(_)) => {
                    let _ = view.update(cx, |v, _| v.download = None);
                    return;
                }
                _ => Err(tr("app-unavailable").to_owned()),
            };
            let _ = view.update(cx, |v, cx| v.preview(result, cx));
        }));
    }

    pub fn export(&mut self, scope: PresetScope, cx: &mut Context<Self>) {
        let preset = Preset::capture(&self.preset, &self.settings, scope);
        let Some(dir) = std::env::home_dir() else {
            self.message = Some(tr("app-unavailable").into());
            return;
        };
        let suggested = match scope {
            PresetScope::Chain => "honeyamp-dsp.json",
            PresetScope::Eq => "honeyamp-eq.json",
        };
        let picked = cx.prompt_for_new_path(&dir, Some(suggested));
        cx.spawn(async move |view, cx| {
            let result = match picked.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor().spawn(async move { export_preset(&preset, &path) }).await
                }
                Ok(Ok(None)) => return,
                _ => Err(tr("app-unavailable").to_owned()),
            };
            let _ = view.update(cx, |v, cx| {
                v.message = Some(result.unwrap_or_else(|e| e));
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_leave_the_active_profile_path_alone_even_before_its_first_save() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("sound.json");
        let sub = root.path().join("export");
        std::fs::create_dir(&sub).unwrap();
        for path in [&profile, &root.path().join("Sound.JSON"), &sub.join("../sound.json")] {
            assert!(same_destination(path, &profile));
        }
        assert!(!same_destination(&root.path().join("other.json"), &profile));
        assert!(!same_destination(&sub.join("sound.json"), &profile));
    }

    #[cfg(unix)]
    #[test]
    fn aliases_cannot_replace_a_damaged_library() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("sound.json");
        let alias = root.path().join("linked");
        symlink(root.path(), &alias).unwrap();
        assert!(same_destination(&alias.join("sound.json"), &profile));
        std::fs::write(&profile, b"{").unwrap();
        let target = root.path().join("other.json");
        symlink(&profile, &target).unwrap();
        assert!(same_destination(&target, &profile));
        assert!(same_destination(&profile, &target));
        assert!(same_destination(&alias.join("sound.json"), &profile));
    }
}
