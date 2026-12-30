use std::sync::LazyLock;

use super::{
    Band, Compressor, EqBank, EqMode, FilterKind, PlaybackSpeed, SoundSettings, graphic_bands, validate_speed,
};
use serde::{Deserialize, Serialize};

/// Read at most one byte past this limit to detect an oversized file.
pub const MAX_PRESET_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetScope {
    Eq,
    Chain,
}

/// A full preset includes these controls in addition to the selected EQ.
/// Remembering speed across restarts is a player preference.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chain {
    pub eq_enabled: bool,
    pub compressor: Compressor,
    pub speed: PlaybackSpeed,
    pub linked: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub mode: EqMode,
    pub eq: EqBank,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain: Option<Chain>,
}

impl Preset {
    pub fn capture(name: impl Into<String>, settings: &SoundSettings, scope: PresetScope) -> Self {
        let chain = (scope == PresetScope::Chain).then_some(Chain {
            eq_enabled: settings.eq_enabled,
            compressor: settings.compressor,
            speed: settings.speed,
            linked: settings.linked,
        });
        Self { name: name.into(), mode: settings.mode, eq: settings.eq().clone(), chain }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.name.trim().is_empty() || self.name.chars().any(char::is_control) || self.name.chars().count() > 128 {
            return Err("Use a preset name of 1 to 128 characters without control characters");
        }
        let compressor = if let Some(chain) = self.chain {
            validate_speed(chain.speed, chain.linked)?;
            chain.compressor
        } else {
            Compressor::default()
        };
        self.eq.validate(self.mode, compressor)
    }

    /// An EQ preset enables its equalizer. A chain restores the saved bypass state.
    /// Both preserve edits in the other equalizer.
    pub fn apply(&self, settings: &mut SoundSettings) -> Result<(), &'static str> {
        self.validate()?;
        settings.preset_name = Some(self.name.clone());
        settings.mode = self.mode;
        settings.eq_mut().clone_from(&self.eq);
        if let Some(chain) = self.chain {
            settings.eq_enabled = chain.eq_enabled;
            settings.compressor = chain.compressor;
            settings.speed = chain.speed;
            settings.linked = chain.linked;
        } else {
            settings.eq_enabled = true;
        }
        Ok(())
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let preset: Self = serde_json::from_str(preset_text(text)?)
            .map_err(|e| format!("Invalid preset JSON at line {}, column {}", e.line(), e.column()))?;
        preset.validate()?;
        Ok(preset)
    }

    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

pub(super) fn preset_text(text: &str) -> Result<&str, &'static str> {
    if text.len() > MAX_PRESET_BYTES {
        return Err("Preset files must be 64 KiB or smaller");
    }
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}

pub fn built_in_presets() -> Vec<Preset> {
    // Estimate headroom once for previews before the player knows the output rate.
    static PRESETS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
        use FilterKind::{HighShelf, LowShelf, Peak};

        fn parametric(name: &str, filters: &[(FilterKind, f32, f32, f32)]) -> Preset {
            let bands = filters
                .iter()
                .map(|&(kind, frequency_hz, gain_db, q)| Band { enabled: true, kind, frequency_hz, gain_db, q })
                .collect();
            let mut eq = EqBank { bands, preamp_db: 0.0, auto_preamp: true };
            eq.preamp_db = eq.dsp(true, Compressor::default()).prepare(48_000).expect("built-in EQ").auto_preamp_db();
            Preset { name: name.into(), mode: EqMode::Parametric, eq, chain: None }
        }

        vec![
            Preset { name: "Flat".into(), mode: EqMode::Graphic, eq: EqBank::flat(graphic_bands(10)), chain: None },
            parametric("Warm bass", &[(LowShelf, 105.0, 5.0, 0.9), (Peak, 350.0, -1.5, 1.4), (Peak, 5500.0, 1.0, 0.6)]),
            parametric(
                "Clear vocals",
                &[
                    (LowShelf, 110.0, -2.0, 1.0),
                    (Peak, 350.0, -1.0, 1.2),
                    (Peak, 2200.0, 3.0, 1.1),
                    (Peak, 6400.0, 1.4, 0.75),
                ],
            ),
            parametric(
                "Afterglow",
                &[
                    (LowShelf, 62.0, 4.2, 0.82),
                    (Peak, 220.0, -2.6, 1.05),
                    (Peak, 1200.0, 3.8, 0.93),
                    (Peak, 4200.0, -3.3, 1.4),
                    (HighShelf, 10500.0, 3.1, 0.85),
                ],
            ),
        ]
    });
    PRESETS.clone()
}
