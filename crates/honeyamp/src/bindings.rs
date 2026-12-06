//! The app's own key bindings, laid under the core keymap.
//!
//! The core keymap binds keys to core commands. A few keys belong to commands of the
//! app alone ([`AppCommand`]), and a few defaults make the spatial movement of the
//! main window and the track keys complete: `]` and `[` for the next and previous
//! track, `h` and `l` out of the open album, the queue and the lyrics. They are looked
//! up only for a key that the core keymap leaves unbound in the focused context
//! ([`lookup`]), so whatever the config file binds always wins.

use honeyamp_core::command::{self, Command};
use honeyamp_core::keymap::{Context, KeyMatch, Keymap};
use honeyamp_core::keys::{KeySequence, KeyStroke, KeyTokens};

/// A command of the app that the core does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppCommand {
    /// Show or hide the format of the playing track (codec, sample rate, bitrate) in
    /// the left panel and the player bar.
    ToggleFormatInfo,
}

impl AppCommand {
    /// Every app command.
    pub const ALL: [AppCommand; 1] = [AppCommand::ToggleFormatInfo];

    /// The name of the command, as typed on the `:` command line.
    pub fn name(self) -> &'static str {
        match self {
            AppCommand::ToggleFormatInfo => "toggle-format-info",
        }
    }

    /// The command typed as `text` on the `:` command line, if it is an app command.
    ///
    /// ```
    /// use honeyamp::bindings::AppCommand;
    ///
    /// assert_eq!(AppCommand::parse(" toggle-format-info "), Some(AppCommand::ToggleFormatInfo));
    /// assert_eq!(AppCommand::parse("next"), None);
    /// ```
    pub fn parse(text: &str) -> Option<AppCommand> {
        let text = text.trim();
        Self::ALL.into_iter().find(|command| command.name() == text)
    }
}

/// What a key is bound to: a core command or an app command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bound {
    /// A command of the core, carried out by the dispatcher.
    Core(Command),
    /// A command of the app, carried out by the main window.
    App(AppCommand),
}

impl std::fmt::Display for Bound {
    /// Writes the command as it is typed on the `:` command line.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Bound::Core(command) => write!(f, "{command}"),
            Bound::App(command) => f.write_str(command.name()),
        }
    }
}

/// The app's bindings: context, keys in keymap notation, and what they run.
const BINDINGS: &[(Context, &str, Target)] = &[
    (Context::Global, "]", Target::Core("next")),
    (Context::Global, "[", Target::Core("previous")),
    (Context::Global, "I", Target::App(AppCommand::ToggleFormatInfo)),
    (Context::Album, "h", Target::Core("move left")),
    (Context::Album, "l", Target::Core("move right")),
    (Context::Album, "<Left>", Target::Core("move left")),
    (Context::Album, "<Right>", Target::Core("move right")),
    (Context::Queue, "h", Target::Core("move left")),
    (Context::Queue, "l", Target::Core("move right")),
    (Context::Queue, "<Left>", Target::Core("move left")),
    (Context::Queue, "<Right>", Target::Core("move right")),
    (Context::Lyrics, "h", Target::Core("move left")),
    (Context::Lyrics, "l", Target::Core("move right")),
    (Context::Lyrics, "<Left>", Target::Core("move left")),
    (Context::Lyrics, "<Right>", Target::Core("move right")),
    (Context::Lyrics, "<Down>", Target::Core("move down")),
    (Context::Lyrics, "<Up>", Target::Core("move up")),
];

/// What an entry of [`BINDINGS`] runs, written as text so that the table stays short.
#[derive(Clone, Copy, Debug)]
enum Target {
    Core(&'static str),
    App(AppCommand),
}

/// The app's bindings of one context that the core keymap leaves free, with the
/// keymap's leader resolved. Global bindings are listed under [`Context::Global`]
/// only.
pub fn bindings(keymap: &Keymap, context: Context) -> Vec<(KeySequence, Bound)> {
    BINDINGS
        .iter()
        .filter(|(bound_in, ..)| *bound_in == context)
        .filter_map(|(_, keys, target)| {
            let sequence = keys.parse::<KeyTokens>().ok()?.resolve(keymap.leader());
            let bound = match target {
                Target::Core(text) => Bound::Core(command::parse(text).ok()?),
                Target::App(command) => Bound::App(*command),
            };
            // A key the user (or the core) has bound keeps that binding.
            let free = keymap.lookup(context, sequence.strokes()) == KeyMatch::None;
            free.then_some((sequence, bound))
        })
        .collect()
}

/// What `stroke` (or its `alternate` reading on a non-Latin layout) runs in
/// `context` among the app's bindings. Call it for a key the core keymap left
/// unhandled; the bindings of `context` win over the global ones, and text input
/// takes no global bindings.
pub fn lookup(keymap: &Keymap, context: Context, stroke: KeyStroke, alternate: Option<KeyStroke>) -> Option<Bound> {
    let mut contexts = vec![context];
    if context != Context::Global && !context.is_text_input() {
        contexts.push(Context::Global);
    }
    let find = |stroke: KeyStroke| {
        contexts.iter().find_map(|context| {
            bindings(keymap, *context)
                .into_iter()
                .find(|(sequence, _)| sequence.strokes() == [stroke])
                .map(|(_, bound)| bound)
        })
    };
    find(stroke).or_else(|| alternate.and_then(find))
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::command::Direction;
    use honeyamp_core::keys::{Key, Modifiers};

    fn key(c: char) -> KeyStroke {
        KeyStroke::new(Modifiers::NONE, Key::Char(c))
    }

    #[test]
    fn every_binding_is_valid() {
        let keymap = Keymap::default();
        for (_, keys, target) in BINDINGS {
            assert!(keys.parse::<KeyTokens>().is_ok(), "{keys}");
            if let Target::Core(text) = target {
                assert!(command::parse(text).is_ok(), "{text}");
            }
        }
        // With the default keymap every one of them is free and so in use.
        let used: usize = Context::ALL.iter().map(|context| bindings(&keymap, *context).len()).sum();
        assert_eq!(used, BINDINGS.len());
    }

    #[test]
    fn app_bindings_fill_the_gaps_of_the_keymap() {
        let keymap = Keymap::default();
        assert_eq!(lookup(&keymap, Context::Grid, key(']'), None), Some(Bound::Core(Command::Next)));
        assert_eq!(lookup(&keymap, Context::Queue, key('['), None), Some(Bound::Core(Command::Previous)));
        assert_eq!(lookup(&keymap, Context::Album, key('l'), None), Some(Bound::Core(Command::Move(Direction::Right))));
        assert_eq!(
            lookup(&keymap, Context::Grid, KeyStroke::plain(Key::Char('I')), None),
            Some(Bound::App(AppCommand::ToggleFormatInfo))
        );
        // Text input takes no global keys, and the grid keeps its own `l`.
        assert_eq!(lookup(&keymap, Context::Search, key(']'), None), None);
        assert!(bindings(&keymap, Context::Grid).is_empty());
        // The Latin reading of a key on another layout is tried too.
        assert_eq!(
            lookup(&keymap, Context::Lyrics, key('д'), Some(key('l'))).map(|b| b.to_string()),
            Some("move right".into())
        );
    }
}
