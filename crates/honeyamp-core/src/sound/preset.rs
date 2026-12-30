use std::sync::LazyLock;

use super::{
    Band, Compressor, EqBank, EqMode, FilterKind, PlaybackSpeed, SoundSettings, graphic_bands, validate_speed,
};
use honeyamp_i18n::tr;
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
    #[serde(default)]
    pub mono: bool,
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
    pub(crate) const MAX_NAME_CHARS: usize = 128;

    pub fn valid_name(name: &str) -> bool {
        !name.trim().is_empty() && !name.chars().any(char::is_control) && name.chars().count() <= Self::MAX_NAME_CHARS
    }

    pub fn capture(name: impl Into<String>, settings: &SoundSettings, scope: PresetScope) -> Self {
        let chain = (scope == PresetScope::Chain).then_some(Chain {
            eq_enabled: settings.eq_enabled,
            compressor: settings.compressor,
            mono: settings.mono,
            speed: settings.speed,
            linked: settings.linked,
        });
        Self { name: name.into(), mode: settings.mode, eq: settings.eq().clone(), chain }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !Self::valid_name(&self.name) {
            return Err(tr("sound-name-error"));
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
            settings.mono = chain.mono;
            settings.speed = chain.speed;
            settings.linked = chain.linked;
        } else {
            settings.eq_enabled = true;
        }
        Ok(())
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let preset: Self = serde_json::from_str(preset_text(text)?).map_err(|e| {
            honeyamp_i18n::format(
                if e.is_data() { "sound-file-fields" } else { "sound-file-json" },
                &[("line", e.line().to_string().into()), ("column", e.column().to_string().into())],
            )
        })?;
        preset.validate().map_err(|_| preset.json_error())?;
        Ok(preset)
    }

    // Only diagnose a rejected file. Never use a more permissive check on import.
    fn json_error(&self) -> String {
        use crate::command::sound::Parameter::*;

        let range = |field: &str, min: f32, max: f32| {
            honeyamp_i18n::format(
                "sound-file-range",
                &[("field", field.into()), ("min", min.to_string().into()), ("max", max.to_string().into())],
            )
        };
        if !Self::valid_name(&self.name) {
            return tr("sound-name-error").to_owned();
        }
        let mut values = vec![("eq.preamp_db", Preamp, self.eq.preamp_db)];
        if let Some(chain) = self.chain {
            let compressor = chain.compressor;
            values.extend([
                ("chain.speed.tempo", Tempo, chain.speed.tempo),
                ("chain.speed.pitch_semitones", Pitch, chain.speed.pitch_semitones),
                ("chain.compressor.threshold_db", Threshold, compressor.threshold_db),
                ("chain.compressor.ratio", Ratio, compressor.ratio),
                ("chain.compressor.attack_ms", Attack, compressor.attack_ms),
                ("chain.compressor.release_ms", Release, compressor.release_ms),
                ("chain.compressor.makeup_db", Makeup, compressor.makeup_db),
            ]);
        }
        for (field, parameter, value) in values {
            if !parameter.accepts(value) {
                let (min, max) = parameter.range();
                return range(field, min, max);
            }
        }
        if let Some(chain) = self.chain
            && validate_speed(chain.speed, chain.linked).is_err()
        {
            let pitch = PlaybackSpeed::linked(chain.speed.tempo).pitch_semitones;
            return format!("{} chain.speed.pitch_semitones = {pitch}", tr("sound-linked-info"));
        }
        let min = if self.mode == EqMode::Graphic { 3 } else { 1 };
        if !(min..=super::MAX_BANDS).contains(&self.eq.bands.len()) {
            return range("eq.bands", min as f32, super::MAX_BANDS as f32);
        }
        for (index, band) in self.eq.bands.iter().enumerate() {
            for (field, parameter, value) in
                [("frequency_hz", Frequency, band.frequency_hz), ("gain_db", Gain, band.gain_db), ("q", Q, band.q)]
            {
                if !parameter.accepts(value) {
                    let (min, max) = parameter.range();
                    return range(&format!("eq.bands[{index}].{field}"), min, max);
                }
            }
        }
        tr("sound-file-graphic").to_owned()
    }

    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

pub(super) fn preset_text(text: &str) -> Result<&str, &'static str> {
    if text.len() > MAX_PRESET_BYTES {
        return Err(tr("sound-file-too-large"));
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
            eq.preamp_db =
                eq.dsp(true, Compressor::default(), false).prepare(48_000).expect("built-in EQ").auto_preamp_db();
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
