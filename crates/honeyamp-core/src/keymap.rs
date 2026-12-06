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
//! The default bindings ([`DEFAULT_BINDINGS`]) are vim-flavoured. The config file adds to
//! them and overrides them per key; binding a key to an empty string removes its default.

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
}

impl Context {
    /// Every context, in the order the config file lists them.
    pub const ALL: [Context; 7] = [
        Context::Global,
        Context::Grid,
        Context::Album,
        Context::Queue,
        Context::Lyrics,
        Context::Search,
        Context::CommandLine,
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
        }
    }

    /// Whether typed characters are text here, so global bindings do not apply.
    pub fn is_text_input(self) -> bool {
        matches!(self, Context::Search | Context::CommandLine)
    }
}

/// The default bindings: context, keys and command. `<leader>` is the configured leader.
pub const DEFAULT_BINDINGS: &[(Context, &str, &str)] = &[
    (Context::Global, "p", "play-pause"),
    (Context::Global, ">", "next"),
    (Context::Global, "<lt>", "previous"),
    (Context::Global, "<S-Right>", "seek +10"),
    (Context::Global, "<S-Left>", "seek -10"),
    (Context::Global, "+", "volume +5"),
    (Context::Global, "=", "volume +5"),
    (Context::Global, "-", "volume -5"),
    (Context::Global, "m", "mute"),
    (Context::Global, "/", "search"),
    (Context::Global, ":", "command-line"),
    (Context::Global, "?", "help"),
    (Context::Global, "<Tab>", "focus-next"),
    (Context::Global, "g t", "next-view"),
    (Context::Global, "g T", "previous-view"),
    (Context::Global, "<leader> f", "search"),
    (Context::Global, "<leader> r", "queue-random-album"),
    (Context::Global, "<leader> s", "shuffle"),
    (Context::Global, "<leader> x", "stop"),
    (Context::Global, "<leader> l", "toggle-panel left"),
    (Context::Global, "<leader> q", "toggle-panel right"),
    (Context::Global, "<C-q>", "quit"),
    (Context::Global, "<D-q>", "quit"),
    (Context::Grid, "h", "move left"),
    (Context::Grid, "j", "move down"),
    (Context::Grid, "k", "move up"),
    (Context::Grid, "l", "move right"),
    (Context::Grid, "<Left>", "move left"),
    (Context::Grid, "<Down>", "move down"),
    (Context::Grid, "<Up>", "move up"),
    (Context::Grid, "<Right>", "move right"),
    (Context::Grid, "g g", "top"),
    (Context::Grid, "G", "bottom"),
    (Context::Grid, "<Home>", "top"),
    (Context::Grid, "<End>", "bottom"),
    (Context::Grid, "<C-f>", "page down"),
    (Context::Grid, "<C-b>", "page up"),
    (Context::Grid, "<PageDown>", "page down"),
    (Context::Grid, "<PageUp>", "page up"),
    (Context::Grid, "<C-d>", "half-page down"),
    (Context::Grid, "<C-u>", "half-page up"),
    (Context::Grid, "o", "open"),
    (Context::Grid, "<Enter>", "activate"),
    (Context::Grid, "<Esc>", "close"),
    (Context::Grid, "i", "play-next"),
    (Context::Grid, "a", "queue-add"),
    (Context::Grid, "n", "search-next"),
    (Context::Grid, "N", "search-previous"),
    (Context::Album, "j", "move down"),
    (Context::Album, "k", "move up"),
    (Context::Album, "<Down>", "move down"),
    (Context::Album, "<Up>", "move up"),
    (Context::Album, "g g", "top"),
    (Context::Album, "G", "bottom"),
    (Context::Album, "<C-d>", "half-page down"),
    (Context::Album, "<C-u>", "half-page up"),
    (Context::Album, "<Enter>", "activate"),
    (Context::Album, "i", "play-next"),
    (Context::Album, "a", "queue-add"),
    (Context::Album, "<Esc>", "close"),
    (Context::Album, "q", "close"),
    (Context::Queue, "j", "move down"),
    (Context::Queue, "k", "move up"),
    (Context::Queue, "<Down>", "move down"),
    (Context::Queue, "<Up>", "move up"),
    (Context::Queue, "g g", "top"),
    (Context::Queue, "G", "bottom"),
    (Context::Queue, "<C-d>", "half-page down"),
    (Context::Queue, "<C-u>", "half-page up"),
    (Context::Queue, "<Enter>", "activate"),
    (Context::Queue, "d d", "queue-remove"),
    (Context::Queue, "x", "queue-remove"),
    (Context::Queue, "<Del>", "queue-remove"),
    (Context::Queue, "<Esc>", "focus grid"),
    (Context::Lyrics, "]", "lyrics-offset +0.1"),
    (Context::Lyrics, "[", "lyrics-offset -0.1"),
    (Context::Lyrics, "}", "lyrics-offset +0.5"),
    (Context::Lyrics, "{", "lyrics-offset -0.5"),
    (Context::Lyrics, "<BS>", "lyrics-offset 0"),
    (Context::Lyrics, "j", "move down"),
    (Context::Lyrics, "k", "move up"),
    (Context::Lyrics, "g g", "top"),
    (Context::Lyrics, "G", "bottom"),
    (Context::Lyrics, "<Enter>", "activate"),
    (Context::Lyrics, "<Esc>", "focus grid"),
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
    (Context::CommandLine, "<Esc>", "close"),
    (Context::CommandLine, "<C-c>", "close"),
    (Context::CommandLine, "<Enter>", "activate"),
];

/// The default leader key, written in key notation.
pub const DEFAULT_LEADER: &str = "<Space>";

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
        }
    }
}

/// The keymap: bindings per context, with the leader resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    leader: KeyStroke,
    bindings: BTreeMap<Context, BTreeMap<KeySequence, Command>>,
}

impl Default for Keymap {
    /// The default bindings with the default leader.
    fn default() -> Self {
        Keymap::with_defaults(KeyStroke::plain(Key::Space))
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

    /// What the keys typed so far mean in `context`. See the
    /// [module documentation](self).
    pub fn lookup(&self, context: Context, keys: &[KeyStroke]) -> KeyMatch<'_> {
        let global = (context != Context::Global && !context.is_text_input())
            .then(|| self.bindings.get(&Context::Global))
            .flatten();
        let tables = [self.bindings.get(&context), global];
        let mut tables = tables.iter().flatten();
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
        text.parse::<KeyTokens>().expect("valid keys").resolve(KeyStroke::plain(Key::Space)).0
    }

    #[test]
    fn every_default_binding_is_valid_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for &(context, keys, command_text) in DEFAULT_BINDINGS {
            let tokens: KeyTokens = keys.parse().unwrap_or_else(|e| panic!("{keys}: {e}"));
            command::parse(command_text).unwrap_or_else(|e| panic!("{command_text}: {e}"));
            assert!(seen.insert((context, tokens.resolve(KeyStroke::plain(Key::Space)))), "duplicate {keys}");
        }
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
        assert_eq!(keymap.lookup(Context::Grid, &keys("p")), KeyMatch::Command(&Command::PlayPause));
        assert_eq!(keymap.lookup(Context::Queue, &keys("d")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Queue, &keys("dd")), KeyMatch::Command(&Command::QueueRemove));
        assert_eq!(keymap.lookup(Context::Grid, &keys("<leader>")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Grid, &keys("<Space> r")), KeyMatch::Command(&Command::QueueRandomAlbum));
        // A context binding wins over a global one.
        assert_eq!(
            keymap.lookup(Context::Queue, &keys("<Esc>")),
            KeyMatch::Command(&Command::Focus(crate::command::Area::Grid))
        );
    }

    #[test]
    fn text_input_ignores_global_bindings() {
        let keymap = Keymap::default();
        assert_eq!(keymap.lookup(Context::Search, &keys("p")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::CommandLine, &keys("<Space>")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::Search, &keys("<S-Enter>")), KeyMatch::Command(&Command::QueueAdd));
        assert_eq!(keymap.lookup(Context::Search, &keys("<C-Enter>")), KeyMatch::Command(&Command::PlayNext));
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
        config.leader = Some(",".into());
        let keymap = Keymap::from_raw(&config).expect("valid");
        assert_eq!(keymap.leader().to_string(), ",");
        assert_eq!(keymap.lookup(Context::Grid, &keys(", n")), KeyMatch::Command(&Command::Next));
        assert_eq!(keymap.lookup(Context::Grid, &keys(", r")), KeyMatch::Command(&Command::QueueRandomAlbum));
        assert_eq!(keymap.lookup(Context::Grid, &keys("<Space>")), KeyMatch::None);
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
