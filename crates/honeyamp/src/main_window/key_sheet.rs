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

use gpui::SharedString;
use honeyamp_core::command::{self, Command, CommandUsage};
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_ui::which_key::NextKey;

/// A key as the keymap reads it, and the same key read another way (another layout, or
/// Control for Command away from macOS).
pub(crate) type ReadKey = (KeyStroke, Option<KeyStroke>);

/// The most rows of commands run often that the keys mode shows before anything is
/// typed.
const MOST_USED: usize = 8;

/// What the keys mode shows first while the palettes have run fewer commands than
/// [`MOST_USED`]: the keys everyone needs.
const ESSENTIALS: [&str; 8] =
    ["play-pause", "next", "previous", "goto-playing", "filter", "command-line", "toggle-lyrics-fullscreen", "shuffle"];

/// A command bound to keys in one context, as a row of the keys mode.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyRow {
    pub command: Command,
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
fn all_rows(keymap: &Keymap) -> Vec<KeyRow> {
    let mut rows = Vec::new();
    for (context, _) in CONTEXTS {
        let mut found: Vec<KeyRow> = Vec::new();
        for (keys, bound) in keymap.bindings(context) {
            match found.iter_mut().find(|row| row.command == *bound) {
                Some(row) => row.keys.push(keys.strokes().to_vec()),
                None => found.push(KeyRow {
                    command: bound.clone(),
                    label: bound.label(),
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

/// The keys of `text` typed one by one: a capital as Shift and its letter, a space as
/// Space. `None` for text no key types alone.
fn text_strokes(text: &str) -> Option<Vec<KeyStroke>> {
    text.chars()
        .map(|c| match c {
            ' ' => Some(KeyStroke::plain(Key::Space)),
            c if c.is_control() => None,
            c if c.is_uppercase() => {
                let lower = c.to_lowercase().next()?;
                Some(KeyStroke::new(Modifiers { shift: true, ..Modifiers::NONE }, Key::Char(lower)))
            }
            c => Some(KeyStroke::plain(Key::Char(c))),
        })
        .collect()
}

/// Whether the bound `sequence` starts with `keys`.
fn starts_with(sequence: &[KeyStroke], keys: &[KeyStroke]) -> bool {
    sequence.len() >= keys.len() && sequence.iter().zip(keys).all(|(bound, key)| bound == key)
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
    context: Context,
    text: &str,
    chord: Option<&ReadKey>,
    usage: &CommandUsage,
    now: SystemTime,
) -> Vec<KeyRow> {
    let rows = all_rows(keymap);
    // The rows of this context and the global ones first: their keys work here.
    let here = |row: &KeyRow| {
        if row.context == context {
            40
        } else if row.context == Context::Global {
            30
        } else {
            0
        }
    };
    let lift = |row: &KeyRow| usage_lift(usage.line_score(&row.command.to_string(), now));
    if let Some((key, other)) = chord {
        let mut found: Vec<(u32, KeyRow)> = rows
            .into_iter()
            .filter_map(|mut row| {
                row.hits = (0..row.keys.len())
                    .filter(|index| {
                        let first = row.keys[*index].first();
                        first == Some(key) || (other.is_some() && first == other.as_ref())
                    })
                    .collect();
                (!row.hits.is_empty()).then(|| (here(&row) + lift(&row), row))
            })
            .collect();
        found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        return found.into_iter().map(|(_, row)| row).collect();
    }
    let text = text.trim_start();
    if text.is_empty() {
        return default_rows(rows, context, usage, now);
    }
    let strokes = text_strokes(text).unwrap_or_default();
    let mut found: Vec<(u32, KeyRow)> = rows
        .into_iter()
        .filter_map(|mut row| {
            if !strokes.is_empty() {
                row.hits = (0..row.keys.len()).filter(|index| starts_with(&row.keys[*index], &strokes)).collect();
            }
            // A key sequence typed whole ranks above one it only starts, and both above
            // what the words find.
            let exact = row.keys.contains(&strokes);
            let words = command::command_matches(text, row.command.name(), &row.label);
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
            Some((rank + here(&row) + lift(&row), row))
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
        if shown.len() >= MOST_USED || shown.iter().any(|row| row.command.to_string() == line) {
            return;
        }
        // The row of this context, if the command has one here.
        let row = rows
            .iter()
            .filter(|row| usable(row) && row.command.to_string() == line)
            .max_by_key(|row| row.context == context);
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
        if !shown.iter().any(|known| known.command == row.command && known.context == row.context) {
            shown.push(row.clone());
        }
    }
    shown
}

/// The contexts of the keymap shown, in order, with the names their rows say.
const CONTEXTS: [(Context, &str); 9] = [
    (Context::Global, ""),
    (Context::Grid, "grid"),
    (Context::Album, "open album"),
    (Context::Queue, "queue"),
    (Context::Lyrics, "lyrics"),
    (Context::LyricsFullscreen, "full-screen lyrics"),
    (Context::Filter, "filter field"),
    (Context::CommandLine, "command line"),
    (Context::Search, "search popup"),
];

/// Where the keys of a row work, as the row says it: `None` for everywhere.
pub(crate) fn context_name(context: Context) -> Option<&'static str> {
    CONTEXTS.iter().find(|(known, _)| *known == context).map(|(_, name)| *name).filter(|name| !name.is_empty())
}

/// A key sequence as the palette shows it on one cap: its keys apart (`g p`), a chord
/// together (`⌘L`). See [`caps`].
pub(crate) fn keys_text(keymap: &Keymap, strokes: &[KeyStroke]) -> String {
    caps(keymap, strokes).iter().map(SharedString::as_ref).collect::<Vec<_>>().join(" ")
}

/// A key pressed, as the field of the keys mode shows it: as the system names it.
pub(crate) fn chord_text(stroke: &KeyStroke) -> SharedString {
    cap(stroke)
}

/// A key sequence as caps show it: one cap per key (`g`, `p`), a chord as one cap. On
/// macOS the modifiers are the glyphs of its menus, the letter of a chord a capital
/// (`⌘L`, `⇧→`); elsewhere they are named (`Ctrl+L`, `Shift+→`). Away from macOS a key
/// written with Command answers to Control where Control and that key do nothing of
/// their own, so it shows as Control there, and as Super where they do.
fn caps(keymap: &Keymap, strokes: &[KeyStroke]) -> Vec<SharedString> {
    let mac = cfg!(target_os = "macos");
    strokes.iter().map(|stroke| cap_for(stroke, mac, mac || !control_taken(keymap, stroke)).into()).collect()
}

/// Whether Control with the key of `stroke`, written with Command, has a binding of its
/// own somewhere, so that Control does not reach the Command binding.
fn control_taken(keymap: &Keymap, stroke: &KeyStroke) -> bool {
    if !stroke.modifiers.cmd || stroke.modifiers.ctrl {
        return false;
    }
    let control = KeyStroke::new(Modifiers { cmd: false, ctrl: true, ..stroke.modifiers }, stroke.key);
    CONTEXTS
        .iter()
        .any(|(context, _)| keymap.bindings(*context).any(|(keys, _)| keys.strokes().first() == Some(&control)))
}

/// A key pressed, as the system names what was pressed.
fn cap(stroke: &KeyStroke) -> SharedString {
    cap_for(stroke, cfg!(target_os = "macos"), false).into()
}

/// [`caps`] of one key for macOS (`mac`) or another system, where `command_as_control`
/// shows Command as Control.
fn cap_for(stroke: &KeyStroke, mac: bool, command_as_control: bool) -> String {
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
        let as_control = held.cmd && !held.ctrl && command_as_control;
        let names = [
            (held.ctrl || as_control, "Ctrl+"),
            (held.cmd && !as_control, "Super+"),
            (held.alt, "Alt+"),
            (shift, "Shift+"),
        ];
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
        _ => {
            let mut chars = name.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    };
    text.push_str(&key);
    text
}

/// The keys that may follow `typed` in `context`, for the which-key panel: the command
/// each completes, or how many longer bindings it starts.
pub(super) fn continuations(keymap: &Keymap, context: Context, typed: &[KeyStroke]) -> Vec<NextKey> {
    keymap
        .continuations(context, typed)
        .iter()
        .map(|next| NextKey {
            key: stroke_text(&next.key).into(),
            label: match next.command {
                Some(command) => command.label().into(),
                None => SharedString::from(format!("{} keys", next.longer)),
            },
            more: next.command.is_none() && next.longer > 0,
            group: next.command.map_or("other", group_of).into(),
        })
        .collect()
}

/// The group of the which-key panel a command is listed under: the places of the
/// window it goes to, the views it switches to, or the rest.
fn group_of(command: &Command) -> &'static str {
    match command {
        Command::View(_) | Command::NextView | Command::PreviousView => "views",
        Command::Focus(_)
        | Command::FocusPanel(_)
        | Command::GotoPlaying
        | Command::GotoPlayingIn(_)
        | Command::GotoQueueCurrent
        | Command::GotoLyricsCurrent
        | Command::Back
        | Command::Top
        | Command::Filter(None) => "places",
        _ => "other",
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
        let mac = |keys: &str| cap_for(&stroke(keys), true, false);
        let other = |keys: &str| cap_for(&stroke(keys), false, true);
        assert_eq!(mac("<D-l>"), "⌘L");
        assert_eq!(mac("<S-Right>"), "⇧→");
        assert_eq!(mac("<C-D-f>"), "⌃⌘F");
        assert_eq!(mac("G"), "G");
        assert_eq!(mac("g"), "g");
        assert_eq!(mac("<CR>"), "↩");
        assert_eq!(other("<D-l>"), "Ctrl+L");
        assert_eq!(other("<C-d>"), "Ctrl+D");
        assert_eq!(other("<S-Right>"), "Shift+→");
        assert_eq!(other("<A-1>"), "Alt+1");
        assert_eq!(other("<Space>"), "Space");
        assert_eq!(cap_for(&stroke("<D-l>"), false, false), "Super+L", "Control+L does something else");
        assert_eq!(cap_for(&stroke("<C-D-f>"), false, true), "Ctrl+Super+F");
        let keymap = Keymap::default();
        assert_eq!(keys_text(&keymap, &[stroke("g"), stroke("p")]), "g p");
        // `<C-l>` moves to the queue, so `<D-l>` needs Super away from macOS.
        assert!(control_taken(&keymap, &stroke("<D-l>")));
        assert!(!control_taken(&keymap, &stroke("<D-q>")));
    }

    fn rows(context: Context, text: &str) -> Vec<KeyRow> {
        key_rows(&Keymap::default(), context, text, None, &CommandUsage::default(), SystemTime::UNIX_EPOCH)
    }

    fn lines(rows: &[KeyRow]) -> Vec<String> {
        rows.iter().map(|row| row.command.to_string()).collect()
    }

    #[test]
    fn nothing_typed_shows_the_essentials_then_the_keys_of_the_place() {
        let grid = rows(Context::Grid, "");
        assert_eq!(lines(&grid[..MOST_USED]), ESSENTIALS);
        // Then the grid's own keys, then every other place's, place by place.
        let own_end = MOST_USED + grid[MOST_USED..].iter().take_while(|row| row.context == Context::Grid).count();
        let own: Vec<String> = lines(&grid[MOST_USED..own_end]);
        assert!(own.contains(&"queue-add".to_string()) && own.contains(&"tag-notes".to_string()), "{own:?}");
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
        let all = all_rows(&Keymap::default());
        assert_eq!(grid.len(), all.len());
        let queue = rows(Context::Queue, "");
        assert!(lines(&queue[..MOST_USED + 3]).iter().all(|line| line != "queue-add"), "the queue's own come first");
        assert!(queue.iter().any(|row| row.command.to_string() == "queue-remove" && row.context == Context::Queue));
    }

    #[test]
    fn commands_run_often_come_first() {
        let mut usage = CommandUsage::default();
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for _ in 0..3 {
            usage.record("toggle-waveform", now);
        }
        usage.record("next", now);
        let found = key_rows(&Keymap::default(), Context::Grid, "", None, &usage, now);
        assert_eq!(lines(&found[..3]), ["toggle-waveform", "next", "play-pause"]);
        assert_eq!(found.iter().filter(|row| row.command == Command::Next).count(), 1, "once");
        // Among matches alike, the one run often first.
        let found = key_rows(&Keymap::default(), Context::Grid, "toggle-", None, &usage, now);
        assert_eq!(found[0].command, Command::ToggleWaveform);
    }

    #[test]
    fn typed_keys_find_their_command_first() {
        let found = rows(Context::Grid, "gp");
        assert_eq!(found[0].command, Command::GotoPlaying);
        assert_eq!(found[0].keys[found[0].hits[0]], [stroke("g"), stroke("p")]);
        // `G` is Shift and g.
        assert_eq!(rows(Context::Grid, "G")[0].command, Command::Bottom);
        // A key bound here ranks above the same key elsewhere.
        let j = rows(Context::LyricsFullscreen, "j");
        assert_eq!(j[0].command.to_string(), "seek-line next");
        assert_eq!(rows(Context::Grid, "j")[0].command.to_string(), "move down");
    }

    #[test]
    fn words_find_commands_by_what_they_do() {
        let found = rows(Context::Grid, "shuffle");
        assert_eq!(found[0].command, Command::Shuffle(None));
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
        let found = key_rows(&keymap, Context::Grid, "ignored", Some(&(ctrl_d, None)), &usage, SystemTime::UNIX_EPOCH);
        assert_eq!(lines(&found), ["half-page down"]);
        // Read another way (Control as Command away from macOS), the key still counts.
        let ctrl_q = KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, Key::Char('q'));
        let cmd_q = KeyStroke::new(Modifiers { cmd: true, ..Modifiers::NONE }, Key::Char('q'));
        let found = key_rows(&keymap, Context::Grid, "", Some(&(ctrl_q, Some(cmd_q))), &usage, SystemTime::UNIX_EPOCH);
        assert_eq!(lines(&found), ["quit"]);
        // A key nothing binds finds nothing.
        let f13 = KeyStroke::plain(Key::F(13));
        assert!(key_rows(&keymap, Context::Grid, "", Some(&(f13, None)), &usage, SystemTime::UNIX_EPOCH).is_empty());
    }

    #[test]
    fn which_key_lists_what_follows_a_prefix() {
        let keymap = Keymap::default();
        let g = KeyStroke::plain(Key::Char('g'));
        let next = continuations(&keymap, Context::Grid, &[g]);
        let top = Command::Top.label();
        assert!(next.iter().any(|key| key.key.as_ref() == "g" && *key.label == *top), "{next:?}");
        assert!(next.iter().all(|key| !key.label.is_empty()));
        // The keys after `g` come in groups: places, views, the rest.
        let group = |key: &str| next.iter().find(|next| next.key.as_ref() == key).map(|next| next.group.clone());
        assert_eq!(group("q").as_deref(), Some("places"));
        assert_eq!(group("r").as_deref(), Some("views"));
        assert_eq!(group("f").as_deref(), Some("other"));
        assert!(continuations(&keymap, Context::Grid, &[KeyStroke::plain(Key::Char('q'))]).is_empty());
    }
}
