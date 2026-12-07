//! The keys as the window shows them: the sheet that `?` lays over the main window
//! and the which-key panel of a pending sequence, both made from the keymap in use, so
//! that they show the keys as they are bound.

use std::collections::BTreeMap;

use gpui::SharedString;
use honeyamp_core::command::Command;
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_ui::key_help::{KeyHelpRow, KeyHelpSection};
use honeyamp_ui::which_key::NextKey;

/// The line under the sheet.
pub(super) const FOOTER: &str = "Esc or ? closes this sheet. Type : and a command name to run any command.";

/// The contexts shown, in order, with their headings.
const CONTEXTS: [(Context, &str); 7] = [
    (Context::Global, "Everywhere"),
    (Context::Grid, "Album grid"),
    (Context::Album, "Tracks of an open album"),
    (Context::Queue, "Queue"),
    (Context::Lyrics, "Lyrics"),
    (Context::LyricsFullscreen, "Full-screen lyrics"),
    (Context::Filter, "Filter field"),
];

/// The sections of the sheet: one per context, one line per command with all the keys
/// bound to it there, the commands in alphabetical order.
pub(super) fn sections(keymap: &Keymap) -> Vec<KeyHelpSection> {
    CONTEXTS
        .iter()
        .map(|(context, title)| {
            let mut by_command: BTreeMap<String, Vec<SharedString>> = BTreeMap::new();
            for (keys, command) in keymap.bindings(*context) {
                by_command.entry(command.label()).or_default().push(sequence_text(keys.strokes()).into());
            }
            KeyHelpSection {
                title: (*title).into(),
                rows: by_command.into_iter().map(|(label, keys)| KeyHelpRow { keys, label: label.into() }).collect(),
            }
        })
        .filter(|section| !section.rows.is_empty())
        .collect()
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
    fn the_sheet_lists_every_context_of_the_keymap() {
        let sections = sections(&Keymap::default());
        let titles: Vec<&str> = sections.iter().map(|section| section.title.as_ref()).collect();
        assert_eq!(titles[..2], ["Everywhere", "Album grid"]);
        let everywhere = &sections[0].rows;
        // The lines say what the keys do in short words, not the commands' names.
        let label = |command: Command| command.label();
        let next = everywhere.iter().find(|row| *row.label == *label(Command::Next)).expect("next is bound");
        assert!(next.keys.iter().any(|key| key.as_ref() == "]"));
        assert!(everywhere.iter().any(|row| *row.label == *label(Command::ToggleFormatInfo)));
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
