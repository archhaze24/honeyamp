//! `[hotkeys]`: keys that work in every application, not only while honeyamp has the
//! focus, such as the one that opens the search popup.
//!
//! A hotkey is one key with its modifiers, written in the same notation as the keymap
//! (`<A-Space>`, `<C-S-p>`, `<F8>`), bound to a command as typed on the `:` command line.
//! Sequences and `<leader>` are not possible: the operating system reports single key
//! presses. The file's bindings change the defaults per key; `""` removes a default.

use std::collections::BTreeMap;

use crate::command::{self, Command, ParseError};
use crate::keys::{KeyError, KeyStroke};

/// The default search popup hotkey and its command. GNOME and Windows reserve Alt-Space
/// for the window menu. Playback has no default global shortcuts.
pub fn default_popup_hotkey() -> (&'static str, &'static str) {
    let gnome =
        cfg!(target_os = "linux") && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| is_gnome(&desktop));
    (popup_key(cfg!(windows) || gnome), "toggle-search-popup")
}

fn is_gnome(desktop: &str) -> bool {
    desktop.split(':').any(|name| name.trim().eq_ignore_ascii_case("GNOME"))
}

fn popup_key(alt_space_reserved: bool) -> &'static str {
    if alt_space_reserved { "<C-A-Space>" } else { "<A-Space>" }
}

/// Commands that are useful as hotkeys, offered as commented examples in the default
/// config file.
pub const HOTKEY_EXAMPLES: &[(&str, &str)] = &[
    ("<C-A-p>", "play-pause"),
    ("<C-A-Right>", "next"),
    ("<C-A-Left>", "previous"),
    ("<C-A-Up>", "volume +5"),
    ("<C-A-Down>", "volume -5"),
];

/// A hotkey of the config file that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyError {
    /// The key is not a single key.
    #[error("invalid hotkey {keys:?} in [hotkeys]: {source}")]
    Keys {
        /// The key as written.
        keys: String,
        /// Why it is invalid.
        #[source]
        source: KeyError,
    },
    /// The command cannot be parsed.
    #[error("invalid command for {keys:?} in [hotkeys]: {source}")]
    Command {
        /// The key as written.
        keys: String,
        /// Why the command is invalid.
        #[source]
        source: ParseError,
    },
}

/// The hotkeys: one command per key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkeys {
    bindings: BTreeMap<KeyStroke, Command>,
}

impl Default for Hotkeys {
    /// The default hotkeys.
    fn default() -> Self {
        let bindings = [default_popup_hotkey()]
            .into_iter()
            // The defaults are checked by the tests; a broken one is skipped, not fatal.
            .filter_map(|(keys, text)| Some((keys.parse::<KeyStroke>().ok()?, command::parse(text).ok()?)))
            .collect();
        Hotkeys { bindings }
    }
}

impl Hotkeys {
    /// The defaults changed by the bindings of the `[hotkeys]` table.
    pub(crate) fn from_raw(raw: &BTreeMap<String, String>) -> Result<Hotkeys, HotkeyError> {
        Self::with_default(raw, default_popup_hotkey().0)
    }

    fn with_default(raw: &BTreeMap<String, String>, popup: &str) -> Result<Hotkeys, HotkeyError> {
        let mut bindings = BTreeMap::new();
        for (keys, text) in raw {
            let stroke =
                keys.parse::<KeyStroke>().map_err(|source| HotkeyError::Keys { keys: keys.clone(), source })?;
            if text.trim().is_empty() {
                bindings.insert(stroke, None);
                continue;
            }
            let command = command::parse(text).map_err(|source| HotkeyError::Command { keys: keys.clone(), source })?;
            bindings.insert(stroke, Some(command));
        }
        if !bindings.values().any(|command| command.as_ref() == Some(&Command::ToggleSearchPopup))
            && let Ok(stroke) = popup.parse()
        {
            bindings.entry(stroke).or_insert(Some(Command::ToggleSearchPopup));
        }
        Ok(Hotkeys {
            bindings: bindings.into_iter().filter_map(|(stroke, command)| Some((stroke, command?))).collect(),
        })
    }

    /// Every hotkey with its command, in key order.
    pub fn bindings(&self) -> impl Iterator<Item = (&KeyStroke, &Command)> {
        self.bindings.iter()
    }

    /// The command bound to a key.
    pub fn get(&self, stroke: &KeyStroke) -> Option<&Command> {
        self.bindings.get(stroke)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(bindings: &[(&str, &str)]) -> BTreeMap<String, String> {
        bindings.iter().map(|&(k, c)| (k.to_string(), c.to_string())).collect()
    }

    fn key(text: &str) -> KeyStroke {
        text.parse().expect("valid key")
    }

    #[test]
    fn defaults_and_examples_are_valid() {
        for &(keys, text) in [default_popup_hotkey()].iter().chain(HOTKEY_EXAMPLES) {
            keys.parse::<KeyStroke>().unwrap_or_else(|e| panic!("{keys}: {e}"));
            command::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        }
        let hotkeys = Hotkeys::default();
        assert_eq!(hotkeys.bindings().count(), 1);
        let popup = default_popup_hotkey().0;
        assert_eq!(hotkeys.get(&key(popup)), Some(&Command::ToggleSearchPopup));
        assert_eq!(hotkeys.get(&key("<C-A-p>")), None, "playback is unbound by default");
    }

    #[test]
    fn gnome_uses_control_alt_space() {
        for desktop in ["GNOME", "ubuntu:GNOME", "ubuntu:gNoMe"] {
            assert!(is_gnome(desktop));
            let hotkeys = Hotkeys::with_default(&raw(&[]), popup_key(is_gnome(desktop))).expect("valid");
            assert_eq!(hotkeys.get(&key("<C-A-Space>")), Some(&Command::ToggleSearchPopup));
            let custom = raw(&[("<A-Space>", "toggle-search-popup")]);
            let hotkeys = Hotkeys::with_default(&custom, popup_key(is_gnome(desktop))).expect("valid");
            assert_eq!(hotkeys.get(&key("<A-Space>")), Some(&Command::ToggleSearchPopup));
            assert_eq!(hotkeys.get(&key("<C-A-Space>")), None);
        }
        for desktop in ["", "KDE", "sway", "Hyprland", "GNOME-like"] {
            assert!(!is_gnome(desktop));
            let hotkeys = Hotkeys::with_default(&raw(&[]), popup_key(is_gnome(desktop))).expect("valid");
            assert_eq!(hotkeys.get(&key("<A-Space>")), Some(&Command::ToggleSearchPopup));
        }
    }

    #[test]
    fn the_file_changes_the_defaults() {
        let hotkeys =
            Hotkeys::from_raw(&raw(&[("<A-Space>", ""), ("<C-S-Space>", "toggle-search-popup"), ("<F8>", "next")]))
                .expect("valid");
        assert_eq!(hotkeys.get(&key("<A-Space>")), None);
        assert_eq!(hotkeys.get(&key("<C-S-Space>")), Some(&Command::ToggleSearchPopup));
        assert_eq!(hotkeys.get(&key("<F8>")), Some(&Command::Next));
    }

    #[test]
    fn sequences_leaders_and_bad_commands_are_refused() {
        for keys in ["g g", "<leader>", "<Nope>"] {
            let error = Hotkeys::from_raw(&raw(&[(keys, "next")])).expect_err("refused");
            assert!(matches!(error, HotkeyError::Keys { .. }), "{keys}: {error}");
        }
        let error = Hotkeys::from_raw(&raw(&[("<F8>", "jump")])).expect_err("refused");
        assert!(matches!(error, HotkeyError::Command { .. }));
    }
}
