//! The keymap: which key sequence runs which command, per context.
//!
//! Bindings are grouped by [`Context`], the part of the window that has the keyboard
//! focus. The global context applies everywhere except in the text-input contexts (the
//! search popup, command palette and filter field), where typed characters are text; a binding of the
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
//! The [default bindings](default_bindings) follow a few rules:
//!
//! - Everything done often is one key: `<Space>` plays and pauses, `]` and `[` go to the
//!   next and previous track, `}` and `{` (with Shift) to the next and previous album and
//!   `)` and `(` to the next and previous lyric line (`j` and `k` over the full-screen
//!   lyrics, which have no cursor),
//!   `i` and `a` queue the selection next or at the end, `s` cycles shuffle, `/` filters
//!   the view, `+` (or `=`) and `-` change the volume everywhere. Over the lyrics, `>`
//!   and `<` move them later and earlier.
//! - Navigation is vim's, in every context that is not text input: `h` `j` `k` `l` and the
//!   arrows, `gg` and `G`, `<C-d>` and `<C-u>`, counts such as `5j`; `zz` scrolls back to
//!   the cursor. Digits are left free for counts. Moving never leaves an area of the
//!   window: Control with `h` and `l` goes to the left and the right panel, with `j` or
//!   `k` back to the grid (Control on every platform), `<Esc>` in a panel goes back to the
//!   grid, and `<Tab>` goes round them all.
//! - In the search popup, Enter plays the selected result. Option and a digit on macOS
//!   or Ctrl and a digit on a PC plays a numbered result. Holding Shift adds it to the queue.
//! - `<D-…>` uses Command on macOS and the configured app modifier on a PC (Alt by
//!   default). Lookup and shortcut hints both use the resulting physical keys.
//! - The few sequences have a prefix that means something: `g` goes somewhere (`gg` the
//!   top, `gt` and `gT` the next and previous view, `gp` the playing album, `gq` the queue
//!   at the playing track, `gl` the lyrics at the current line, `ge` Sound, `gb` back after a link,
//!   `gc` and a letter for the album, artist, year or genre under the cursor, and a view by a letter:
//!   `ga` Albums, `gr` Artists, `gy` Years, `gn` Genres, `gd` Recently added, `gh`
//!   Recently played), `dd` removes from the queue, and the leader (`,`) switches parts of
//!   the window on and off. [`Command::label`] names each for a which-key popup.
//!
//! The config file adds to them and overrides them per key; binding a key to an empty
//! string removes its default.

use std::collections::BTreeMap;
use std::ops::Bound;

use serde::Deserialize;

use crate::command::{self, Command, ParseError};
use crate::keys::{Key, KeyError, KeySequence, KeyStroke, KeyTokens, Modifiers};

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
    /// The lyrics shown over the whole window.
    LyricsFullscreen,
}

impl Context {
    /// Every context, in the order the config file lists them.
    pub const ALL: [Context; 9] = [
        Context::Global,
        Context::Grid,
        Context::Album,
        Context::Queue,
        Context::Lyrics,
        Context::Search,
        Context::CommandLine,
        Context::Filter,
        Context::LyricsFullscreen,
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
            Context::LyricsFullscreen => "lyrics-fullscreen",
        }
    }

    /// Whether typed characters are text here, so global bindings do not apply.
    pub fn is_text_input(self) -> bool {
        matches!(self, Context::Search | Context::CommandLine | Context::Filter)
    }
}

/// The common defaults before platform-specific bindings are applied. Use
/// [`default_bindings`] for the full list and [`Keymap`] for live shortcuts.
pub const DEFAULT_BINDINGS: &[(Context, &str, &str)] = &[
    // Playback.
    (Context::Global, "<Space>", "play-pause"),
    (Context::Global, "]", "next"),
    (Context::Global, "[", "previous"),
    (Context::Global, "w", "seek -10"),
    (Context::Global, "e", "seek +10"),
    (Context::Global, "<S-Right>", "seek +10"),
    (Context::Global, "<S-Left>", "seek -10"),
    (Context::Global, "+", "volume +5"),
    (Context::Global, "=", "volume +5"),
    (Context::Global, "-", "volume -5"),
    (Context::Global, "m", "mute"),
    (Context::Global, "s", "shuffle"),
    (Context::Global, "R", "repeat"),
    (Context::Global, "r", "queue-random-album"),
    (Context::Global, "}", "next-album"),
    (Context::Global, "{", "previous-album"),
    (Context::Global, "<D-S-Right>", "next-album"),
    (Context::Global, "<D-S-Left>", "previous-album"),
    // The lyric lines, as `]` and `[` the tracks.
    (Context::Global, ")", "seek-line next"),
    (Context::Global, "(", "seek-line previous"),
    // The window.
    (Context::Global, "/", "filter"),
    (Context::Global, ":", "command-palette"),
    (Context::Global, "?", "help"),
    (Context::Global, "I", "toggle-format-info"),
    (Context::Global, "f", "toggle-lyrics-fullscreen"),
    (Context::Global, "<Tab>", "focus-next"),
    (Context::Global, "<S-Tab>", "focus-previous"),
    // The areas of the window, with Control on every platform.
    (Context::Global, "<C-h>", "focus left"),
    (Context::Global, "<C-l>", "focus right"),
    (Context::Global, "<C-k>", "focus grid"),
    (Context::Global, "<C-j>", "focus grid"),
    // Navigation within an area, the same in every area.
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
    (Context::Global, "z z", "scroll-to-cursor"),
    (Context::Global, "<Enter>", "activate"),
    (Context::Global, "<Esc>", "close"),
    // `g`: go somewhere.
    (Context::Global, "g v", "tab-list"),
    (Context::Global, "g t", "next-view"),
    (Context::Global, "g T", "previous-view"),
    (Context::Global, "g p", "goto-playing"),
    (Context::Global, "g P", "goto-playing-track"),
    (Context::Global, "<leader> m", "show-playing-details"),
    // The capital of a view's letter: that view at the playing album.
    (Context::Global, "g A", "goto-playing album"),
    (Context::Global, "g R", "goto-playing artist"),
    (Context::Global, "g Y", "goto-playing year"),
    (Context::Global, "g N", "goto-playing genre"),
    (Context::Global, "g c a", "goto-cursor album"),
    (Context::Global, "g c r", "goto-cursor artist"),
    (Context::Global, "g c y", "goto-cursor year"),
    (Context::Global, "g c n", "goto-cursor genre"),
    (Context::Global, "g q", "goto-queue"),
    (Context::Global, "g l", "goto-lyrics"),
    (Context::Global, "g e", "eq"),
    (Context::Global, "g E", "eq autoeq"),
    (Context::Global, "g b", "back"),
    // `g` and a letter of a default view; renamed views are found by their place.
    (Context::Global, "g a", "view Albums"),
    (Context::Global, "g r", "view Artists"),
    (Context::Global, "g y", "view Years"),
    (Context::Global, "g n", "view Genres"),
    (Context::Global, "g s", "view Playlists"),
    (Context::Global, "g d", "view Recently added"),
    (Context::Global, "g h", "view Recently played"),
    // The leader: parts of the window and what is done seldom.
    (Context::Global, "<leader> h", "toggle-panel left"),
    (Context::Global, "<leader> i", "force-instrumental"),
    (Context::Global, "<leader> l", "toggle-panel right"),
    (Context::Global, "<leader> w", "toggle-waveform"),
    (Context::Global, "<leader> v", "toggle-spectrum"),
    (Context::Global, "<leader> f", "search-popup"),
    (Context::Global, "<leader> x", "stop"),
    (Context::Global, "<leader> c", "queue-clear"),
    (Context::Global, "u", "undo"),
    (Context::Global, "<leader> o", "open-config"),
    (Context::Global, "<leader> r", "reload-config"),
    (Context::Global, "<leader> R", "rescan-library"),
    (Context::Global, "<leader> D", "debug"),
    // The app modifier.
    (Context::Global, "<D-q>", "quit"),
    (Context::Global, "<D-w>", "close-window"),
    (Context::Global, "<D-,>", "settings"),
    (Context::Global, "<D-f>", "filter"),
    (Context::Global, "<D-S-f>", "search"),
    (Context::Global, "<D-S-p>", "command-palette"),
    (Context::Global, "<D-l>", "goto-playing"),
    (Context::Global, "<D-S-l>", "like-playing"),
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
    (Context::Global, "<D-7>", "view 7"),
    // The grid: Enter opens, Shift+Enter plays.
    (Context::Grid, "<Enter>", "open"),
    (Context::Grid, "<lt>", "lyrics-offset -0.1"),
    (Context::Grid, ">", "lyrics-offset +0.1"),
    (Context::Album, "<lt>", "lyrics-offset -0.1"),
    (Context::Album, ">", "lyrics-offset +0.1"),
    (Context::Grid, "v", "visual"),
    (Context::Grid, "V", "visual-range"),
    (Context::Grid, "<S-Space>", "selection-order"),
    (Context::Grid, "P", "add-to-playlist"),
    (Context::Grid, "<leader> n", "new-playlist"),
    (Context::Album, "v", "visual"),
    (Context::Album, "V", "visual-range"),
    (Context::Album, "<S-Space>", "selection-order"),
    (Context::Album, "P", "add-to-playlist"),
    (Context::Album, "<leader> n", "new-playlist"),
    (Context::Grid, "o", "open-folder"),
    (Context::Album, "o", "open-folder"),
    (Context::Queue, "o", "open-folder"),
    (Context::Grid, "L", "like"),
    (Context::Album, "L", "like"),
    (Context::Queue, "L", "like"),
    (Context::Lyrics, "L", "like"),
    (Context::LyricsFullscreen, "L", "like"),
    (Context::Grid, "d", "keep-offline"),
    (Context::Album, "d", "keep-offline"),
    (Context::Grid, "D", "keep-list-offline"),
    (Context::Album, "D", "keep-list-offline"),
    (Context::Grid, "W", "track-wave"),
    (Context::Album, "W", "track-wave"),
    (Context::Queue, "W", "track-wave"),
    (Context::Lyrics, "W", "track-wave"),
    (Context::LyricsFullscreen, "W", "track-wave"),
    (Context::Grid, "p", "play-album"),
    (Context::Grid, "<S-Enter>", "play-selection"),
    (Context::Grid, "i", "play-next"),
    (Context::Grid, "a", "queue-add"),
    (Context::Grid, "!", "tag-warnings"),
    // An open album: Enter plays from the track, Command+Enter from the lyric line the
    // filter found in it.
    (Context::Album, "<S-Enter>", "play-album"),
    (Context::Album, "p", "play-album"),
    (Context::Album, "<D-Enter>", "play-from-line"),
    (Context::Album, "!", "tag-warnings"),
    (Context::Album, "i", "play-next"),
    (Context::Album, "a", "queue-add"),
    // The queue.
    (Context::Queue, "d d", "queue-remove"),
    (Context::Queue, "x", "queue-remove"),
    (Context::Queue, "<Del>", "queue-remove"),
    (Context::Queue, "<S-Up>", "queue-move-up"),
    (Context::Queue, "<S-Down>", "queue-move-down"),
    (Context::Queue, "v", "visual"),
    (Context::Queue, "V", "visual-range"),
    // The lyrics: `<` and `>` (the keys of `,` and `.` with Shift) show them earlier and
    // later. Not `+` and `-`: those are the volume everywhere, and `=` (the unshifted `+`)
    // would raise the volume while `-` moved the lyrics.
    (Context::Lyrics, "<lt>", "lyrics-offset -0.1"),
    (Context::Lyrics, ">", "lyrics-offset +0.1"),
    (Context::Lyrics, "<BS>", "lyrics-offset 0"),
    (Context::Lyrics, "<Esc>", "focus grid"),
    // The lyrics over the whole window.
    (Context::LyricsFullscreen, "v", "lyrics-visual next"),
    (Context::LyricsFullscreen, "b", "lyrics-bars"),
    // No cursor here: `j` and `k` go through the song by its lines.
    (Context::LyricsFullscreen, "j", "seek-line next"),
    (Context::LyricsFullscreen, "k", "seek-line previous"),
    // Up into the links of the track where they show (a narrow window, a track without
    // lyrics), as the arrow up does; `h` and `l` go there too.
    (Context::LyricsFullscreen, "K", "move up"),
    (Context::LyricsFullscreen, "<lt>", "lyrics-offset -0.1"),
    (Context::LyricsFullscreen, ">", "lyrics-offset +0.1"),
    (Context::LyricsFullscreen, "<BS>", "lyrics-offset 0"),
    // The search popup: Enter plays (a lyric line's track from its start), Command+Enter
    // plays a lyric line from the line.
    (Context::Search, "<Esc>", "close"),
    (Context::Search, "<D-S-f>", "search"),
    (Context::Search, "<D-S-p>", "command-palette"),
    (Context::Search, "<Enter>", "activate"),
    (Context::Search, "<S-Enter>", "queue-add"),
    (Context::Search, "<C-Enter>", "play-next"),
    (Context::Search, "<C-S-Enter>", "track-wave"),
    (Context::Search, "<D-Enter>", "play-from-line"),
    (Context::Search, "<D-o>", "open-in-window"),
    // What the selected result belongs to, in the main window.
    (Context::Search, "<D-1>", "open-in-window album"),
    (Context::Search, "<D-2>", "open-in-window artist"),
    (Context::Search, "<D-3>", "open-in-window year"),
    (Context::Search, "<D-4>", "open-in-window genre"),
    (Context::Search, "<Down>", "move down"),
    (Context::Search, "<Up>", "move up"),
    (Context::Search, "<PageDown>", "page down"),
    (Context::Search, "<PageUp>", "page up"),
    (Context::Search, "<C-n>", "move down"),
    (Context::Search, "<C-p>", "move up"),
    (Context::Search, "<C-j>", "move down"),
    (Context::Search, "<C-k>", "move up"),
    // The command line, with its suggestions.
    (Context::CommandLine, "<Esc>", "close"),
    (Context::CommandLine, "<D-S-f>", "search"),
    (Context::CommandLine, "<D-S-p>", "command-palette"),
    (Context::CommandLine, "<Enter>", "activate"),
    (Context::CommandLine, "<Tab>", "move down"),
    (Context::CommandLine, "<S-Tab>", "move up"),
    (Context::CommandLine, "<Down>", "move down"),
    (Context::CommandLine, "<Up>", "move up"),
    (Context::CommandLine, "<C-j>", "move down"),
    (Context::CommandLine, "<C-k>", "move up"),
    // The filter field: Enter focuses the results, Shift+Enter plays the highlighted match.
    (Context::Filter, "<Esc>", "filter-clear"),
    (Context::Filter, "<D-S-f>", "search"),
    (Context::Filter, "<D-S-p>", "command-palette"),
    (Context::Filter, "<Enter>", "focus grid"),
    (Context::Filter, "<S-Enter>", "play-selection"),
    (Context::Filter, "<D-Enter>", "play-from-line"),
    (Context::Filter, "<Down>", "filter-next"),
    (Context::Filter, "<Up>", "filter-previous"),
    (Context::Filter, "<C-n>", "filter-next"),
    (Context::Filter, "<C-p>", "filter-previous"),
];

/// The default leader key, written in key notation.
pub const DEFAULT_LEADER: &str = ",";

type Binding = (Context, &'static str, &'static str);

const MAC_BINDINGS: &[Binding] = &[
    (Context::Global, "<D-m>", "minimize"),
    (Context::Global, "<D-h>", "hide"),
    (Context::Global, "<C-D-f>", "toggle-fullscreen"),
    (Context::CommandLine, "<C-c>", "close"),
    (Context::Search, "<A-Enter>", "play-from-line"),
];

const PC_CTRL_BINDINGS: &[Binding] = &[
    (Context::Global, "<C-q>", "quit"),
    (Context::Global, "<C-w>", "close-window"),
    (Context::Global, "<C-f>", "filter"),
    (Context::Global, "<C-,>", "settings"),
    (Context::Global, "<C-=>", "zoom in"),
    (Context::Global, "<C-+>", "zoom in"),
    (Context::Global, "<C-->", "zoom out"),
    (Context::Global, "<C-0>", "zoom reset"),
];

// macOS keys, PC keys, command.
const RESULT_PICKS: &[(&str, &str, &str)] = &[
    ("<A-1>", "<C-1>", "pick-result 1"),
    ("<A-2>", "<C-2>", "pick-result 2"),
    ("<A-3>", "<C-3>", "pick-result 3"),
    ("<A-4>", "<C-4>", "pick-result 4"),
    ("<A-5>", "<C-5>", "pick-result 5"),
    ("<A-6>", "<C-6>", "pick-result 6"),
    ("<A-7>", "<C-7>", "pick-result 7"),
    ("<A-8>", "<C-8>", "pick-result 8"),
    ("<A-9>", "<C-9>", "pick-result 9"),
    ("<A-S-1>", "<C-S-1>", "pick-result 1 queue"),
    ("<A-S-2>", "<C-S-2>", "pick-result 2 queue"),
    ("<A-S-3>", "<C-S-3>", "pick-result 3 queue"),
    ("<A-S-4>", "<C-S-4>", "pick-result 4 queue"),
    ("<A-S-5>", "<C-S-5>", "pick-result 5 queue"),
    ("<A-S-6>", "<C-S-6>", "pick-result 6 queue"),
    ("<A-S-7>", "<C-S-7>", "pick-result 7 queue"),
    ("<A-S-8>", "<C-S-8>", "pick-result 8 queue"),
    ("<A-S-9>", "<C-S-9>", "pick-result 9 queue"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CommandModifier {
    #[default]
    Alt,
    Ctrl,
    Super,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    Mac,
    Pc(CommandModifier),
}

impl Platform {
    fn current(modifier: CommandModifier) -> Self {
        if cfg!(target_os = "macos") { Self::Mac } else { Self::Pc(modifier) }
    }

    fn defaults(self) -> impl Iterator<Item = Binding> {
        let platform_bindings = match self {
            Self::Mac => MAC_BINDINGS,
            Self::Pc(CommandModifier::Ctrl) => &[],
            Self::Pc(_) => PC_CTRL_BINDINGS,
        };
        let fullscreen = (self != Self::Mac).then_some((Context::Global, "<F11>", "toggle-fullscreen"));
        let original = if self == Self::Mac { "<D-C-S-c>" } else { "<C-A-S-c>" };
        let (copy, copy_file) = if self == Self::Mac { ("<D-c>", "<D-S-c>") } else { ("<C-c>", "<C-S-c>") };
        let download = if self == Self::Mac { "<D-S-d>" } else { "<C-S-d>" };
        let folder = if self == Self::Mac { "<D-S-o>" } else { "<C-S-o>" };
        let picks = RESULT_PICKS
            .iter()
            .map(move |&(mac, pc, command)| (Context::Search, if self == Self::Mac { mac } else { pc }, command));
        DEFAULT_BINDINGS
            .iter()
            .filter_map(move |&(context, key, command)| {
                let key = match (self, context, key) {
                    // Control-L focuses the right panel. The playing album still has gp.
                    (Self::Pc(CommandModifier::Ctrl), Context::Global, "<D-l>") => return None,
                    (Self::Pc(CommandModifier::Ctrl), Context::Search, "<D-1>") => "<A-1>",
                    (Self::Pc(CommandModifier::Ctrl), Context::Search, "<D-2>") => "<A-2>",
                    (Self::Pc(CommandModifier::Ctrl), Context::Search, "<D-3>") => "<A-3>",
                    (Self::Pc(CommandModifier::Ctrl), Context::Search, "<D-4>") => "<A-4>",
                    (
                        Self::Pc(CommandModifier::Ctrl),
                        Context::Search | Context::Album | Context::Filter,
                        "<D-Enter>",
                    ) => "<A-Enter>",
                    _ => key,
                };
                Some((context, key, command))
            })
            .chain(platform_bindings.iter().copied())
            .chain(fullscreen)
            .chain([
                (Context::Grid, folder, "open-folder"),
                (Context::Album, folder, "open-folder"),
                (Context::Queue, folder, "open-folder"),
                (Context::Search, folder, "open-folder"),
                (Context::Global, copy, "copy-selection"),
                (Context::Global, copy_file, "copy-file"),
                (Context::Global, download, "download"),
                (Context::Global, original, "copy-original"),
                (Context::Global, "M", "context-menu"),
                (Context::Global, "<S-F10>", "context-menu"),
                (Context::Search, "<S-F10>", "context-menu"),
                (Context::Search, original, "copy-original"),
                (Context::Global, if self == Self::Mac { "<D-z>" } else { "<C-z>" }, "undo"),
                (Context::Search, copy, "copy-selection"),
                (Context::Search, copy_file, "copy-file"),
                (Context::Search, download, "download"),
            ])
            .chain(picks)
    }

    fn stroke(self, mut stroke: KeyStroke) -> KeyStroke {
        if stroke.modifiers.cmd {
            match self {
                Self::Pc(CommandModifier::Alt) => {
                    stroke.modifiers.cmd = false;
                    stroke.modifiers.alt = true;
                }
                Self::Pc(CommandModifier::Ctrl) => {
                    stroke.modifiers.cmd = false;
                    stroke.modifiers.ctrl = true;
                }
                Self::Mac | Self::Pc(CommandModifier::Super) => {}
            }
        }
        stroke
    }

    fn sequence(self, mut keys: KeySequence) -> KeySequence {
        for stroke in &mut keys.0 {
            *stroke = self.stroke(*stroke);
        }
        keys
    }
}

/// Default bindings in config notation for this platform, including the portable app modifier.
pub fn default_bindings() -> impl Iterator<Item = (Context, &'static str, &'static str)> {
    Platform::current(CommandModifier::default()).defaults()
}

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
    #[serde(rename = "command-modifier")]
    command_modifier: CommandModifier,
    pub global: BTreeMap<String, String>,
    pub grid: BTreeMap<String, String>,
    pub album: BTreeMap<String, String>,
    pub queue: BTreeMap<String, String>,
    pub lyrics: BTreeMap<String, String>,
    pub search: BTreeMap<String, String>,
    #[serde(rename = "command-line")]
    pub command_line: BTreeMap<String, String>,
    pub filter: BTreeMap<String, String>,
    #[serde(rename = "lyrics-fullscreen")]
    pub lyrics_fullscreen: BTreeMap<String, String>,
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
            Context::LyricsFullscreen => &self.lyrics_fullscreen,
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
    platform: Platform,
    leader: KeyStroke,
    bindings: BTreeMap<Context, BTreeMap<KeySequence, Command>>,
    unbound: std::collections::BTreeSet<(Context, KeySequence)>,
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
        Self::defaults_for(Platform::current(CommandModifier::default()), leader)
    }

    fn defaults_for(platform: Platform, leader: KeyStroke) -> Keymap {
        let mut bindings: BTreeMap<Context, BTreeMap<KeySequence, Command>> = BTreeMap::new();
        for (context, keys, command_text) in platform.defaults() {
            // The defaults are checked by the tests; a broken one is skipped, not fatal.
            if let (Ok(tokens), Ok(command)) = (keys.parse::<KeyTokens>(), command::parse(command_text)) {
                bindings.entry(context).or_default().insert(platform.sequence(tokens.resolve(leader)), command);
            }
        }
        Keymap { platform, leader: platform.stroke(leader), bindings, unbound: Default::default() }
    }

    /// Builds the keymap of the config file: the defaults, with the file's leader, changed
    /// by the file's bindings.
    pub(crate) fn from_raw(raw: &RawKeymap) -> Result<Keymap, KeymapError> {
        Self::from_raw_for(raw, Platform::current(raw.command_modifier))
    }

    fn from_raw_for(raw: &RawKeymap, platform: Platform) -> Result<Keymap, KeymapError> {
        let leader_text = raw.leader.as_deref().unwrap_or(DEFAULT_LEADER);
        let leader = leader_text
            .parse::<KeyStroke>()
            .map_err(|source| KeymapError::Leader { text: leader_text.to_string(), source })?;
        let mut keymap = Keymap::defaults_for(platform, leader);
        for context in Context::ALL {
            let mut overrides = Vec::new();
            for (keys, command_text) in raw.table(context) {
                let tokens = keys.parse::<KeyTokens>().map_err(|source| KeymapError::Keys {
                    context,
                    keys: keys.clone(),
                    source,
                })?;
                let command = if command_text.trim().is_empty() {
                    None
                } else {
                    Some(command::parse(command_text).map_err(|source| KeymapError::Command {
                        context,
                        keys: keys.clone(),
                        source,
                    })?)
                };
                let logical = tokens.resolve(leader);
                let physical = !logical.strokes().iter().any(|key| key.modifiers.cmd);
                if matches!(platform, Platform::Pc(CommandModifier::Alt | CommandModifier::Super))
                    && !context.is_text_input()
                    && let [
                        KeyStroke { modifiers, key: key @ Key::Char('q' | 'w' | 'f' | ',' | '=' | '+' | '-' | '0') },
                    ] = logical.strokes()
                    && *modifiers == (Modifiers { cmd: true, ..Modifiers::NONE })
                {
                    let ctrl = KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, *key);
                    overrides.push((false, KeySequence(vec![ctrl]), command.clone()));
                }
                overrides.push((physical, platform.sequence(logical), command));
            }
            // An explicit physical binding or unbind wins over a portable shortcut that
            // lands on the same chord. This also applies to multi-key sequences.
            overrides.sort_by_key(|(physical, _, _)| *physical);
            let table = keymap.bindings.entry(context).or_default();
            for (_, keys, command) in overrides {
                if let Some(command) = command {
                    table.insert(keys, command);
                } else {
                    table.remove(&keys);
                    keymap.unbound.insert((context, keys));
                }
            }
        }
        Ok(keymap)
    }

    /// The leader key.
    pub fn leader(&self) -> KeyStroke {
        self.leader
    }

    /// The configurable app modifier. macOS always uses Command.
    pub fn command_modifier(&self) -> Option<&'static str> {
        match self.platform {
            Platform::Mac => None,
            Platform::Pc(CommandModifier::Alt) => Some("alt"),
            Platform::Pc(CommandModifier::Ctrl) => Some("ctrl"),
            Platform::Pc(CommandModifier::Super) => Some("super"),
        }
    }

    /// Resolve a shortcut entered in the same notation as the config file.
    pub fn resolve(&self, text: &str) -> Result<KeySequence, KeyError> {
        Ok(self.platform.sequence(text.parse::<KeyTokens>()?.resolve(self.leader)))
    }

    /// The bindings of one context (without the global ones), in key order.
    pub fn bindings(&self, context: Context) -> impl Iterator<Item = (&KeySequence, &Command)> {
        self.bindings.get(&context).into_iter().flatten()
    }

    /// Whether a built-in single-key fallback is free and was not disabled by the user.
    pub fn allows_fallback(&self, context: Context, key: KeyStroke) -> bool {
        self.lookup(context, &[key]) == KeyMatch::None && !self.unbound.contains(&(context, KeySequence(vec![key])))
    }

    /// Add a contextual default without replacing a binding or a longer sequence.
    pub fn fallback(&mut self, context: Context, keys: &str, command: Command) {
        let Ok(keys) = self.resolve(keys) else { return };
        if !context.is_text_input()
            && !self.unbound.contains(&(context, keys.clone()))
            && !self.unbound.contains(&(Context::Global, keys.clone()))
            && self.lookup(context, keys.strokes()) == KeyMatch::None
        {
            self.bindings.entry(context).or_default().insert(keys, command);
        }
    }

    /// Project the configured shortcuts onto the actions available in a view.
    pub fn retain_commands(&mut self, mut keep: impl FnMut(Context, &mut Command) -> bool) {
        for (&context, bindings) in &mut self.bindings {
            bindings.retain(|_, command| keep(context, command));
        }
    }

    /// Physical shortcuts reachable in this context, local bindings first, followed by
    /// global bindings whose keys are free here. Text fields use only their own table.
    pub fn effective_bindings(&self, context: Context) -> impl Iterator<Item = (&KeySequence, &Command)> {
        let mut tables = self.tables(context);
        let local = tables.next();
        local
            .into_iter()
            .flatten()
            .chain(tables.flatten().filter(move |(keys, _)| !local.is_some_and(|table| table.contains_key(*keys))))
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
    fn service_shortcuts_respect_remaps_unbinds_and_longer_sequences() {
        for platform in [
            Platform::Mac,
            Platform::Pc(CommandModifier::Alt),
            Platform::Pc(CommandModifier::Ctrl),
            Platform::Pc(CommandModifier::Super),
        ] {
            let mut raw = RawKeymap::default();
            raw.grid.insert("g f".into(), "next".into());
            raw.global.insert("g o".into(), String::new());
            raw.grid.insert("g u x".into(), "previous".into());
            let mut map = Keymap::from_raw_for(&raw, platform).unwrap();
            for context in [Context::Grid, Context::Queue, Context::Search] {
                for seq in ["g o", "g f", "g u"] {
                    map.fallback(context, seq, Command::View("Home".into()));
                }
            }
            assert_eq!(map.lookup(Context::Grid, &keys("g f")), KeyMatch::Command(&Command::Next));
            assert_eq!(map.lookup(Context::Grid, &keys("g o")), KeyMatch::None);
            assert_eq!(map.lookup(Context::Grid, &keys("g u")), KeyMatch::Pending);
            assert_eq!(map.lookup(Context::Queue, &keys("g f")), KeyMatch::Command(&Command::View("Home".into())));
            assert_eq!(map.lookup(Context::Search, &keys("g f")), KeyMatch::None);
            map.retain_commands(|_, cmd| !matches!(cmd, Command::View(_)));
            assert_eq!(map.lookup(Context::Queue, &keys("g f")), KeyMatch::None);
        }
    }

    #[test]
    fn seek_letters_leave_text_and_the_waveform_shortcut_alone() {
        for platform in [
            Platform::Mac,
            Platform::Pc(CommandModifier::Alt),
            Platform::Pc(CommandModifier::Ctrl),
            Platform::Pc(CommandModifier::Super),
        ] {
            let map = Keymap::defaults_for(platform, leader());
            for context in Context::ALL {
                for (key, arrow, millis) in [("w", "<S-Left>", -10_000), ("e", "<S-Right>", 10_000)] {
                    if context.is_text_input() {
                        assert_eq!(map.lookup(context, &keys(key)), KeyMatch::None);
                    } else {
                        let seek = Command::Seek(Change::By(millis));
                        assert_eq!(map.lookup(context, &keys(key)), KeyMatch::Command(&seek));
                        assert_eq!(map.lookup(context, &keys(arrow)), KeyMatch::Command(&seek));
                    }
                }
            }
            assert_eq!(map.lookup(Context::Grid, &keys(", w")), KeyMatch::Command(&Command::ToggleWaveform));
        }
    }

    #[test]
    fn sound_sequence_is_editable_and_leaves_text_fields_alone() {
        let map = Keymap::default();
        let sound = command::parse("eq").unwrap();
        assert_eq!(sound, Command::OPEN_SOUND);
        let preview = command::parse("eq autoeq").unwrap();
        assert_eq!(preview, Command::PREVIEW_AUTOEQ);
        assert_eq!(preview.to_string(), "eq autoeq");
        assert_eq!(map.lookup(Context::Grid, &keys("g E")), KeyMatch::Command(&preview));
        assert_eq!(map.lookup(Context::Filter, &keys("g E")), KeyMatch::None);
        assert_eq!(sound.label(), honeyamp_i18n::tr("sound-title"));
        for context in Context::ALL {
            let expected = if context.is_text_input() { KeyMatch::None } else { KeyMatch::Command(&sound) };
            assert_eq!(map.lookup(context, &keys("g e")), expected, "{context:?}");
        }

        let custom = raw(Context::Global, &[("g e", ""), ("g x", "eq")]);
        let map = Keymap::from_raw(&custom).unwrap();
        assert_eq!(map.lookup(Context::Grid, &keys("g e")), KeyMatch::None);
        assert_eq!(map.lookup(Context::Queue, &keys("g x")), KeyMatch::Command(&sound));
        assert_eq!(map.lookup(Context::Filter, &keys("g x")), KeyMatch::None);
    }

    #[test]
    fn every_default_binding_is_valid_and_unique() {
        for platform in [
            Platform::Mac,
            Platform::Pc(CommandModifier::Alt),
            Platform::Pc(CommandModifier::Ctrl),
            Platform::Pc(CommandModifier::Super),
        ] {
            let mut seen = std::collections::HashSet::new();
            let keymap = Keymap::defaults_for(platform, leader());
            for (context, keys, command_text) in platform.defaults() {
                let tokens: KeyTokens = keys.parse().unwrap_or_else(|e| panic!("{keys}: {e}"));
                let command = command::parse(command_text).unwrap_or_else(|e| panic!("{command_text}: {e}"));
                let sequence = platform.sequence(tokens.resolve(leader()));
                assert!(seen.insert((context, sequence.clone())), "duplicate {keys}");
                assert_eq!(keymap.lookup(context, sequence.strokes()), KeyMatch::Command(&command), "{keys}");
                let reparsed: KeyTokens = sequence.to_string().parse().expect("displayed notation");
                assert_eq!(reparsed.resolve(leader()), sequence, "{keys}");
            }
            assert_eq!(Context::ALL.iter().map(|&c| keymap.bindings(c).count()).sum::<usize>(), seen.len());
        }
        assert_eq!(Keymap::default(), Keymap::with_defaults(leader()));
    }

    #[test]
    fn lookup_with_sequences_and_global_fallback() {
        let keymap = Keymap::default();
        assert_eq!(keymap.lookup(Context::Grid, &keys("j")), KeyMatch::Command(&Command::Move(Direction::Down)));
        assert_eq!(keymap.lookup(Context::Grid, &keys("g")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Grid, &keys("gg")), KeyMatch::Command(&Command::Top));
        for area in [Context::Grid, Context::Album, Context::Queue, Context::Lyrics] {
            assert_eq!(keymap.lookup(area, &keys("gv")), KeyMatch::Command(&Command::TabList));
        }
        // `g t` comes from the global context.
        assert_eq!(keymap.lookup(Context::Grid, &keys("gt")), KeyMatch::Command(&Command::NextView));
        assert_eq!(keymap.lookup(Context::Grid, &keys("gx")), KeyMatch::None);
        assert_eq!(keymap.lookup(Context::Grid, &keys("<Space>")), KeyMatch::Command(&Command::PlayPause));
        for area in [Context::Grid, Context::Album] {
            assert_eq!(keymap.lookup(area, &keys("d")), KeyMatch::Command(&Command::KeepOffline));
            assert_eq!(keymap.lookup(area, &keys("D")), KeyMatch::Command(&Command::KeepListOffline));
        }
        assert_eq!(keymap.lookup(Context::Queue, &keys("d")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Queue, &keys("dd")), KeyMatch::Command(&Command::QueueRemove));
        assert_eq!(keymap.lookup(Context::Grid, &keys("<leader>")), KeyMatch::Pending);
        assert_eq!(keymap.lookup(Context::Grid, &keys(", w")), KeyMatch::Command(&Command::ToggleWaveform));
        // A context binding wins over a global one.
        assert_eq!(
            keymap.lookup(Context::Lyrics, &keys("<Esc>")),
            KeyMatch::Command(&Command::Focus(crate::command::Area::Grid))
        );
        assert_eq!(keymap.lookup(Context::Grid, &keys("<Enter>")), KeyMatch::Command(&Command::Open));
        assert_eq!(keymap.lookup(Context::Album, &keys("<Enter>")), KeyMatch::Command(&Command::Activate));
        assert_eq!(keymap.lookup(Context::Grid, &keys("<S-Enter>")), KeyMatch::Command(&Command::PlaySelection));
    }

    #[test]
    fn the_owners_keys() {
        let keymap = Keymap::defaults_for(Platform::Mac, leader());
        let command = |context: Context, text: &str| match keymap.lookup(context, &keys(text)) {
            KeyMatch::Command(command) => command.to_string(),
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(command(Context::Grid, "]"), "next");
        assert_eq!(command(Context::Grid, "["), "previous");
        // `}` and `{` go by albums.
        assert_eq!(command(Context::Grid, "}"), "next-album");
        assert_eq!(command(Context::Lyrics, "{"), "previous-album");
        assert_eq!(command(Context::Grid, "<D-S-Right>"), "next-album");
        assert_eq!(command(Context::Grid, "<D-S-Left>"), "previous-album");
        // `+`, `=` and `-` are the volume everywhere; over the lyrics `<` and `>` move them.
        for context in [Context::Grid, Context::Album, Context::Queue, Context::Lyrics, Context::LyricsFullscreen] {
            assert_eq!(command(context, "+"), "volume +5", "{context:?}");
            assert_eq!(command(context, "="), "volume +5", "{context:?}");
            assert_eq!(command(context, "-"), "volume -5", "{context:?}");
        }
        for context in [Context::Grid, Context::Album, Context::Lyrics, Context::LyricsFullscreen] {
            assert_eq!(command(context, "<lt>"), "lyrics-offset -0.1", "{context:?}");
            assert_eq!(command(context, ">"), "lyrics-offset +0.1", "{context:?}");
        }
        for context in [Context::Lyrics, Context::LyricsFullscreen] {
            assert_eq!(command(context, "<BS>"), "lyrics-offset 0", "{context:?}");
        }
        assert_eq!(keymap.lookup(Context::Filter, &keys(">")), KeyMatch::None);
        assert_eq!(command(Context::Search, "<D-o>"), "open-in-window");
        assert_eq!(command(Context::Search, "<D-1>"), "open-in-window album");
        assert_eq!(command(Context::Search, "<D-2>"), "open-in-window artist");
        assert_eq!(command(Context::Search, "<D-3>"), "open-in-window year");
        assert_eq!(command(Context::Search, "<D-4>"), "open-in-window genre");
        assert_eq!(command(Context::Search, "<A-1>"), "pick-result 1");
        assert_eq!(command(Context::Search, "<A-S-9>"), "pick-result 9 queue");
        assert_eq!(keymap.lookup(Context::Grid, &keys("<D-o>")), KeyMatch::None, "only in the popup");
        assert_eq!(command(Context::Grid, "I"), "toggle-format-info");
        assert_eq!(command(Context::Grid, "f"), "toggle-lyrics-fullscreen");
        assert_eq!(command(Context::Album, "h"), "move left", "spatial moves out of the album");
        assert_eq!(command(Context::Lyrics, "l"), "move right");
        assert_eq!(command(Context::Grid, "/"), "filter");
        assert_eq!(command(Context::Grid, "<D-3>"), "view 3");
        assert_eq!(command(Context::Grid, "<D-->"), "zoom out");
        assert_eq!(command(Context::Grid, "<C-D-f>"), "toggle-fullscreen");
        for context in [Context::Grid, Context::Album, Context::Queue, Context::Search] {
            assert_eq!(command(context, "<D-c>"), "copy-selection");
            assert_eq!(command(context, "<D-S-c>"), "copy-file");
            assert_eq!(command(context, "<D-S-d>"), "download");
            assert_eq!(command(context, "<D-S-o>"), "open-folder");
            if context != Context::Search {
                assert_eq!(command(context, "o"), "open-folder");
            } else {
                assert_eq!(keymap.lookup(context, &keys("o")), KeyMatch::None);
            }
        }
        assert_eq!(command(Context::CommandLine, "<C-c>"), "close");
        assert_eq!(keymap.lookup(Context::Filter, &keys("<D-c>")), KeyMatch::None);
        for context in [Context::CommandLine, Context::Filter] {
            assert_eq!(keymap.lookup(context, &keys("<D-S-c>")), KeyMatch::None);
        }
        assert_eq!(command(Context::Filter, "<Esc>"), "filter-clear");
        for removed in ["n", "N", "gf", "gw"] {
            assert_eq!(keymap.lookup(Context::Grid, &keys(removed)), KeyMatch::None);
        }
        for context in [Context::Album, Context::Grid] {
            for (sequence, facet) in [("gca", "album"), ("gcr", "artist"), ("gcy", "year"), ("gcn", "genre")] {
                assert_eq!(command(context, sequence), format!("goto-cursor {facet}"));
            }
            assert_eq!(command(context, "gs"), "view Playlists");
            assert_eq!(command(context, "gl"), "goto-lyrics");
            assert_eq!(command(context, "p"), "play-album");
        }
        assert_eq!(command(Context::Filter, "<C-n>"), "filter-next");
        assert_eq!(command(Context::Filter, "<C-p>"), "filter-previous");
        // Digits stay free for counts.
        for digit in '0'..='9' {
            let stroke = KeyStroke::plain(Key::Char(digit));
            for context in Context::ALL {
                assert_eq!(keymap.lookup(context, &[stroke]), KeyMatch::None, "{digit} in {context:?}");
            }
        }
    }

    #[test]
    fn pc_profiles_keep_window_shortcuts_and_popup_keys_distinct() {
        use crate::command::{Facet, Panel};
        for (modifier, app, facet) in
            [(CommandModifier::Alt, "A", "A"), (CommandModifier::Ctrl, "C", "A"), (CommandModifier::Super, "D", "D")]
        {
            let map = Keymap::defaults_for(Platform::Pc(modifier), leader());
            let check = |context, key: &str, command: Command| {
                assert_eq!(map.lookup(context, &keys(key)), KeyMatch::Command(&command), "{modifier:?} {key}");
                assert!(map.effective_bindings(context).any(|(seq, cmd)| seq.0 == keys(key) && cmd == &command));
            };
            check(Context::Grid, "<F11>", Command::ToggleFullscreen);
            check(Context::Grid, "<C-l>", Command::FocusPanel(Panel::Right));
            check(Context::Grid, "gp", Command::GotoPlaying);
            check(Context::Grid, "gP", Command::GotoPlayingTrack);
            check(Context::Grid, "<C-q>", Command::Quit);
            for context in [Context::Grid, Context::Album, Context::Queue, Context::Search] {
                check(context, "<C-c>", Command::CopySelection);
                check(context, "<C-S-c>", Command::CopyFile);
                check(context, "<C-S-d>", Command::Download);
                check(context, "<C-S-o>", Command::OpenFolder);
                assert_eq!(map.lookup(context, &keys("<A-S-c>")), KeyMatch::None);
                assert_eq!(map.lookup(context, &keys("<D-S-c>")), KeyMatch::None);
            }
            check(Context::Grid, &format!("<{app}-q>"), Command::Quit);
            for context in [Context::Grid, Context::Filter, Context::Search, Context::CommandLine] {
                check(context, &format!("<{app}-S-f>"), Command::Search(None));
                check(context, &format!("<{app}-S-p>"), Command::CommandLine);
            }
            check(Context::Search, &format!("<{facet}-1>"), Command::ShowInWindow(Some(Facet::Album)));
            check(Context::Search, "<C-Enter>", Command::PlayNext);
            for context in [Context::Search, Context::Filter, Context::Album] {
                check(context, &format!("<{facet}-Enter>"), Command::PlayFromLine);
            }
            for row in 1..=9 {
                check(Context::Search, &format!("<C-{row}>"), Command::PickResult { row, queue: false });
                check(Context::Search, &format!("<C-S-{row}>"), Command::PickResult { row, queue: true });
            }
            assert_eq!(map.lookup(Context::CommandLine, &keys("<C-c>")), KeyMatch::None);
            assert_eq!(map.lookup(Context::Filter, &keys("<C-c>")), KeyMatch::None);
            for context in [Context::CommandLine, Context::Filter] {
                assert_eq!(map.lookup(context, &keys("<C-S-c>")), KeyMatch::None);
            }
            assert!(
                !map.effective_bindings(Context::Grid).any(|(_, cmd)| matches!(cmd, Command::Minimize | Command::Hide))
            );
            assert!(!map.effective_bindings(Context::Grid).any(|(_, cmd)| cmd == &Command::Activate));
            assert!(!map.effective_bindings(Context::Filter).any(|(_, cmd)| cmd == &Command::Quit));
        }
    }

    #[test]
    fn filter_playback_can_be_remapped_independently_of_the_grid_and_search() {
        let mut config = RawKeymap::default();
        config.filter.insert("<S-Enter>".into(), String::new());
        config.filter.insert("<F6>".into(), "play-selection".into());
        for platform in [Platform::Mac, Platform::Pc(CommandModifier::Alt)] {
            let map = Keymap::defaults_for(platform, leader());
            let play = KeyMatch::Command(&Command::PlaySelection);
            assert_eq!(map.lookup(Context::Filter, &keys("<S-Enter>")), play);
            assert_eq!(
                map.lookup(Context::Filter, &keys("<Enter>")),
                KeyMatch::Command(&Command::Focus(crate::command::Area::Grid))
            );
            let map = Keymap::from_raw_for(&config, platform).unwrap();
            assert_eq!(map.lookup(Context::Filter, &keys("<S-Enter>")), KeyMatch::None);
            assert_eq!(map.lookup(Context::Filter, &keys("<F6>")), play);
            assert_eq!(map.lookup(Context::Grid, &keys("<S-Enter>")), play);
            assert_eq!(map.lookup(Context::Search, &keys("<S-Enter>")), KeyMatch::Command(&Command::QueueAdd));
        }
    }

    #[test]
    fn copy_file_shortcuts_can_be_overridden_and_unbound() {
        for (platform, shortcut) in [(Platform::Mac, "<D-S-c>"), (Platform::Pc(CommandModifier::Alt), "<C-S-c>")] {
            let mut cfg = raw(Context::Global, &[(shortcut, ""), ("<C-S-x>", "copy-file")]);
            cfg.search.insert(shortcut.into(), "copy-selection".into());
            let map = Keymap::from_raw_for(&cfg, platform).unwrap();
            assert_eq!(map.lookup(Context::Grid, &keys(shortcut)), KeyMatch::None);
            assert_eq!(map.lookup(Context::Grid, &keys("<C-S-x>")), KeyMatch::Command(&Command::CopyFile));
            assert_eq!(map.lookup(Context::Search, &keys(shortcut)), KeyMatch::Command(&Command::CopySelection));

            cfg.search.insert(shortcut.into(), String::new());
            let map = Keymap::from_raw_for(&cfg, platform).unwrap();
            assert_eq!(map.lookup(Context::Search, &keys(shortcut)), KeyMatch::None);
        }
    }

    #[test]
    fn physical_overrides_win_over_portable_roles_and_supplemental_ctrl_shortcuts() {
        let platform = Platform::Pc(CommandModifier::Alt);
        let mut cfg = raw(
            Context::Global,
            &[("<D-q>", ""), ("<D-w>", "stop"), ("<C-w>", "next"), ("<D-x> j", "play-next"), ("<A-x> j", "previous")],
        );
        cfg.leader = Some("<D-9>".into());
        let map = Keymap::from_raw_for(&cfg, platform).unwrap();
        assert_eq!(map.leader(), keys("<A-9>")[0]);
        assert_eq!(map.lookup(Context::Grid, &keys("<A-9> w")), KeyMatch::Command(&Command::ToggleWaveform));
        assert_eq!(map.lookup(Context::Grid, &keys("<C-q>")), KeyMatch::None);
        assert_eq!(map.lookup(Context::Grid, &keys("<A-q>")), KeyMatch::None);
        assert_eq!(map.lookup(Context::Grid, &keys("<C-w>")), KeyMatch::Command(&Command::Next));
        assert_eq!(map.lookup(Context::Grid, &keys("<A-w>")), KeyMatch::Command(&Command::Stop));
        assert_eq!(map.lookup(Context::Grid, &keys("<A-x> j")), KeyMatch::Command(&Command::Previous));
    }

    #[test]
    fn menu_and_original_file_shortcuts_leave_letter_input_alone() {
        for (platform, original) in [
            (Platform::Mac, "<C-D-S-c>"),
            (Platform::Pc(CommandModifier::Alt), "<C-A-S-c>"),
            (Platform::Pc(CommandModifier::Ctrl), "<C-A-S-c>"),
        ] {
            let map = Keymap::defaults_for(platform, leader());
            for area in [Context::Grid, Context::Album, Context::Queue, Context::Lyrics, Context::Search] {
                assert_eq!(map.lookup(area, &keys("<S-F10>")), KeyMatch::Command(&Command::ContextMenu));
                assert_eq!(map.lookup(area, &keys(original)), KeyMatch::Command(&Command::CopyOriginal));
                let expected =
                    if area == Context::Search { KeyMatch::None } else { KeyMatch::Command(&Command::ContextMenu) };
                assert_eq!(map.lookup(area, &keys("M")), expected);
            }
        }
    }

    #[test]
    fn undo_uses_the_system_shortcut_outside_text_fields() {
        for (platform, shortcut) in [
            (Platform::Mac, "<D-z>"),
            (Platform::Pc(CommandModifier::Alt), "<C-z>"),
            (Platform::Pc(CommandModifier::Ctrl), "<C-z>"),
        ] {
            let map = Keymap::defaults_for(platform, leader());
            for binding in ["u", shortcut] {
                for area in [Context::Grid, Context::Queue, Context::Album, Context::Lyrics, Context::LyricsFullscreen]
                {
                    assert_eq!(map.lookup(area, &keys(binding)), KeyMatch::Command(&Command::Undo));
                }
                for area in [Context::Search, Context::Filter, Context::CommandLine] {
                    assert_eq!(map.lookup(area, &keys(binding)), KeyMatch::None);
                }
            }
        }
    }

    #[test]
    fn service_track_letters_only_act_outside_text_inputs() {
        for platform in [
            Platform::Mac,
            Platform::Pc(CommandModifier::Alt),
            Platform::Pc(CommandModifier::Ctrl),
            Platform::Pc(CommandModifier::Super),
        ] {
            let map = Keymap::defaults_for(platform, leader());
            assert_eq!(map.lookup(Context::Search, &keys("<C-S-Enter>")), KeyMatch::Command(&Command::TrackWave));
            for (binding, command) in
                [("L", Command::Like), ("<D-S-l>", Command::LikePlaying), ("W", Command::TrackWave)]
            {
                let sequence = map.resolve(binding).unwrap();
                for area in [Context::Grid, Context::Album, Context::Queue, Context::Lyrics, Context::LyricsFullscreen]
                {
                    assert_eq!(map.lookup(area, sequence.strokes()), KeyMatch::Command(&command));
                }
                for area in [Context::Search, Context::Filter, Context::CommandLine] {
                    assert_eq!(map.lookup(area, sequence.strokes()), KeyMatch::None);
                }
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
        let pc = Keymap::defaults_for(Platform::Pc(CommandModifier::Alt), leader());
        assert_eq!(pc.lookup(Context::Search, &keys("<A-Enter>")), KeyMatch::Command(&Command::PlayFromLine));
    }

    #[test]
    fn focus_keys_lyric_lines_and_the_cursor() {
        use crate::command::{Area, Panel};
        let keymap = Keymap::defaults_for(Platform::Mac, leader());
        let command = |context: Context, text: &str| match keymap.lookup(context, &keys(text)) {
            KeyMatch::Command(command) => command.clone(),
            other => panic!("{text} in {context:?}: {other:?}"),
        };
        // Control on every platform: `<C-…>`, not `<D-…>`.
        for context in [Context::Grid, Context::Album, Context::Queue, Context::Lyrics, Context::LyricsFullscreen] {
            assert_eq!(command(context, "<C-h>"), Command::FocusPanel(Panel::Left), "{context:?}");
            assert_eq!(command(context, "<C-l>"), Command::FocusPanel(Panel::Right), "{context:?}");
            assert_eq!(command(context, "<C-k>"), Command::Focus(Area::Grid), "{context:?}");
            assert_eq!(command(context, "<C-j>"), Command::Focus(Area::Grid), "{context:?}");
            assert_eq!(command(context, "<Tab>"), Command::FocusNext, "{context:?}");
            assert_eq!(command(context, "zz"), Command::RevealCursor, "{context:?}");
        }
        assert_eq!(command(Context::Queue, "<Esc>"), Command::Close);
        assert_eq!(command(Context::Queue, "v"), Command::Visual);
        assert_eq!(command(Context::Queue, "V"), Command::VisualRange);
        assert_eq!(command(Context::Lyrics, "<Esc>"), Command::Focus(Area::Grid));
        // The plain keys move within an area.
        assert_eq!(command(Context::Album, "h"), Command::Move(Direction::Left));
        // A lyric line: Enter from the start of the track, Command+Enter from the line.
        assert_eq!(command(Context::Search, "<Enter>"), Command::Activate);
        for context in [Context::Search, Context::Filter, Context::Album] {
            assert_eq!(command(context, "<D-Enter>"), Command::PlayFromLine, "{context:?}");
        }
        assert_eq!(command(Context::LyricsFullscreen, "v"), Command::LyricsVisual(None));
        assert_eq!(command(Context::Grid, "v"), Command::Visual);
        assert_eq!(command(Context::Grid, "V"), Command::VisualRange);
        assert_eq!(command(Context::Album, "v"), Command::Visual);
        assert_eq!(command(Context::Album, "V"), Command::VisualRange);
        for area in [Context::Grid, Context::Album] {
            assert_eq!(command(area, "<S-Space>"), Command::SelectionOrder);
            assert_eq!(command(area, "<Space>"), Command::PlayPause);
        }
        // The search popup is text input: its own Control keys win there.
        assert_eq!(command(Context::Search, "<C-j>"), Command::Move(Direction::Down));
        assert_eq!(command(Context::Search, "<PageUp>"), Command::Page(crate::command::Vertical::Up));
        assert_eq!(command(Context::Search, "<PageDown>"), Command::Page(crate::command::Vertical::Down));
    }

    #[test]
    fn playlist_shortcuts_apply_only_in_the_grid_and_open_album() {
        let keymap = Keymap::default();
        for context in Context::ALL {
            let library = matches!(context, Context::Grid | Context::Album);
            for (key, command) in [("P", Command::AddToPlaylist), (",n", Command::NewPlaylist)] {
                let expected = if library { KeyMatch::Command(&command) } else { KeyMatch::None };
                assert_eq!(keymap.lookup(context, &keys(key)), expected, "{context:?} {key}");
            }
        }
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
        assert_eq!(
            go,
            [
                ("a", "view Albums"),
                ("b", "back"),
                ("c", ""),
                ("d", "view Recently added"),
                ("e", "eq"),
                ("g", "top"),
                ("h", "view Recently played"),
                ("l", "goto-lyrics"),
                ("n", "view Genres"),
                ("p", "goto-playing"),
                ("q", "goto-queue"),
                ("r", "view Artists"),
                ("s", "view Playlists"),
                ("t", "next-view"),
                ("v", "tab-list"),
                ("y", "view Years"),
                ("A", "goto-playing album"),
                ("E", "eq autoeq"),
                ("N", "goto-playing genre"),
                ("P", "goto-playing-track"),
                ("R", "goto-playing artist"),
                ("T", "previous-view"),
                ("Y", "goto-playing year"),
            ]
        );
        // Each with a short label for the which-key popup.
        let labels: Vec<String> = keymap
            .continuations(Context::Grid, &keys("g"))
            .iter()
            .filter_map(|next| next.command.map(Command::label))
            .collect();
        assert!(
            labels.contains(&"switch to Artists".to_string()) && labels.contains(&"playing track in queue".to_string())
        );
        assert!(labels.iter().all(|label| !label.is_empty() && label.len() <= 30), "{labels:?}");
        let leader = keymap.continuations(Context::Album, &keys("<leader>"));
        assert_eq!(leader.len(), 14);
        let instrumental = leader.iter().find(|next| next.key.to_string() == "i").expect("i");
        assert_eq!(instrumental.command, Some(&Command::ForceInstrumental));
        let details = leader.iter().find(|next| next.key.to_string() == "m").expect("m");
        assert_eq!(details.command, Some(&Command::ShowPlayingDetails));
        let rescan = leader.iter().find(|next| next.key.to_string() == "R").expect("R");
        assert_eq!(rescan.command, Some(&Command::Rescan));
        let waveform = leader.iter().find(|next| next.key.to_string() == "w").expect("w");
        assert_eq!(waveform.description, "Show or hide the waveform in the seek bar");
        assert_eq!(listed(Context::Queue, "d"), [("d".to_string(), "queue-remove".to_string(), 0)]);
        // Nothing follows a complete binding, nor keys that start none.
        assert!(listed(Context::Grid, "gg").is_empty());
        assert!(listed(Context::Grid, "q").is_empty());
        // `zz` is listed after `z`, with what it does, for the which-key popup.
        let z = keymap.continuations(Context::Album, &keys("z"));
        assert_eq!(z.len(), 1);
        assert_eq!(
            (z[0].command, z[0].description),
            (Some(&Command::RevealCursor), "Scroll the keyboard selection into view")
        );
        // The full-screen lyrics have their own key, and the global ones.
        let fullscreen = keymap.continuations(Context::LyricsFullscreen, &[]);
        let v = fullscreen.iter().find(|next| next.key.to_string() == "v").expect("v");
        assert_eq!(v.command, Some(&Command::LyricsVisual(None)));
        assert!(fullscreen.iter().any(|next| next.key.to_string() == "<Space>"));
        // From nothing typed: every first key, with prefixes counted.
        let first = keymap.continuations(Context::Queue, &[]);
        let g = first.iter().find(|next| next.key.to_string() == "g").expect("g");
        assert_eq!((g.command, g.longer), (None, 26));
        let escape = first.iter().find(|next| next.key.to_string() == "<Esc>").expect("Esc");
        assert_eq!(escape.command, Some(&Command::Close), "Esc clears marks before leaving the queue");
        let range = first.iter().find(|next| next.key.to_string() == "V").expect("V");
        assert_eq!(range.command, Some(&Command::VisualRange));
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
    fn plugin_binding_keeps_both_identifiers() {
        let config = raw(Context::Global, &[("<C-x>", "plugin org.example save-track")]);
        let keymap = Keymap::from_raw(&config).expect("valid");
        let command = Command::Plugin { id: "org.example".into(), action: "save-track".into() };
        assert_eq!(keymap.lookup(Context::Grid, &keys("<C-x>")), KeyMatch::Command(&command));
        assert_eq!(command.label(), "org.example · save-track");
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
        let mut config = raw(Context::Global, &[("<leader> t", "next")]);
        config.leader = Some(";".into());
        let keymap = Keymap::from_raw(&config).expect("valid");
        assert_eq!(keymap.leader().to_string(), ";");
        assert_eq!(keymap.lookup(Context::Grid, &keys("; t")), KeyMatch::Command(&Command::Next));
        assert_eq!(keymap.lookup(Context::Grid, &keys("; n")), KeyMatch::Command(&Command::NewPlaylist));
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
