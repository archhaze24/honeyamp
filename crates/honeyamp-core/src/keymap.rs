//! The keymap: which key sequence runs which command, per context.
//!
//! Bindings are grouped by [`Context`], the part of the window that has the keyboard
//! focus. The global context applies everywhere except in the text-input contexts (the
//! search popup and the command line), where typed characters are text; a binding of the
//! focused context wins over a global one for the same keys.
//!
//! The UI feeds keys to [`Keymap::lookup`] one at a time, keeping the keys typed so far
//! while the answer is [`KeyMatch::Pending`]. For a sequence that is both bound and the
//! start of a longer binding ([`KeyMatch::CommandOrPending`]), it runs the command after a
//! short timeout or when the next key does not continue a binding, as vim does.
//!
//! While keys are pending, [`Keymap::continuations`] lists what can follow them, for a
//! which-key popup.
//!
//! # The default bindings
//!
//! [`DEFAULT_BINDINGS`] follow a few rules:
//!
//! - Everything done often is one key: `<Space>` plays and pauses, `]` and `[` go to the
//!   next and previous track, `i` and `a` queue the selection next or at the end, `s`
//!   cycles shuffle, `/` filters the view.
//! - Navigation is vim's, in every context that is not text input: `h` `j` `k` `l` and the
//!   arrows (`h` and `l` also move between the areas of the window), `gg` and `G`,
//!   `<C-d>` and `<C-u>`, counts such as `5j`. Digits are left free for counts.
//! - The usual macOS shortcuts work with Command (`<D-…>`): `<D-w>`, `<D-q>`, `<D-,>`,
//!   `<D-f>`, `<D-1>` to `<D-6>`, `<D-=>` and `<D-->`. An interface on another platform
//!   reads Command bindings with Control where that is the platform's habit.
//! - The few sequences have a prefix that means something: `g` goes somewhere (`gg`, `gt`,
//!   `gp`), `dd` removes from the queue, and the leader (`,`) switches parts of the window
//!   on and off.
//!
//! The config file adds to them and overrides them per key; binding a key to an empty
//! string removes its default.

use std::collections::BTreeMap;
use std::ops::Bound;

use serde::Deserialize;

use crate::command::{self, Command, ParseError};
use crate::keys::{Key, KeyError, KeySequence, KeyStroke, KeyTokens};

/// The part of the window that has the keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Context {
    /// Everywhere except text input.
    Global,
    /// The album grid.
    Grid,
    /// The track list of an open album.
    Album,
    /// The queue panel.
    Queue,
    /// The lyrics panel.
    Lyrics,
    /// The search popup (text input).
    Search,
    /// The `:` command line (text input).
    CommandLine,
    /// The filter field of the view (text input).
    Filter,
}

impl Context {
    /// Every context, in the order the config file lists them.
    pub const ALL: [Context; 8] = [
        Context::Global,
        Context::Grid,
        Context::Album,
        Context::Queue,
        Context::Lyrics,
        Context::Search,
        Context::CommandLine,
        Context::Filter,
    ];

    /// The name of the context's table in the config file: `[keymap.<name>]`.
    pub fn name(self) -> &'static str {
        match self {
            Context::Global => "global",
            Context::Grid => "grid",
            Context::Album => "album",
            Context::Queue => "queue",
            Context::Lyrics => "lyrics",
            Context::Search => "search",
            Context::CommandLine => "command-line",
            Context::Filter => "filter",
        }
    }

    /// Whether typed characters are text here, so global bindings do not apply.
    pub fn is_text_input(self) -> bool {
        matches!(self, Context::Search | Context::CommandLine | Context::Filter)
    }
}

/// The default bindings: context, keys and command. `<leader>` is the configured leader.
/// See the [module documentation](self) for the rules they follow.
pub const DEFAULT_BINDINGS: &[(Context, &str, &str)] = &[
    // Playback.
    (Context::Global, "<Space>", "play-pause"),
    (Context::Global, "]", "next"),
    (Context::Global, "[", "previous"),
    (Context::Global, "<S-Right>", "seek +10"),
    (Context::Global, "<S-Left>", "seek -10"),
    (Context::Global, "+", "volume +5"),
    (Context::Global, "=", "volume +5"),
    (Context::Global, "-", "volume -5"),
    (Context::Global, "m", "mute"),
    (Context::Global, "s", "shuffle"),
    (Context::Global, "r", "queue-random-album"),
    (Context::Global, "}", "lyrics-offset +0.1"),
    (Context::Global, "{", "lyrics-offset -0.1"),
    // The window.
    (Context::Global, "/", "filter"),
    (Context::Global, "n", "search-next"),
    (Context::Global, "N", "search-previous"),
    (Context::Global, ":", "command-line"),
    (Context::Global, "?", "help"),
    (Context::Global, "I", "toggle-format-info"),
    (Context::Global, "f", "toggle-lyrics-fullscreen"),
    (Context::Global, "<Tab>", "focus-next"),
    (Context::Global, "<S-Tab>", "focus-previous"),
    // Navigation, the same in every area.
    (Context::Global, "h", "move left"),
    (Context::Global, "j", "move down"),
    (Context::Global, "k", "move up"),
    (Context::Global, "l", "move right"),
    (Context::Global, "<Left>", "move left"),
    (Context::Global, "<Down>", "move down"),
    (Context::Global, "<Up>", "move up"),
    (Context::Global, "<Right>", "move right"),
    (Context::Global, "g g", "top"),
    (Context::Global, "G", "bottom"),
    (Context::Global, "<Home>", "top"),
    (Context::Global, "<End>", "bottom"),
    (Context::Global, "<C-d>", "half-page down"),
    (Context::Global, "<C-u>", "half-page up"),
    (Context::Global, "<PageDown>", "page down"),
    (Context::Global, "<PageUp>", "page up"),
    (Context::Global, "<Enter>", "activate"),
    (Context::Global, "<Esc>", "close"),
    // `g`: go somewhere.
    (Context::Global, "g t", "next-view"),
    (Context::Global, "g T", "previous-view"),
    (Context::Global, "g p", "goto-playing"),
    // The leader: parts of the window and what is done seldom.
    (Context::Global, "<leader> h", "toggle-panel left"),
    (Context::Global, "<leader> l", "toggle-panel right"),
    (Context::Global, "<leader> w", "toggle-waveform"),
    (Context::Global, "<leader> v", "toggle-spectrum"),
    (Context::Global, "<leader> f", "toggle-search-popup"),
    (Context::Global, "<leader> x", "stop"),
    (Context::Global, "<leader> c", "queue-clear"),
    (Context::Global, "<leader> o", "open-config"),
    (Context::Global, "<leader> r", "reload-config"),
    // Command (macOS); Control elsewhere where that is the habit.
    (Context::Global, "<D-q>", "quit"),
    (Context::Global, "<D-w>", "close-window"),
    (Context::Global, "<D-m>", "minimize"),
    (Context::Global, "<D-h>", "hide"),
    (Context::Global, "<C-D-f>", "toggle-fullscreen"),
    (Context::Global, "<D-,>", "open-config"),
    (Context::Global, "<D-f>", "filter"),
    (Context::Global, "<D-l>", "goto-playing"),
    (Context::Global, "<D-Right>", "next"),
    (Context::Global, "<D-Left>", "previous"),
    (Context::Global, "<D-Up>", "volume +5"),
    (Context::Global, "<D-Down>", "volume -5"),
    (Context::Global, "<D-=>", "zoom in"),
    (Context::Global, "<D-+>", "zoom in"),
    (Context::Global, "<D-->", "zoom out"),
    (Context::Global, "<D-0>", "zoom reset"),
    (Context::Global, "<D-1>", "view 1"),
    (Context::Global, "<D-2>", "view 2"),
    (Context::Global, "<D-3>", "view 3"),
    (Context::Global, "<D-4>", "view 4"),
    (Context::Global, "<D-5>", "view 5"),
    (Context::Global, "<D-6>", "view 6"),
    // The grid: Enter opens, Shift+Enter plays.
    (Context::Grid, "<Enter>", "open"),
    (Context::Grid, "<S-Enter>", "play-album"),
    (Context::Grid, "i", "play-next"),
    (Context::Grid, "a", "queue-add"),
    // An open album: Enter plays from the track.
    (Context::Album, "<S-Enter>", "play-album"),
    (Context::Album, "i", "play-next"),
    (Context::Album, "a", "queue-add"),
    // The queue.
    (Context::Queue, "d d", "queue-remove"),
    (Context::Queue, "x", "queue-remove"),
    (Context::Queue, "<Del>", "queue-remove"),
    (Context::Queue, "<Esc>", "focus grid"),
    // The lyrics.
    (Context::Lyrics, "<BS>", "lyrics-offset 0"),
    (Context::Lyrics, "<Esc>", "focus grid"),
    // The search popup.
    (Context::Search, "<Esc>", "close"),
    (Context::Search, "<Enter>", "activate"),
    (Context::Search, "<S-Enter>", "queue-add"),
    (Context::Search, "<C-Enter>", "play-next"),
    (Context::Search, "<Down>", "move down"),
    (Context::Search, "<Up>", "move up"),
    (Context::Search, "<C-n>", "move down"),
    (Context::Search, "<C-p>", "move up"),
    (Context::Search, "<C-j>", "move down"),
    (Context::Search, "<C-k>", "move up"),
    // The command line, with its suggestions.
    (Context::CommandLine, "<Esc>", "close"),
    (Context::CommandLine, "<C-c>", "close"),
    (Context::CommandLine, "<Enter>", "activate"),
    (Context::CommandLine, "<Tab>", "move down"),
    (Context::CommandLine, "<S-Tab>", "move up"),
    (Context::CommandLine, "<Down>", "move down"),
    (Context::CommandLine, "<Up>", "move up"),
    // The filter field: Enter keeps the filter and goes to the grid, Esc removes it.
    (Context::Filter, "<Esc>", "filter-clear"),
    (Context::Filter, "<Enter>", "focus grid"),
    (Context::Filter, "<Down>", "search-next"),
    (Context::Filter, "<Up>", "search-previous"),
    (Context::Filter, "<C-n>", "search-next"),
    (Context::Filter, "<C-p>", "search-previous"),
];

/// The default leader key, written in key notation.
pub const DEFAULT_LEADER: &str = ",";

/// What the keys typed so far mean in a context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMatch<'a> {
    /// No binding starts with these keys.
    None,
    /// These keys start one or more longer bindings: wait for the next key.
    Pending,
    /// These keys are bound to a command and start no longer binding.
    Command(&'a Command),
    /// These keys are bound to a command and also start a longer binding.
    CommandOrPending(&'a Command),
}

/// A binding of the config file that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeymapError {
    /// The leader is not a single key.
    #[error("invalid leader key {text:?}: {source}")]
    Leader {
        /// The leader as written.
        text: String,
        /// Why it is invalid.
        #[source]
        source: KeyError,
    },
    /// A key sequence that cannot be read.
    #[error("invalid key sequence {keys:?} in [keymap.{}]: {source}", .context.name())]
    Keys {
        /// The context of the binding.
        context: Context,
        /// The keys as written.
        keys: String,
        /// Why they are invalid.
        #[source]
        source: KeyError,
    },
    /// A command that cannot be parsed.
    #[error("invalid command for {keys:?} in [keymap.{}]: {source}", .context.name())]
    Command {
        /// The context of the binding.
        context: Context,
        /// The keys as written.
        keys: String,
        /// Why the command is invalid.
        #[source]
        source: ParseError,
    },
}

/// The `[keymap]` table of the config file, before it is checked.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawKeymap {
    pub leader: Option<String>,
    pub global: BTreeMap<String, String>,
    pub grid: BTreeMap<String, String>,
    pub album: BTreeMap<String, String>,
    pub queue: BTreeMap<String, String>,
    pub lyrics: BTreeMap<String, String>,
    pub search: BTreeMap<String, String>,
    #[serde(rename = "command-line")]
    pub command_line: BTreeMap<String, String>,
    pub filter: BTreeMap<String, String>,
}

impl RawKeymap {
    fn table(&self, context: Context) -> &BTreeMap<String, String> {
        match context {
            Context::Global => &self.global,
            Context::Grid => &self.grid,
            Context::Album => &self.album,
            Context::Queue => &self.queue,
            Context::Lyrics => &self.lyrics,
            Context::Search => &self.search,
            Context::CommandLine => &self.command_line,
            Context::Filter => &self.filter,
        }
    }
}

/// A key that can follow the keys typed so far, for a which-key popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Continuation<'a> {
    /// The next key.
    pub key: KeyStroke,
    /// The command the keys typed and this one run, if they are bound.
    pub command: Option<&'a Command>,
    /// What the command does, from the registry; empty without a command.
    pub description: &'static str,
    /// How many longer bindings start with the keys typed and this one: more than zero
    /// makes it a prefix of its own.
    pub longer: usize,
}

/// The keymap: bindings per context, with the leader resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    leader: KeyStroke,
    bindings: BTreeMap<Context, BTreeMap<KeySequence, Command>>,
}

impl Default for Keymap {
    /// The default bindings with the default leader, `,`.
    fn default() -> Self {
        Keymap::with_defaults(KeyStroke::plain(Key::Char(',')))
    }
}

impl Keymap {
    /// The default bindings with `leader` as the leader key.
    pub fn with_defaults(leader: KeyStroke) -> Keymap {
        let mut bindings: BTreeMap<Context, BTreeMap<KeySequence, Command>> = BTreeMap::new();
        for &(context, keys, command_text) in DEFAULT_BINDINGS {
            // The defaults are checked by the tests; a broken one is skipped, not fatal.
            if let (Ok(tokens), Ok(command)) = (keys.parse::<KeyTokens>(), command::parse(command_text)) {
                bindings.entry(context).or_default().insert(tokens.resolve(leader), command);
            }
        }
        Keymap { leader, bindings }
    }

    /// Builds the keymap of the config file: the defaults, with the file's leader, changed
    /// by the file's bindings.
    pub(crate) fn from_raw(raw: &RawKeymap) -> Result<Keymap, KeymapError> {
        let leader_text = raw.leader.as_deref().unwrap_or(DEFAULT_LEADER);
        let leader = leader_text
            .parse::<KeyStroke>()
            .map_err(|source| KeymapError::Leader { text: leader_text.to_string(), source })?;
        let mut keymap = Keymap::with_defaults(leader);
        for context in Context::ALL {
            for (keys, command_text) in raw.table(context) {
                let tokens = keys.parse::<KeyTokens>().map_err(|source| KeymapError::Keys {
                    context,
                    keys: keys.clone(),
                    source,
                })?;
                let sequence = tokens.resolve(leader);
                let table = keymap.bindings.entry(context).or_default();
                if command_text.trim().is_empty() {
                    table.remove(&sequence);
                    continue;
                }
                let command = command::parse(command_text).map_err(|source| KeymapError::Command {
                    context,
                    keys: keys.clone(),
                    source,
                })?;
                table.insert(sequence, command);
            }
        }
        Ok(keymap)
    }

    /// The leader key.
    pub fn leader(&self) -> KeyStroke {
        self.leader
    }

    /// The bindings of one context (without the global ones), in key order.
    pub fn bindings(&self, context: Context) -> impl Iterator<Item = (&KeySequence, &Command)> {
        self.bindings.get(&context).into_iter().flatten()
    }

    /// The tables that apply in `context`, the context's own first.
    fn tables(&self, context: Context) -> impl Iterator<Item = &BTreeMap<KeySequence, Command>> + Clone {
        let global = (context != Context::Global && !context.is_text_input())
            .then(|| self.bindings.get(&Context::Global))
            .flatten();
        [self.bindings.get(&context), global].into_iter().flatten()
    }

    /// The keys that can follow `prefix` in `context`, in key order, each once: the
    /// commands they complete and how many longer bindings they start. A binding of the
    /// context hides a global one for the same keys. Empty when nothing starts with
    /// `prefix`.
    pub fn continuations(&self, context: Context, prefix: &[KeyStroke]) -> Vec<Continuation<'_>> {
        let mut next: BTreeMap<KeyStroke, Continuation<'_>> = BTreeMap::new();
        // Sequences already counted, so that a global one hidden by the context's is not.
        let mut seen: std::collections::HashSet<&KeySequence> = std::collections::HashSet::new();
        for table in self.tables(context) {
            let longer = table
                .range::<[KeyStroke], _>((Bound::Excluded(prefix), Bound::Unbounded))
                .take_while(|(sequence, _)| sequence.strokes().starts_with(prefix));
            for (sequence, command) in longer {
                if !seen.insert(sequence) {
                    continue;
                }
                let Some(&key) = sequence.strokes().get(prefix.len()) else { continue };
                let entry = next.entry(key).or_insert(Continuation { key, command: None, description: "", longer: 0 });
                if sequence.strokes().len() == prefix.len() + 1 {
                    entry.command = Some(command);
                    entry.description = command::find(command.name()).map_or("", |spec| spec.description);
                } else {
                    entry.longer += 1;
                }
            }
        }
        next.into_values().collect()
    }

    /// What the keys typed so far mean in `context`. See the
    /// [module documentation](self).
    pub fn lookup(&self, context: Context, keys: &[KeyStroke]) -> KeyMatch<'_> {
        let mut tables = self.tables(context);
        let exact = tables.clone().find_map(|table| table.get(keys));
        let longer = tables.any(|table| {
            table
                .range::<[KeyStroke], _>((Bound::Excluded(keys), Bound::Unbounded))
                .next()
                .is_some_and(|(sequence, _)| sequence.strokes().starts_with(keys))
        });
        match (exact, longer) {
            (Some(command), false) => KeyMatch::Command(command),
            (Some(command), true) => KeyMatch::CommandOrPending(command),
            (None, true) => KeyMatch::Pending,
            (None, false) => KeyMatch::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Change, Direction};

    fn keys(text: &str) -> Vec<KeyStroke> {
        text.parse::<KeyTokens>().expect("valid keys").resolve(leader()).0
    }

    fn leader() -> KeyStroke {
        DEFAULT_LEADER.parse().expect("a valid leader")
    }

    #[test]
    fn every_default_binding_is_valid_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for &(context, keys, command_text) in DEFAULT_BINDINGS {
            let tokens: KeyTokens = keys.parse().unwrap_or_else(|e| panic!("{keys}: {e}"));
            command::parse(command_text).unwrap_or_else(|e| panic!("{command_text}: {e}"));
            assert!(seen.insert((context, tokens.resolve(leader()))), "duplicate {keys}");
            // Written in the notation it is shown in, so the help and the config file agree.
            let shown = tokens.resolve(leader()).to_string();
            let reparsed: KeyTokens = shown.parse().unwrap_or_else(|e| panic!("{shown}: {e}"));
            assert_eq!(reparsed.resolve(leader()), tokens.resolve(leader()), "{keys}");
        }
        assert_eq!(Keymap::default(), Keymap::with_defaults(leader()));
        let keymap = Keymap::default();
        let total: usize = Context::ALL.iter().map(|&c| keymap.bindings(c).count()).sum();
        assert_eq!(total, DEFAULT_BINDINGS.len());
    }

    #[test]
    fn lookup_with_sequences_and_global_fallback() {
        let keymap = Keymap::default();
        assert_eq!(keymap.lookup(Context::Grid, &keys("j")), KeyMatch::Command(&Command::Move(Direction::Down)));
        assert_eq!(keymap.lookup(Context::Grid, &keys("g")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Grid, &keys("gg")), KeyMatch::Command(&Command::Top));
        // `g t` comes from the global context.
        assert_eq!(keymap.lookup(Context::Grid, &keys("gt")), KeyMatch::Command(&Command::NextView));
        assert_eq!(keymap.lookup(Context::Grid, &keys("gx")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::Grid, &keys("<Space>")), KeyMatch::Command(&Command::PlayPause));
        assert_eq!(keymap.lookup(Context::Queue, &keys("d")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Queue, &keys("dd")), KeyMatch::Command(&Command::QueueRemove));
        assert_eq!(keymap.lookup(Context::Grid, &keys("<leader>")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Grid, &keys(", w")), KeyMatch::Command(&Command::ToggleWaveform));
        // A context binding wins over a global one.
        assert_eq!(
            keymap.lookup(Context::Queue, &keys("<Esc>")),
            KeyMatch::Command(&Command::Focus(crate::command::Area::Grid))
        );
        assert_eq!(keymap.lookup(Context::Grid, &keys("<Enter>")), KeyMatch::Command(&Command::Open));
        assert_eq!(keymap.lookup(Context::Album, &keys("<Enter>")), KeyMatch::Command(&Command::Activate));
        assert_eq!(keymap.lookup(Context::Grid, &keys("<S-Enter>")), KeyMatch::Command(&Command::PlayAlbum));
    }

    #[test]
    fn the_owners_keys() {
        let keymap = Keymap::default();
        let command = |context: Context, text: &str| match keymap.lookup(context, &keys(text)) {
            KeyMatch::Command(command) => command.to_string(),
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(command(Context::Grid, "]"), "next");
        assert_eq!(command(Context::Grid, "["), "previous");
        assert_eq!(command(Context::Lyrics, "}"), "lyrics-offset +0.1");
        assert_eq!(command(Context::Grid, "I"), "toggle-format-info");
        assert_eq!(command(Context::Grid, "f"), "toggle-lyrics-fullscreen");
        assert_eq!(command(Context::Album, "h"), "move left", "spatial moves out of the album");
        assert_eq!(command(Context::Lyrics, "l"), "move right");
        assert_eq!(command(Context::Grid, "/"), "filter");
        assert_eq!(command(Context::Grid, "<D-3>"), "view 3");
        assert_eq!(command(Context::Grid, "<D-->"), "zoom out");
        assert_eq!(command(Context::Grid, "<C-D-f>"), "toggle-fullscreen");
        assert_eq!(command(Context::Filter, "<Esc>"), "filter-clear");
        // Digits stay free for counts.
        for digit in '0'..='9' {
            let stroke = KeyStroke::plain(Key::Char(digit));
            for context in Context::ALL {
                assert_eq!(keymap.lookup(context, &[stroke]), KeyMatch::None, "{digit} in {context:?}");
            }
        }
    }

    #[test]
    fn text_input_ignores_global_bindings() {
        let keymap = Keymap::default();
        assert_eq!(keymap.lookup(Context::Search, &keys("p")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::CommandLine, &keys("<Space>")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::Filter, &keys("j")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::Search, &keys("<S-Enter>")), KeyMatch::Command(&Command::QueueAdd));
        assert_eq!(keymap.lookup(Context::Search, &keys("<C-Enter>")), KeyMatch::Command(&Command::PlayNext));
    }

    #[test]
    fn continuations_list_what_can_follow_a_prefix() {
        let keymap = Keymap::default();
        let listed = |context: Context, prefix: &str| -> Vec<(String, String, usize)> {
            keymap
                .continuations(context, &keys(prefix))
                .iter()
                .map(|next| {
                    (next.key.to_string(), next.command.map(Command::to_string).unwrap_or_default(), next.longer)
                })
                .collect()
        };
        let go = listed(Context::Grid, "g");
        let go: Vec<(&str, &str)> = go.iter().map(|(key, command, _)| (key.as_str(), command.as_str())).collect();
        assert_eq!(go, [("g", "top"), ("p", "goto-playing"), ("t", "next-view"), ("T", "previous-view")]);
        let leader = keymap.continuations(Context::Album, &keys("<leader>"));
        assert_eq!(leader.len(), 9);
        let waveform = leader.iter().find(|next| next.key.to_string() == "w").expect("w");
        assert_eq!(waveform.description, "Show or hide the waveform in the seek bar");
        assert_eq!(listed(Context::Queue, "d"), [("d".to_string(), "queue-remove".to_string(), 0)]);
        // Nothing follows a complete binding, nor keys that start none.
        assert!(listed(Context::Grid, "gg").is_empty());
        assert!(listed(Context::Grid, "z").is_empty());
        // From nothing typed: every first key, with prefixes counted.
        let first = keymap.continuations(Context::Queue, &[]);
        let g = first.iter().find(|next| next.key.to_string() == "g").expect("g");
        assert_eq!((g.command, g.longer), (None, 4));
        let escape = first.iter().find(|next| next.key.to_string() == "<Esc>").expect("Esc");
        assert_eq!(escape.command, Some(&Command::Focus(crate::command::Area::Grid)), "the context's own binding");
        // A text input has only its own keys.
        assert!(
            keymap.continuations(Context::Filter, &[]).iter().all(|next| next.key.modifiers.any()
                || matches!(next.key.key, Key::Escape | Key::Enter | Key::Up | Key::Down))
        );
    }

    fn raw(context: Context, bindings: &[(&str, &str)]) -> RawKeymap {
        let mut raw = RawKeymap::default();
        let table: BTreeMap<String, String> = bindings.iter().map(|&(k, c)| (k.to_string(), c.to_string())).collect();
        match context {
            Context::Grid => raw.grid = table,
            Context::Global => raw.global = table,
            _ => raw.lyrics = table,
        }
        raw
    }

    #[test]
    fn config_overrides_adds_and_removes() {
        let keymap =
            Keymap::from_raw(&raw(Context::Grid, &[("j", "move up"), ("<C-x>", "seek +30"), ("o", ""), ("g", "top")]))
                .expect("valid");
        assert_eq!(keymap.lookup(Context::Grid, &keys("j")), KeyMatch::Command(&Command::Move(Direction::Up)));
        assert_eq!(keymap.lookup(Context::Grid, &keys("<C-x>")), KeyMatch::Command(&Command::Seek(Change::By(30_000))));
        assert_eq!(keymap.lookup(Context::Grid, &keys("o")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::Grid, &keys("g")), KeyMatch::CommandOrPending(&Command::Top));
        // Untouched defaults stay.
        assert_eq!(keymap.lookup(Context::Grid, &keys("k")), KeyMatch::Command(&Command::Move(Direction::Up)));
    }

    #[test]
    fn leader_is_configurable() {
        let mut config = raw(Context::Global, &[("<leader> n", "next")]);
        config.leader = Some(";".into());
        let keymap = Keymap::from_raw(&config).expect("valid");
        assert_eq!(keymap.leader().to_string(), ";");
        assert_eq!(keymap.lookup(Context::Grid, &keys("; n")), KeyMatch::Command(&Command::Next));
        assert_eq!(keymap.lookup(Context::Grid, &keys("; w")), KeyMatch::Command(&Command::ToggleWaveform));
        assert_eq!(keymap.lookup(Context::Grid, &keys(",")), KeyMatch::None);
    }

    #[test]
    fn bad_bindings_are_reported() {
        let error = Keymap::from_raw(&raw(Context::Grid, &[("<Nope>", "next")])).expect_err("bad keys");
        assert!(matches!(&error, KeymapError::Keys { context: Context::Grid, keys, .. } if keys == "<Nope>"));
        let error = Keymap::from_raw(&raw(Context::Lyrics, &[("j", "jump around")])).expect_err("bad command");
        assert!(matches!(&error, KeymapError::Command { context: Context::Lyrics, .. }));
        assert_eq!(error.to_string(), "invalid command for \"j\" in [keymap.lyrics]: unknown command `jump`");
        let mut config = RawKeymap { leader: Some("<C-a> b".into()), ..RawKeymap::default() };
        assert!(matches!(Keymap::from_raw(&config), Err(KeymapError::Leader { .. })));
        config.leader = Some("<leader>".into());
        assert!(matches!(Keymap::from_raw(&config), Err(KeymapError::Leader { .. })));
    }
}
