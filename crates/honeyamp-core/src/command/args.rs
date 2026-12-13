//! Reading and writing command arguments: times, seconds, volume levels and names.

use std::fmt;

use super::{Area, Change, Command, Direction, LineStep, LyricsVisual, Panel, Switch, Vertical, Zoom};

/// The largest number of whole seconds accepted anywhere (a bit over 31 years), which keeps
/// every millisecond value far from overflowing.
const MAX_SECONDS: i64 = 999_999_999;

/// Match the manifest grammar without depending on the plugin runtime.
pub(super) fn plugin_identifier(name: &str) -> Option<String> {
    let valid = (1..=96).contains(&name.len())
        && name.split('.').all(|segment| {
            segment.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && segment.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        });
    valid.then(|| name.to_string())
}

/// A sign or `=` in front of a number.
enum Mode {
    Absolute,
    Plus,
    Minus,
}

fn split_mode(text: &str) -> (Mode, &str) {
    if let Some(rest) = text.strip_prefix('+') {
        (Mode::Plus, rest)
    } else if let Some(rest) = text.strip_prefix('-') {
        (Mode::Minus, rest)
    } else if let Some(rest) = text.strip_prefix('=') {
        (Mode::Absolute, rest)
    } else {
        (Mode::Absolute, text)
    }
}

/// Unsigned seconds with an optional fraction (`12`, `0.5`, `1.250`), in milliseconds.
/// Digits beyond milliseconds are dropped.
fn unsigned_seconds(text: &str) -> Option<i64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(whole) || !all_digits(fraction) || whole.len() > 9 {
        return None;
    }
    let whole: i64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let mut millis = 0;
    for (i, digit) in fraction.bytes().take(3).enumerate() {
        millis += i64::from(digit - b'0') * [100, 10, 1][i];
    }
    Some(whole * 1000 + millis)
}

/// A seek position: `[+|-|=]` and seconds (`90`, `12.5`) or a clock time (`1:30`,
/// `1:02:03.5`), in milliseconds.
pub(super) fn seek(text: &str) -> Option<Change> {
    let (mode, rest) = split_mode(text);
    let parts: Vec<&str> = rest.split(':').collect();
    let millis = match parts.as_slice() {
        [seconds] => unsigned_seconds(seconds)?,
        [higher @ .., seconds] if higher.len() <= 2 => {
            let seconds = unsigned_seconds(seconds)?;
            if seconds >= 60_000 {
                return None;
            }
            let mut total: i64 = 0;
            for (i, part) in higher.iter().enumerate() {
                if part.is_empty() || part.len() > 6 || !part.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let value: i64 = part.parse().ok()?;
                // Minutes below hours are at most 59.
                if i > 0 && value >= 60 {
                    return None;
                }
                total = total * 60 + value;
            }
            if total > MAX_SECONDS / 60 {
                return None;
            }
            total * 60_000 + seconds
        }
        _ => return None,
    };
    Some(match mode {
        Mode::Absolute => Change::To(millis),
        Mode::Plus => Change::By(millis),
        Mode::Minus => Change::By(-millis),
    })
}

/// A volume in percent: `0`-`100` to set it, `+N` or `-N` to change it.
pub(super) fn volume(text: &str) -> Option<Change> {
    let (mode, rest) = split_mode(text);
    if rest.is_empty() || rest.len() > 3 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i64 = rest.parse().ok()?;
    if value > 100 {
        return None;
    }
    Some(match mode {
        Mode::Absolute => Change::To(value),
        Mode::Plus => Change::By(value),
        Mode::Minus => Change::By(-value),
    })
}

/// The largest output delay correction a command takes, in milliseconds: as far as the
/// fixed delay of the config goes.
const MAX_DELAY_MS: i64 = 2000;

/// An output delay correction in milliseconds: `+20` and `-20` change it, `40` and
/// `=-30` set it, `reset` sets it to zero.
pub(super) fn delay(text: &str) -> Option<Change> {
    if text.eq_ignore_ascii_case("reset") {
        return Some(Change::To(0));
    }
    let (mode, rest) = split_mode(text);
    let (negative, rest) = match (&mode, rest.strip_prefix('-')) {
        (Mode::Absolute, Some(rest)) if text.starts_with('=') => (true, rest),
        _ => (false, rest),
    };
    if rest.is_empty() || rest.len() > 4 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i64 = rest.parse().ok()?;
    if value > MAX_DELAY_MS {
        return None;
    }
    Some(match mode {
        Mode::Absolute if negative => Change::To(-value),
        Mode::Absolute => Change::To(value),
        Mode::Plus => Change::By(value),
        Mode::Minus => Change::By(-value),
    })
}

/// Writes a [`Change`] of the output delay correction the way [`delay`] reads it.
pub(super) struct DelayText(pub Change);

impl fmt::Display for DelayText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Change::To(value) if value < 0 => write!(f, "={value}"),
            Change::To(value) => write!(f, "{value}"),
            Change::By(step) if step < 0 => write!(f, "{step}"),
            Change::By(step) => write!(f, "+{step}"),
        }
    }
}

/// Seconds with an optional fraction and sign, in milliseconds: `+0.5` and `-1` change
/// the value, `2` and `=-0.25` set it.
pub(super) fn seconds(text: &str) -> Option<Change> {
    let (mode, rest) = split_mode(text);
    let change = match mode {
        Mode::Plus => Change::By(unsigned_seconds(rest)?),
        Mode::Minus => Change::By(-unsigned_seconds(rest)?),
        Mode::Absolute => match rest.strip_prefix('-') {
            Some(negative) => Change::To(-unsigned_seconds(negative)?),
            None => Change::To(unsigned_seconds(rest.strip_prefix('+').unwrap_or(rest))?),
        },
    };
    Some(change)
}

/// Writes milliseconds as seconds with the fraction only as long as needed: `90`, `0.5`,
/// `1.25`.
fn write_seconds(f: &mut fmt::Formatter<'_>, millis: u64) -> fmt::Result {
    let (whole, fraction) = (millis / 1000, millis % 1000);
    if fraction == 0 {
        return write!(f, "{whole}");
    }
    let digits = format!("{fraction:03}");
    write!(f, "{whole}.{}", digits.trim_end_matches('0'))
}

fn write_signed_seconds(f: &mut fmt::Formatter<'_>, millis: i64) -> fmt::Result {
    f.write_str(if millis < 0 { "-" } else { "+" })?;
    write_seconds(f, millis.unsigned_abs())
}

/// Writes a seek [`Change`] the way [`seek`] reads it.
pub(super) struct SeekText(pub Change);

impl fmt::Display for SeekText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Change::By(millis) => write_signed_seconds(f, millis),
            Change::To(millis) => {
                if millis < 0 {
                    // Not a position; written so that it fails to parse rather than lie.
                    return write!(f, "={millis}");
                }
                let millis = millis.unsigned_abs();
                let total_seconds = millis / 1000;
                let (hours, minutes) = (total_seconds / 3600, total_seconds / 60 % 60);
                let rest = millis - (hours * 3600 + minutes * 60) * 1000;
                if hours > 0 {
                    write!(f, "{hours}:{minutes:02}:")?;
                } else if minutes > 0 {
                    write!(f, "{minutes}:")?;
                } else {
                    return write_seconds(f, rest);
                }
                if rest < 10_000 {
                    f.write_str("0")?;
                }
                write_seconds(f, rest)
            }
        }
    }
}

/// Writes a volume [`Change`] the way [`volume`] reads it.
pub(super) struct VolumeText(pub Change);

impl fmt::Display for VolumeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Change::To(value) => write!(f, "{value}"),
            Change::By(step) if step < 0 => write!(f, "{step}"),
            Change::By(step) => write!(f, "+{step}"),
        }
    }
}

/// Writes a [`Change`] in milliseconds as seconds, the way [`seconds`] reads it.
pub(super) struct SecondsText(pub Change);

impl fmt::Display for SecondsText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Change::By(millis) => write_signed_seconds(f, millis),
            Change::To(millis) if millis < 0 => {
                f.write_str("=")?;
                write_signed_seconds(f, millis)
            }
            Change::To(millis) => write_seconds(f, millis.unsigned_abs()),
        }
    }
}

/// The names of a choice argument and the values they stand for.
pub(super) type Choices<T> = &'static [(&'static str, T)];

pub(super) const DIRECTIONS: Choices<Direction> =
    &[("left", Direction::Left), ("down", Direction::Down), ("up", Direction::Up), ("right", Direction::Right)];
pub(super) const VERTICALS: Choices<Vertical> = &[("up", Vertical::Up), ("down", Vertical::Down)];
pub(super) const LINE_STEPS: Choices<LineStep> =
    &[("next", LineStep::Next), ("previous", LineStep::Previous), ("prev", LineStep::Previous)];
pub(super) const PANELS: Choices<Panel> = &[("left", Panel::Left), ("right", Panel::Right)];
pub(super) const AREAS: Choices<Area> = &[("grid", Area::Grid), ("queue", Area::Queue), ("lyrics", Area::Lyrics)];
pub(super) const ZOOMS: Choices<Zoom> = &[("in", Zoom::In), ("out", Zoom::Out), ("reset", Zoom::Reset)];
pub(super) const SWITCHES: Choices<Switch> = &[("on", Switch::On), ("off", Switch::Off), ("toggle", Switch::Toggle)];

pub(super) fn switch_name(switch: Switch) -> &'static str {
    name_of(SWITCHES, switch)
}

/// The word for "the next one" of a cycling argument.
pub(super) const NEXT: &str = "next";

/// What `focus` moves the focus to: an area (`grid`, `queue`, `lyrics`) or a side panel
/// (`left`, `right`).
pub(super) fn focus(name: &str) -> Option<Command> {
    choice(AREAS, name).map(Command::Focus).or_else(|| choice(PANELS, name).map(Command::FocusPanel))
}

/// A visualization of the full-screen lyrics by name, or `next` (`Some(None)`).
pub(super) fn lyrics_visual(name: &str) -> Option<Option<LyricsVisual>> {
    if name.eq_ignore_ascii_case(NEXT) { Some(None) } else { LyricsVisual::from_name(name).map(Some) }
}

/// The value of `name` among `choices`, ignoring case.
pub(super) fn choice<T: Copy>(choices: Choices<T>, name: &str) -> Option<T> {
    choices.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|&(_, value)| value)
}

fn name_of<T: Copy + PartialEq>(choices: Choices<T>, value: T) -> &'static str {
    choices.iter().find(|(_, v)| *v == value).map_or("", |&(name, _)| name)
}

pub(super) fn direction_name(direction: Direction) -> &'static str {
    name_of(DIRECTIONS, direction)
}

pub(super) fn vertical_name(vertical: Vertical) -> &'static str {
    name_of(VERTICALS, vertical)
}

pub(super) fn line_step_name(step: LineStep) -> &'static str {
    name_of(LINE_STEPS, step)
}

pub(super) fn panel_name(panel: Panel) -> &'static str {
    name_of(PANELS, panel)
}

pub(super) fn area_name(area: Area) -> &'static str {
    name_of(AREAS, area)
}

pub(super) fn zoom_name(zoom: Zoom) -> &'static str {
    name_of(ZOOMS, zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_positions() {
        assert_eq!(seek("+10"), Some(Change::By(10_000)));
        assert_eq!(seek("-5"), Some(Change::By(-5_000)));
        assert_eq!(seek("90"), Some(Change::To(90_000)));
        assert_eq!(seek("1:30"), Some(Change::To(90_000)));
        assert_eq!(seek("+1:30"), Some(Change::By(90_000)));
        assert_eq!(seek("1:02:03.5"), Some(Change::To(3_723_500)));
        assert_eq!(seek("0.25"), Some(Change::To(250)));
        assert_eq!(seek(".5"), Some(Change::To(500)));
        assert_eq!(seek("1.23456"), Some(Change::To(1_234)));
        assert_eq!(seek("=15"), Some(Change::To(15_000)));
        for bad in ["", "+", "abc", "1:60", "1:75:00", "1::30", ":30", "1:2:3:4", "1e3", "1.2.3", "- 5", "9999999999"] {
            assert_eq!(seek(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn volume_levels() {
        assert_eq!(volume("50"), Some(Change::To(50)));
        assert_eq!(volume("+5"), Some(Change::By(5)));
        assert_eq!(volume("-5"), Some(Change::By(-5)));
        assert_eq!(volume("100"), Some(Change::To(100)));
        for bad in ["101", "-101", "1.5", "", "loud", "+"] {
            assert_eq!(volume(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn signed_seconds() {
        assert_eq!(seconds("+0.5"), Some(Change::By(500)));
        assert_eq!(seconds("-1.25"), Some(Change::By(-1_250)));
        assert_eq!(seconds("0"), Some(Change::To(0)));
        assert_eq!(seconds("=-0.3"), Some(Change::To(-300)));
        assert_eq!(seconds("=+2"), Some(Change::To(2_000)));
        for bad in ["", "+", "x", "1:30", "--1"] {
            assert_eq!(seconds(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn text_forms_read_back() {
        for change in [
            Change::By(10_000),
            Change::By(-500),
            Change::To(0),
            Change::To(90_000),
            Change::To(3_723_500),
            Change::To(5_250),
        ] {
            let text = SeekText(change).to_string();
            assert_eq!(seek(&text), Some(change), "{text}");
        }
        assert_eq!(SeekText(Change::To(90_000)).to_string(), "1:30");
        assert_eq!(SeekText(Change::To(3_605_000)).to_string(), "1:00:05");
        assert_eq!(SeekText(Change::To(65_500)).to_string(), "1:05.5");
        for change in [Change::By(500), Change::By(-1_250), Change::To(0), Change::To(-300), Change::To(1_500)] {
            let text = SecondsText(change).to_string();
            assert_eq!(seconds(&text), Some(change), "{text}");
        }
        for change in [Change::To(0), Change::To(100), Change::By(5), Change::By(-5)] {
            assert_eq!(volume(&VolumeText(change).to_string()), Some(change));
        }
    }
}
