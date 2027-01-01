//! Values beside Sound commands reflect the same selected band and output as the editor.
use std::cell::OnceCell;

use gpui::App;
use honeyamp_core::{
    command::sound::{Parameter, SoundCommand},
    sound::EqMode,
};
use honeyamp_i18n::tr;

use super::{Session, Sound, pages};

/// An EQ action changes a setting. Only the bare command opens the editor.
pub(crate) fn describe_eq(action: &str) -> &'static str {
    match action {
        "band" => tr("sound-bands"),
        "add" => tr("sound-add-band"),
        "remove" => tr("sound-remove-band"),
        "freq" => tr("sound-frequency"),
        "q" => "Q",
        "autoeq" => "AutoEq",
        "preset" => tr("sound-presets"),
        "assign" => tr("sound-assign"),
        "on" | "off" => tr("sound-equalizer"),
        _ => honeyamp_i18n::lookup(&format!("sound-{action}")).unwrap_or_default(),
    }
}

pub(crate) struct Values<'a> {
    session: &'a Session,
    preset: OnceCell<Option<String>>,
}

impl<'a> Values<'a> {
    pub(crate) fn new(cx: &'a App) -> Option<Self> {
        let session = &cx.try_global::<Sound>()?.session;
        Some(Self { session, preset: OnceCell::new() })
    }

    pub(crate) fn state(&self, line: &str) -> Option<String> {
        use Parameter::*;
        let line = line.trim();
        let (name, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        if !matches!(name, "eq" | "compressor" | "mono" | "speed" | "dsp" | "tempo" | "pitch" | "rate") {
            return None;
        }
        let s = &self.session.now.settings;
        let selected = self.session.now.selected;
        let eq = s.eq();
        let band = eq.bands.get(selected)?;
        let parametric = s.mode == EqMode::Parametric;
        let args = args.trim_start();
        let (action, value) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let value = value.trim_start();
        let check = |yes: bool| yes.then(|| "✓".to_owned());
        let toggle = |option: &str, on| match option {
            "" => Some(tr(if on { "card-on" } else { "card-off" }).to_owned()),
            "on" => check(on),
            "off" => check(!on),
            _ => None,
        };
        let parameter = match (name, action) {
            ("eq", "" | "on" | "off") => return toggle(action, s.eq_enabled),
            ("eq", "graphic") => return check(!parametric),
            ("eq", "parametric") => return check(parametric),
            ("eq", "band") => {
                return match value {
                    "" => Some(format!("{} / {}", selected + 1, eq.bands.len())),
                    "on" | "off" => toggle(value, band.enabled),
                    _ => check(value.parse::<usize>().ok()? == selected + 1),
                };
            }
            ("eq", "assign") if self.session.output.is_some() => return toggle(value, self.session.assigned()),
            ("eq", "filter") if parametric => {
                if value.is_empty() {
                    return Some(pages::kind(band.kind).to_owned());
                }
                return check(SoundCommand::parse(name, args) == Some(SoundCommand::Filter(band.kind)));
            }
            ("eq", "preset") => {
                let current = self.preset.get_or_init(|| self.session.current()).as_ref()?;
                return if value.is_empty() { Some(current.clone()) } else { check(value == current) };
            }
            ("eq", "preamp") if value == "auto" => return check(eq.auto_preamp),
            ("eq", "preamp") => Preamp,
            ("eq", "gain") if band.kind.uses_gain() => Gain,
            ("eq", "freq") if parametric => Frequency,
            ("eq", "q") if parametric => Q,
            ("mono", _) => return toggle(action, s.mono),
            ("dsp", "mono") => return toggle(value, s.mono),
            ("compressor", "" | "on" | "off") => return toggle(action, s.compressor.enabled),
            ("compressor", "threshold") => Threshold,
            ("compressor", "ratio") => Ratio,
            ("compressor", "attack") => Attack,
            ("compressor", "release") => Release,
            ("compressor", "makeup") => Makeup,
            ("speed", "link") => return toggle(value, s.linked),
            ("speed", "remember") => return toggle(value, s.remember_speed),
            ("speed", "nightcore") => return check(s.linked && s.speed.tempo == 1.25),
            ("speed", "daycore") => return check(s.linked && s.speed.tempo == 0.8),
            ("tempo", _) | ("speed", "") => Tempo,
            ("pitch", _) => Pitch,
            ("rate", _) if s.linked => Rate,
            _ => return None,
        };
        let number = pages::value(parameter, parameter.value(s, selected));
        let unit = pages::unit(parameter);
        Some(if unit.is_empty() { number } else { format!("{number} {unit}") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::sound::SoundLibrary;

    #[test]
    fn current_values_and_checks_follow_the_selected_band() {
        let mut session = Session::new(SoundLibrary::default());
        for command in ["band 2", "gain 3.5", "filter bell"] {
            session.command(&SoundCommand::parse("eq", command).unwrap()).unwrap();
        }
        let values = Values { session: &session, preset: OnceCell::new() };
        for (line, expected) in [
            ("eq band ", "2 / 5"),
            ("eq band 2", "✓"),
            ("eq gain ", "+3.5 dB"),
            ("eq gain -1", "+3.5 dB"),
            ("eq filter bell", "✓"),
            ("eq filter peak", "✓"),
            ("eq parametric", "✓"),
            ("mono", tr("card-off")),
            ("mono off", "✓"),
            ("dsp mono off", "✓"),
            ("compressor off", "✓"),
        ] {
            assert_eq!(values.state(line).as_deref(), Some(expected), "{line}");
        }
        for line in [
            "eq band 3",
            "eq graphic",
            "eq filter notch",
            "eq assign off",
            "mono on",
            "dsp mono on",
            "speed nope",
            "next",
        ] {
            assert_eq!(values.state(line), None, "{line}");
        }
    }
}
