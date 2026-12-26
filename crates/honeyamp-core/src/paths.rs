//! Where honeyamp keeps its files.
//!
//! - The config file is `~/.config/honeyamp/config.toml` on every system, macOS and
//!   Windows (`%USERPROFILE%\.config`) included, so that it is easy to find and to keep
//!   with other dotfiles. `$XDG_CONFIG_HOME` is honoured when it is set to an absolute
//!   path.
//! - The user data (history, lyric offsets, session) lives in the platform data folder:
//!   `~/.local/share/honeyamp` on Linux, `~/Library/Application Support/honeyamp` on
//!   macOS, `%APPDATA%\honeyamp` on Windows.
//! - The cache lives in the platform cache folder: `~/.cache/honeyamp` on Linux,
//!   `~/Library/Caches/honeyamp` on macOS, `%LOCALAPPDATA%\honeyamp` on Windows. It can
//!   be deleted at any time.
//!
//! Each function returns `None` when the home folder cannot be determined.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const APP: &str = "honeyamp";
static DEMO: OnceLock<PathBuf> = OnceLock::new();

/// Give the demo its own config, databases and cache on every thread. Call once
/// after claiming the instance and keep the directory until the app quits.
/// Late workers must never fall back to the user's files, even after cleanup.
pub fn demo_profile() -> std::io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.prefix("honeyamp-demo-").tempdir()?;
    DEMO.set(dir.path().to_path_buf()).map_err(|_| std::io::Error::other("demo profile already installed"))?;
    Ok(dir)
}

/// The config file.
pub fn config_file() -> Option<PathBuf> {
    if let Some(dir) = DEMO.get() {
        return Some(dir.join("config.toml"));
    }
    config_file_in(std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from), dirs::home_dir())
}

fn config_file_in(xdg_config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let base = match xdg_config_home.filter(|dir| dir.is_absolute()) {
        Some(dir) => dir,
        None => home?.join(".config"),
    };
    Some(base.join(APP).join("config.toml"))
}

/// The folder of the user data.
pub fn data_dir() -> Option<PathBuf> {
    DEMO.get().cloned().or_else(|| dirs::data_dir().map(|dir| dir.join(APP)))
}

/// The user data database inside [`data_dir`].
pub fn user_store_file() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("user-data.sqlite"))
}

/// An absolute SQLite file URI for opening an existing database read-only.
pub(crate) fn sqlite_read_only_uri(path: &Path) -> Result<String, crate::store::StoreError> {
    use crate::store::StoreError;
    let absolute = std::path::absolute(expand_home(path))
        .map_err(|source| StoreError::ResolvePath { path: path.to_path_buf(), source })?;
    let filename = absolute.to_str().ok_or_else(|| StoreError::PathNotUnicode(absolute.clone()))?;
    #[cfg(windows)]
    let (filename, prefix) = {
        let filename = filename.replace('\\', "/");
        let filename = filename.strip_prefix("//?/").unwrap_or(&filename);
        if let Some(unc) = filename.strip_prefix("UNC/") {
            (unc.to_string(), "file:////")
        } else if let Some(unc) = filename.strip_prefix("//") {
            (unc.to_string(), "file:////")
        } else {
            (filename.to_string(), "file:///")
        }
    };
    #[cfg(not(windows))]
    let prefix = "file://";
    let mut uri = String::from(prefix);
    for byte in filename.bytes() {
        if byte.is_ascii_alphanumeric() || b"/:-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            write!(uri, "%{byte:02X}").expect("writing to a string");
        }
    }
    uri.push_str("?mode=ro");
    Ok(uri)
}

/// The cache folder.
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = DEMO.get() {
        return Some(dir.join("cache"));
    }
    dirs::cache_dir().map(|dir| dir.join(APP))
}

/// Expands a leading `~` in a path from the config file to the home folder. Other paths
/// are returned as they are.
pub fn expand_home(path: &Path) -> PathBuf {
    expand_home_in(path, dirs::home_dir().as_deref())
}

/// A path to show a person: the home folder written as `~`, as in
/// `~/Library/Caches/honeyamp`. Other paths are shown as they are.
pub fn display(path: &Path) -> String {
    display_in(path, dirs::home_dir().as_deref())
}

fn display_in(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn expand_home_in(path: &Path, home: Option<&Path>) -> PathBuf {
    let mut components = path.components();
    match (components.next(), home) {
        (Some(first), Some(home)) if first.as_os_str() == "~" => home.join(components.as_path()),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_shown_from_home() {
        let home = Some(Path::new("/home/me"));
        assert_eq!(display_in(Path::new("/home/me/.cache/honeyamp"), home), "~/.cache/honeyamp");
        assert_eq!(display_in(Path::new("/home/me"), home), "~");
        assert_eq!(display_in(Path::new("/home/meow/x"), home), "/home/meow/x", "whole components only");
        assert_eq!(display_in(Path::new("/var/cache"), None), "/var/cache");
    }

    #[test]
    fn config_lives_in_dot_config() {
        let home = Some(PathBuf::from("/home/me"));
        assert_eq!(config_file_in(None, home.clone()), Some(PathBuf::from("/home/me/.config/honeyamp/config.toml")));
        // An absolute path has a drive on Windows.
        let xdg = if cfg!(windows) { "C:/xdg" } else { "/xdg" };
        assert_eq!(
            config_file_in(Some(PathBuf::from(xdg)), home.clone()),
            Some(PathBuf::from(xdg).join("honeyamp/config.toml"))
        );
        // A relative XDG_CONFIG_HOME is invalid by the spec and ignored.
        assert_eq!(
            config_file_in(Some(PathBuf::from("rel")), home),
            Some(PathBuf::from("/home/me/.config/honeyamp/config.toml"))
        );
        assert_eq!(config_file_in(None, None), None);
    }

    #[test]
    fn tilde_expansion() {
        let home = Some(Path::new("/home/me"));
        assert_eq!(expand_home_in(Path::new("~/Music"), home), PathBuf::from("/home/me/Music"));
        assert_eq!(expand_home_in(Path::new("~"), home), PathBuf::from("/home/me"));
        assert_eq!(expand_home_in(Path::new("/srv/music"), home), PathBuf::from("/srv/music"));
        assert_eq!(expand_home_in(Path::new("~other/Music"), home), PathBuf::from("~other/Music"));
        assert_eq!(expand_home_in(Path::new("~/Music"), None), PathBuf::from("~/Music"));
    }

    #[test]
    fn platform_folders_end_in_the_app_name() {
        for dir in [data_dir(), cache_dir()].into_iter().flatten() {
            assert!(dir.ends_with("honeyamp"), "{dir:?}");
        }
        if let Some(file) = user_store_file() {
            assert!(file.ends_with("honeyamp/user-data.sqlite"));
        }
    }
}
