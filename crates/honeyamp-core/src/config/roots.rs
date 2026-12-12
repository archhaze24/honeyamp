//! Changing the library folders in the config file, keeping the rest of its text: comments,
//! order and formatting stay as the user wrote them.

use std::path::{Path, PathBuf};

use toml_edit::{Array, DocumentMut, Item, Value};

use super::edit::edit_file;
use super::{ConfigError, ConfigProblem, LoadedConfig};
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
    let (loaded, changed) = edit_file(path, |document| edit_roots(document, change))?;
    Ok(RootsChanged { loaded, changed })
}

/// Replace the ordered list the user saw, preserving the spelling of retained
/// folders. A concurrent change to the roots requires a fresh selection.
pub fn replace_library_roots(path: &Path, old: &[PathBuf], new: &[PathBuf]) -> Result<LoadedConfig, ConfigError> {
    let (loaded, _) = edit_file(path, |document| {
        let current = super::Config::from_toml(&document.to_string())?.config.library.resolved_roots();
        if current != old {
            return Err(ConfigError::Invalid {
                location: None,
                problem: ConfigProblem::Value("The music folders changed. Reopen Settings and try again.".into()),
            });
        }
        let mut kept = 0;
        for folder in old {
            if new.get(kept) == Some(folder) {
                kept += 1;
            } else {
                edit_roots(document, &RootChange::Remove(folder.clone()))?;
            }
        }
        for folder in &new[kept..] {
            edit_roots(document, &RootChange::Add(folder.clone()))?;
        }
        Ok(old != new)
    })?;
    Ok(loaded)
}

pub(super) fn edit_roots(document: &mut DocumentMut, change: &RootChange) -> Result<bool, ConfigError> {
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
    Ok(changed)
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
    fn reordering_changes_priority_and_rejects_stale_removals() {
        let (_dir, path) = file("[library]\nroots = ['one','two']\n");
        let old = [PathBuf::from("one"), PathBuf::from("two")];
        let new = [old[1].clone(), old[0].clone()];
        let loaded = replace_library_roots(&path, &old, &new).unwrap();
        assert_eq!(loaded.config.library.roots, new);
        assert!(replace_library_roots(&path, &old, &[]).is_err());
        assert_eq!(super::super::Config::load(&path).unwrap().config.library.roots, new);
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
