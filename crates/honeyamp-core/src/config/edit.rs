use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

use tempfile::NamedTempFile;
use toml_edit::{DocumentMut, Item, Value};

use super::{ConfigError, ConfigProblem, LoadedConfig, default_config_text, parse};

// Opening the editor, adding a folder and saving a setting can race on first use.
static WRITER: Mutex<()> = Mutex::new(());

/// Create the commented defaults for an editor. Leave existing files alone,
/// including invalid files the user wants to repair.
pub fn ensure_config_file(path: &Path) -> io::Result<()> {
    let _guard = WRITER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if path.is_file() {
        return Ok(());
    }
    match replace(path, None, &default_config_text()) {
        // An external editor may have created the file in the meantime.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_file() => Ok(()),
        result => result,
    }
}

/// A scalar value as written in the config file.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    Bool(bool),
    Integer(i64),
    Float(f64),
    Text(String),
}

/// A change to one key in a top-level table. Removing the key restores its default.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingEdit {
    pub section: &'static str,
    pub key: &'static str,
    pub value: Option<SettingValue>,
}

/// Applies the edits together, keeping other settings and their formatting.
///
/// # Errors
///
/// Fails if the file cannot be read or saved, changes during the edit, or is invalid
/// before or after the changes.
pub fn edit_settings(path: &Path, edits: &[SettingEdit]) -> Result<LoadedConfig, ConfigError> {
    edit_settings_and_roots(path, edits, &[])
}

/// Save preferences and folder changes in the same file replacement.
///
/// # Errors
///
/// Returns the same errors as [`edit_settings`] or an invalid folder change.
pub fn edit_settings_and_roots(
    path: &Path,
    edits: &[SettingEdit],
    folders: &[super::RootChange],
) -> Result<LoadedConfig, ConfigError> {
    let (loaded, _) = edit_file(path, |document| {
        let mut changed = false;
        for folder in folders {
            changed |= super::roots::edit_roots(document, folder)?;
        }
        for edit in edits {
            if edit.value.is_none() && !document.contains_key(edit.section) {
                continue;
            }
            let section = document.entry(edit.section).or_insert_with(toml_edit::table);
            let table = section.as_table_like_mut().ok_or_else(|| ConfigError::Invalid {
                location: None,
                problem: ConfigProblem::Value(format!("`{}` is not a table", edit.section)),
            })?;
            let Some(value) = &edit.value else {
                changed |= table.remove(edit.key).is_some();
                continue;
            };
            let mut value = match value {
                SettingValue::Bool(b) => Value::from(*b),
                SettingValue::Integer(i) => Value::from(*i),
                SettingValue::Float(f) => Value::from(*f),
                SettingValue::Text(s) => Value::from(s.as_str()),
            };
            // Replace only the value. The key owns leading comments, the value any trailing comment.
            if let Some(old) = table.get_mut(edit.key).and_then(Item::as_value_mut) {
                *value.decor_mut() = old.decor().clone();
                *old = value;
            } else {
                table.insert(edit.key, Item::Value(value));
            }
            changed = true;
        }
        Ok(changed)
    })?;
    Ok(loaded)
}

pub(super) fn edit_file(
    path: &Path,
    edit: impl FnOnce(&mut DocumentMut) -> Result<bool, ConfigError>,
) -> Result<(LoadedConfig, bool), ConfigError> {
    let _guard = WRITER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let original = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => return Err(ConfigError::Read { path: path.to_path_buf(), source }),
    };
    let text = original.as_deref().unwrap_or_default();
    let loaded = parse(text, Some(path))?;
    let mut document = text.parse::<DocumentMut>().map_err(|error| ConfigError::Invalid {
        location: None,
        problem: ConfigProblem::Value(error.message().to_string()),
    })?;
    if !edit(&mut document)? {
        return Ok((loaded, false));
    }
    let updated = document.to_string();
    if updated == text {
        return Ok((loaded, false));
    }
    let loaded = parse(&updated, Some(path))?;
    replace(path, original.as_deref(), &updated)
        .map_err(|source| ConfigError::Write { path: path.to_path_buf(), source })?;
    Ok((loaded, true))
}

fn replace(path: &Path, original: Option<&str>, updated: &str) -> io::Result<()> {
    // Replace the target of an existing symlink, leaving the link itself in place.
    let target = path.is_symlink().then(|| path.canonicalize()).transpose()?;
    let path = target.as_deref().unwrap_or(path);
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut temporary = NamedTempFile::new_in(parent)?;
    temporary.write_all(updated.as_bytes())?;
    temporary.as_file().sync_all()?;
    if let Some(original) = original {
        // Check for external edits as late as possible before the atomic rename.
        if std::fs::read_to_string(path)? != original {
            return Err(io::Error::other("the file changed while saving"));
        }
        temporary.persist(path).map_err(|error| error.error)?;
    } else {
        temporary.persist_noclobber(path).map_err(|error| error.error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, RootChange, change_library_roots};

    const OFFLINE: SettingEdit =
        SettingEdit { section: "network", key: "enabled", value: Some(SettingValue::Bool(false)) };
    const RESET: SettingEdit = SettingEdit { value: None, ..OFFLINE };

    #[test]
    fn a_batch_preserves_comments_unknown_keys_and_inline_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text = "# header\nnetwork = { enabled=true, other = 1 } # inline\n[playback]\n# gain\npreamp_db= 2 # dB\n";
        std::fs::write(&path, text).unwrap();
        let gain = SettingEdit { section: "playback", key: "preamp_db", value: Some(SettingValue::Float(-1.5)) };
        let loaded = edit_settings(&path, &[OFFLINE, gain]).unwrap();
        assert_eq!(loaded.warnings[0].key, "network.other");
        assert!(!loaded.config.network.enabled);
        assert_eq!(loaded.config.playback.preamp_db, -1.5);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text.replace("true", "false").replace("2", "-1.5"));
        let reset = edit_settings(&path, &[RESET]).unwrap();
        assert!(reset.config.network.enabled);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("enabled"));
        assert!(text.contains("other = 1"));
    }

    #[test]
    fn missing_file_is_created_only_when_needed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.toml");
        edit_settings(&path, &[RESET]).unwrap();
        assert!(!path.exists());
        let font = SettingEdit {
            section: "appearance",
            key: "font_family",
            value: Some(SettingValue::Text("A \"B\"".into())),
        };
        let scale = SettingEdit { section: "appearance", key: "ui_scale", value: Some(SettingValue::Integer(120)) };
        let loaded = edit_settings(&path, &[font, scale]).unwrap();
        assert_eq!(loaded, Config::load(&path).unwrap());
        assert_eq!(loaded.config.appearance.font_family, "A \"B\"");
        assert_eq!(loaded.config.appearance.ui_scale, 120);
    }

    #[test]
    fn invalid_file_or_batch_leaves_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let invalid = SettingEdit { section: "playback", key: "preamp_db", value: Some(SettingValue::Float(42.0)) };
        for (text, edits) in [("[network]\nenabled = 1", vec![OFFLINE]), ("# original\n", vec![OFFLINE, invalid])] {
            std::fs::write(&path, text).unwrap();
            assert!(matches!(edit_settings(&path, &edits), Err(ConfigError::Invalid { .. })));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn external_change_or_creation_wins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for text in ["# created", "# modified"] {
            let result = edit_file(&path, |document| {
                document["network"]["enabled"] = toml_edit::value(false);
                std::fs::write(&path, text).unwrap();
                Ok(true)
            });
            assert!(matches!(result, Err(ConfigError::Write { .. })));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_symlink_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        let path = dir.path().join("config.toml");
        std::fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        edit_settings(&path, &[OFFLINE]).unwrap();
        assert!(path.is_symlink());
        assert!(!Config::load(&target).unwrap().config.network.enabled);
    }

    #[test]
    fn opening_the_editor_initializes_only_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings/config.toml");
        ensure_config_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), default_config_text());
        std::fs::write(&path, "broken = [").unwrap();
        ensure_config_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken = [");
        assert!(ensure_config_file(dir.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn opening_a_dangling_link_does_not_create_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let target = dir.path().join("missing");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(ensure_config_file(&path).is_err());
        assert!(path.is_symlink());
        assert!(!target.exists());
    }

    #[test]
    fn concurrent_folder_and_setting_edits_both_survive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::thread::scope(|scope| {
            scope.spawn(|| ensure_config_file(&path).unwrap());
            scope.spawn(|| change_library_roots(&path, &RootChange::Add("music".into())).unwrap());
            edit_settings(&path, &[OFFLINE]).unwrap();
        });
        let config = Config::load(&path).unwrap().config;
        assert_eq!(config.library.roots, [Path::new("music")]);
        assert!(!config.network.enabled);
    }
}
