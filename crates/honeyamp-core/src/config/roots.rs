//! Changing the library folders in the config file, keeping the rest of its text: comments,
//! order and formatting stay as the user wrote them.

use std::path::{Path, PathBuf};

use toml_edit::{Array, DocumentMut, Item, Value};

use super::{ConfigError, ConfigProblem, LoadedConfig, default_config_text, parse};
use crate::paths::expand_home;

/// A change to `[library] roots`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootChange {
    /// Add this folder, unless it is a library folder already.
    Add(PathBuf),
    /// Remove this folder, however it is written in the file (`~` or not).
    Remove(PathBuf),
}

/// What [`change_library_roots`] did.
#[derive(Clone, Debug, PartialEq)]
pub struct RootsChanged {
    /// The config as the file now says.
    pub loaded: LoadedConfig,
    /// Whether the file was changed: `false` when the folder to add was there already, or
    /// the one to remove was not.
    pub changed: bool,
}

/// Adds a folder to, or removes one from, `[library] roots` in the config file at `path`,
/// and returns the config the file then holds. A missing file is created. The file is
/// replaced in one step, so a failure leaves the old one intact.
///
/// # Errors
///
/// When the file cannot be read or written, or does not hold a valid config (before or
/// after the change).
pub fn change_library_roots(path: &Path, change: &RootChange) -> Result<RootsChanged, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(source) => return Err(ConfigError::Read { path: path.to_path_buf(), source }),
    };
    // A file that is not a valid config is left alone, with the error that says where.
    parse(&text, Some(path))?;
    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| ConfigError::Invalid {
        location: None,
        problem: ConfigProblem::Value(error.message().to_string()),
    })?;
    let invalid = |what: &str| ConfigError::Invalid {
        location: None,
        problem: ConfigProblem::Value(format!("`library.roots` cannot be changed: {what}")),
    };
    let library = document
        .entry("library")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| invalid("`library` is not a table"))?;
    let roots = library.entry("roots").or_insert(Item::Value(Value::Array(Array::new())));
    let roots = roots.as_array_mut().ok_or_else(|| invalid("`roots` is not a list"))?;
    let same = |value: &Value, folder: &Path| value.as_str().is_some_and(|text| expand_home(Path::new(text)) == folder);
    let changed = match change {
        RootChange::Add(folder) => {
            let resolved = expand_home(folder);
            if roots.iter().any(|value| same(value, &resolved)) {
                false
            } else {
                let text = folder.to_str().ok_or_else(|| invalid("the folder name is not valid Unicode"))?;
                roots.push(text);
                true
            }
        }
        RootChange::Remove(folder) => {
            let resolved = expand_home(folder);
            let before = roots.len();
            roots.retain(|value| !same(value, &resolved));
            roots.len() != before
        }
    };
    let new_text = if changed { document.to_string() } else { text };
    let loaded = parse(&new_text, Some(path))?;
    if changed {
        write_replacing(path, &new_text).map_err(|source| ConfigError::Read { path: path.to_path_buf(), source })?;
    }
    Ok(RootsChanged { loaded, changed })
}

/// Writes `text` to a file next to `path` and moves it over `path`.
fn write_replacing(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".new");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Saves the first-run choices together, preserving other settings if the file
/// was created while setup was open.
///
/// # Errors
///
/// If the file cannot be read, parsed or written, or a folder name is not Unicode.
pub fn save_first_run(path: &Path, folders: &[PathBuf], network: bool) -> Result<LoadedConfig, ConfigError> {
    let file_error = |source| ConfigError::Read { path: path.to_path_buf(), source };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => default_config_text(),
        Err(error) => return Err(file_error(error)),
    };
    let previous = parse(&text, Some(path))?;
    let invalid =
        |message: &str| ConfigError::Invalid { location: None, problem: ConfigProblem::Value(message.to_string()) };
    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| invalid(error.message()))?;
    let library = document
        .entry("library")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| invalid("`library` is not a table"))?;
    let roots = library.entry("roots").or_insert(Item::Value(Value::Array(Array::new())));
    let roots = roots.as_array_mut().ok_or_else(|| invalid("`library.roots` is not a list"))?;
    let mut resolved = previous.config.library.resolved_roots();
    for folder in folders {
        if !resolved.contains(folder) {
            let text = folder.to_str().ok_or_else(|| invalid("the folder name is not valid Unicode"))?;
            roots.push(text);
            resolved.push(folder.clone());
        }
    }
    let network_table = document
        .entry("network")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| invalid("`network` is not a table"))?;
    network_table.insert("enabled", toml_edit::value(network));
    let text = document.to_string();
    let loaded = parse(&text, Some(path))?;
    write_replacing(path, &text).map_err(file_error)?;
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# My player\n\n[library]\n# Where the music is\nroots = [\"/srv/flac\"]\n\n[playback]\ngain = \"track\" # always\n";

    fn file(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, text).expect("written");
        (dir, path)
    }

    #[test]
    fn adding_keeps_the_rest_of_the_file() {
        let (_dir, path) = file(FILE);
        let result = change_library_roots(&path, &RootChange::Add("/srv/opus".into())).expect("changed");
        assert!(result.changed);
        assert_eq!(result.loaded.config.library.roots, [PathBuf::from("/srv/flac"), PathBuf::from("/srv/opus")]);
        let text = std::fs::read_to_string(&path).expect("read");
        for kept in ["# My player", "# Where the music is", "gain = \"track\" # always"] {
            assert!(text.contains(kept), "{kept:?} in {text}");
        }
        // Adding it again changes nothing.
        let again = change_library_roots(&path, &RootChange::Add("/srv/opus/".into())).expect("read");
        assert!(!again.changed);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
    }

    #[test]
    fn setup_saves_folders_and_network_together() {
        let (_dir, path) = file(FILE);
        let folders = [PathBuf::from("/srv/opus"), PathBuf::from("/srv/opus"), PathBuf::from("/srv/flac")];
        let setup = save_first_run(&path, &folders, false).expect("setup saved");
        assert_eq!(setup.config.library.roots, [PathBuf::from("/srv/flac"), PathBuf::from("/srv/opus")]);
        assert!(!setup.config.network.enabled);
        let saved = std::fs::read_to_string(&path).expect("read");
        assert!(saved.contains("gain = \"track\" # always"));
        assert_eq!(parse(&saved, Some(&path)).expect("config loaded").config, setup.config);
    }

    #[test]
    fn removing_matches_however_the_folder_is_written() {
        let home = dirs::home_dir().expect("home");
        let (_dir, path) = file("[library]\nroots = [\"~/Music\", \"/srv/flac\"]\n");
        let result = change_library_roots(&path, &RootChange::Remove(home.join("Music"))).expect("changed");
        assert!(result.changed);
        assert_eq!(result.loaded.config.library.roots, [PathBuf::from("/srv/flac")]);
        let missing = change_library_roots(&path, &RootChange::Remove("/nowhere".into())).expect("read");
        assert!(!missing.changed);
    }

    #[test]
    fn a_missing_file_is_created_and_a_broken_one_left_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("sub").join("config.toml");
        let result = change_library_roots(&path, &RootChange::Add("/srv/flac".into())).expect("created");
        assert!(result.changed);
        assert_eq!(result.loaded.config.library.roots, [PathBuf::from("/srv/flac")]);
        let broken = "[library\nroots = 1";
        std::fs::write(&path, broken).expect("written");
        assert!(change_library_roots(&path, &RootChange::Add("/x".into())).is_err());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), broken);
        let (_dir, wrong) = file("[library]\nroots = \"/srv\"\n");
        assert!(change_library_roots(&wrong, &RootChange::Add("/x".into())).is_err());
    }
}
