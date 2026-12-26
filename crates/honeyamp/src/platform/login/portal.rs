//! Flatpak delegates launch at login to the desktop's Background portal.

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use ashpd::desktop::background::Background;
use honeyamp_core::paths;
use honeyamp_i18n::tr;

use super::{APP_ID, BACKGROUND_FLAG, LoginState};

const MARKER: &str = "flatpak-autostart";

pub(crate) fn active() -> bool {
    std::env::var("FLATPAK_ID").as_deref() == Ok(APP_ID)
}

/// The portal has no read operation. Keep its last answer in this profile,
/// including in memory if the disk fills up after the desktop accepts a change.
fn enabled() -> &'static AtomicBool {
    static ENABLED: OnceLock<AtomicBool> = OnceLock::new();
    ENABLED.get_or_init(|| AtomicBool::new(paths::data_dir().is_some_and(|dir| dir.join(MARKER).is_file())))
}

pub(crate) fn state() -> LoginState {
    if enabled().load(Ordering::Relaxed) { LoginState::On } else { LoginState::Off }
}

pub(crate) async fn request(on: bool) -> Result<LoginState, String> {
    let mut request = Background::request().auto_start(on);
    if on {
        request = request.command(["honeyamp", BACKGROUND_FLAG]).reason(tr("settings-launch-at-login-info"));
    }
    let response = request.send().await.and_then(|request| request.response()).map_err(|error| error.to_string())?;
    let confirmed = response.auto_start();
    enabled().store(confirmed, Ordering::Relaxed);
    let dir = paths::data_dir().ok_or(tr("platform-home-unknown"))?;
    remember(&dir, confirmed).map_err(|error| {
        honeyamp_i18n::format(
            "platform-write-failed",
            &[("path", dir.join(MARKER).display().to_string().into()), ("error", error.to_string().into())],
        )
    })?;
    if confirmed != on {
        return Err(super::describe(state()));
    }
    Ok(state())
}

fn remember(dir: &Path, on: bool) -> std::io::Result<()> {
    let path = dir.join(MARKER);
    if on {
        std::fs::create_dir_all(dir)?;
        if !path.is_file() {
            std::fs::File::create_new(path)?;
        }
    } else if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_tracks_confirmed_autostart_in_one_profile() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("profile");
        for on in [false, true, true, false, false] {
            remember(&dir, on).unwrap();
            assert_eq!(dir.join(MARKER).is_file(), on);
            assert!(!root.path().join(MARKER).exists());
        }
    }
}
