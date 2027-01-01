//! Sound controls and portable presets. Each equalizer keeps its own bands and preamp.

mod apo;
pub mod autoeq;
mod library;
pub use library::SoundLibrary;
mod preset;
#[cfg(test)]
mod tests;

use honeyamp_audio::PlaybackSpeed;
use honeyamp_audio::dsp::{
    Band, Compressor, DspSettings, FilterKind, MAX_BANDS, MIN_GRAPHIC_BANDS, graphic_bands, resize_graphic,
};
use serde::{Deserialize, Serialize};

pub use preset::{Chain, MAX_PRESET_BYTES, Preset, PresetScope, built_in_presets};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqMode {
    Graphic,
    #[default]
    Parametric,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EqBank {
    pub bands: Vec<Band>,
    /// The manual setting or the most recent estimate for the output rate.
    pub preamp_db: f32,
    pub auto_preamp: bool,
}

impl EqBank {
    fn new(bands: Vec<Band>) -> Self {
        Self { bands, preamp_db: 0.0, auto_preamp: false }
    }

    fn default_parametric() -> Self {
        let bands = [80.0, 250.0, 1000.0, 4000.0, 10000.0]
            .into_iter()
            .map(|frequency_hz| Band { frequency_hz, ..Band::default() })
            .collect();
        Self::new(bands)
    }

    fn dsp(&self, eq_enabled: bool, compressor: Compressor, mono: bool) -> DspSettings {
        DspSettings { eq_enabled, preamp_db: self.preamp_db, bands: self.bands.clone(), compressor, mono }
    }

    fn validate(&self, mode: EqMode, compressor: Compressor) -> Result<(), &'static str> {
        let count = self.bands.len();
        match mode {
            EqMode::Graphic => {
                if !(MIN_GRAPHIC_BANDS..=MAX_BANDS).contains(&count) {
                    return Err("Graphic EQ needs 3 to 32 bands");
                }
                for (band, slider) in self.bands.iter().zip(graphic_bands(count)) {
                    if band.kind != FilterKind::Peak || band.frequency_hz != slider.frequency_hz || band.q != slider.q {
                        return Err("Graphic EQ uses fixed frequencies, filter types and Q values");
                    }
                }
            }
            EqMode::Parametric if !(1..=MAX_BANDS).contains(&count) => {
                return Err("Parametric EQ needs 1 to 32 bands");
            }
            EqMode::Parametric => {}
        }
        self.dsp(true, compressor, false).validate()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoundSettings {
    /// Prefer the chosen name when several presets match the same sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset_name: Option<String>,
    pub eq_enabled: bool,
    pub mode: EqMode,
    pub graphic: EqBank,
    pub parametric: EqBank,
    pub compressor: Compressor,
    pub mono: bool,
    pub speed: PlaybackSpeed,
    pub linked: bool,
    pub remember_speed: bool,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            preset_name: None,
            eq_enabled: false,
            mode: EqMode::default(),
            graphic: EqBank::new(graphic_bands(10)),
            parametric: EqBank::default_parametric(),
            compressor: Compressor::default(),
            mono: false,
            speed: PlaybackSpeed::default(),
            linked: false,
            remember_speed: false,
        }
    }
}

impl SoundSettings {
    pub fn eq(&self) -> &EqBank {
        match self.mode {
            EqMode::Graphic => &self.graphic,
            EqMode::Parametric => &self.parametric,
        }
    }

    pub fn eq_mut(&mut self) -> &mut EqBank {
        match self.mode {
            EqMode::Graphic => &mut self.graphic,
            EqMode::Parametric => &mut self.parametric,
        }
    }

    pub fn dsp(&self) -> DspSettings {
        self.eq().dsp(self.eq_enabled, self.compressor, self.mono)
    }

    /// Check both equalizers so a later mode switch cannot activate invalid filters.
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_speed(self.speed, self.linked)?;
        self.graphic.validate(EqMode::Graphic, self.compressor)?;
        self.parametric.validate(EqMode::Parametric, self.compressor)
    }

    /// Refresh the active bank after editing or switching outputs, even while bypassed.
    pub fn update_preamp(&mut self, sample_rate: u32) -> Result<(), &'static str> {
        if SoundSettings::eq(self).auto_preamp {
            let plan = SoundSettings::eq(self).dsp(true, self.compressor, self.mono).prepare(sample_rate)?;
            self.eq_mut().preamp_db = plan.auto_preamp_db();
        }
        Ok(())
    }

    /// Resample the graphic sliders without changing the selected equalizer.
    pub fn resize_graphic(&mut self, count: usize) -> Result<(), &'static str> {
        if !(MIN_GRAPHIC_BANDS..=MAX_BANDS).contains(&count) {
            return Err("Graphic EQ needs 3 to 32 bands");
        }
        self.graphic.bands = resize_graphic(&self.graphic.bands, count);
        Ok(())
    }

    /// Append a parametric filter without changing the selected equalizer.
    pub fn add_band(&mut self, band: Band) -> Result<(), &'static str> {
        if self.parametric.bands.len() >= MAX_BANDS {
            return Err(honeyamp_i18n::tr("sound-apo-count"));
        }
        DspSettings { bands: vec![band], ..DspSettings::default() }.validate()?;
        self.parametric.bands.push(band);
        Ok(())
    }

    /// Remove a parametric filter by its zero-based index.
    pub fn remove_band(&mut self, index: usize) -> Result<(), &'static str> {
        if index >= self.parametric.bands.len() {
            return Err(honeyamp_i18n::tr("sound-no-band"));
        }
        if self.parametric.bands.len() == 1 {
            return Err(honeyamp_i18n::tr("sound-last-band"));
        }
        self.parametric.bands.remove(index);
        Ok(())
    }

    /// Graphic EQ keeps its slider count. Resetting parametric EQ also restores
    /// the original filter types, frequencies, widths and number of points.
    pub fn flatten(&mut self) {
        match self.mode {
            EqMode::Graphic => self.graphic = EqBank::new(graphic_bands(self.graphic.bands.len())),
            EqMode::Parametric => self.parametric = EqBank::default_parametric(),
        }
    }

    pub fn reset_speed(&mut self) {
        self.speed = PlaybackSpeed::default();
        self.linked = false;
    }

    /// Keep tempo and pitch across tracks. Only reset them at the session boundary.
    pub fn for_restart(&self) -> Self {
        let mut settings = self.clone();
        if !self.remember_speed {
            settings.reset_speed();
        }
        settings
    }
}

fn validate_speed(speed: PlaybackSpeed, linked: bool) -> Result<(), &'static str> {
    speed.validate()?;
    // Computing the linked rate from a pitch and back can round by a few millionths.
    if linked && (speed.pitch_semitones - PlaybackSpeed::linked(speed.tempo).pitch_semitones).abs() > 0.0001 {
        return Err("Linked pitch must match the playback rate");
    }
    Ok(())
}
