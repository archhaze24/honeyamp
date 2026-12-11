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

const ALT_SPACE: &str = "<A-Space>";
const CONTROL_ALT_SPACE: &str = "<C-A-Space>";

/// The default search popup hotkey and its command. Linux and Windows use Ctrl+Alt+Space
/// to avoid the window menu. On macOS the default is Option+Space.
pub fn default_popup_hotkey() -> (&'static str, &'static str) {
    let key = if cfg!(any(target_os = "linux", windows)) { CONTROL_ALT_SPACE } else { ALT_SPACE };
    (key, "search-popup")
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
        Self::with_default(raw, default_popup_hotkey().0, cfg!(target_os = "linux"))
    }

    fn with_default(
        raw: &BTreeMap<String, String>,
        popup: &str,
        honor_legacy_popup_key: bool,
    ) -> Result<Hotkeys, HotkeyError> {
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
        // Alt+Space used to be the default on many Linux desktops. Keep an existing
        // replacement or removal of that shortcut effective after the default changes.
        let legacy_override =
            honor_legacy_popup_key && ALT_SPACE.parse::<KeyStroke>().is_ok_and(|stroke| bindings.contains_key(&stroke));
        if !legacy_override
            && !bindings.values().any(|command| command.as_ref() == Some(&Command::ToggleSearchPopup))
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
    fn the_default_shortcut_is_platform_specific() {
        let (popup, _) = default_popup_hotkey();
        if cfg!(any(target_os = "linux", windows)) {
            assert_eq!(popup, "<C-A-Space>");
        } else {
            assert_eq!(popup, "<A-Space>");
        }
    }

    #[test]
    fn explicit_popup_bindings_replace_the_default() {
        let custom = raw(&[("<F7>", "toggle-search-popup"), ("<F8>", "toggle-popup")]);
        for (popup, legacy) in [(ALT_SPACE, false), (CONTROL_ALT_SPACE, true), (CONTROL_ALT_SPACE, false)] {
            let hotkeys = Hotkeys::with_default(&custom, popup, legacy).expect("valid");
            assert_eq!(hotkeys.get(&key("<F7>")), Some(&Command::ToggleSearchPopup));
            assert_eq!(hotkeys.get(&key("<F8>")), Some(&Command::ToggleSearchPopup));
            assert_eq!(hotkeys.get(&key(popup)), None);
            assert_eq!(hotkeys.bindings().count(), 2);
        }
    }

    #[test]
    fn the_current_default_can_be_removed_or_replaced() {
        for (popup, legacy) in [(ALT_SPACE, false), (CONTROL_ALT_SPACE, true), (CONTROL_ALT_SPACE, false)] {
            let hotkeys = Hotkeys::with_default(&raw(&[(popup, "")]), popup, legacy).expect("valid");
            assert_eq!(hotkeys.bindings().count(), 0);

            let hotkeys = Hotkeys::with_default(&raw(&[(popup, "next")]), popup, legacy).expect("valid");
            assert_eq!(hotkeys.get(&key(popup)), Some(&Command::Next));
            assert_eq!(hotkeys.bindings().count(), 1);
        }
    }

    #[test]
    fn linux_preserves_legacy_replacements_and_opt_outs() {
        let opt_out = raw(&[("<a-space>", "")]);
        let linux = Hotkeys::with_default(&opt_out, CONTROL_ALT_SPACE, true).expect("valid");
        assert_eq!(linux.bindings().count(), 0);

        let windows = Hotkeys::with_default(&opt_out, CONTROL_ALT_SPACE, false).expect("valid");
        assert_eq!(windows.get(&key("<C-A-Space>")), Some(&Command::ToggleSearchPopup));

        let old_popup = raw(&[("<A-Space>", "toggle-search-popup")]);
        let linux = Hotkeys::with_default(&old_popup, CONTROL_ALT_SPACE, true).expect("valid");
        assert_eq!(linux.get(&key("<A-Space>")), Some(&Command::ToggleSearchPopup));
        assert_eq!(linux.bindings().count(), 1);

        let replacement = raw(&[("<A-Space>", "next")]);
        let linux = Hotkeys::with_default(&replacement, CONTROL_ALT_SPACE, true).expect("valid");
        assert_eq!(linux.get(&key("<A-Space>")), Some(&Command::Next));
        assert_eq!(linux.get(&key("<C-A-Space>")), None);

        let explicit = raw(&[("<A-Space>", ""), ("<C-A-Space>", "search-popup")]);
        let linux = Hotkeys::with_default(&explicit, CONTROL_ALT_SPACE, true).expect("valid");
        assert_eq!(linux.get(&key("<A-Space>")), None);
        assert_eq!(linux.get(&key("<C-A-Space>")), Some(&Command::ToggleSearchPopup));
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
