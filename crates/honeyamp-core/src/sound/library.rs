//! Personal presets and the equalizer to restore when a known output becomes active.

use super::{EqBank, EqMode, MAX_PRESET_BYTES, Preset, SoundSettings, built_in_presets};
use honeyamp_audio::dsp::{DspProfile, DspProfiles};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::Path;

const LIBRARY_BYTES: usize = 8 * 1024 * 1024;
const LIBRARY_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoundLibrary {
    // Missing in files written before automatic preamp became opt-in.
    #[serde(default)]
    version: u32,
    /// Settings for unassigned outputs, plus the dynamics and timing shared by all outputs.
    pub settings: SoundSettings,
    pub presets: Vec<Preset>,
    outputs: BTreeMap<String, Equalizer>,
}

impl Default for SoundLibrary {
    fn default() -> Self {
        Self {
            version: LIBRARY_VERSION,
            settings: SoundSettings::default(),
            presets: Vec::new(),
            outputs: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Equalizer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset_name: Option<String>,
    enabled: bool,
    mode: EqMode,
    graphic: EqBank,
    parametric: EqBank,
}

impl Equalizer {
    fn capture(settings: &SoundSettings) -> Self {
        Self {
            preset_name: settings.preset_name.clone(),
            enabled: settings.eq_enabled,
            mode: settings.mode,
            graphic: settings.graphic.clone(),
            parametric: settings.parametric.clone(),
        }
    }

    fn restore(&self, settings: &mut SoundSettings) {
        settings.preset_name.clone_from(&self.preset_name);
        settings.eq_enabled = self.enabled;
        settings.mode = self.mode;
        settings.graphic.clone_from(&self.graphic);
        settings.parametric.clone_from(&self.parametric);
    }
}

fn bounded_text(path: &Path, limit: usize) -> io::Result<String> {
    let mut result = Vec::new();
    std::fs::File::open(path)?.take(limit as u64 + 1).read_to_end(&mut result)?;
    if result.len() > limit {
        let message = if limit == MAX_PRESET_BYTES {
            honeyamp_i18n::tr("sound-file-too-large")
        } else {
            "Sound file exceeds the size limit"
        };
        return Err(io::Error::new(io::ErrorKind::InvalidData, message));
    }
    String::from_utf8(result)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, honeyamp_i18n::tr("sound-file-encoding")))
}

impl SoundLibrary {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match bounded_text(path, LIBRARY_BYTES) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let mut library: Self = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if library.version == 0 {
            library.migrate_preamp();
        }
        library.validate()?;
        library.settings = library.settings.for_restart();
        Ok(library)
    }

    fn migrate_preamp(&mut self) {
        let mut old_default = Equalizer::capture(&SoundSettings::default());
        old_default.mode = EqMode::Graphic;
        old_default.graphic.auto_preamp = true;
        old_default.parametric.auto_preamp = true;

        // The old format recorded the last estimate but couldn't distinguish
        // an explicit Auto choice from the default. Keep that gain until edited.
        let mut shared = Equalizer::capture(&self.settings);
        for eq in std::iter::once(&mut shared).chain(self.outputs.values_mut()) {
            if *eq == old_default {
                eq.mode = EqMode::Parametric;
            }
            eq.graphic.auto_preamp = false;
            eq.parametric.auto_preamp = false;
        }
        shared.restore(&mut self.settings);
        for preset in &mut self.presets {
            preset.eq.auto_preamp = false;
        }
        self.version = LIBRARY_VERSION;
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.version != LIBRARY_VERSION {
            return Err("Unsupported sound library version");
        }
        self.settings.validate()?;
        for preset in &self.presets {
            preset.validate()?;
        }
        for output in self.outputs.values() {
            output.graphic.validate(EqMode::Graphic, self.settings.compressor)?;
            output.parametric.validate(EqMode::Parametric, self.settings.compressor)?;
        }
        Ok(())
    }

    /// Keep a damaged or oversized library from replacing the last good copy.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > LIBRARY_BYTES {
            return Err("Too many saved sound profiles".into());
        }
        crate::net::write_atomically(path, &bytes).map_err(|e| e.to_string())
    }

    pub fn for_output(&self, device: Option<&str>) -> SoundSettings {
        let mut result = self.settings.clone();
        if let Some(eq) = device.and_then(|id| self.outputs.get(id)) {
            eq.restore(&mut result);
        }
        result
    }

    /// Give the engine only the active banks. It can select an output before
    /// notifying the player, even if the interface is busy or hidden.
    pub fn dsp_profiles(&self) -> DspProfiles {
        let profile = |bank: &EqBank, enabled| DspProfile {
            settings: bank.dsp(enabled, self.settings.compressor, self.settings.mono),
            auto_preamp: bank.auto_preamp,
        };
        DspProfiles {
            fallback: profile(self.settings.eq(), self.settings.eq_enabled),
            outputs: self
                .outputs
                .iter()
                .map(|(key, eq)| {
                    let bank = match eq.mode {
                        EqMode::Graphic => &eq.graphic,
                        EqMode::Parametric => &eq.parametric,
                    };
                    (key.clone(), profile(bank, eq.enabled))
                })
                .collect(),
        }
    }

    pub fn assigned(&self, device: Option<&str>) -> bool {
        device.is_some_and(|id| self.outputs.contains_key(id))
    }

    /// Capture the current EQ without changing the one used on speakers or other outputs.
    pub fn assign(&mut self, device: &str, settings: &SoundSettings) -> Result<(), &'static str> {
        if device.trim().is_empty() {
            return Err(honeyamp_i18n::tr("sound-no-output-id"));
        }
        settings.validate()?;
        self.outputs.insert(device.into(), Equalizer::capture(settings));
        Ok(())
    }

    pub fn forget(&mut self, device: &str) {
        self.outputs.remove(device);
    }

    pub fn remember(&mut self, device: Option<&str>, settings: &SoundSettings) {
        if let Some(eq) = device.and_then(|id| self.outputs.get_mut(id)) {
            *eq = Equalizer::capture(settings);
            self.settings.compressor = settings.compressor;
            self.settings.mono = settings.mono;
            self.settings.speed = settings.speed;
            self.settings.linked = settings.linked;
            self.settings.remember_speed = settings.remember_speed;
        } else {
            self.settings.clone_from(settings);
        }
    }

    pub fn named(&self, name: &str) -> Option<Preset> {
        let name = name.trim().to_lowercase();
        self.presets.iter().chain(&built_in_presets()).find(|p| p.name.to_lowercase() == name).cloned()
    }

    /// Preserve existing profiles when importing another preset with the same name.
    pub fn insert(&mut self, mut preset: Preset) -> Result<String, &'static str> {
        preset.name = preset.name.trim().to_owned();
        preset.validate()?;
        if self.presets.contains(&preset) {
            return Ok(preset.name);
        }
        let original = preset.name.clone();
        let mut suffix = 2;
        while self.named(&preset.name).is_some() {
            let end = format!(" ({suffix})");
            let stem: String = original.chars().take(Preset::MAX_NAME_CHARS - end.len()).collect();
            preset.name = format!("{stem}{end}");
            if self.presets.contains(&preset) {
                return Ok(preset.name);
            }
            suffix += 1;
        }
        let name = preset.name.clone();
        self.presets.push(preset);
        Ok(name)
    }
}

impl Preset {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = bounded_text(path, MAX_PRESET_BYTES).map_err(|e| e.to_string())?;
        let text = text.trim_start_matches('\u{feff}');
        if text.trim_start().starts_with('{') {
            return Self::from_json(text);
        }
        let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("Imported");
        Self::from_apo(name, text)
    }

    pub fn export(&self, path: &Path) -> Result<(), String> {
        let text = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt")) {
            self.to_apo()?
        } else {
            self.to_json()?
        };
        crate::net::write_atomically(path, text.as_bytes()).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::PresetScope;
    use honeyamp_audio::PlaybackSpeed;

    #[test]
    fn unversioned_profiles_keep_their_gains_and_only_untouched_equalizers_change_mode() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sound.json");
        let mut old = SoundLibrary::default();
        old.settings.mode = EqMode::Graphic;
        old.settings.graphic.auto_preamp = true;
        old.settings.parametric.auto_preamp = true;
        old.settings.mono = true;
        let mut edited = old.settings.clone();
        old.assign("desk", &edited).unwrap();
        edited.graphic.bands[3].gain_db = 4.;
        edited.graphic.preamp_db = -4.;
        edited.parametric.bands[2].gain_db = 3.;
        edited.parametric.preamp_db = -3.;
        old.assign("usb", &edited).unwrap();
        old.insert(Preset::capture("Saved", &edited, PresetScope::Chain)).unwrap();
        let mut manual = old.settings.clone();
        manual.graphic.auto_preamp = false;
        old.assign("manual", &manual).unwrap();
        let mut file = serde_json::to_value(&old).unwrap();
        file.as_object_mut().unwrap().remove("version");
        std::fs::write(&path, file.to_string()).unwrap();

        let mut library = SoundLibrary::load(&path).unwrap();
        assert_eq!(library.settings, SoundSettings { mono: true, ..Default::default() });
        assert_eq!(library.for_output(Some("desk")), library.settings);
        edited.graphic.auto_preamp = false;
        edited.parametric.auto_preamp = false;
        assert_eq!(library.for_output(Some("usb")), edited);
        assert_eq!(library.presets, [Preset::capture("Saved", &edited, PresetScope::Chain)]);
        manual.parametric.auto_preamp = false;
        assert_eq!(library.for_output(Some("manual")), manual);

        // Explicit choices can now match the old defaults exactly.
        library.settings = old.settings;
        library.assign("desk", &library.settings.clone()).unwrap();
        let imported = Preset::from_json(&old.presets[0].to_json().unwrap()).unwrap();
        library.insert(imported).unwrap();
        library.save(&path).unwrap();
        assert_eq!(SoundLibrary::load(&path).unwrap(), library);
    }

    #[test]
    fn unsupported_sound_library_versions_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sound.json");
        std::fs::write(&path, format!(r#"{{"version":{}}}"#, LIBRARY_VERSION + 1)).unwrap();
        assert!(SoundLibrary::load(&path).is_err());
    }

    #[test]
    fn changing_output_restores_both_equalizers_and_keeps_playback_speed() {
        let mut library = SoundLibrary::default();
        let mut headphones = library.for_output(None);
        headphones.mode = EqMode::Graphic;
        headphones.graphic.bands[0].gain_db = 3.0;
        headphones.eq_enabled = true;
        library.assign("usb:1", &headphones).unwrap();
        headphones.mode = EqMode::Parametric;
        headphones.speed = PlaybackSpeed::linked(1.25);
        library.remember(Some("usb:1"), &headphones);
        let speaker = library.for_output(Some("usb:2"));
        assert!(!speaker.eq_enabled);
        assert_eq!(speaker.graphic.bands[0].gain_db, 0.0);
        assert_eq!(speaker.speed, headphones.speed);
        assert_eq!(library.for_output(Some("usb:1")), headphones);
        library.forget("usb:1");
        assert_eq!(library.for_output(Some("usb:1")), speaker);
        assert!(library.assign("", &headphones).is_err());
    }

    #[test]
    fn the_engine_prepares_the_same_bank_and_headroom_as_the_editor() {
        let mut library = SoundLibrary::default();
        let mut settings = SoundSettings { mode: EqMode::Graphic, eq_enabled: true, ..Default::default() };
        settings.graphic.auto_preamp = true;
        settings.graphic.bands[9].gain_db = 9.;
        settings.update_preamp(48_000).unwrap();
        library.assign("headphones", &settings).unwrap();
        settings.mode = EqMode::Parametric;
        settings.parametric.bands[2].gain_db = 5.;
        settings.parametric.auto_preamp = false;
        settings.parametric.preamp_db = -4.;
        library.assign("speakers", &settings).unwrap();
        library.settings.compressor.enabled = true;
        let profiles = library.dsp_profiles();
        for output in [None, Some("headphones"), Some("speakers"), Some("other")] {
            for rate in [32000, 44100, 48000, 96000] {
                let mut expected = library.for_output(output);
                expected.update_preamp(rate).unwrap();
                assert_eq!(
                    profiles.prepare(output, rate).unwrap(),
                    expected.dsp().prepare(rate).unwrap(),
                    "{output:?} at {rate} Hz"
                );
            }
        }
        library.forget("headphones");
        assert!(!library.dsp_profiles().outputs.contains_key("headphones"));
    }

    #[test]
    fn preferred_names_are_optional_and_belong_to_the_output() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profiles.json");
        let mut library = SoundLibrary::default();
        library.assign("usb", &library.settings.clone()).unwrap();
        library.save(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("preset_name"));
        let mut library = SoundLibrary::load(&path).unwrap();
        assert_eq!(library.for_output(Some("usb")).preset_name, None);

        let preset = Preset::capture("Speakers", &library.settings, PresetScope::Eq);
        library.insert(preset.clone()).unwrap();
        preset.apply(&mut library.settings).unwrap();
        let mut headphones = library.for_output(Some("usb"));
        library.named("Flat").unwrap().apply(&mut headphones).unwrap();
        library.remember(Some("usb"), &headphones);
        library.save(&path).unwrap();
        let loaded = SoundLibrary::load(&path).unwrap();
        assert_eq!(loaded.for_output(None).preset_name.as_deref(), Some("Speakers"));
        assert_eq!(loaded.for_output(Some("usb")).preset_name.as_deref(), Some("Flat"));
        let portable = Preset::capture("Shared", &headphones, PresetScope::Chain).to_json().unwrap();
        assert!(!portable.contains("preset_name"));
        assert!(!portable.contains("Flat"));
    }

    #[test]
    fn restarting_preserves_the_preset_and_only_resets_session_speed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profiles.json");
        let mut library = SoundLibrary::load(&path).unwrap();
        library.settings.speed = PlaybackSpeed::linked(1.25);
        library.settings.linked = true;
        let preset = Preset::capture("Faster", &library.settings, PresetScope::Chain);
        library.insert(preset.clone()).unwrap();
        library.save(&path).unwrap();
        let mut read = SoundLibrary::load(&path).unwrap();
        assert_eq!(read.settings.speed, PlaybackSpeed::default());
        assert_eq!(read.named("FASTER"), Some(preset));
        library.settings.remember_speed = true;
        library.save(&path).unwrap();
        assert_eq!(SoundLibrary::load(&path).unwrap(), library);

        read.settings.eq_mut().bands.clear();
        assert!(read.save(&path).is_err());
        assert_eq!(SoundLibrary::load(&path).unwrap(), library);
        std::fs::write(&path, "broken").unwrap();
        assert!(SoundLibrary::load(&path).is_err());
    }

    #[test]
    fn saving_rejects_an_invalid_eq_for_an_inactive_output() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sound.json");
        let mut library = SoundLibrary::default();
        let mut settings = library.settings.clone();
        library.assign("desk", &settings).unwrap();
        library.save(&path).unwrap();
        let previous = library.clone();

        settings.eq_mut().bands.clear();
        library.remember(Some("desk"), &settings);
        assert!(library.save(&path).is_err());
        assert_eq!(SoundLibrary::load(&path).unwrap(), previous);
    }

    #[test]
    fn exporting_a_preset_leaves_nearby_files_alone_even_if_replacement_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Saved.json");
        let folder = dir.path().join("Saved.txt");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&file, "old").unwrap();
        let nearby = file.with_extension(format!("tmp{}-0", std::process::id()));
        std::fs::write(&nearby, "keep").unwrap();

        let preset = Preset::capture("Saved", &SoundSettings::default(), PresetScope::Eq);
        preset.export(&file).unwrap();
        assert_eq!(Preset::read(&file).unwrap(), preset);
        assert!(preset.export(&folder).is_err());
        assert_eq!(std::fs::read_to_string(&nearby).unwrap(), "keep");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
        assert!(folder.is_dir());
    }

    #[test]
    fn file_errors_count_blank_lines_and_check_the_size_before_decoding() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("preset.txt");
        for text in ["\n\n# Comment\nFilter: ON PK Fc 250 Hz Gain 2 dB", "\n\n{\n!}"] {
            std::fs::write(&path, format!("\u{feff}{text}")).unwrap();
            let error = Preset::read(&path).unwrap_err();
            assert!(error.contains('4'), "{error}");
            assert!(!error.contains("sound-"), "{error}");
        }
        std::fs::write(&path, [0xff]).unwrap();
        assert_eq!(Preset::read(&path).unwrap_err(), honeyamp_i18n::tr("sound-file-encoding"));
        std::fs::write(&path, format!("{}音", " ".repeat(MAX_PRESET_BYTES))).unwrap();
        assert_eq!(Preset::read(&path).unwrap_err(), honeyamp_i18n::tr("sound-file-too-large"));
    }

    #[test]
    fn import_keeps_builtins_and_conflicting_names() {
        let temp = tempfile::tempdir().unwrap();
        let mut library = SoundLibrary::default();
        let mut eq = SoundSettings { mode: EqMode::Graphic, ..Default::default() };
        let name = "Flat";
        eq.graphic.bands[2].gain_db = 4.;
        let mut p = Preset::capture(name, &eq, PresetScope::Eq);
        let path = temp.path().join("example.json");
        p.export(&path).unwrap();
        assert_eq!(library.insert(Preset::read(&path).unwrap()).unwrap(), "Flat (2)");
        assert_eq!(library.insert(p.clone()).unwrap(), "Flat (2)");
        p.eq.bands[2].gain_db = 5.;
        assert_eq!(library.insert(p).unwrap(), "Flat (3)");
        assert_eq!(library.presets.len(), 2);
        let path = temp.path().join("example.txt");
        std::fs::write(&path, "Preamp: -2 dB\nFilter 1: ON PK Fc 900 Hz Gain 2 dB Q 1").unwrap();
        assert_eq!(Preset::read(&path).unwrap().name, "example");
        std::fs::write(&path, " ".repeat(MAX_PRESET_BYTES + 1)).unwrap();
        assert!(Preset::read(&path).is_err());
    }
}
