//! The keys as the window shows them: the rows of the palette's keys mode (`?`) and the
//! which-key panel of a pending sequence, both made from the keymap in use, so that they
//! show the keys as they are bound.
//!
//! The keys mode lists the commands bound to keys, one row per command and context
//! ([`key_rows`]). With nothing typed it shows the commands run most from the palettes
//! (a few essentials until there are enough) and those of the place the keyboard is in.
//! What is typed finds commands two ways at once: as keys (typing `gp` finds the command
//! of `g p`, ranked first) and by what they do, with the fuzzy matching of the command
//! palette. A key pressed with Control, Alt or Command, or a key that types nothing (a
//! function key, Page Down), is not text: it finds the commands bound to it ([`ReadKey`]).

use std::ops::Range;
use std::time::SystemTime;

use super::grid_keys::{GridKeys, GridShortcut};
use gpui::SharedString;
use honeyamp_core::command::{self, Command, CommandUsage};
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_ui::which_key::NextKey;

/// A service can give two tabs the same title or use a title such as "1".
/// Keep the command intact for grouping, usage tracking and execution.
#[derive(Clone, Debug)]
pub(crate) struct ServiceKeys {
    pub map: Keymap,
    pub titles: std::collections::HashMap<String, String>,
    /// Keep the bound commands intact when a search result changes what they do.
    pub search_labels: Vec<(Command, SharedString)>,
}

impl From<Keymap> for ServiceKeys {
    fn from(map: Keymap) -> Self {
        Self { map, titles: Default::default(), search_labels: Vec::new() }
    }
}

impl ServiceKeys {
    pub(crate) fn search_label(&self, command: &Command) -> Option<&SharedString> {
        self.search_labels.iter().find(|(cmd, _)| cmd == command).map(|(_, label)| label)
    }
}

fn label(context: Context, command: &Command, service: Option<&ServiceKeys>) -> String {
    if context == Context::Search
        && let Some(label) = service.and_then(|keys| keys.search_label(command))
    {
        return label.to_string();
    }
    if context == Context::Filter && command == &Command::PlaySelection {
        return honeyamp_i18n::tr("key-play-filter-match").to_owned();
    }
    if command == &Command::Open && service.is_some() {
        return honeyamp_i18n::tr("ui-open").to_owned();
    }
    if let Command::View(name) = command
        && let Some(title) = service.and_then(|s| s.titles.get(name))
    {
        return honeyamp_i18n::format("key-view", &[("name", title.as_str().into())]);
    }
    command.label()
}

/// A key as the keymap reads it, and the same key read another way (another layout, or
/// Control for Command away from macOS).
pub(crate) type ReadKey = (KeyStroke, Option<KeyStroke>);

/// The most rows of commands run often that the keys mode shows before anything is
/// typed.
const MOST_USED: usize = 8;

/// What the keys mode shows first while the palettes have run fewer commands than
/// [`MOST_USED`]: the keys everyone needs.
const ESSENTIALS: [&str; 8] = [
    "play-pause",
    "next",
    "previous",
    "goto-playing",
    "filter",
    "command-palette",
    "toggle-lyrics-fullscreen",
    "shuffle",
];

/// Bindings and playback controls for the place that opened the guide.
#[derive(Clone, Copy, Default)]
pub(crate) struct KeyLayer<'a> {
    pub service: Option<&'a ServiceKeys>,
    pub grid: Option<GridKeys>,
    pub device: Option<crate::api::external::DeviceCommands>,
}

/// Grid edits are local to the window. They have no command line or usage score.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum KeyAction {
    Run(Command),
    Grid(GridShortcut),
}

impl KeyAction {
    pub(crate) fn command(&self) -> Option<&Command> {
        match self {
            Self::Run(command) => Some(command),
            Self::Grid(_) => None,
        }
    }

    pub(crate) fn line(&self) -> String {
        self.command().map(ToString::to_string).unwrap_or_default()
    }
}

/// An action bound to keys in one context, as a row of the keys mode.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyRow {
    pub action: KeyAction,
    /// What it does, in short words ([`Command::label`]).
    pub label: String,
    /// The context of the keys; [`Context::Global`] for those that work everywhere.
    pub context: Context,
    /// Every key sequence bound to it there.
    pub keys: Vec<Vec<KeyStroke>>,
    /// The sequences the keys typed or pressed found, by index.
    pub hits: Vec<usize>,
    /// The byte ranges of `label` that match what is typed.
    pub matches: Vec<Range<usize>>,
}

/// Every command bound to keys, one row per context it is bound in, in the order of
/// [`CONTEXTS`] and alphabetical within each.
fn all_rows(base: &Keymap, service: Option<&ServiceKeys>) -> Vec<KeyRow> {
    let keymap = service.map_or(base, |s| &s.map);
    let mut rows = Vec::new();
    for (context, _) in CONTEXTS {
        let mut found: Vec<KeyRow> = Vec::new();
        for (keys, bound) in keymap.bindings(context) {
            match found.iter_mut().find(|row| row.action.command() == Some(bound)) {
                Some(row) => row.keys.push(keys.strokes().to_vec()),
                None => found.push(KeyRow {
                    action: KeyAction::Run(bound.clone()),
                    label: capitalized(&label(context, bound, service)),
                    context,
                    keys: vec![keys.strokes().to_vec()],
                    hits: Vec::new(),
                    matches: Vec::new(),
                }),
            }
        }
        found.sort_by(|a, b| a.label.cmp(&b.label));
        rows.extend(found);
    }
    rows
}

/// A key handled before the keymap cannot also start a mapped sequence.
/// Keep other areas as reference rows, and keep unshadowed alternatives
/// such as `u` for queue undo while Ctrl+Z edits the playlist.
fn apply_grid(rows: &mut Vec<KeyRow>, map: &Keymap, context: Context, grid: GridKeys) {
    for row in rows.iter_mut().filter(|row| row.context == context || row.context == Context::Global) {
        row.keys.retain(|keys| grid.action(keys[0], map).is_none());
    }
    rows.retain(|row| !row.keys.is_empty());
    for (key, edit) in grid.bindings(map) {
        let action =
            if edit == GridShortcut::New { KeyAction::Run(Command::NewPlaylist) } else { KeyAction::Grid(edit) };
        match rows.iter_mut().find(|row| row.context == context && row.action == action) {
            Some(row) => row.keys.push(vec![key]),
            None => rows.push(KeyRow {
                action,
                label: edit.label().to_owned(),
                context,
                keys: vec![vec![key]],
                hits: Vec::new(),
                matches: Vec::new(),
            }),
        }
    }
}

/// Look up even shortcuts consumed by the palette or desktop without pressing them.
/// Use physical modifiers here, as on the key caps, regardless of the app modifier.
fn typed_chord(text: &str) -> Option<KeyStroke> {
    let mut rest = text.trim();
    let mut held = Modifiers::NONE;
    loop {
        let first = rest.chars().next()?;
        let (name, key) = match first {
            '⌃' | '⌘' | '⌥' | '⇧' => rest.split_at(first.len_utf8()),
            _ if rest == "+" => break,
            _ => match rest.split_once('+') {
                Some(parts) => parts,
                None => break,
            },
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "⌃" => held.ctrl = true,
            "cmd" | "command" | "super" | "⌘" => held.cmd = true,
            "alt" | "option" | "⌥" => held.alt = true,
            "shift" | "⇧" => held.shift = true,
            _ => return None,
        }
        rest = key.trim_start();
    }
    if held == Modifiers::NONE {
        return None;
    }
    Some(KeyStroke::new(held, cap_key(rest)?))
}

/// Names as printed on key caps. In a chord the modifier, not the case
/// of the key name, says whether Shift is down.
fn cap_key(name: &str) -> Option<Key> {
    Some(match name.to_lowercase().as_str() {
        "↑" => Key::Up,
        "↓" => Key::Down,
        "←" => Key::Left,
        "→" => Key::Right,
        "↩" => Key::Enter,
        "⇥" => Key::Tab,
        "⌫" => Key::Backspace,
        "⌦" => Key::Delete,
        "pgup" => Key::PageUp,
        "pgdn" => Key::PageDown,
        name => {
            let stroke = format!("<{name}>").parse::<KeyStroke>().ok()?;
            if stroke.modifiers != Modifiers::NONE {
                return None;
            }
            stroke.key
        }
    })
}

/// Accept the printed spelling ("Space j", "g p") as well as a binding
/// copied from config.toml. A leading literal space is itself a key.
fn displayed_strokes(keymap: &Keymap, text: &str) -> Option<Vec<KeyStroke>> {
    if text.starts_with(' ') {
        return None;
    }
    if text.contains('<')
        && let Ok(keys) = keymap.resolve(text)
    {
        return Some(keys.0);
    }
    text.split_whitespace()
        .map(|name| {
            if name.len() == 1 {
                return Some(KeyStroke::plain(Key::Char(name.chars().next()?)));
            }
            typed_chord(name).or_else(|| cap_key(name).map(KeyStroke::plain))
        })
        .collect::<Option<Vec<_>>>()
        .filter(|keys| !keys.is_empty())
}

/// The keys of `text` typed one by one: a capital as Shift and its letter, a space as
/// Space. `None` for text no key types alone.
fn text_strokes(text: &str) -> Option<Vec<KeyStroke>> {
    text.chars()
        .map(|c| match c {
            ' ' => Some(KeyStroke::plain(Key::Space)),
            c if c.is_control() => None,
            c => Some(KeyStroke::plain(Key::Char(c))),
        })
        .collect()
}

/// How much a command run often from the palettes is lifted among rows that match
/// alike: at most this many points, far less than between two kinds of match.
const USAGE_LIFT: f64 = 80.0;

/// The lift for a usage score: more with more use, never more than [`USAGE_LIFT`].
pub(crate) fn usage_lift(score: f64) -> u32 {
    (USAGE_LIFT * score / (score + 2.0)).round() as u32
}

/// The rows of the keys mode opened from `context`, for `text` typed or the key
/// `chord` pressed (which wins), best first. See the [module documentation](self).
pub(crate) fn key_rows(
    keymap: &Keymap,
    layer: KeyLayer<'_>,
    context: Context,
    text: &str,
    chord: Option<&ReadKey>,
    usage: &CommandUsage,
    now: SystemTime,
) -> Vec<KeyRow> {
    let mut rows = all_rows(keymap, layer.service);
    if let Some(keys) = layer.grid.filter(|_| layer.service.is_none()) {
        apply_grid(&mut rows, keymap, context, keys);
    }
    if let Some(device) = layer.device {
        for row in &mut rows {
            let Some(command) = row.action.command() else { continue };
            let name = match command {
                Command::Shuffle(None) if !device.shuffle => Some(honeyamp_i18n::tr("card-shuffle")),
                Command::Repeat(None) if !device.repeat => Some(honeyamp_i18n::tr("card-repeat")),
                Command::Shuffle(None) | Command::Repeat(None) | Command::Stop => device.description(command.name()),
                _ => None,
            };
            if let Some(name) = name {
                row.label = name.to_string();
            }
        }
    }
    // For an exact shortcut, the focused area outranks global keys and both
    // outrank other areas, even with the full usage bonus. Keep the smaller
    // locality bonus for word searches and unfinished sequences.
    let priority = |row: &KeyRow, exact: bool| {
        let scope = match row.context {
            c if c == context => {
                if exact {
                    200
                } else {
                    40
                }
            }
            Context::Global => {
                if exact {
                    100
                } else {
                    30
                }
            }
            _ => 0,
        };
        scope + row.action.command().map_or(0, |command| usage_lift(usage.line_score(&command.to_string(), now)))
    };
    let typed = typed_chord(text).map(|stroke| (stroke, None));
    if let Some((key, other)) = chord.or(typed.as_ref()) {
        let mut found: Vec<(u32, KeyRow)> = rows
            .into_iter()
            .filter_map(|mut row| {
                row.hits = (0..row.keys.len())
                    .filter(|index| {
                        let first = row.keys[*index].first();
                        first == Some(key) || (other.is_some() && first == other.as_ref())
                    })
                    .collect();
                let exact = row.hits.iter().any(|&i| row.keys[i].len() == 1);
                (!row.hits.is_empty()).then(|| (u32::from(exact) * 1000 + priority(&row, exact), row))
            })
            .collect();
        found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        return found.into_iter().map(|(_, row)| row).collect();
    }
    if text.is_empty() {
        return default_rows(rows, context, usage, now);
    }
    let mut literal = text_strokes(text);
    // Keep accepting "? gp" unless the leading space belongs to a shortcut.
    let text = if text.starts_with(' ')
        && !text.trim_start().is_empty()
        && !literal.as_ref().is_some_and(|keys| rows.iter().flat_map(|row| &row.keys).any(|s| s.starts_with(keys)))
    {
        literal = text_strokes(text.trim_start());
        text.trim_start()
    } else {
        text
    };
    let readings = [literal, displayed_strokes(keymap, text)];
    let mut found: Vec<(u32, KeyRow)> = rows
        .into_iter()
        .filter_map(|mut row| {
            row.hits = (0..row.keys.len())
                .filter(|&i| readings.iter().flatten().any(|keys| row.keys[i].starts_with(keys)))
                .collect();
            // A key sequence typed whole ranks above one it only starts, and both above
            // what the words find.
            let exact = readings.iter().flatten().any(|keys| row.keys.contains(keys));
            let words = command::command_matches(text, row.action.command().map_or("", Command::name), &row.label);
            let rank = match (row.hits.is_empty(), words) {
                (false, words) => {
                    row.matches = words.map(|(_, ranges)| ranges).unwrap_or_default();
                    if exact { 3000 } else { 2000 }
                }
                (true, Some((points, ranges))) => {
                    row.matches = ranges;
                    points
                }
                (true, None) => return None,
            };
            Some((rank + priority(&row, exact), row))
        })
        .collect();
    // Best first; the sort is stable, so equal ranks keep the order of the contexts.
    found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    found.into_iter().map(|(_, row)| row).collect()
}

/// The rows before anything is typed: the commands run most from the palettes (the
/// essentials while there are few), then those of `context` itself, then all the others.
fn default_rows(rows: Vec<KeyRow>, context: Context, usage: &CommandUsage, now: SystemTime) -> Vec<KeyRow> {
    let usable = |row: &KeyRow| row.context == Context::Global || row.context == context;
    let mut shown: Vec<KeyRow> = Vec::new();
    let take = |line: &str, shown: &mut Vec<KeyRow>| {
        if shown.len() >= MOST_USED || shown.iter().any(|row| row.action.line() == line) {
            return;
        }
        // The row of this context, if the command has one here.
        let row =
            rows.iter().filter(|row| usable(row) && row.action.line() == line).max_by_key(|row| row.context == context);
        if let Some(row) = row {
            shown.push(row.clone());
        }
    };
    for line in usage.top(MOST_USED * 2, now) {
        take(line, &mut shown);
    }
    for line in ESSENTIALS {
        take(line, &mut shown);
    }
    // Then those of the place, then every other binding, place by place in the order of
    // [`CONTEXTS`]: with nothing typed the list holds every key.
    let here = rows.iter().filter(|row| row.context == context);
    let elsewhere = rows.iter().filter(|row| row.context != context);
    for row in here.chain(elsewhere) {
        if !shown.iter().any(|known| known.action == row.action && known.context == row.context) {
            shown.push(row.clone());
        }
    }
    shown
}

/// The contexts of the keymap shown, in order, with the names their rows say.
const CONTEXTS: [(Context, &str); 9] = [
    (Context::Global, ""),
    (Context::Grid, "app-ctx-grid"),
    (Context::Album, "app-ctx-album"),
    (Context::Queue, "app-ctx-queue"),
    (Context::Lyrics, "app-ctx-lyrics"),
    (Context::LyricsFullscreen, "app-ctx-full"),
    (Context::Filter, "app-ctx-filter"),
    (Context::CommandLine, "app-ctx-command"),
    (Context::Search, "app-ctx-search"),
];

/// Where the keys of a row work, as the row says it: `None` for everywhere.
pub(crate) fn context_name(context: Context) -> Option<&'static str> {
    CONTEXTS
        .iter()
        .find(|(known, _)| *known == context)
        .map(|(_, name)| *name)
        .filter(|name| !name.is_empty())
        .map(honeyamp_i18n::tr)
}

/// A key sequence as the palette shows it on one cap: its keys apart (`g p`), a chord
/// together (`⌘L`). See [`caps`].
pub(crate) fn keys_text(strokes: &[KeyStroke]) -> String {
    strokes.iter().map(|stroke| cap_for(stroke, cfg!(target_os = "macos"))).collect::<Vec<_>>().join(" ")
}

/// A key pressed, as the field of the keys mode shows it: as the system names it.
pub(crate) fn chord_text(stroke: &KeyStroke) -> SharedString {
    cap(stroke)
}

/// A key pressed, as the system names what was pressed.
fn cap(stroke: &KeyStroke) -> SharedString {
    cap_for(stroke, cfg!(target_os = "macos")).into()
}

/// A physical chord as written in the menus of this platform.
fn cap_for(stroke: &KeyStroke, mac: bool) -> String {
    let held = stroke.modifiers;
    // A shifted letter alone is the capital letter; with other modifiers Shift shows.
    let capital = matches!(stroke.key, Key::Char(c) if held.shift && c.is_alphabetic());
    let chord = held.ctrl || held.alt || held.cmd;
    let shift = held.shift && (!capital || chord);
    let mut text = String::new();
    if mac {
        for (on, glyph) in [(held.ctrl, "⌃"), (held.alt, "⌥"), (shift, "⇧"), (held.cmd, "⌘")] {
            if on {
                text.push_str(glyph);
            }
        }
    } else {
        let names = [(held.ctrl, "Ctrl+"), (held.cmd, "Super+"), (held.alt, "Alt+"), (shift, "Shift+")];
        for (on, name) in names {
            if on {
                text.push_str(name);
            }
        }
    }
    let name = stroke.key_name();
    let key = match stroke.key {
        // A chord's letter is a capital, as menus write it; a letter alone is as typed.
        Key::Char(c) if chord || capital => c.to_uppercase().collect(),
        Key::Char(_) => name.into_owned(),
        Key::Up => "↑".to_string(),
        Key::Down => "↓".to_string(),
        Key::Left => "←".to_string(),
        Key::Right => "→".to_string(),
        Key::Escape => "esc".to_string(),
        Key::Enter if mac => "↩".to_string(),
        Key::Tab if mac => "⇥".to_string(),
        Key::Backspace if mac => "⌫".to_string(),
        Key::Delete if mac => "⌦".to_string(),
        Key::PageUp => "PgUp".to_string(),
        Key::PageDown => "PgDn".to_string(),
        // `space`, `enter`, `home`, `f5`: capitalized.
        _ => capitalized(&name),
    };
    text.push_str(&key);
    text
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The keys that may follow `typed` in `context`, for the which-key panel: the command
/// each completes, or how many longer bindings it starts.
pub(super) fn continuations(
    base: &Keymap,
    service: Option<&ServiceKeys>,
    context: Context,
    typed: &[KeyStroke],
) -> Vec<NextKey> {
    service
        .map_or(base, |s| &s.map)
        .continuations(context, typed)
        .iter()
        .map(|next| NextKey {
            key: stroke_text(&next.key).into(),
            label: match next.command {
                Some(command) => label(context, command, service).into(),
                None => SharedString::from(format!("×{}", next.longer)),
            },
            more: next.command.is_none() && next.longer > 0,
            group: next.command.map_or(honeyamp_i18n::tr("app-ctx-other"), group_of).into(),
        })
        .collect()
}

/// The group of the which-key panel a command is listed under: the places of the
/// window it goes to, the views it switches to, or the rest.
fn group_of(command: &Command) -> &'static str {
    match command {
        Command::View(_) | Command::NextView | Command::PreviousView | Command::TabList => {
            honeyamp_i18n::tr("app-ctx-views")
        }
        Command::Focus(_)
        | Command::FocusPanel(_)
        | Command::GotoPlaying
        | Command::GotoPlayingTrack
        | Command::GotoPlayingIn(_)
        | Command::GotoQueueCurrent
        | Command::GotoLyricsCurrent
        | Command::Back
        | Command::Top
        | Command::Filter(None) => honeyamp_i18n::tr("app-ctx-places"),
        _ => honeyamp_i18n::tr("app-ctx-other"),
    }
}

/// A key sequence as the window shows it: the keys separated by spaces, named as on a
/// keyboard (`Space f`, `Ctrl-d`, `↓`).
pub(crate) fn sequence_text(keys: &[KeyStroke]) -> String {
    keys.iter().map(stroke_text).collect::<Vec<_>>().join(" ")
}

/// One key as the window shows it.
fn stroke_text(stroke: &KeyStroke) -> String {
    let held = stroke.modifiers;
    let mut text = String::new();
    for (on, name) in [(held.ctrl, "Ctrl-"), (held.alt, "Alt-"), (held.cmd, "Cmd-")] {
        if on {
            text.push_str(name);
        }
    }
    // A shifted letter is the capital letter; other shifted keys say so.
    let capital = matches!(stroke.key, Key::Char(c) if held.shift && c.is_alphabetic());
    if held.shift && !capital {
        text.push_str("Shift-");
    }
    let name = stroke.key_name();
    let key = match stroke.key {
        Key::Char(c) if capital => c.to_uppercase().collect(),
        Key::Char(_) => name.into_owned(),
        Key::Up => "↑".to_string(),
        Key::Down => "↓".to_string(),
        Key::Left => "←".to_string(),
        Key::Right => "→".to_string(),
        Key::Escape => "Esc".to_string(),
        Key::PageUp => "PgUp".to_string(),
        Key::PageDown => "PgDn".to_string(),
        // `space`, `enter`, `pagedown`, `f5`: capitalized.
        _ => {
            let mut chars = name.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    };
    text.push_str(&key);
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::keys::{KeySequence, KeyTokens};

    fn shown(keys: &str) -> String {
        let sequence: KeySequence =
            keys.parse::<KeyTokens>().expect("valid keys").resolve(KeyStroke::plain(Key::Space));
        sequence_text(sequence.strokes())
    }

    fn stroke(keys: &str) -> KeyStroke {
        let sequence: KeySequence =
            keys.parse::<KeyTokens>().expect("valid keys").resolve(KeyStroke::plain(Key::Char(',')));
        sequence.strokes()[0]
    }

    #[test]
    fn typed_shortcuts_match_physical_keys_without_pressing_them() {
        for (text, keys) in [
            ("ctrl+j", "<C-j>"),
            ("Control + J", "<C-j>"),
            ("Ctrl++", "<C-+>"),
            ("Shift+Right", "<S-Right>"),
            ("⇧→", "<S-Right>"),
            ("⌘⇧O", "<D-S-o>"),
            ("Cmd+Shift+O", "<D-S-o>"),
        ] {
            assert_eq!(typed_chord(text), Some(stroke(keys)), "{text}");
        }
        for text in ["gp", "G", "+", "Ctrl+", "Ctrl+J+K", "Ctrl+C-J", "unknown+j"] {
            assert_eq!(typed_chord(text), None, "{text}");
        }
        let matches = rows(Context::Grid, "Ctrl+J");
        assert!(matches.iter().any(|row| row.context == Context::CommandLine && !row.hits.is_empty()));
    }

    #[test]
    fn keys_are_named_as_on_a_keyboard() {
        assert_eq!(shown("g g"), "g g");
        assert_eq!(shown("G"), "G");
        assert_eq!(shown("<leader> f"), "Space f");
        assert_eq!(shown("<C-d>"), "Ctrl-d");
        assert_eq!(shown("<S-Right>"), "Shift-→");
        assert_eq!(shown("<lt>"), "<");
        assert_eq!(shown("<Down>"), "↓");
    }

    #[test]
    fn caps_write_chords_as_the_system_does() {
        let mac = |keys: &str| cap_for(&stroke(keys), true);
        let other = |keys: &str| cap_for(&stroke(keys), false);
        assert_eq!(mac("<D-l>"), "⌘L");
        assert_eq!(mac("<S-Right>"), "⇧→");
        assert_eq!(mac("<C-D-f>"), "⌃⌘F");
        assert_eq!(mac("G"), "G");
        assert_eq!(mac("g"), "g");
        assert_eq!(mac("<CR>"), "↩");
        assert_eq!(other("<D-l>"), "Super+L");
        assert_eq!(other("<C-d>"), "Ctrl+D");
        assert_eq!(other("<S-Right>"), "Shift+→");
        assert_eq!(other("<A-1>"), "Alt+1");
        assert_eq!(other("<Space>"), "Space");
        assert_eq!(other("<C-D-f>"), "Ctrl+Super+F");
        assert_eq!(keys_text(&[stroke("g"), stroke("p")]), "g p");
    }

    fn rows(context: Context, text: &str) -> Vec<KeyRow> {
        key_rows(
            &Keymap::default(),
            KeyLayer::default(),
            context,
            text,
            None,
            &CommandUsage::default(),
            SystemTime::UNIX_EPOCH,
        )
    }

    fn lines(rows: &[KeyRow]) -> Vec<String> {
        rows.iter().map(|row| row.action.line()).collect()
    }

    #[test]
    fn filter_playback_names_a_match_instead_of_the_marked_albums() {
        let map = Keymap::default();
        for service in [None, Some(ServiceKeys::from(map.clone()))] {
            let rows = all_rows(&map, service.as_ref());
            let play = |context| {
                rows.iter()
                    .find(|r| r.context == context && r.action == KeyAction::Run(Command::PlaySelection))
                    .unwrap()
            };
            assert_eq!(play(Context::Filter).label, capitalized(honeyamp_i18n::tr("key-play-filter-match")));
            assert_eq!(play(Context::Grid).label, capitalized(&Command::PlaySelection.label()));
        }
    }

    #[test]
    fn service_result_labels_only_apply_to_search_bindings() {
        let mut service = ServiceKeys::from(Keymap::default());
        service.search_labels.push((Command::PlayFromLine, "Start radio".into()));
        assert_eq!(label(Context::Search, &Command::PlayFromLine, Some(&service)), "Start radio");
        assert_eq!(label(Context::Album, &Command::PlayFromLine, Some(&service)), Command::PlayFromLine.label());
        assert_eq!(label(Context::Search, &Command::PlayFromLine, None), Command::PlayFromLine.label());
    }

    #[test]
    fn service_key_help_displays_titles_but_keeps_tabs_with_identical_names_separate() {
        let map = Keymap::default();
        let mut service = ServiceKeys::from(map.clone());
        for (key, role) in [("g o", "home"), ("g u", "discover")] {
            service.map.fallback(Context::Grid, key, Command::View(role.into()));
            service.titles.insert(role.into(), "Mix".into());
        }
        let hints = continuations(&map, Some(&service), Context::Grid, &[stroke("g")]);
        let usage = CommandUsage::default();
        for (key, role) in [("go", "home"), ("gu", "discover")] {
            let rows = key_rows(
                &map,
                KeyLayer { service: Some(&service), ..Default::default() },
                Context::Grid,
                key,
                None,
                &usage,
                SystemTime::UNIX_EPOCH,
            );
            assert_eq!(rows[0].action, KeyAction::Run(Command::View(role.into())));
            let label = &rows[0].label;
            assert!(label.contains("Mix"));
            assert!(hints.iter().any(|hint| hint.key.as_ref() == &key[1..] && capitalized(&hint.label) == *label));
        }
    }

    #[test]
    fn nothing_typed_shows_the_essentials_then_the_keys_of_the_place() {
        let grid = rows(Context::Grid, "");
        assert_eq!(lines(&grid[..MOST_USED]), ESSENTIALS);
        // Then the grid's own keys, then every other place's, place by place.
        let own_end = MOST_USED + grid[MOST_USED..].iter().take_while(|row| row.context == Context::Grid).count();
        let own: Vec<String> = lines(&grid[MOST_USED..own_end]);
        assert!(own.contains(&"queue-add".to_string()) && own.contains(&"tag-warnings".to_string()), "{own:?}");
        let places: Vec<Context> = grid[own_end..].iter().map(|row| row.context).collect();
        let mut order: Vec<Context> = places.clone();
        order.dedup();
        assert_eq!(
            order,
            [
                Context::Global,
                Context::Album,
                Context::Queue,
                Context::Lyrics,
                Context::LyricsFullscreen,
                Context::Filter,
                Context::CommandLine,
                Context::Search
            ],
            "the other places in order, each once"
        );
        // Every binding is there, each once.
        let all = all_rows(&Keymap::default(), None);
        assert_eq!(grid.len(), all.len());
        let queue = rows(Context::Queue, "");
        assert!(lines(&queue[..MOST_USED + 3]).iter().all(|line| line != "queue-add"), "the queue's own come first");
        assert!(queue.iter().any(|row| row.action.line() == "queue-remove" && row.context == Context::Queue));
    }

    fn playlist_keys(row: Option<usize>, order: bool) -> GridKeys {
        use super::super::grid_keys::PlaylistFocus;
        let playlist = PlaylistFocus { target: Some((7, 3)), row, open: row.is_some(), can_undo: row.is_some() };
        GridKeys { playlist: Some(playlist), order }
    }

    #[test]
    fn playlist_help_displaces_global_keys_but_keeps_queue_undo_on_u() {
        let map = Keymap::default();
        for row in [None, Some(0)] {
            let context = if row.is_some() { Context::Album } else { Context::Grid };
            let grid = playlist_keys(row, false);
            let lookup = |text| {
                key_rows(
                    &map,
                    KeyLayer { grid: Some(grid), ..Default::default() },
                    context,
                    text,
                    None,
                    &CommandUsage::default(),
                    SystemTime::UNIX_EPOCH,
                )
            };
            for (key, action) in [
                ("r", GridShortcut::Rename),
                ("F2", GridShortcut::Rename),
                ("D", GridShortcut::Delete),
                ("Ctrl+Z", GridShortcut::Undo),
                ("Shift+Down", GridShortcut::Move(true)),
            ] {
                assert_eq!(lookup(key)[0].action, KeyAction::Grid(action), "{key} in {context:?}");
            }
            assert_eq!(lookup("n")[0].action, KeyAction::Run(Command::NewPlaylist));
            let undo = &lookup("u")[0];
            assert_eq!(undo.action, KeyAction::Run(Command::Undo));
            assert_eq!(undo.keys, [vec![stroke("u")]]);
            assert!(!lookup("").iter().any(|r| r.action == KeyAction::Run(Command::QueueRandomAlbum)));
            assert_eq!(grid.enabled(GridShortcut::Undo), row.is_some());
        }
        assert_eq!(rows(Context::Grid, "r")[0].action, KeyAction::Run(Command::QueueRandomAlbum));
    }

    #[test]
    fn selection_order_and_playlist_edits_beat_frequent_queue_shortcuts() {
        let mut usage = CommandUsage::default();
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(60);
        for _ in 0..24 {
            usage.record("queue-remove", now);
            usage.record("queue-move-down", now);
        }
        for (row, order, target) in [
            (None, false, GridShortcut::Delete),
            (Some(0), false, GridShortcut::Remove),
            (Some(0), true, GridShortcut::Unmark),
        ] {
            let grid = playlist_keys(row, order);
            let context = if row.is_some() { Context::Album } else { Context::Grid };
            let lookup = |text, pressed| {
                key_rows(
                    &Keymap::default(),
                    KeyLayer { grid: Some(grid), ..Default::default() },
                    context,
                    text,
                    pressed,
                    &usage,
                    now,
                )
            };
            for name in ["x", "Delete", "Backspace", "⌫"] {
                let found = lookup(name, None);
                assert_eq!(found[0].action, KeyAction::Grid(target), "{name}");
                assert_eq!(found[0].context, context);
            }
            let shift_down = (stroke("<S-Down>"), None);
            let edit = if order { GridShortcut::Reorder(true) } else { GridShortcut::Move(true) };
            assert_eq!(lookup("", Some(&shift_down))[0].action, KeyAction::Grid(edit));
        }
    }

    #[test]
    fn playlist_help_respects_a_rebound_function_key() {
        let mut map = Keymap::default();
        map.fallback(Context::Grid, "<F2>", Command::ToggleMute);
        let grid = playlist_keys(None, false);
        let lookup = |text| {
            key_rows(
                &map,
                KeyLayer { grid: Some(grid), ..Default::default() },
                Context::Grid,
                text,
                None,
                &CommandUsage::default(),
                SystemTime::UNIX_EPOCH,
            )
        };
        assert_eq!(lookup("F2")[0].action, KeyAction::Run(Command::ToggleMute));
        assert_eq!(lookup("r")[0].keys, [vec![stroke("r")]]);
    }

    #[test]
    fn commands_run_often_come_first() {
        let mut usage = CommandUsage::default();
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for _ in 0..3 {
            usage.record("toggle-waveform", now);
        }
        usage.record("next", now);
        let found = key_rows(&Keymap::default(), KeyLayer::default(), Context::Grid, "", None, &usage, now);
        assert_eq!(lines(&found[..3]), ["toggle-waveform", "next", "play-pause"]);
        assert_eq!(found.iter().filter(|row| row.action == KeyAction::Run(Command::Next)).count(), 1, "once");
        // Among matches alike, the one run often first.
        let found = key_rows(&Keymap::default(), KeyLayer::default(), Context::Grid, "toggle-", None, &usage, now);
        assert_eq!(found[0].action, KeyAction::Run(Command::ToggleWaveform));
    }

    #[test]
    fn typed_keys_find_their_command_first() {
        let found = rows(Context::Grid, "gp");
        assert_eq!(found[0].action, KeyAction::Run(Command::GotoPlaying));
        assert_eq!(found[0].keys[found[0].hits[0]], [stroke("g"), stroke("p")]);
        // `G` is Shift and g.
        assert_eq!(rows(Context::Grid, "G")[0].action, KeyAction::Run(Command::Bottom));
        // A key bound here ranks above the same key elsewhere.
        let j = rows(Context::LyricsFullscreen, "j");
        assert_eq!(j[0].action.line(), "seek-line next");
        assert_eq!(rows(Context::Grid, "j")[0].action.line(), "move down");
    }

    #[test]
    fn a_complete_chord_beats_a_longer_binding_with_the_same_start() {
        let map = honeyamp_core::config::Config::from_toml(
            "[keymap.global]\n\"<C-F9>\" = \"mute\"\n[keymap.grid]\n\"<C-F9> j\" = \"next\"",
        )
        .unwrap()
        .config
        .keymap;
        let usage = CommandUsage::default();
        for text in ["Ctrl+F9", "<C-F9>"] {
            let found = key_rows(&map, KeyLayer::default(), Context::Grid, text, None, &usage, SystemTime::UNIX_EPOCH);
            assert_eq!(found[0].action, KeyAction::Run(Command::ToggleMute), "{text}");
            assert!(found.iter().any(|r| r.action == KeyAction::Run(Command::Next) && !r.hits.is_empty()));
        }
    }

    #[test]
    fn all_default_shortcuts_can_be_typed_as_printed_on_either_platform() {
        let map = Keymap::default();
        for context in Context::ALL {
            for (keys, _) in map.bindings(context) {
                for mac in [true, false] {
                    let text = keys.0.iter().map(|k| cap_for(k, mac)).collect::<Vec<_>>().join(" ");
                    assert_eq!(displayed_strokes(&map, &text).as_deref(), Some(keys.strokes()), "{context:?} {text}");
                }
            }
        }
    }

    #[test]
    fn printed_names_and_literal_sequences_find_the_same_binding() {
        for (text, expected) in [
            (" ", "<Space>"),
            ("Space", "<Space>"),
            ("space", "<Space>"),
            ("<Space>", "<Space>"),
            ("g p", "gp"),
            (" gp", "gp"),
            ("g T", "gT"),
            ("g t", "gt"),
            (", f", ",f"),
            ("<leader>f", ",f"),
            ("↓", "<Down>"),
            ("PgDn", "<PageDown>"),
            ("↩", "<Enter>"),
            ("Shift+Enter", "<S-Enter>"),
            ("⇧↩", "<S-Enter>"),
        ] {
            let found = rows(Context::Grid, text);
            let first = found.first().unwrap_or_else(|| panic!("no matches for {text:?}"));
            let expected = Keymap::default().resolve(expected).unwrap();
            assert!(
                first.hits.iter().any(|&i| first.keys[i] == expected.0),
                "{text:?} matched {}",
                first.action.line()
            );
        }
    }

    #[test]
    fn a_space_leader_searches_for_the_whole_shortcut() {
        let map = Keymap::with_defaults(stroke("<Space>"));
        let usage = CommandUsage::default();
        for text in [" f", "Space f", "space f", "<Space> f", "<leader> f"] {
            let rows = key_rows(&map, KeyLayer::default(), Context::Grid, text, None, &usage, SystemTime::UNIX_EPOCH);
            assert_eq!(rows.first().and_then(|r| r.action.command()), Some(&Command::ToggleSearchPopup), "{text:?}");
            assert_eq!(rows[0].keys[rows[0].hits[0]], [stroke("<Space>"), stroke("f")]);
        }
        let rows = key_rows(&map, KeyLayer::default(), Context::Grid, " ", None, &usage, SystemTime::UNIX_EPOCH);
        assert_eq!(rows[0].action, KeyAction::Run(Command::PlayPause));
        assert!(rows.iter().any(|r| r.action == KeyAction::Run(Command::ToggleSearchPopup)));
    }

    #[test]
    fn words_find_commands_by_what_they_do() {
        let found = rows(Context::Grid, "shuffle");
        assert_eq!(found[0].action, KeyAction::Run(Command::Shuffle(None)));
        assert!(found[0].hits.is_empty(), "no key sequence spells shuffle");
        let start = found[0].label.to_lowercase().find("shuffle").expect("the word");
        assert_eq!(found[0].matches, vec![start..start + "shuffle".len()]);
        assert!(rows(Context::Grid, "qqqzzzq").is_empty());
        // Rows of other places are found too, and say where their keys work.
        let offset = rows(Context::Grid, "lyrics-offset");
        assert!(offset.iter().any(|row| row.context == Context::Lyrics));
        assert_eq!(context_name(Context::Lyrics), Some("lyrics"));
        assert_eq!(context_name(Context::Global), None);
    }

    #[test]
    fn a_pressed_chord_finds_the_commands_bound_to_it() {
        let keymap = Keymap::default();
        let usage = CommandUsage::default();
        let ctrl_d = KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, Key::Char('d'));
        let found = key_rows(
            &keymap,
            KeyLayer::default(),
            Context::Grid,
            "ignored",
            Some(&(ctrl_d, None)),
            &usage,
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(lines(&found), ["half-page down"]);
        // Read another way (Control as Command away from macOS), the key still counts.
        let ctrl_q = KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, Key::Char('q'));
        let cmd_q = KeyStroke::new(Modifiers { cmd: true, ..Modifiers::NONE }, Key::Char('q'));
        let found = key_rows(
            &keymap,
            KeyLayer::default(),
            Context::Grid,
            "",
            Some(&(ctrl_q, Some(cmd_q))),
            &usage,
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(lines(&found), ["quit"]);
        // A key nothing binds finds nothing.
        let f13 = KeyStroke::plain(Key::F(13));
        assert!(
            key_rows(
                &keymap,
                KeyLayer::default(),
                Context::Grid,
                "",
                Some(&(f13, None)),
                &usage,
                SystemTime::UNIX_EPOCH
            )
            .is_empty()
        );
    }

    #[test]
    fn which_key_lists_what_follows_a_prefix() {
        let keymap = Keymap::default();
        let g = KeyStroke::plain(Key::Char('g'));
        let next = continuations(&keymap, None, Context::Grid, &[g]);
        assert_eq!(rows(Context::Grid, "gp")[0].label, "Find playing playlist or album");
        assert!(
            next.iter().any(|key| key.key.as_ref() == "p" && key.label.as_ref() == "find playing playlist or album")
        );
        assert!(next.iter().any(|key| key.key.as_ref() == "P" && key.label.as_ref() == "jump to playing track"));
        let top = Command::Top.label();
        assert!(next.iter().any(|key| key.key.as_ref() == "g" && *key.label == *top), "{next:?}");
        assert!(next.iter().all(|key| !key.label.is_empty()));
        // The keys after `g` come in groups: places, views, the rest.
        let group = |key: &str| next.iter().find(|next| next.key.as_ref() == key).map(|next| next.group.clone());
        assert_eq!(group("q").as_deref(), Some(honeyamp_i18n::tr("app-ctx-places")));
        assert_eq!(group("r").as_deref(), Some(honeyamp_i18n::tr("app-ctx-views")));
        assert_eq!(group("c").as_deref(), Some(honeyamp_i18n::tr("app-ctx-other")));
        assert!(next.iter().any(|key| key.key.as_ref() == "c" && key.more));
        assert!(continuations(&keymap, None, Context::Grid, &[KeyStroke::plain(Key::Char('q'))]).is_empty());
    }
}
