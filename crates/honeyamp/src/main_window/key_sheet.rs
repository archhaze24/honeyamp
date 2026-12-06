//! The sheet of keys that `?` lays over the main window, made from the keymap in use
//! and the app's own bindings, so that it shows the keys as they are bound.

use std::collections::BTreeMap;

use gpui::SharedString;
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeySequence, KeyStroke};
use honeyamp_ui::key_help::{KeyHelpRow, KeyHelpSection};

use crate::bindings::{self, Bound};

/// The line under the sheet.
pub(super) const FOOTER: &str = "Esc or ? closes this sheet. Type : and a command name to run any command.";

/// The contexts shown, in order, with their headings.
const CONTEXTS: [(Context, &str); 5] = [
    (Context::Global, "Everywhere"),
    (Context::Grid, "Album grid"),
    (Context::Album, "Tracks of an open album"),
    (Context::Queue, "Queue"),
    (Context::Lyrics, "Lyrics"),
];

/// The sections of the sheet: one per context, one line per command with all the keys
/// bound to it there, the commands in alphabetical order.
pub(super) fn sections(keymap: &Keymap) -> Vec<KeyHelpSection> {
    CONTEXTS
        .iter()
        .map(|(context, title)| {
            let core = keymap.bindings(*context).map(|(keys, command)| (keys.clone(), Bound::Core(command.clone())));
            let mut by_command: BTreeMap<String, Vec<SharedString>> = BTreeMap::new();
            for (keys, bound) in core.chain(bindings::bindings(keymap, *context)) {
                by_command.entry(bound.to_string()).or_default().push(sequence_text(&keys).into());
            }
            KeyHelpSection {
                title: (*title).into(),
                rows: by_command.into_iter().map(|(label, keys)| KeyHelpRow { keys, label: label.into() }).collect(),
            }
        })
        .filter(|section| !section.rows.is_empty())
        .collect()
}

/// A key sequence as the sheet shows it: the keys separated by spaces, named as on a
/// keyboard (`Space f`, `Ctrl-d`, `↓`).
fn sequence_text(keys: &KeySequence) -> String {
    keys.strokes().iter().map(stroke_text).collect::<Vec<_>>().join(" ")
}

/// One key as the sheet shows it.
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
    use honeyamp_core::keys::KeyTokens;

    fn shown(keys: &str) -> String {
        sequence_text(&keys.parse::<KeyTokens>().expect("valid keys").resolve(KeyStroke::plain(Key::Space)))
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
    fn the_sheet_lists_every_context_and_the_app_keys() {
        let sections = sections(&Keymap::default());
        let titles: Vec<&str> = sections.iter().map(|section| section.title.as_ref()).collect();
        assert_eq!(titles, ["Everywhere", "Album grid", "Tracks of an open album", "Queue", "Lyrics"]);
        let everywhere = &sections[0].rows;
        let next = everywhere.iter().find(|row| row.label.as_ref() == "next").expect("next is bound");
        assert!(next.keys.iter().any(|key| key.as_ref() == ">") && next.keys.iter().any(|key| key.as_ref() == "]"));
        assert!(everywhere.iter().any(|row| row.label.as_ref() == "toggle-format-info"));
        let album = &sections[2].rows;
        assert!(
            album.iter().any(|row| row.label.as_ref() == "move left" && row.keys.iter().any(|k| k.as_ref() == "h"))
        );
    }
}
