//! The keys as the window shows them: the sheet that `?` lays over the main window
//! and the which-key panel of a pending sequence, both made from the keymap in use, so
//! that they show the keys as they are bound.
//!
//! The sheet searches as it is typed into ([`SheetSearch`]): the keys typed find the
//! commands they are bound to (typing `gp` lights the playing album's line) and the text
//! finds commands by what they do, with the fuzzy matching of the command palette. A
//! key pressed with Control, Alt or Command, or a key that types nothing (an arrow, a
//! function key), is not text: it lights the lines of every context that binds it.

use std::collections::BTreeMap;

use gpui::SharedString;
use honeyamp_core::command::{self, Command};
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_ui::key_help::{KeyHelpRow, KeyHelpSection, KeySearch};
use honeyamp_ui::which_key::NextKey;

/// A key as the keymap reads it, and the same key read another way (another layout, or
/// Control for Command away from macOS).
type ReadKey = (KeyStroke, Option<KeyStroke>);

/// What was typed into the sheet's search line, or the keys pressed there.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SheetSearch {
    text: String,
    /// Each key typed, with how much of `text` it typed: keys and text go back together.
    keys: Vec<(ReadKey, usize)>,
    /// A key that types nothing, pressed in place of text.
    chord: Option<ReadKey>,
}

impl SheetSearch {
    /// Whether nothing is searched for.
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.chord.is_none()
    }

    /// A key typed `typed`: it goes on the text, and on the keys looked for.
    pub(crate) fn type_key(&mut self, typed: &str, key: ReadKey) {
        if self.chord.take().is_some() {
            self.text.clear();
            self.keys.clear();
        }
        self.text.push_str(typed);
        self.keys.push((key, typed.len()));
    }

    /// Backspace: takes back the last key typed, or the key pressed.
    pub(crate) fn backspace(&mut self) {
        if self.chord.take().is_some() {
            return;
        }
        if let Some((_, length)) = self.keys.pop() {
            self.text.truncate(self.text.len().saturating_sub(length));
        }
    }

    /// A key that types nothing: it is looked for in place of the text.
    pub(crate) fn press(&mut self, key: ReadKey) {
        self.text.clear();
        self.keys.clear();
        self.chord = Some(key);
    }

    pub(crate) fn clear(&mut self) {
        *self = SheetSearch::default();
    }
}

/// Whether the bound `sequence` starts with the keys looked for, each one as read or
/// read another way.
fn starts_with(sequence: &[KeyStroke], keys: &[&ReadKey]) -> bool {
    sequence.len() >= keys.len()
        && sequence.iter().zip(keys).all(|(bound, (key, other))| bound == key || Some(*bound) == *other)
}

/// The sheet for `search`: the sections that show (all of them, or what the search
/// kept, the lit ones first), and what the search line says. Before a search the
/// sections are [`sections`].
pub(super) fn sheet(keymap: &Keymap, search: &SheetSearch) -> (Vec<KeyHelpSection>, KeySearch) {
    if search.is_empty() {
        return (sections(keymap), KeySearch::default());
    }
    let chord = search.chord.as_ref();
    let typed: Vec<&ReadKey> = search.keys.iter().map(|(key, _)| key).collect();
    let mut lit_rows = 0;
    let mut found: Vec<(bool, KeyHelpSection)> = Vec::new();
    for (context, title) in CONTEXTS {
        // One line per command, as on the sheet, with its rank in the search.
        let mut lines: BTreeMap<String, (Command, Vec<Vec<KeyStroke>>)> = BTreeMap::new();
        for (keys, command) in keymap.bindings(context) {
            lines
                .entry(command.label())
                .or_insert_with(|| (command.clone(), Vec::new()))
                .1
                .push(keys.strokes().to_vec());
        }
        let mut rows: Vec<(u32, KeyHelpRow)> = Vec::new();
        for (label, (command, sequences)) in lines {
            let hits: Vec<usize> = sequences
                .iter()
                .enumerate()
                .filter(|(_, sequence)| match chord {
                    Some(chord) => starts_with(sequence, &[chord]),
                    None => starts_with(sequence, &typed),
                })
                .map(|(index, _)| index)
                .collect();
            // A key sequence typed whole ranks above one it only starts.
            let exact = sequences.iter().any(|sequence| sequence.len() == typed.len() && starts_with(sequence, &typed));
            let found = match chord {
                None => command::command_matches(&search.text, command.name(), &label),
                Some(_) => None,
            };
            let (rank, matches) = match (hits.is_empty(), chord, found) {
                (false, _, found) if exact => (3000, found.map(|(_, ranges)| ranges).unwrap_or_default()),
                (false, _, found) => (2000, found.map(|(_, ranges)| ranges).unwrap_or_default()),
                // A key pressed keeps every line, the lit ones first.
                (true, Some(_), _) => (0, Vec::new()),
                (true, None, Some(found)) => found,
                (true, None, None) => continue,
            };
            let keys = sequences.iter().map(|sequence| caps(keymap, sequence)).collect();
            rows.push((rank, KeyHelpRow { keys, label: label.into(), matches, hits }));
        }
        if rows.is_empty() {
            continue;
        }
        // Best first; the sort is stable, so equal ranks stay in alphabetical order.
        rows.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        let lit = rows.iter().filter(|(_, row)| !row.hits.is_empty()).count();
        lit_rows += lit;
        found.push((
            lit > 0,
            KeyHelpSection { title: title.into(), rows: rows.into_iter().map(|(_, row)| row).collect() },
        ));
    }
    // The contexts that bind the keys come first, in their usual order.
    found.sort_by_key(|(lit, _)| !*lit);
    let shown: usize = found.iter().map(|(_, section)| section.rows.len()).sum();
    let note = match (chord, lit_rows, shown) {
        (Some(_), 0, _) => "not bound".to_string(),
        (Some(_), 1, _) => "1 key".to_string(),
        (Some(_), count, _) => format!("{count} keys"),
        (None, _, 0) => "nothing found".to_string(),
        (None, _, 1) => "1 line".to_string(),
        (None, _, count) => format!("{count} lines"),
    };
    let line = KeySearch { text: search.text.clone().into(), chord: chord.map(|(key, _)| cap(key)), note: note.into() };
    (found.into_iter().map(|(_, section)| section).collect(), line)
}

/// The contexts shown, in order, with their headings.
const CONTEXTS: [(Context, &str); 7] = [
    (Context::Global, "Everywhere"),
    (Context::Grid, "Grid"),
    (Context::Album, "Open album"),
    (Context::Queue, "Queue"),
    (Context::Lyrics, "Lyrics"),
    (Context::LyricsFullscreen, "Full-screen lyrics"),
    (Context::Filter, "Filter field"),
];

/// The sections of the sheet: one per context, one line per command with all the keys
/// bound to it there, the commands in alphabetical order.
fn sections(keymap: &Keymap) -> Vec<KeyHelpSection> {
    CONTEXTS
        .iter()
        .map(|(context, title)| {
            let mut by_command: BTreeMap<String, Vec<Vec<SharedString>>> = BTreeMap::new();
            for (keys, command) in keymap.bindings(*context) {
                by_command.entry(command.label()).or_default().push(caps(keymap, keys.strokes()));
            }
            KeyHelpSection {
                title: (*title).into(),
                rows: by_command
                    .into_iter()
                    .map(|(label, keys)| KeyHelpRow {
                        keys,
                        label: label.into(),
                        matches: Vec::new(),
                        hits: Vec::new(),
                    })
                    .collect(),
            }
        })
        .filter(|section| !section.rows.is_empty())
        .collect()
}

/// A key sequence as the sheet's caps show it: one cap per key (`g`, `p`), a chord as
/// one cap. On macOS the modifiers are the glyphs of its menus, the letter of a chord a
/// capital (`⌘L`, `⇧→`); elsewhere they are named (`Ctrl+L`, `Shift+→`). Away from
/// macOS a key written with Command answers to Control where Control and that key do
/// nothing of their own, so it shows as Control there, and as Super where they do.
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

/// A key pressed, as the search line shows it: as the system names what was pressed.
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
    fn the_sheet_writes_chords_as_the_system_does() {
        let stroke = |keys: &str| {
            let sequence: KeySequence =
                keys.parse::<KeyTokens>().expect("valid keys").resolve(KeyStroke::plain(Key::Char(',')));
            sequence.strokes()[0]
        };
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
        assert_eq!(caps(&keymap, &[stroke("g"), stroke("p")]), ["g", "p"]);
        // `<C-l>` moves to the queue, so `<D-l>` needs Super away from macOS.
        assert!(control_taken(&keymap, &stroke("<D-l>")));
        assert!(!control_taken(&keymap, &stroke("<D-q>")));
    }

    #[test]
    fn typed_text_is_marked_in_the_line() {
        let (found, _) = sheet(&Keymap::default(), &typed("shuffle"));
        let row =
            found.iter().flat_map(|section| &section.rows).find(|row| row.label.contains("shuffle")).expect("row");
        let start = row.label.find("shuffle").expect("the word");
        assert_eq!(row.matches.len(), 1);
        assert_eq!(row.matches[0], start..start + "shuffle".len());
    }

    #[test]
    fn the_sheet_lists_every_context_of_the_keymap() {
        let sections = sections(&Keymap::default());
        let titles: Vec<&str> = sections.iter().map(|section| section.title.as_ref()).collect();
        assert_eq!(titles[..2], ["Everywhere", "Grid"]);
        let everywhere = &sections[0].rows;
        // The lines say what the keys do in short words, not the commands' names.
        let label = |command: Command| command.label();
        let next = everywhere.iter().find(|row| *row.label == *label(Command::Next)).expect("next is bound");
        assert!(next.keys.iter().any(|key| *key == [SharedString::from("]")]));
        assert!(everywhere.iter().any(|row| *row.label == *label(Command::ToggleFormatInfo)));
    }

    fn typed(text: &str) -> SheetSearch {
        let mut search = SheetSearch::default();
        for c in text.chars() {
            let key = if c == ' ' { Key::Space } else { Key::Char(c.to_ascii_lowercase()) };
            let shift = Modifiers { shift: c.is_uppercase(), ..Modifiers::NONE };
            search.type_key(&c.to_string(), (KeyStroke::new(shift, key), None));
        }
        search
    }

    fn lit(sections: &[KeyHelpSection]) -> Vec<(String, String)> {
        sections
            .iter()
            .flat_map(|section| {
                section
                    .rows
                    .iter()
                    .filter(|row| !row.hits.is_empty())
                    .map(|row| (section.title.to_string(), row.label.to_string()))
            })
            .collect()
    }

    #[test]
    fn typed_keys_light_their_command_first() {
        let keymap = Keymap::default();
        let (found, line) = sheet(&keymap, &typed("gp"));
        let playing = Command::GotoPlaying.label();
        assert_eq!(found[0].rows[0].label.as_ref(), playing, "the line of `g p` comes first");
        assert_eq!(found[0].rows[0].hits.len(), 1);
        assert_eq!(found[0].rows[0].keys[found[0].rows[0].hits[0]], ["g", "p"], "one cap per key");
        assert!(lit(&found).iter().all(|(_, label)| *label == playing), "{:?}", lit(&found));
        assert_eq!(line.text.as_ref(), "gp");

        // `g` alone starts many: all of them are lit.
        let (found, _) = sheet(&keymap, &typed("g"));
        assert!(lit(&found).len() > 5);
    }

    #[test]
    fn text_finds_commands_by_what_they_do() {
        let keymap = Keymap::default();
        let (found, line) = sheet(&keymap, &typed("shuffle"));
        assert!(found.iter().flat_map(|section| &section.rows).any(|row| row.label.contains("shuffle")), "{found:?}");
        assert!(lit(&found).is_empty(), "no key sequence spells shuffle");
        assert!(line.note.ends_with("line") || line.note.ends_with("lines"), "{}", line.note);
        let (found, line) = sheet(&keymap, &typed("qqqzzzq"));
        assert!(found.is_empty());
        assert_eq!(line.note.as_ref(), "nothing found");
        // Backspace takes back what was typed, and Esc clears it all.
        let mut search = typed("gpx");
        search.backspace();
        assert_eq!(search, typed("gp"));
        search.clear();
        assert!(search.is_empty());
    }

    #[test]
    fn a_pressed_chord_lights_every_context_that_binds_it() {
        let keymap = Keymap::default();
        let mut search = typed("abc");
        let ctrl_d = KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, Key::Char('d'));
        search.press((ctrl_d, None));
        let (found, line) = sheet(&keymap, &search);
        assert_eq!(line.chord, Some(cap(&ctrl_d)));
        assert_eq!(line.text.as_ref(), "", "a chord replaces the text");
        let lit = lit(&found);
        assert!(!lit.is_empty());
        assert_eq!(lit[0].0, "Everywhere");
        // Every line stays; the lit ones lead their sections.
        let all: usize = sections(&keymap).iter().map(|section| section.rows.len()).sum();
        assert_eq!(found.iter().map(|section| section.rows.len()).sum::<usize>(), all);
        assert!(found[0].rows[0].hits.len() == 1);
        // Read another way (Control as Command away from macOS), the key still counts.
        let ctrl_q = KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, Key::Char('q'));
        let cmd_q = KeyStroke::new(Modifiers { cmd: true, ..Modifiers::NONE }, Key::Char('q'));
        search.press((ctrl_q, Some(cmd_q)));
        let (found, line) = sheet(&keymap, &search);
        assert_eq!(line.note.as_ref(), "1 key", "{found:?}");
        // A key nothing binds says so.
        search.press((KeyStroke::plain(Key::F(13)), None));
        assert_eq!(sheet(&keymap, &search).1.note.as_ref(), "not bound");
        // Backspace takes the chord back.
        search.backspace();
        assert!(search.is_empty());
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
