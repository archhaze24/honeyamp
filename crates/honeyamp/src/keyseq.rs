//! Key sequences in the main window: counts, multi-key bindings and the leader.
//!
//! GPUI reports one keystroke at a time; [`key_stroke`] turns it into the core's
//! [`KeyStroke`], and a [`KeySequencer`] collects strokes and asks
//! [`Keymap::lookup`] what they mean in the focused [`Context`]:
//!
//! - Digits typed while no sequence is pending form a count (`5j`), unless the
//!   context binds a sequence that starts with that digit; `0` starts a count only
//!   after another digit. Text-input contexts take no counts.
//! - Keys that start a longer binding wait for the next key ([`Step::Pending`]).
//! - Keys that are bound and also start a longer binding run their command when the
//!   next key does not continue a binding, or when [`SEQUENCE_TIMEOUT`] runs out
//!   ([`KeySequencer::timeout`]).
//! - Escape cancels a pending sequence or count.
//! - On a keyboard layout without Latin letters, a key that means nothing as typed is
//!   tried as the Latin letter on the same key, so that `j` works under a Cyrillic
//!   layout too.
//! - Away from macOS, a key with Control that means nothing is tried with Command
//!   instead: the keymap's Command shortcuts (`<D-q>`) are Control shortcuts there.

use honeyamp_core::command::Command;
use honeyamp_core::keymap::{Context, KeyMatch, Keymap};
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};

/// How long a sequence that is both bound and the start of a longer one waits for
/// its next key, as vim's `timeoutlen`.
pub const SEQUENCE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1000);

/// The largest count; more digits are ignored.
const MAX_COUNT: u32 = 9999;

/// A command found for the keys typed, with the count typed before them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The command.
    pub command: Command,
    /// The count, 1 when none was typed.
    pub count: u32,
}

/// What a keystroke did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// The key means nothing here: let it through, it may be text.
    Unhandled,
    /// The key was taken; more keys are expected.
    Pending,
    /// The key was taken and these commands run, in order.
    Run(Vec<Resolved>),
}

/// Collects keystrokes into commands. See the [module documentation](self).
#[derive(Debug, Default)]
pub struct KeySequencer {
    context: Option<Context>,
    pending: Vec<KeyStroke>,
    /// The command bound to the first `.1` keys of `pending`, run if no longer
    /// binding completes.
    fallback: Option<(Command, usize)>,
    count: Option<u32>,
}

impl KeySequencer {
    /// A sequencer with nothing typed.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets what was typed.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.fallback = None;
        self.count = None;
    }

    /// Takes a keystroke typed in `context`. `alternate` is the same key read as a
    /// Latin letter, when the layout typed something else ([`alternate_stroke`]).
    pub fn feed(&mut self, keymap: &Keymap, context: Context, stroke: KeyStroke, alternate: Option<KeyStroke>) -> Step {
        if self.context != Some(context) {
            self.reset();
            self.context = Some(context);
        }
        if stroke == KeyStroke::plain(Key::Escape) && self.is_pending() {
            self.reset();
            return Step::Pending;
        }
        if self.pending.is_empty()
            && !context.is_text_input()
            && let Some(digit) = digit(stroke)
            && (digit != 0 || self.count.is_some())
            && keymap.lookup(context, &[stroke]) == KeyMatch::None
        {
            let count = self.count.unwrap_or(0).saturating_mul(10).saturating_add(digit);
            self.count = Some(count.min(MAX_COUNT));
            return Step::Pending;
        }

        let mut run = Vec::new();
        let step = match self.extend(keymap, context, stroke, &mut run) {
            Extended::None => match alternate {
                Some(alternate) => match self.extend(keymap, context, alternate, &mut run) {
                    Extended::None => self.flush_and_retry(keymap, context, stroke, &mut run),
                    extended => extended,
                },
                None => self.flush_and_retry(keymap, context, stroke, &mut run),
            },
            extended => extended,
        };
        match step {
            Extended::None if run.is_empty() => Step::Unhandled,
            Extended::Waiting if run.is_empty() => Step::Pending,
            _ => Step::Run(run),
        }
    }

    /// Whether keys of a sequence are waiting that are bound themselves: the caller
    /// then calls [`KeySequencer::timeout`] after [`SEQUENCE_TIMEOUT`] unless another
    /// key comes. Keys that only start longer bindings, and a count alone, wait as long
    /// as it takes (the which-key panel lists what may follow; Escape cancels).
    pub fn wants_timeout(&self) -> bool {
        self.fallback.is_some()
    }

    /// The timeout of a pending sequence ran out: runs the command bound to its
    /// start, if any, and forgets the rest.
    pub fn timeout(&mut self) -> Vec<Resolved> {
        let resolved = self.fallback.take().map(|(command, _)| self.resolve(command));
        self.reset();
        resolved.into_iter().collect()
    }

    /// Whether keys or a count are waiting.
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty() || self.count.is_some()
    }

    /// The keys of a sequence typed so far, with the context they were typed in: what
    /// a which-key popup lists the continuations of.
    pub fn pending(&self) -> Option<(Context, &[KeyStroke])> {
        let context = self.context?;
        (!self.pending.is_empty()).then_some((context, self.pending.as_slice()))
    }

    fn resolve(&mut self, command: Command) -> Resolved {
        Resolved { command, count: self.count.take().unwrap_or(1) }
    }

    /// Adds `stroke` to the pending keys if that continues or completes a binding.
    fn extend(&mut self, keymap: &Keymap, context: Context, stroke: KeyStroke, run: &mut Vec<Resolved>) -> Extended {
        let mut keys = self.pending.clone();
        keys.push(stroke);
        match keymap.lookup(context, &keys) {
            KeyMatch::None => Extended::None,
            KeyMatch::Command(command) => {
                let command = command.clone();
                self.pending.clear();
                self.fallback = None;
                let resolved = self.resolve(command);
                run.push(resolved);
                Extended::Done
            }
            KeyMatch::CommandOrPending(command) => {
                self.fallback = Some((command.clone(), keys.len()));
                self.pending = keys;
                Extended::Waiting
            }
            KeyMatch::Pending => {
                self.pending = keys;
                Extended::Waiting
            }
        }
    }

    /// `stroke` continues no binding: runs the command bound to the start of the
    /// pending keys, if any, then reads the keys after it and `stroke` afresh.
    fn flush_and_retry(
        &mut self,
        keymap: &Keymap,
        context: Context,
        stroke: KeyStroke,
        run: &mut Vec<Resolved>,
    ) -> Extended {
        if self.pending.is_empty() {
            // An unbound key also drops a count typed before it.
            self.count = None;
            return Extended::None;
        }
        let pending = std::mem::take(&mut self.pending);
        let rest = match self.fallback.take() {
            Some((command, length)) => {
                let resolved = self.resolve(command);
                run.push(resolved);
                pending[length..].to_vec()
            }
            None => {
                // An incomplete sequence is dropped, with its count.
                self.count = None;
                Vec::new()
            }
        };
        let mut last = Extended::None;
        for key in rest.into_iter().chain(std::iter::once(stroke)) {
            last = match self.extend(keymap, context, key, run) {
                Extended::None => self.flush_and_retry(keymap, context, key, run),
                extended => extended,
            };
        }
        last
    }
}

/// What adding a key to the pending ones did.
enum Extended {
    /// It continues no binding.
    None,
    /// It completed a binding.
    Done,
    /// It started or continued a longer binding.
    Waiting,
}

fn digit(stroke: KeyStroke) -> Option<u32> {
    match stroke {
        KeyStroke { modifiers: Modifiers::NONE, key: Key::Char(c) } => c.to_digit(10),
        _ => None,
    }
}

/// The core's form of a GPUI keystroke, or `None` for a modifier key pressed alone.
///
/// A key typed without Control, Alt or Command is read as the character it types, so
/// that `:` is `:` and `G` is Shift-g whatever the layout; with those modifiers it is
/// read as the key's name with every modifier held (`<C-d>`, `<S-Right>`).
pub fn key_stroke(keystroke: &gpui::Keystroke) -> Option<KeyStroke> {
    let held = &keystroke.modifiers;
    let modifiers = Modifiers { ctrl: held.control, alt: held.alt, shift: held.shift, cmd: held.platform };
    if !(held.control || held.alt || held.platform)
        && let Some(c) = typed_char(keystroke)
    {
        return Some(KeyStroke::new(Modifiers::NONE, Key::Char(c)));
    }
    named_key(&keystroke.key).map(|key| KeyStroke::new(modifiers, key))
}

/// The same key read another way, tried when it means nothing as typed: the Latin
/// letter on it when the layout typed a character that is not ASCII (`о` on a
/// Cyrillic layout for the `j` key), or, away from macOS, with Command in place of
/// Control, so that the Command shortcuts of the keymap work with Control there.
pub fn alternate_stroke(keystroke: &gpui::Keystroke) -> Option<KeyStroke> {
    let held = &keystroke.modifiers;
    // Away from macOS, Control does what Command does there: `<D-q>` is Control-q.
    if cfg!(not(target_os = "macos")) && held.control && !held.platform {
        let stroke = key_stroke(keystroke)?;
        let modifiers = Modifiers { ctrl: false, cmd: true, ..stroke.modifiers };
        return Some(KeyStroke::new(modifiers, stroke.key));
    }
    if held.control || held.alt || held.platform {
        return None;
    }
    let typed = typed_char(keystroke)?;
    let mut key = keystroke.key.chars();
    match (key.next(), key.next()) {
        (Some(letter), None) if !typed.is_ascii() && letter.is_ascii_alphabetic() => {
            let shift = Modifiers { shift: held.shift, ..Modifiers::NONE };
            Some(KeyStroke::new(shift, Key::Char(letter.to_ascii_lowercase())))
        }
        _ => None,
    }
}

/// The printable character a keystroke types, if it types exactly one (space aside,
/// which is the named key `<Space>`).
fn typed_char(keystroke: &gpui::Keystroke) -> Option<char> {
    let text = keystroke.key_char.as_deref()?;
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() && !c.is_whitespace() => Some(c),
        _ => None,
    }
}

/// A key by its GPUI name: a character, or one of the named keys.
fn named_key(name: &str) -> Option<Key> {
    let key = match name {
        "space" => Key::Space,
        "enter" => Key::Enter,
        "escape" => Key::Escape,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => {
            if let Some(number) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                return (1..=24).contains(&number).then_some(Key::F(number));
            }
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !c.is_control() => Key::Char(c),
                // Modifier keys alone and keys the core has no name for.
                _ => return None,
            }
        }
    };
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::command::{Area, Direction, Vertical};
    use honeyamp_core::config::Config;
    use honeyamp_core::keys::KeyTokens;

    fn strokes(text: &str) -> Vec<KeyStroke> {
        text.parse::<KeyTokens>().expect("valid keys").resolve(KeyStroke::plain(Key::Space)).0
    }

    fn stroke(text: &str) -> KeyStroke {
        strokes(text)[0]
    }

    /// Feeds keys one by one and collects every command run.
    fn type_keys(sequencer: &mut KeySequencer, keymap: &Keymap, context: Context, keys: &str) -> Vec<Resolved> {
        let mut run = Vec::new();
        for key in strokes(keys) {
            if let Step::Run(resolved) = sequencer.feed(keymap, context, key, None) {
                run.extend(resolved);
            }
        }
        run
    }

    fn once(command: Command) -> Resolved {
        Resolved { command, count: 1 }
    }

    fn keymap_with(bindings: &str) -> Keymap {
        Config::from_toml(bindings).expect("valid config").config.keymap
    }

    #[test]
    fn single_keys_and_sequences() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        assert_eq!(
            keys.feed(&keymap, Context::Grid, stroke("j"), None),
            Step::Run(vec![once(Command::Move(Direction::Down))])
        );
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("g"), None), Step::Pending);
        assert!(!keys.wants_timeout(), "`g` alone is bound to nothing: it waits");
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("g"), None), Step::Run(vec![once(Command::Top)]));
        assert!(!keys.wants_timeout());
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "G"), vec![once(Command::Bottom)]);
        assert_eq!(type_keys(&mut keys, &keymap, Context::Queue, "dd"), vec![once(Command::QueueRemove)]);
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("<F5>"), None), Step::Unhandled);
    }

    #[test]
    fn counts_go_with_the_command() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "5j"),
            vec![Resolved { command: Command::Move(Direction::Down), count: 5 }]
        );
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "10<C-d>"),
            vec![Resolved { command: Command::HalfPage(Vertical::Down), count: 10 }]
        );
        // The count is used up.
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "k"), vec![once(Command::Move(Direction::Up))]);
        // A count survives the keys of a sequence.
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "3gg"),
            vec![Resolved { command: Command::Top, count: 3 }]
        );
        // `0` alone is no count, and huge counts are capped.
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("0"), None), Step::Unhandled);
        let run = type_keys(&mut keys, &keymap, Context::Grid, "123456j");
        assert_eq!(run[0].count, MAX_COUNT);
    }

    #[test]
    fn escape_and_unbound_keys_drop_the_count() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        type_keys(&mut keys, &keymap, Context::Grid, "4");
        assert!(keys.is_pending());
        assert!(!keys.wants_timeout(), "a count waits");
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("<Esc>"), None), Step::Pending);
        assert!(!keys.is_pending());
        // With nothing pending, Escape is an ordinary key: `close` in the grid.
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "<Esc>"), vec![once(Command::Close)]);
        type_keys(&mut keys, &keymap, Context::Grid, "7");
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("<F5>"), None), Step::Unhandled);
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "j"), vec![once(Command::Move(Direction::Down))]);
    }

    #[test]
    fn a_digit_bound_in_the_context_is_no_count() {
        let keymap = keymap_with("[keymap.grid]\n\"1\" = \"focus queue\"\n");
        let mut keys = KeySequencer::new();
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "1"), vec![once(Command::Focus(Area::Queue))]);
        // Text input takes digits as text.
        assert_eq!(keys.feed(&keymap, Context::CommandLine, stroke("5"), None), Step::Unhandled);
    }

    #[test]
    fn leader_sequences() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke(","), None), Step::Pending);
        assert_eq!(keys.pending().map(|(context, typed)| (context, typed.len())), Some((Context::Grid, 1)));
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("x"), None), Step::Run(vec![once(Command::Stop)]));
        assert_eq!(keys.pending(), None);
        let keymap = keymap_with("[keymap]\nleader = \";\"\n");
        assert_eq!(type_keys(&mut keys, &keymap, Context::Album, ";x"), vec![once(Command::Stop)]);
    }

    #[test]
    fn an_incomplete_sequence_gives_way_to_the_next_key() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        // `g` waits for `g`, `t` or `T`; `j` is none of them, so `g` is dropped and `j` runs.
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "gj"), vec![once(Command::Move(Direction::Down))]);
        assert!(!keys.is_pending());
        // A pending sequence without a command of its own simply expires.
        type_keys(&mut keys, &keymap, Context::Grid, "<Space>");
        assert_eq!(keys.timeout(), Vec::new());
        assert!(!keys.is_pending());
    }

    #[test]
    fn a_bound_prefix_runs_on_timeout_or_on_the_next_key() {
        let keymap = keymap_with("[keymap.grid]\ng = \"top\"\n");
        let mut keys = KeySequencer::new();
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("g"), None), Step::Pending);
        assert!(keys.wants_timeout());
        assert_eq!(keys.timeout(), vec![once(Command::Top)]);
        // The next key that continues nothing runs the prefix, then counts on its own.
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "gj"),
            vec![once(Command::Top), once(Command::Move(Direction::Down))]
        );
        // The longer binding still wins when it is completed.
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "gt"), vec![once(Command::NextView)]);
        // The count goes to the prefix that runs.
        type_keys(&mut keys, &keymap, Context::Grid, "2g");
        assert_eq!(keys.timeout(), vec![Resolved { command: Command::Top, count: 2 }]);
    }

    #[test]
    fn a_change_of_context_starts_over() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        type_keys(&mut keys, &keymap, Context::Grid, "3g");
        assert!(keys.is_pending());
        assert_eq!(type_keys(&mut keys, &keymap, Context::Queue, "j"), vec![once(Command::Move(Direction::Down))]);
    }

    #[test]
    fn a_non_latin_layout_falls_back_to_the_latin_key() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        let cyrillic = KeyStroke::plain(Key::Char('о'));
        let latin = KeyStroke::plain(Key::Char('j'));
        assert_eq!(
            keys.feed(&keymap, Context::Grid, cyrillic, Some(latin)),
            Step::Run(vec![once(Command::Move(Direction::Down))])
        );
        assert_eq!(keys.feed(&keymap, Context::Grid, cyrillic, None), Step::Unhandled);
    }

    fn gpui_keystroke(key: &str, key_char: Option<&str>, modifiers: gpui::Modifiers) -> gpui::Keystroke {
        gpui::Keystroke { modifiers, key: key.into(), key_char: key_char.map(Into::into) }
    }

    #[test]
    fn gpui_keystrokes_become_core_strokes() {
        let none = gpui::Modifiers::default();
        let shift = gpui::Modifiers { shift: true, ..none };
        let control = gpui::Modifiers { control: true, ..none };
        assert_eq!(key_stroke(&gpui_keystroke("j", Some("j"), none)), Some(stroke("j")));
        assert_eq!(key_stroke(&gpui_keystroke("g", Some("G"), shift)), Some(stroke("G")));
        assert_eq!(key_stroke(&gpui_keystroke(";", Some(":"), shift)), Some(stroke(":")));
        assert_eq!(key_stroke(&gpui_keystroke("space", Some(" "), none)), Some(stroke("<Space>")));
        assert_eq!(key_stroke(&gpui_keystroke("d", None, control)), Some(stroke("<C-d>")));
        assert_eq!(key_stroke(&gpui_keystroke("right", None, shift)), Some(stroke("<S-Right>")));
        assert_eq!(key_stroke(&gpui_keystroke("enter", None, shift)), Some(stroke("<S-Enter>")));
        assert_eq!(key_stroke(&gpui_keystroke("escape", None, none)), Some(stroke("<Esc>")));
        assert_eq!(key_stroke(&gpui_keystroke("f5", None, none)), Some(stroke("<F5>")));
        let command = gpui::Modifiers { platform: true, ..none };
        assert_eq!(key_stroke(&gpui_keystroke("q", Some("q"), command)), Some(stroke("<D-q>")));
        assert_eq!(key_stroke(&gpui_keystroke("shift", None, shift)), None);
        // Option-s types ß on a Mac; with Alt held the key counts, not the character.
        let alt = gpui::Modifiers { alt: true, ..none };
        assert_eq!(key_stroke(&gpui_keystroke("s", Some("ß"), alt)), Some(stroke("<A-s>")));
    }

    #[test]
    fn the_latin_letter_under_a_cyrillic_one() {
        let none = gpui::Modifiers::default();
        let shift = gpui::Modifiers { shift: true, ..none };
        assert_eq!(alternate_stroke(&gpui_keystroke("j", Some("о"), none)), Some(stroke("j")));
        assert_eq!(alternate_stroke(&gpui_keystroke("g", Some("П"), shift)), Some(stroke("G")));
        assert_eq!(alternate_stroke(&gpui_keystroke("j", Some("j"), none)), None);
        assert_eq!(alternate_stroke(&gpui_keystroke(";", Some("ж"), none)), None);
    }
}
