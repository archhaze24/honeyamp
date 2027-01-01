//! Numeric sound settings use absolute values, including signed gains and semitone offsets.

use honeyamp_audio::PlaybackSpeed;
use honeyamp_audio::dsp::{FilterKind, MAX_BANDS, MIN_GRAPHIC_BANDS};
use honeyamp_i18n::tr;
use std::fmt;

use super::{ArgSpec, Switch, args};
use crate::sound::{EqMode, PresetScope, SoundSettings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundPage {
    Equalizer,
    Dynamics,
    Speed,
    Info,
}

/// Ranges apply equally to dragging, exact value entry and command arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parameter {
    Preamp,
    Gain,
    Frequency,
    Q,
    Threshold,
    Ratio,
    Attack,
    Release,
    Makeup,
    Tempo,
    Pitch,
    Rate,
}

impl Parameter {
    pub fn range(self) -> (f32, f32) {
        use Parameter::*;
        match self {
            Preamp => (-18., 6.),
            Gain | Makeup | Pitch => (-12., 12.),
            Frequency => (20., 20000.),
            Q => (0.1, 12.),
            Threshold => (-48., 0.),
            Ratio => (1., 20.),
            Attack => (0.1, 200.),
            Release => (10., 2000.),
            Rate | Tempo => (0.5, 2.),
        }
    }

    pub fn key(self) -> &'static str {
        use Parameter::*;
        match self {
            Preamp => "preamp",
            Gain => "gain",
            Frequency => "freq",
            Q => "q",
            Threshold => "threshold",
            Ratio => "ratio",
            Attack => "attack",
            Release => "release",
            Makeup => "makeup",
            Tempo => "tempo",
            Pitch => "pitch",
            Rate => "rate",
        }
    }

    pub fn page(self) -> SoundPage {
        use Parameter::*;
        match self {
            Preamp | Gain | Frequency | Q => SoundPage::Equalizer,
            Threshold | Ratio | Attack | Release | Makeup => SoundPage::Dynamics,
            Tempo | Pitch | Rate => SoundPage::Speed,
        }
    }

    pub fn value(self, settings: &SoundSettings, band: usize) -> f32 {
        use Parameter::*;
        let eq = settings.eq();
        let band = &eq.bands[band.min(eq.bands.len() - 1)];
        let compressor = settings.compressor;
        match self {
            Preamp => eq.preamp_db,
            Gain => band.gain_db,
            Frequency => band.frequency_hz,
            Q => band.q,
            Threshold => compressor.threshold_db,
            Ratio => compressor.ratio,
            Attack => compressor.attack_ms,
            Release => compressor.release_ms,
            Makeup => compressor.makeup_db,
            Rate | Tempo => settings.speed.tempo,
            Pitch => settings.speed.pitch_semitones,
        }
    }

    pub(crate) fn accepts(self, value: f32) -> bool {
        let (min, max) = self.range();
        (min..=max).contains(&value)
    }

    pub fn set(self, value: f32) -> Option<SoundCommand> {
        self.accepts(value).then(|| SoundCommand::Set(self, Amount(value.to_bits())))
    }

    fn apply(self, value: f32, settings: &mut SoundSettings, band: usize) -> Result<(), &'static str> {
        use Parameter::*;
        let (min, max) = self.range();
        if !(min..=max).contains(&value) {
            return Err("Value outside the control's range");
        }
        match self {
            Preamp => {
                settings.eq_mut().auto_preamp = false;
                settings.eq_mut().preamp_db = value;
            }
            Gain | Frequency | Q => {
                if self != Gain && settings.mode != EqMode::Parametric {
                    return Err(tr("sound-need-parametric"));
                }
                let selected = settings.eq_mut().bands.get_mut(band).ok_or_else(|| tr("sound-no-band"))?;
                match self {
                    Gain if !selected.kind.uses_gain() => return Err(tr("sound-no-gain")),
                    Gain => selected.gain_db = value,
                    Frequency => selected.frequency_hz = value,
                    _ => selected.q = value,
                }
                settings.eq_enabled = true;
            }
            Threshold => settings.compressor.threshold_db = value,
            Ratio => settings.compressor.ratio = value,
            Attack => settings.compressor.attack_ms = value,
            Release => settings.compressor.release_ms = value,
            Makeup => settings.compressor.makeup_db = value,
            Rate => {
                settings.linked = true;
                settings.speed = PlaybackSpeed::linked(value);
            }
            Tempo => {
                settings.linked = false;
                settings.speed.tempo = value;
            }
            Pitch => {
                settings.linked = false;
                settings.speed.pitch_semitones = value;
            }
        }
        Ok(())
    }
}

/// A finite number validated by the parameter at construction. Preserve exact values when rebinding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Amount(u32);

impl Amount {
    pub fn get(self) -> f32 {
        f32::from_bits(self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundCommand {
    Open(SoundPage),
    AutoEq,
    Eq(bool),
    Graphic(Option<usize>),
    Parametric,
    Select(usize),
    Band(bool),
    Add(Option<Amount>),
    Remove,
    Filter(FilterKind),
    AutoPreamp,
    Flatten,
    Undo,
    Redo,
    Compressor(bool),
    Mono(Switch),
    Nightcore,
    Daycore,
    Set(Parameter, Amount),
    Link(bool),
    Remember(bool),
    ResetSpeed,
    Preset(String),
    Save(PresetScope, String),
    Import,
    Export(PresetScope),
    Assign(bool),
}

fn toggle(value: &str) -> Option<bool> {
    match value {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}
fn state(enabled: bool) -> &'static str {
    if enabled { "on" } else { "off" }
}

pub const FILTERS: [(FilterKind, &str); 6] = [
    (FilterKind::Peak, "bell"),
    (FilterKind::LowShelf, "low shelf"),
    (FilterKind::HighShelf, "high shelf"),
    (FilterKind::LowCut, "low cut"),
    (FilterKind::HighCut, "high cut"),
    (FilterKind::Notch, "notch"),
];

/// The second argument depends on the action. The palette and parser share its usage.
pub(super) fn setting(name: &str, action: &str) -> Option<&'static ArgSpec> {
    Some(match (name, action) {
        ("eq", "assign") | ("dsp", "mono") | ("speed", "link" | "remember") => {
            &ArgSpec { name: "switch", forms: "on|off", optional: false }
        }
        ("eq" | "dsp", "save") | ("eq", "preset") => &ArgSpec { name: "name", forms: "NAME", optional: true },
        ("eq", "graphic") => &ArgSpec { name: "bands", forms: "3-32", optional: true },
        ("eq", "band") => &ArgSpec { name: "bands", forms: "on|off|1-32", optional: false },
        ("eq", "add") => &ArgSpec { name: "frequency", forms: "20-20000", optional: true },
        ("eq", "filter") => {
            &ArgSpec { name: "filter", forms: "bell|low shelf|high shelf|low cut|high cut|notch", optional: false }
        }
        ("eq", "preamp") => &ArgSpec { name: "preamp", forms: "auto|-18..6", optional: false },
        ("eq", "gain") => &ArgSpec { name: "gain", forms: "-12..12", optional: false },
        ("compressor", "makeup") => &ArgSpec { name: "makeup", forms: "-12..12", optional: false },
        ("eq", "freq") => &ArgSpec { name: "frequency", forms: "20-20000", optional: false },
        ("eq", "q") => &ArgSpec { name: "Q", forms: "0.1-12", optional: false },
        ("compressor", "threshold") => &ArgSpec { name: "threshold", forms: "-48..0", optional: false },
        ("compressor", "ratio") => &ArgSpec { name: "ratio", forms: "1-20", optional: false },
        ("compressor", "attack") => &ArgSpec { name: "attack", forms: "0.1-200", optional: false },
        ("compressor", "release") => &ArgSpec { name: "release", forms: "10-2000", optional: false },
        _ => return None,
    })
}

/// Horizontal distance on the plot is the log of a frequency ratio. Prefer
/// an interior gap on a tie so the first new point isn't against the edge.
fn free_frequency(settings: &SoundSettings) -> f32 {
    let (low, high) = Parameter::Frequency.range();
    let mut edges = vec![low, high];
    edges.extend(settings.parametric.bands.iter().map(|b| b.frequency_hz));
    edges.sort_unstable_by(f32::total_cmp);
    let mut widest = (low, low);
    for pair in edges.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let ratio = b / a;
        let best = widest.1 / widest.0;
        if ratio > best || (ratio == best && widest.0 == low && b < high) {
            widest = (a, b);
        }
    }
    (widest.0 * widest.1).sqrt().round()
}

impl SoundCommand {
    pub fn name(&self) -> &'static str {
        use SoundCommand::*;
        match self {
            Open(SoundPage::Equalizer) => "eq",
            Open(SoundPage::Speed) | Link(_) | Remember(_) | ResetSpeed | Nightcore | Daycore => "speed",
            Open(SoundPage::Info) | Save(PresetScope::Chain, _) | Export(PresetScope::Chain) => "dsp",
            Mono(_) => "mono",
            Open(SoundPage::Dynamics) | Compressor(_) => "compressor",
            Set(parameter, _) => match parameter.page() {
                SoundPage::Speed => parameter.key(),
                SoundPage::Dynamics => "compressor",
                _ => "eq",
            },
            _ => "eq",
        }
    }

    pub fn parse(name: &str, text: &str) -> Option<Self> {
        use Parameter::*;
        use SoundCommand::*;
        let text = text.trim();
        let (verb, arg) = text.split_once(char::is_whitespace).map_or((text, ""), |(v, a)| (v, a.trim()));
        // Match the numeric fields in Sound without changing commas in preset names.
        let number = |s: &str| s.replace(',', ".").parse::<f32>().ok();
        let numeric = |p: Parameter, s: &str| p.set(number(s)?);
        let scope = if name == "eq" { PresetScope::Eq } else { PresetScope::Chain };
        if matches!(name, "eq" | "dsp") {
            if verb == "save" && (arg.is_empty() || crate::sound::Preset::valid_name(arg)) {
                return Some(Save(scope, arg.to_string()));
            }
            if text == "export" {
                return Some(Export(scope));
            }
        }
        Some(match (name, text) {
            ("eq", "") | ("dsp", "" | "equalizer") => Open(SoundPage::Equalizer),
            ("dsp", "info") => Open(SoundPage::Info),
            ("compressor", "") | ("dsp", "dynamics") => Open(SoundPage::Dynamics),
            ("dsp", "speed") | ("speed", "") => Open(SoundPage::Speed),
            ("speed", "reset") => ResetSpeed,
            ("speed", "nightcore") => Nightcore,
            ("speed", "daycore") => Daycore,
            ("mono", "") => Mono(Switch::Toggle),
            ("mono", _) => Mono(args::choice(args::SWITCHES, text)?),
            ("dsp", _) if verb == "mono" => Mono(if toggle(arg)? { Switch::On } else { Switch::Off }),
            ("speed", _) if verb == "link" => Link(toggle(arg)?),
            ("speed", _) if verb == "remember" => Remember(toggle(arg)?),
            ("rate", _) => numeric(Rate, text)?,
            ("tempo", _) => numeric(Tempo, text)?,
            ("pitch", _) => numeric(Pitch, text)?,
            ("compressor", "on" | "off") => Compressor(toggle(text)?),
            ("compressor", _) => {
                numeric([Threshold, Ratio, Attack, Release, Makeup].into_iter().find(|p| p.key() == verb)?, arg)?
            }
            ("eq", "autoeq") => AutoEq,
            ("eq", "on" | "off") => Eq(toggle(text)?),
            ("eq", "graphic") => Graphic(None),
            ("eq", "parametric") => Parametric,
            ("eq", "reset") => Flatten,
            ("eq", "undo") => Undo,
            ("eq", "redo") => Redo,
            ("eq", "remove") => Remove,
            ("eq", "import") => Import,
            ("eq", "add") => Add(None),
            ("eq", _) => match verb {
                "preamp" if arg == "auto" => AutoPreamp,
                "graphic" => Graphic(Some(arg.parse().ok().filter(|n| (MIN_GRAPHIC_BANDS..=MAX_BANDS).contains(n))?)),
                "band" if toggle(arg).is_some() => Band(toggle(arg)?),
                "band" => Select(arg.parse::<usize>().ok().filter(|n| (1..=MAX_BANDS).contains(n))? - 1),
                "add" => Add(Some(Amount(number(arg).filter(|hz| (20.0..=20000.0).contains(hz))?.to_bits()))),
                "filter" if arg == "peak" => Filter(FilterKind::Peak),
                "filter" => Filter(FILTERS.into_iter().find(|(_, key)| *key == arg)?.0),
                "preset" if arg.is_empty() || crate::sound::Preset::valid_name(arg) => Preset(arg.to_string()),
                "assign" => Assign(toggle(arg)?),
                _ => numeric([Gain, Q, Frequency, Preamp].into_iter().find(|p| p.key() == verb)?, arg)?,
            },
            _ => return None,
        })
    }

    /// Apply to a working copy. The caller publishes it only after validation succeeds.
    pub fn edit(&self, settings: &mut SoundSettings, selected: &mut usize) -> Result<(), &'static str> {
        use SoundCommand::*;
        let parametric = settings.mode == EqMode::Parametric;
        match *self {
            Eq(on) => settings.eq_enabled = on,
            Graphic(count) => {
                if let Some(count) = count {
                    settings.resize_graphic(count)?;
                }
                settings.mode = EqMode::Graphic;
            }
            Parametric => settings.mode = EqMode::Parametric,
            Select(i) => {
                if i >= SoundSettings::eq(settings).bands.len() {
                    return Err(tr("sound-no-band"));
                }
                *selected = i;
            }
            Band(enabled) => {
                settings.eq_mut().bands.get_mut(*selected).ok_or_else(|| tr("sound-no-band"))?.enabled = enabled
            }
            Add(freq) => {
                settings.add_band(honeyamp_audio::dsp::Band {
                    frequency_hz: freq.map_or_else(|| free_frequency(settings), Amount::get),
                    ..Default::default()
                })?;
                settings.mode = EqMode::Parametric;
                *selected = settings.parametric.bands.len() - 1;
            }
            Remove if parametric => settings.remove_band(*selected)?,
            Filter(kind) if parametric => {
                settings.eq_mut().bands.get_mut(*selected).ok_or_else(|| tr("sound-no-band"))?.kind = kind;
                settings.eq_enabled = true;
            }
            Remove | Filter(_) => return Err(tr("sound-need-parametric")),
            AutoPreamp => settings.eq_mut().auto_preamp = true,
            Flatten => settings.flatten(),
            Compressor(on) => settings.compressor.enabled = on,
            Mono(switch) => settings.mono = switch.apply(settings.mono),
            Set(p, amount) => p.apply(amount.get(), settings, *selected)?,
            Link(on) => {
                settings.linked = on;
                if on {
                    settings.speed = PlaybackSpeed::linked(settings.speed.tempo);
                }
            }
            Remember(on) => settings.remember_speed = on,
            ResetSpeed => settings.reset_speed(),
            _ => return Err("This command needs the Sound window"),
        }
        *selected = (*selected).min(SoundSettings::eq(settings).bands.len() - 1);
        settings.validate()
    }

    pub(super) fn write_args(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use SoundCommand::*;
        match self {
            Open(SoundPage::Info) => f.write_str(" info"),
            Open(_) | Mono(Switch::Toggle) => Ok(()),
            AutoEq => f.write_str(" autoeq"),
            Eq(on) | Compressor(on) => write!(f, " {}", state(*on)),
            Graphic(None) => f.write_str(" graphic"),
            Graphic(Some(n)) => write!(f, " graphic {n}"),
            Parametric => f.write_str(" parametric"),
            Select(i) => write!(f, " band {}", i + 1),
            Band(on) => write!(f, " band {}", state(*on)),
            Add(None) => f.write_str(" add"),
            Add(Some(x)) => write!(f, " add {}", x.get()),
            Remove => f.write_str(" remove"),
            Filter(kind) => write!(f, " filter {}", FILTERS.iter().find(|(k, _)| k == kind).expect("known filter").1),
            AutoPreamp => f.write_str(" preamp auto"),
            Flatten => f.write_str(" reset"),
            Undo => f.write_str(" undo"),
            Redo => f.write_str(" redo"),
            Set(p, v) if p.page() == SoundPage::Speed => write!(f, " {}", v.get()),
            Set(p, v) => write!(f, " {} {}", p.key(), v.get()),
            Link(on) => write!(f, " link {}", state(*on)),
            Remember(on) => write!(f, " remember {}", state(*on)),
            ResetSpeed => f.write_str(" reset"),
            Mono(switch) => write!(f, " {}", args::switch_name(*switch)),
            Nightcore => f.write_str(" nightcore"),
            Daycore => f.write_str(" daycore"),
            Preset(name) | Save(_, name) => {
                f.write_str(if matches!(self, Preset(_)) { " preset" } else { " save" })?;
                if !name.is_empty() {
                    write!(f, " {name}")?;
                }
                Ok(())
            }
            Import => f.write_str(" import"),
            Export(_) => f.write_str(" export"),
            Assign(on) => write!(f, " assign {}", state(*on)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, ParseError, parse, suggest};

    #[test]
    fn new_points_split_the_widest_log_gap_without_moving_existing_bands() {
        let mut settings = SoundSettings::default();
        let mut selected = 0;
        for expected in [500., 2000., 40.] {
            let previous = settings.parametric.bands.clone();
            SoundCommand::Add(None).edit(&mut settings, &mut selected).unwrap();
            assert_eq!(selected, previous.len());
            assert_eq!(&settings.parametric.bands[..selected], &previous);
            assert_eq!(settings.parametric.bands[selected].frequency_hz, expected);
        }
        let Command::Sound(explicit) = parse("eq add 300").unwrap() else { panic!() };
        for _ in 0..2 {
            explicit.edit(&mut settings, &mut selected).unwrap();
            assert_eq!(settings.parametric.bands[selected].frequency_hz, 300.);
        }
        settings.parametric.bands.reverse();
        while settings.parametric.bands.len() < MAX_BANDS {
            SoundCommand::Add(None).edit(&mut settings, &mut selected).unwrap();
            let bands = &settings.parametric.bands;
            assert!(bands[..selected].iter().all(|b| b.frequency_hz != bands[selected].frequency_hz));
        }
        assert!(SoundCommand::Add(None).edit(&mut settings, &mut selected).is_err());
    }

    #[test]
    fn sound_commands_round_trip() {
        for text in [
            "dsp",
            "eq",
            "dsp equalizer",
            "dsp speed",
            "dsp dynamics",
            "dsp info",
            "mono",
            "mono on",
            "mono off",
            "mono toggle",
            "dsp mono on",
            "dsp mono off",
            "speed nightcore",
            "speed daycore",
            "eq preset",
            "eq preset My headphones",
            "eq preamp auto",
            "eq preamp -6.5",
            "eq off",
            "eq graphic",
            "eq graphic 31",
            "eq parametric",
            "eq add",
            "eq add 300",
            "eq band 2",
            "eq band off",
            "eq filter low shelf",
            "eq freq 880.5",
            "eq q 1.25",
            "eq gain -2",
            "eq remove",
            "eq reset",
            "eq undo",
            "eq redo",
            "eq save",
            "eq save Warm sound",
            "dsp save Night",
            "eq assign on",
            "eq import",
            "eq export",
            "dsp export",
            "compressor",
            "compressor on",
            "compressor attack 0.1",
            "compressor threshold -18",
            "compressor ratio 4",
            "compressor release 500",
            "compressor makeup 4",
            "tempo 2",
            "pitch +3",
            "rate 1.25",
            "speed link off",
            "speed remember on",
            "speed reset",
        ] {
            let cmd = parse(text).unwrap_or_else(|_| panic!("cannot read {text}"));
            assert!(matches!(cmd, Command::Sound(_)));
            assert_eq!(parse(&cmd.to_string()).unwrap(), cmd, "{text}");
        }
        for text in [
            "tempo 0",
            "pitch NaN",
            "rate inf",
            "rate 2.1",
            "eq q 0",
            "eq freq 18",
            "eq band 0",
            "eq band 33",
            "eq graphic 10.1",
            "eq preamp -19",
            "eq gain -14",
            "compressor ratio 21",
            "speed reset now",
            "dsp export path",
            "mono yes",
            "mono on off",
            "dsp mono",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn keymap_and_hotkeys_resolve_the_same_sound_commands_as_the_palette() {
        use crate::config::Config;
        use crate::keymap::{Context, KeyMatch};

        let config = Config::from_toml(
            r#"
            [keymap.global]
            "<leader>e" = "eq preset My headphones"
            [hotkeys]
            "<F8>" = "rate 1.25"
            "#,
        )
        .unwrap()
        .config;
        let keys = config.keymap.resolve("<leader>e").unwrap();
        let preset = parse("eq preset My headphones").unwrap();
        assert_eq!(config.keymap.lookup(Context::Grid, keys.strokes()), KeyMatch::Command(&preset));
        assert_eq!(preset.label(), "eq preset My headphones");
        assert_eq!(config.hotkeys.get(&"<F8>".parse().unwrap()), Some(&parse("rate 1.25").unwrap()));
        assert!(Config::from_toml("[keymap.global]\nX = 'eq band 0'").is_err());
    }

    #[test]
    fn preset_names_accept_the_same_length_as_the_library() {
        let name = "音".repeat(128);
        for action in ["eq save", "dsp save", "eq preset"] {
            assert!(parse(&format!("{action} {name}")).is_ok());
            assert!(parse(&format!("{action} {name}x")).is_err());
            assert!(parse(&format!("{action} one\ntwo")).is_err());
        }
    }

    #[test]
    fn filter_names_and_decimal_commas_match_the_sound_window() {
        for (input, canonical) in [
            ("eq filter peak", "eq filter bell"),
            ("eq gain +2,5", "eq gain 2.5"),
            ("eq add 300,25", "eq add 300.25"),
            ("eq freq 880,5", "eq freq 880.5"),
            ("eq q 1,25", "eq q 1.25"),
            ("compressor attack 0,1", "compressor attack 0.1"),
            ("tempo 1,5", "tempo 1.5"),
            ("pitch -2,5", "pitch -2.5"),
            ("eq preset Rock, live", "eq preset Rock, live"),
            ("dsp save Rock, live", "dsp save Rock, live"),
        ] {
            let cmd = parse(input).unwrap();
            assert_eq!(cmd.to_string(), canonical);
            assert_eq!(parse(canonical), Ok(cmd));
        }
        for text in ["eq q 1,1,1", "eq gain 1.2,3", "eq add NaN", "eq band 2,0", "eq graphic 5,0"] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn errors_identify_the_missing_setting_or_rejected_value() {
        for (text, expected) in [
            ("rate", "rate <0.5-2>"),
            ("eq gain", "eq gain <-12..12>"),
            ("speed remember", "speed remember <on|off>"),
            ("compressor attack", "compressor attack <0.1-200>"),
        ] {
            assert!(matches!(parse(text), Err(ParseError::MissingArgument { usage, .. }) if usage == expected));
        }
        for (text, bad, forms) in [
            ("tempo inf", "inf", "0.5-2"),
            ("pitch -13", "-13", "-12..12"),
            ("eq preamp 7", "7", "auto|-18..6"),
            ("speed link yes", "yes", "on|off"),
            ("compressor ratio 21", "21", "1-20"),
        ] {
            assert!(matches!(
                parse(text),
                Err(ParseError::InvalidArgument { value, expected, .. }) if value == bad && expected == forms
            ));
        }
        for text in ["pitch 1 extra", "dsp info extra", "eq band 2 extra", "speed reset extra"] {
            assert!(matches!(parse(text), Err(ParseError::UnexpectedArgument { extra, .. }) if extra == "extra"));
        }
    }

    #[test]
    fn completion_offers_values_for_the_selected_action() {
        for (input, line) in [
            ("eq gai", "eq gain "),
            ("eq preamp au", "eq preamp auto"),
            ("eq preset My headphones", "eq preset My headphones"),
            ("compressor thr", "compressor threshold "),
            ("speed link of", "speed link off"),
            ("dsp dy", "dsp dynamics"),
        ] {
            assert_eq!(suggest(input, &[])[0].line, line);
        }
        assert_eq!(suggest("eq gain -2", &[])[0].usage, "eq gain <-12..12>");
        assert_eq!(suggest("eq gai", &[])[0].usage, "eq gain <-12..12>");
        let filters = suggest("eq filter ", &[]);
        assert_eq!(filters.len(), FILTERS.len());
        for (choice, (kind, _)) in filters.iter().zip(FILTERS) {
            assert_eq!(parse(&choice.line), Ok(Command::Sound(SoundCommand::Filter(kind))));
        }
        assert_eq!(suggest("speed reset ", &[])[0].line, "speed reset");
    }

    #[test]
    fn only_auto_adjusts_the_preamp_after_a_boost_and_reset_returns_to_manual() {
        let mut settings = SoundSettings::default();
        let mut band = 0;
        for mode in ["parametric", "graphic 12"] {
            let mut edit = |args: &str| {
                SoundCommand::parse("eq", args).unwrap().edit(&mut settings, &mut band).unwrap();
                settings.update_preamp(48_000).unwrap();
                (settings.eq().auto_preamp, settings.eq().preamp_db)
            };
            assert_eq!(edit(mode), (false, 0.));
            assert_eq!(edit("gain 4"), (false, 0.));
            assert_eq!(edit("preamp auto"), (true, -4.));
            assert_eq!(edit("reset"), (false, 0.));
            assert_eq!(edit("gain 6"), (false, 0.));
        }
    }

    #[test]
    fn linked_rate_and_independent_controls_do_not_reset_the_equalizer() {
        let mut settings = SoundSettings::default();
        let mut band = 0;
        for text in ["eq gain 4", "rate 1.25", "pitch -3", "tempo 1.5"] {
            let (name, args) = text.split_once(' ').unwrap();
            SoundCommand::parse(name, args).unwrap().edit(&mut settings, &mut band).unwrap();
        }
        assert_eq!(settings.speed, PlaybackSpeed { tempo: 1.5, pitch_semitones: -3. });
        assert!(!settings.linked);
        SoundCommand::ResetSpeed.edit(&mut settings, &mut band).unwrap();
        assert_eq!(settings.speed, PlaybackSpeed::default());
        assert_eq!(settings.eq().bands[0].gain_db, 4.);
        assert!(settings.eq_enabled);
    }
}
