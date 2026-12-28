//! Preferences that used to shadow config.toml after the first command.
//! Keep the old rows for older installations. Only mark this profile as migrated
//! after the complete file has been validated and written.

use super::{
    ARTIST_PICTURES_SETTING, Config, Core, FILTER_ORDER_SETTING, LANGUAGE_SETTING, MUSICBRAINZ_WARNINGS_SETTING,
    NETWORK_SETTING, POWER_SETTING, Path, PlayerEvent, Publish, SPECTRUM_SETTING, UI_SCALE_SETTING, UiSettings, Update,
    UserData, WAVEFORM_SETTING, load_ui,
};
use crate::config::{SettingEdit, SettingValue, edit_settings};

const MIGRATED: &str = "local.preferences_in_config.v1";
const KEYS: &[&str] = &[
    WAVEFORM_SETTING,
    SPECTRUM_SETTING,
    LANGUAGE_SETTING,
    UI_SCALE_SETTING,
    FILTER_ORDER_SETTING,
    POWER_SETTING,
    NETWORK_SETTING,
    MUSICBRAINZ_WARNINGS_SETTING,
    ARTIST_PICTURES_SETTING,
];

pub(super) fn edit(key: &str, ui: &UiSettings) -> Option<SettingEdit> {
    use SettingValue::{Bool, Integer, Text};
    let (section, key, value) = match key {
        WAVEFORM_SETTING => ("appearance", "waveform", Bool(ui.waveform)),
        SPECTRUM_SETTING => ("appearance", "spectrum", Bool(ui.spectrum)),
        LANGUAGE_SETTING => ("appearance", "language", Text(ui.language.code().into())),
        UI_SCALE_SETTING => ("appearance", "ui_scale", Integer(ui.ui_scale.into())),
        FILTER_ORDER_SETTING => ("appearance", "filter_order", Text(ui.filter_order.name().into())),
        POWER_SETTING => ("appearance", "power", Text(ui.power.name().into())),
        NETWORK_SETTING => ("network", "enabled", Bool(ui.network)),
        MUSICBRAINZ_WARNINGS_SETTING => ("library", "musicbrainz_warnings", Bool(ui.musicbrainz_warnings)),
        ARTIST_PICTURES_SETTING => ("appearance", "artist_pictures", Bool(ui.artist_pictures)),
        _ => return None,
    };
    Some(SettingEdit { section, key, value: Some(value) })
}

pub(super) fn copy_to_config(ui: &UiSettings, config: &mut Config) {
    let appearance = &mut config.appearance;
    appearance.waveform = ui.waveform;
    appearance.spectrum = ui.spectrum;
    appearance.language = ui.language;
    appearance.ui_scale = ui.ui_scale;
    appearance.filter_order = ui.filter_order;
    appearance.power = ui.power;
    appearance.artist_pictures = ui.artist_pictures;
    config.network.enabled = ui.network;
    config.library.musicbrainz_warnings = ui.musicbrainz_warnings;
}

fn migrate(store: &crate::store::UserStore, path: &Path, ui: &UiSettings, config: &mut Config) -> Result<(), String> {
    if store.setting(MIGRATED).map_err(|e| e.to_string())?.is_some() {
        return Ok(());
    }
    let mut edits = Vec::new();
    for &key in KEYS {
        // The file already defaults to online. Never overwrite an explicit
        // refusal, including one saved while the upgrade was starting.
        if key == NETWORK_SETTING && ui.network {
            continue;
        }
        if store.setting(key).map_err(|e| e.to_string())?.is_some()
            && let Some(edit) = edit(key, ui)
        {
            edits.push(edit);
        }
    }
    if !edits.is_empty() {
        let saved = edit_settings(path, &edits).map_err(|e| e.to_string())?;
        copy_to_config(ui, config);
        config.network.enabled = saved.config.network.enabled;
    }
    store.set_setting(MIGRATED, "1").map_err(|e| e.to_string())
}

pub(super) fn load(
    data: &mut UserData,
    config: &mut Config,
    path: Option<&Path>,
    publish: &Publish,
) -> (UiSettings, bool) {
    let mut ui = load_ui(data, config);
    let Some(path) = path else { return (ui, false) };
    if config.startup_fallback {
        ui.network = false;
        return (ui, false);
    }
    let Some(store) = data.persistent_reader() else {
        ui.network &= config.network.enabled;
        return (ui, false);
    };
    if let Err(error) = migrate(store, path, &ui, config) {
        publish(Update::Event(PlayerEvent::Error(format!("could not migrate preferences to config.toml: {error}"))));
        ui.network = false;
        return (ui, false);
    }
    let appearance = &config.appearance;
    ui.waveform = appearance.waveform;
    ui.spectrum = appearance.spectrum;
    ui.language = appearance.language;
    ui.ui_scale = appearance.ui_scale;
    ui.filter_order = appearance.filter_order;
    ui.power = appearance.power;
    ui.artist_pictures = appearance.artist_pictures;
    ui.network = config.network.enabled;
    ui.musicbrainz_warnings = config.library.musicbrainz_warnings;
    (ui, true)
}

/// A profile still waiting for the setup choice must also block playback
/// requests, which do not use the grants for lyrics and pictures.
pub(super) fn setup_allows_network(
    profile: Option<&crate::net::NetworkPermissions>,
    status: Option<crate::store::SetupStatus>,
) -> bool {
    profile.is_none() || matches!(status, Some(crate::store::SetupStatus::Complete { .. }))
}

pub(super) fn permissions(
    data: &mut UserData,
    grants: Option<&crate::net::NetworkPermissions>,
) -> Option<crate::store::SetupStatus> {
    let grants = grants?;
    let status = data.persistent_reader().and_then(|store| store.setup_status().ok());
    if let Some(crate::store::SetupStatus::Complete { lyrics, pictures }) = status {
        grants.set(lyrics, pictures);
    } else {
        grants.set(false, false);
    }
    status
}

impl Core {
    pub(super) fn reload_preferences(&mut self) {
        self.setup_status = permissions(&mut self.data, self.profile.as_ref());
        (self.ui, self.file_preferences) =
            load(&mut self.data, &mut self.config, self.config_file.as_deref(), &self.publish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::LyricsVisual;

    #[test]
    fn migration_keeps_a_refusal_saved_after_the_first_read() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("user.db");
        let file = dir.path().join("config.toml");
        let store = crate::store::UserStore::open(&db).unwrap();
        store.set_setting(NETWORK_SETTING, "true").unwrap();
        store.set_setting(UI_SCALE_SETTING, "120").unwrap();
        let mut config = Config::load(&file).unwrap().config;
        std::fs::write(&file, "[network]\nenabled = false\n").unwrap();
        let publish: Publish = std::sync::Arc::new(|_| {});
        let mut data = UserData::open(&db, &publish).unwrap();
        let (ui, saved) = load(&mut data, &mut config, Some(&file), &publish);
        assert!(saved);
        assert_eq!(ui.ui_scale, 120);
        assert!(!ui.network);
        assert!(!Config::load(&file).unwrap().config.network.enabled);
    }

    #[test]
    fn new_visual_default_never_overrides_an_existing_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let publish: Publish = std::sync::Arc::new(|_| {});
        let read = || {
            let mut data = UserData::open(&path, &publish).unwrap();
            load_ui(&mut data, &Config::default()).lyrics_visual
        };
        assert_eq!(read(), LyricsVisual::Aurora);
        let store = crate::store::UserStore::open(&path).unwrap();
        store.set_setting(super::super::LYRICS_VISUAL_SETTING, "off").unwrap();
        assert_eq!(read(), LyricsVisual::Off);
        // Simulate a profile created before local defaults were recorded.
        let db = rusqlite::Connection::open(&path).unwrap();
        let keys = [super::super::LYRICS_VISUAL_SETTING, crate::store::DEFAULT_VISUAL];
        db.execute("DELETE FROM settings WHERE key IN (?1, ?2)", keys).unwrap();
        assert_eq!(read(), LyricsVisual::Glow);
    }
}
