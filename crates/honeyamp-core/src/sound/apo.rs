//! Equalizer APO's stereo Preamp and Filter commands. Reject commands we cannot
//! reproduce rather than importing only part of a profile.

use honeyamp_i18n::tr;
use std::fmt::Write;
use std::str::SplitWhitespace;

use super::preset::preset_text;
use super::{Band, EqBank, EqMode, FilterKind, MAX_BANDS, Preset};
use crate::command::sound::Parameter;

fn line_error(line: usize, key: &'static str) -> String {
    honeyamp_i18n::format("sound-apo-line", &[("line", line.to_string().into()), ("reason", tr(key).into())])
}

impl Preset {
    pub fn from_apo(name: impl Into<String>, text: &str) -> Result<Self, String> {
        let mut bands = Vec::new();
        let mut preamp_db = 0.0;
        let mut last_preamp = None;
        for (index, line) in preset_text(text)?.lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let error = |key| line_error(index + 1, key);
            let line = line.to_ascii_lowercase().replace(',', ".");
            let (command, args) = line.split_once(':').ok_or_else(|| error("sound-apo-command"))?;
            let mut command = command.split_whitespace();
            let mut args = args.split_whitespace();
            match (command.next(), command.next(), command.next()) {
                (Some("preamp"), None, None) => {
                    let gain = quantity(&mut args, "db").map_err(error)?;
                    // APO adds all preamps for the selected channels.
                    preamp_db += gain;
                    last_preamp = Some(index + 1);
                }
                (Some("filter"), number, None) if number.is_none_or(|n| n.bytes().all(|b| b.is_ascii_digit())) => {
                    if args.clone().eq(["off", "none"]) {
                        continue;
                    }
                    if bands.len() == MAX_BANDS {
                        return Err(error("sound-apo-count"));
                    }
                    bands.push(filter(&mut args).map_err(error)?);
                }
                _ => return Err(error("sound-apo-command")),
            }
            if args.next().is_some() {
                return Err(error("sound-apo-extra"));
            }
        }
        if let Some(line) = last_preamp
            && !Parameter::Preamp.accepts(preamp_db)
        {
            return Err(line_error(line, "sound-apo-preamp"));
        }
        if bands.is_empty() {
            if last_preamp.is_none() {
                return Err(tr("sound-apo-none").into());
            }
            // Keep a flat band available for editing a preamp-only preset.
            bands.push(Band::default());
        }
        let eq = EqBank { bands, preamp_db, auto_preamp: false };
        let preset = Self { name: name.into(), mode: EqMode::Parametric, eq, chain: None };
        preset.validate()?;
        Ok(preset)
    }

    /// Export the current preamp value and each biquad, including disabled filters.
    /// APO's GraphicEQ interpolates a curve, so use peak filters for sliders too.
    pub fn to_apo(&self) -> Result<String, String> {
        self.validate()?;
        if self.chain.is_some() {
            return Err(tr("sound-file-all-effects").into());
        }
        let mut text = format!("Preamp: {} dB\n", self.eq.preamp_db);
        for (index, band) in self.eq.bands.iter().enumerate() {
            let state = if band.enabled { "ON" } else { "OFF" };
            let kind = match band.kind {
                FilterKind::Peak => "PK",
                FilterKind::LowShelf => "LSC",
                FilterKind::HighShelf => "HSC",
                FilterKind::LowCut => "HPQ",
                FilterKind::HighCut => "LPQ",
                FilterKind::Notch => "NO",
            };
            let mut frequency = band.frequency_hz.to_string();
            if thousands_separator(&frequency) {
                frequency.push('0');
            }
            write!(text, "Filter {}: {state} {kind} Fc {frequency} Hz", index + 1).unwrap();
            if band.kind.uses_gain() {
                write!(text, " Gain {} dB", band.gain_db).unwrap();
            }
            writeln!(text, " Q {}", band.q).unwrap();
        }
        Ok(text)
    }
}

fn number(value: &str) -> Result<f32, &'static str> {
    value.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or("sound-apo-value")
}

// Equalizer APO reads "1.250 Hz" as 1250 Hz in Room EQ Wizard exports.
fn thousands_separator(value: &str) -> bool {
    value.split_once('.').is_some_and(|(whole, digits)| {
        !whole.is_empty() && digits.len() == 3 && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn quantity(args: &mut SplitWhitespace<'_>, unit: &str) -> Result<f32, &'static str> {
    let value = args.next().ok_or("sound-apo-value")?;
    let value = if let Some(value) = value.strip_suffix(unit) {
        value
    } else if args.next() == Some(unit) {
        value
    } else {
        return Err("sound-apo-unit");
    };
    let scale = if unit == "hz" && thousands_separator(value) { 1000.0 } else { 1.0 };
    Ok(number(value)? * scale)
}

fn filter(args: &mut SplitWhitespace<'_>) -> Result<Band, &'static str> {
    use FilterKind::*;
    let enabled = match args.next() {
        Some("on") => true,
        Some("off") => false,
        _ => return Err("sound-apo-state"),
    };
    let code = args.next().ok_or("sound-apo-type")?;
    let kind = match code {
        "pk" | "peq" | "modal" => Peak,
        "ls" | "lsc" => LowShelf,
        "hs" | "hsc" => HighShelf,
        "hp" | "hpq" => LowCut,
        "lp" | "lpq" => HighCut,
        "no" => Notch,
        _ => return Err("sound-apo-type"),
    };
    let shelf = matches!(kind, LowShelf | HighShelf);
    let slope = if shelf && args.clone().next() != Some("fc") { Some(quantity(args, "db")?) } else { None };
    if args.next() != Some("fc") {
        return Err("sound-apo-frequency");
    }
    let mut frequency_hz = quantity(args, "hz")?;
    let gain_db = if kind.uses_gain() {
        if args.next() != Some("gain") {
            return Err("sound-apo-gain");
        }
        quantity(args, "db")?
    } else {
        0.0
    };
    if !Parameter::Gain.accepts(gain_db) {
        return Err("sound-apo-gain");
    }
    let q = match args.next() {
        Some("q") if slope.is_none() => Some(number(args.next().ok_or("sound-apo-q")?)?),
        None => None,
        _ => return Err("sound-apo-q"),
    };
    let q = match kind {
        Peak => q.ok_or("sound-apo-q")?,
        Notch => q.ok_or("sound-apo-notch")?,
        LowCut | HighCut => q.unwrap_or(std::f32::consts::FRAC_1_SQRT_2),
        LowShelf | HighShelf => {
            let corner = !code.ends_with('c') && (slope.is_some() || q.is_some());
            shelf_q(&mut frequency_hz, gain_db, kind, corner, q, slope)?
        }
    };
    if !Parameter::Q.accepts(q) {
        return Err("sound-apo-q");
    }
    if !Parameter::Frequency.accepts(frequency_hz) {
        return Err("sound-apo-frequency");
    }
    Ok(Band { enabled, kind, frequency_hz, gain_db, q })
}

/// Convert APO shelf slope to biquad Q. LS and HS with an explicit width
/// specify the corner, whereas LSC and HSC always specify the center.
fn shelf_q(
    frequency_hz: &mut f32,
    gain_db: f32,
    kind: FilterKind,
    corner: bool,
    q: Option<f32>,
    slope: Option<f32>,
) -> Result<f32, &'static str> {
    let amplitude = 10_f32.powf(gain_db / 40.0);
    let scale = amplitude + amplitude.recip();
    let (q, inverse_slope) = if let Some(q) = q {
        (q, 1.0 + ((q * q).recip() - 2.0) / scale)
    } else {
        let slope = slope.unwrap_or(10.8);
        if !(0.0 < slope && slope <= 12.0) {
            return Err("sound-apo-slope");
        }
        let inverse_slope = 12.0 / slope;
        ((2.0 + scale * (inverse_slope - 1.0)).sqrt().recip(), inverse_slope)
    };
    if corner {
        let direction = if kind == FilterKind::LowShelf { 1.0 } else { -1.0 };
        *frequency_hz *= 10_f32.powf(direction * gain_db.abs() * inverse_slope / 80.0);
    }
    Ok(q)
}
