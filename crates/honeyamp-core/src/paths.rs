//! Where honeyamp keeps its files.
//!
//! - The config file is `~/.config/honeyamp/config.toml` on every system, macOS included,
//!   so that it is easy to find and to keep with other dotfiles. `$XDG_CONFIG_HOME` is
//!   honoured when it is set to an absolute path.
//! - The user data (history, lyric offsets, session) lives in the platform data folder:
//!   `~/.local/share/honeyamp` on Linux, `~/Library/Application Support/honeyamp` on
//!   macOS.
//! - The cache lives in the platform cache folder: `~/.cache/honeyamp` on Linux,
//!   `~/Library/Caches/honeyamp` on macOS. It can be deleted at any time.
//!
//! Each function returns `None` when the home folder cannot be determined.

use std::path::{Path, PathBuf};

const APP: &str = "honeyamp";

/// The config file.
pub fn config_file() -> Option<PathBuf> {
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
    dirs::data_dir().map(|dir| dir.join(APP))
}

/// The user data database inside [`data_dir`].
pub fn user_store_file() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("user-data.sqlite"))
}

/// The cache folder.
pub fn cache_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|dir| dir.join(APP))
}

/// Expands a leading `~` in a path from the config file to the home folder. Other paths
/// are returned as they are.
pub fn expand_home(path: &Path) -> PathBuf {
    expand_home_in(path, dirs::home_dir().as_deref())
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
    fn config_lives_in_dot_config() {
        let home = Some(PathBuf::from("/home/me"));
        assert_eq!(config_file_in(None, home.clone()), Some(PathBuf::from("/home/me/.config/honeyamp/config.toml")));
        assert_eq!(
            config_file_in(Some(PathBuf::from("/xdg")), home.clone()),
            Some(PathBuf::from("/xdg/honeyamp/config.toml"))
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
