//! Equalization, compression and mono mixing at the output sample rate.
//!
//! Prepare a [plan](DspSettings::prepare) off the audio thread. The [processor](Processor) can
//! switch plans while it plays. It leaves peaks above full scale to the output's limiter.

mod biquad;
mod processor;

#[cfg(test)]
mod tests;

pub(crate) use processor::FilterHistory;
pub use processor::Processor;

use crate::loudness::{db_to_linear, linear_to_db};
use biquad::Biquad;
use processor::Dynamics;

/// Smallest graphic layout, with low, middle and high frequency sliders.
pub const MIN_GRAPHIC_BANDS: usize = 3;

/// Maximum number of bands in either equalizer.
pub const MAX_BANDS: usize = 32;

/// The shape of one equalizer band.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    /// Boost or cut around the center frequency.
    #[default]
    Peak,
    /// Boost or cut frequencies below the center.
    LowShelf,
    /// Boost or cut frequencies above the center.
    HighShelf,
    /// High pass filter.
    LowCut,
    /// Low pass filter.
    HighCut,
    /// Reject the center frequency.
    Notch,
}

impl FilterKind {
    /// Whether the gain control affects this filter.
    pub fn uses_gain(self) -> bool {
        matches!(self, Self::Peak | Self::LowShelf | Self::HighShelf)
    }
}

/// One parametric filter or a slider in the graphic equalizer.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Band {
    /// A disabled band retains its settings.
    pub enabled: bool,
    /// Filter shape.
    pub kind: FilterKind,
    /// Center or cutoff in Hz, 20 to 20000.
    pub frequency_hz: f32,
    /// Gain for peak and shelf filters, -12 to 12 dB.
    pub gain_db: f32,
    /// Quality factor, 0.1 to 12. Higher Q narrows a peak or notch and increases resonance.
    pub q: f32,
}

impl Default for Band {
    fn default() -> Self {
        Self { enabled: true, kind: FilterKind::Peak, frequency_hz: 1000.0, gain_db: 0.0, q: 1.0 }
    }
}

/// Flat graphic equalizer with 3 to 32 sliders. Ten sliders use the usual octave centers.
pub fn graphic_bands(count: usize) -> Vec<Band> {
    const OCTAVES: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
    let count = count.clamp(MIN_GRAPHIC_BANDS, MAX_BANDS);
    let q = (count as f32 / 8.0).max(0.5);
    (0..count)
        .map(|index| {
            let frequency_hz = if count == OCTAVES.len() {
                OCTAVES[index]
            } else {
                let position = index as f32 / (count - 1) as f32;
                (25.0 * 640.0_f32.powf(position)).round()
            };
            Band { frequency_hz, q, ..Band::default() }
        })
        .collect()
}

/// Resample graphic slider gains on a logarithmic frequency scale. The input must be in
/// ascending frequency order. Disabled sliders contribute zero gain.
pub fn resize_graphic(bands: &[Band], count: usize) -> Vec<Band> {
    let count = count.clamp(MIN_GRAPHIC_BANDS, MAX_BANDS);
    if count == bands.len() {
        return bands.to_vec();
    }
    let mut resized = graphic_bands(count);
    let gain = |band: &Band| if band.enabled { f64::from(band.gain_db) } else { 0.0 };
    for band in &mut resized {
        let index = bands.partition_point(|old| old.frequency_hz < band.frequency_hz);
        band.gain_db = match (bands[..index].last(), bands.get(index)) {
            (Some(a), Some(b)) => {
                let low = f64::from(a.frequency_hz).ln();
                let t = (f64::from(band.frequency_hz).ln() - low) / (f64::from(b.frequency_hz).ln() - low);
                (1.0 - t) * gain(a) + t * gain(b)
            }
            (Some(old), None) | (None, Some(old)) => gain(old),
            (None, None) => 0.0,
        } as f32;
    }
    resized
}

/// Both channels share the gain reduction set by the louder channel.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compressor {
    /// Independent of the EQ switch.
    pub enabled: bool,
    /// Level above which the compressor reduces gain, -48 to 0 dBFS.
    pub threshold_db: f32,
    /// Input change per dB of output change above the threshold, 1 to 20.
    pub ratio: f32,
    /// Time constant for applying gain reduction, 0.1 to 200 ms.
    pub attack_ms: f32,
    /// Time constant for restoring gain, 10 to 2000 ms.
    pub release_ms: f32,
    /// Gain after compression, -12 to 12 dB.
    pub makeup_db: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self { enabled: false, threshold_db: -18.0, ratio: 3.0, attack_ms: 12.0, release_ms: 160.0, makeup_db: 0.0 }
    }
}

/// One output's filters. Automatic preamp follows the device's actual sample rate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DspProfile {
    /// EQ, manual preamp, compression and mono mixing.
    pub settings: DspSettings,
    /// Recalculate the preamp at the output rate when the EQ is active.
    pub auto_preamp: bool,
}

/// A complete set of output assignments. The audio engine selects one before opening
/// each renderer, including when a device changes while its successor starts playing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DspProfiles {
    /// Used when no identifier is available or no profile is assigned.
    pub fallback: DspProfile,
    /// Assignments keyed by the exact local identifier reported by the output.
    pub outputs: std::collections::BTreeMap<String, DspProfile>,
}

impl DspProfiles {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.fallback.settings.validate()?;
        for (id, profile) in &self.outputs {
            if id.trim().is_empty() {
                return Err("Missing audio output identifier");
            }
            profile.settings.validate()?;
        }
        Ok(())
    }

    /// Build the response for an output without consulting the user interface.
    pub fn prepare(&self, device: Option<&str>, sample_rate: u32) -> Result<DspPlan, &'static str> {
        let profile = device.and_then(|id| self.outputs.get(id)).unwrap_or(&self.fallback);
        let mut plan = profile.settings.prepare(sample_rate)?;
        if profile.auto_preamp && profile.settings.eq_enabled {
            plan.preamp = db_to_linear(f64::from(plan.auto_preamp_db()));
        }
        Ok(plan)
    }
}

/// Output processing settings. All effects default to bypass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DspSettings {
    /// Bypass both the EQ bands and preamp when false.
    pub eq_enabled: bool,
    /// Gain for every track, including tracks without loudness tags, -18 to 6 dB.
    pub preamp_db: f32,
    /// Filters in processing order. An empty list allows the preamp to work alone.
    pub bands: Vec<Band>,
    /// Compressor after the equalizer and preamp.
    pub compressor: Compressor,
    /// Send the average of the left and right channels to both channels after compression.
    pub mono: bool,
}

impl DspSettings {
    /// Check all values, including those of disabled controls.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.bands.len() > MAX_BANDS {
            return Err("The equalizer supports up to 32 bands");
        }
        if !(-18.0..=6.0).contains(&self.preamp_db) {
            return Err("EQ preamp must be between -18 and 6 dB");
        }
        for band in &self.bands {
            if !(20.0..=20000.0).contains(&band.frequency_hz) {
                return Err("Band frequency must be between 20 and 20000 Hz");
            }
            if !(-12.0..=12.0).contains(&band.gain_db) {
                return Err("Band gain must be between -12 and 12 dB");
            }
            if !(0.1..=12.0).contains(&band.q) {
                return Err("Band Q must be between 0.1 and 12");
            }
        }
        let compressor = self.compressor;
        if !(-48.0..=0.0).contains(&compressor.threshold_db) {
            return Err("Compressor threshold must be between -48 and 0 dBFS");
        }
        if !(1.0..=20.0).contains(&compressor.ratio) {
            return Err("Compressor ratio must be between 1 and 20");
        }
        if !(0.1..=200.0).contains(&compressor.attack_ms) {
            return Err("Compressor attack must be between 0.1 and 200 ms");
        }
        if !(10.0..=2000.0).contains(&compressor.release_ms) {
            return Err("Compressor release must be between 10 and 2000 ms");
        }
        if !(-12.0..=12.0).contains(&compressor.makeup_db) {
            return Err("Compressor makeup gain must be between -12 and 12 dB");
        }
        Ok(())
    }

    /// Calculate coefficients for a positive output rate up to 768 kHz. Bands at or above half the rate
    /// are skipped. Prepare again for each new output rate to restore any such bands.
    pub fn prepare(&self, sample_rate: u32) -> Result<DspPlan, &'static str> {
        self.validate()?;
        if !(1..=768_000).contains(&sample_rate) {
            return Err("Unsupported DSP sample rate");
        }
        let mut plan = DspPlan::bypass(sample_rate);
        if self.eq_enabled {
            plan.preamp = db_to_linear(f64::from(self.preamp_db));
            for band in &self.bands {
                if band.enabled
                    && band.frequency_hz < sample_rate as f32 * 0.5
                    && (!band.kind.uses_gain() || band.gain_db != 0.0)
                {
                    plan.filters[plan.count] = Biquad::new(*band, sample_rate);
                    plan.count += 1;
                }
            }
        }
        let compressor = self.compressor;
        if compressor.enabled && (compressor.ratio != 1.0 || compressor.makeup_db != 0.0) {
            plan.dynamics = Some(Dynamics::new(compressor, sample_rate));
        }
        plan.mono = self.mono;
        Ok(plan)
    }
}

/// Prepared coefficients for one output. This value owns no heap memory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DspPlan {
    sample_rate: u32,
    preamp: f64,
    filters: [Biquad; MAX_BANDS],
    count: usize,
    dynamics: Option<Dynamics>,
    mono: bool,
}

impl DspPlan {
    /// An exact pass through, also available when the output rate is unknown.
    pub fn bypass(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            preamp: 1.0,
            filters: [Biquad::default(); MAX_BANDS],
            count: 0,
            dynamics: None,
            mono: false,
        }
    }

    /// Output rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// True if this plan leaves all samples untouched.
    pub fn is_bypassed(&self) -> bool {
        self.count == 0 && self.preamp == 1.0 && self.dynamics.is_none() && !self.mono
    }

    fn filters(&self) -> &[Biquad] {
        &self.filters[..self.count]
    }

    fn filter_db(&self, hz: f64) -> f64 {
        let angle = std::f64::consts::TAU * hz / f64::from(self.sample_rate);
        let (sin, cos) = angle.sin_cos();
        self.filters().iter().map(|filter| filter.response_db(sin, cos)).sum()
    }

    /// Equalizer response including preamp, before compression. The graph stops at half the
    /// output rate and bottoms out at -180 dB even for an exact zero at a notch.
    pub fn response_db(&self, hz: f32) -> f32 {
        if self.sample_rate == 0 || !hz.is_finite() {
            return 0.0;
        }
        let hz = f64::from(hz).clamp(0.0, f64::from(self.sample_rate) * 0.5);
        (linear_to_db(self.preamp) + self.filter_db(hz)).max(-180.0) as f32
    }

    /// Estimate the preamp needed to offset the highest boost of the enabled bands, rounded
    /// down to a tenth of a dB within the preamp range. Peaks can still reach the output limiter.
    pub fn auto_preamp_db(&self) -> f32 {
        if self.count == 0 {
            return 0.0;
        }
        // The bilinear transform squeezes resonances near Nyquist. Search in the original
        // filter frequency scale so those peaks get the same resolution as peaks near DC.
        let rate = f64::from(self.sample_rate);
        let scale = rate / std::f64::consts::PI;
        let response = |x: f64| self.filter_db(x.exp().atan() * scale);
        let mut lowest = f64::INFINITY;
        let mut highest = f64::NEG_INFINITY;
        let mut peak = self.filter_db(0.0).max(self.filter_db(rate * 0.5));
        for filter in self.filters() {
            let center = (f64::from(filter.frequency_hz) / scale).tan().ln();
            lowest = lowest.min(center - 2.0);
            highest = highest.max(center + 2.0);
        }
        let mut step = (highest - lowest) / 1024.0;
        let mut best = lowest;
        for i in 0..=1024 {
            let x = lowest + step * f64::from(i);
            let db = response(x);
            if db > peak {
                peak = db;
                best = x;
            }
        }
        // Refine the strongest sampled peak before rounding to the next tenth.
        for _ in 0..10 {
            step *= 0.5;
            for x in [best - step, best + step] {
                let db = response(x);
                if db > peak {
                    peak = db;
                    best = x;
                }
            }
        }
        if peak < 1e-6 { 0.0 } else { -(peak as f32 * 10.0).ceil().min(180.0) / 10.0 }
    }
}
