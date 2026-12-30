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
//! - Outside text input, a key is read as the US key at its place ([`read`]): on a
//!   Russian layout the `j` key types `о`, the `[` key `х` and the `/` key a full stop,
//!   and they still do what `j`, `[` and `/` do. What a key types is tried after that.
//!   Text fields always get what was typed.
//! - On another keyboard layout without Latin letters, a key that means nothing as
//!   typed is tried as the Latin letter on the same key.

use honeyamp_core::command::{Command, Switch};
use honeyamp_core::keymap::{Context, KeyMatch, Keymap};
use honeyamp_core::keys::{Key, KeyStroke, KeyboardLayout, Modifiers};
use honeyamp_plugins::native::ActionStop;
use std::sync::{Arc, Weak};

/// GPUI passes WM_SYSKEYDOWN to Windows only if the app lets it propagate.
/// Defer Alt+F4 to key down, where we can tell a repeat from a fresh press.
pub(crate) fn native_close_key(key: &gpui::Keystroke) -> bool {
    windows_close_key(key, cfg!(windows))
}

fn windows_close_key(key: &gpui::Keystroke, windows: bool) -> bool {
    windows && key.key == "f4" && key.modifiers == (gpui::Modifiers { alt: true, ..Default::default() })
}

/// A repeat can arrive in a different window after the first one closes.
/// Run a matching binding only on a fresh press. Otherwise Windows sends
/// WM_CLOSE to the receiving window.
pub(crate) fn pass_native_close(event: &gpui::KeyDownEvent, cx: &mut gpui::App) -> bool {
    pass_close(event, cfg!(windows), || cx.stop_propagation())
}

fn pass_close(event: &gpui::KeyDownEvent, windows: bool, stop: impl FnOnce()) -> bool {
    if !windows_close_key(&event.keystroke, windows) {
        return false;
    }
    if event.is_held {
        stop();
    }
    true
}

/// A press can start in one view and end in another. Check repeats before
/// the new view can accept a confirmation or type into a search field.
#[derive(Default)]
pub(crate) struct ShortcutPress {
    down: Option<String>,
    enter_released: Option<std::time::Instant>,
}

impl gpui::Global for ShortcutPress {}

impl ShortcutPress {
    pub(crate) fn capture(&mut self, key: &str) {
        self.down = Some(key.to_owned());
    }

    /// A shortcut may hand focus straight to an editor. Stop its printable
    /// repeats before text input handles them. Arrows can keep moving.
    pub(crate) fn entering_field(&mut self, key: &gpui::Keystroke) {
        if key_stroke(key).is_some_and(|stroke| matches!(stroke.key, Key::Char(_) | Key::Space)) {
            self.capture(&key.key);
        }
    }

    fn is_down(&self, key: &str) -> bool {
        // Releasing Shift first can change the name of the key that opened
        // the command palette or shortcut help before its last repeat.
        self.down
            .as_deref()
            .is_some_and(|down| key.eq_ignore_ascii_case(down) || matches!((down, key), (":", ";") | ("?", "/")))
    }

    pub(crate) fn consume_repeat(&mut self, key: &str) -> bool {
        if self.is_down(key) {
            return true;
        }
        // Another key recovers from a lost release when a view goes away.
        if key != "enter" {
            *self = Self::default();
            return false;
        }
        self.capture(key);
        // X11 can split a synthetic release/press pair across event batches.
        cfg!(target_os = "linux")
            && self.enter_released.take().is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(20))
    }

    pub(crate) fn release(&mut self, key: &str) {
        if self.is_down(key) {
            self.down = None;
            if key == "enter" {
                self.enter_released = Some(std::time::Instant::now());
            }
        }
    }
}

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
    /// Whether a count was typed, including an explicit 1.
    pub count_specified: bool,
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
    sender: Option<Weak<ActionStop>>,
    pending: Vec<KeyStroke>,
    /// The readings of each pending physical key, for replay after a shorter binding.
    readings: Vec<(KeyStroke, Option<KeyStroke>)>,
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

    /// Call before routing a press, even if a dialog or a native shortcut may take it.
    /// A disconnected controller can leave half a binding behind. Never join that
    /// prefix or count to a key from the keyboard or a different plugin session.
    /// Return true if the window needs to dismiss its hint and cancel its timer.
    pub(crate) fn begin_key(&mut self, sender: Option<&Arc<ActionStop>>) -> bool {
        let next = sender.map(Arc::downgrade);
        match (&self.sender, &next) {
            (None, None) => return false,
            (Some(old), Some(new)) if old.ptr_eq(new) => return false,
            _ => {}
        }
        self.sender = next;
        let interrupted = self.is_pending();
        self.reset();
        interrupted
    }

    /// Let a system shortcut pass through an unrelated pending sequence.
    pub(crate) fn binds(&self, map: &Keymap, context: Context, key: KeyStroke) -> bool {
        map.lookup(context, &[key]) != KeyMatch::None
            || self.pending().is_some_and(|(active, prefix)| {
                active == context && map.lookup(context, &[prefix, &[key]].concat()) != KeyMatch::None
            })
    }

    /// Forgets what was typed.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.readings.clear();
        self.fallback = None;
        self.count = None;
    }

    /// Takes a keystroke typed in `context`. `alternate` is the same key read as a
    /// Latin letter, when the layout typed something else ([`alternate_stroke`]).
    pub fn feed(&mut self, keymap: &Keymap, context: Context, stroke: KeyStroke, alternate: Option<KeyStroke>) -> Step {
        self.feed_press(keymap, context, stroke, alternate).0
    }

    /// The second result tells the window to wait for release. Holding the last
    /// key of `,w` must not turn a waveform toggle into a series of backward seeks.
    pub(crate) fn feed_press(
        &mut self,
        keymap: &Keymap,
        context: Context,
        stroke: KeyStroke,
        alternate: Option<KeyStroke>,
    ) -> (Step, bool) {
        if self.context != Some(context) {
            self.reset();
            self.context = Some(context);
        }
        if stroke == KeyStroke::plain(Key::Escape) && self.is_pending() {
            self.reset();
            return (Step::Pending, false);
        }
        let mut run = Vec::new();
        let step = self.process(keymap, context, stroke, alternate, &mut run);
        let wait_for_release = matches!(step, Extended::Done { sequence: true })
            || !self.pending.is_empty()
            || run.iter().any(|resolved| {
                matches!(
                    resolved.command,
                    Command::CommandLine
                        | Command::NewPlaylist
                        | Command::Help(None)
                        | Command::Filter(_)
                        | Command::Search(_)
                        | Command::ToggleSearchPopup
                        | Command::CloseWindow
                        | Command::Quit
                )
            });
        let result = match step {
            Extended::None if run.is_empty() => Step::Unhandled,
            Extended::Waiting if run.is_empty() => Step::Pending,
            _ => Step::Run(run),
        };
        (result, wait_for_release)
    }

    fn process(
        &mut self,
        keymap: &Keymap,
        context: Context,
        stroke: KeyStroke,
        alternate: Option<KeyStroke>,
        run: &mut Vec<Resolved>,
    ) -> Extended {
        if self.pending.is_empty()
            && !context.is_text_input()
            && let Some(digit) = digit(stroke)
            && (digit != 0 || self.count.is_some())
            && keymap.lookup(context, &[stroke]) == KeyMatch::None
        {
            let count = self.count.unwrap_or(0).saturating_mul(10).saturating_add(digit);
            self.count = Some(count.min(MAX_COUNT));
            return Extended::Waiting;
        }

        for key in [Some(stroke), alternate].into_iter().flatten() {
            match self.extend(keymap, context, key, run) {
                Extended::None => continue,
                done @ Extended::Done { .. } => return done,
                Extended::Waiting => {
                    self.readings.push((stroke, alternate));
                    return Extended::Waiting;
                }
            }
        }
        self.flush_and_retry(keymap, context, stroke, alternate, run)
    }

    /// Call [`KeySequencer::timeout`] after [`SEQUENCE_TIMEOUT`] unless another key
    /// arrives. Only a keyboard prefix or count without a binding waits indefinitely.
    pub fn wants_timeout(&self) -> bool {
        self.fallback.is_some() || self.sender.is_some() && self.is_pending()
    }

    /// The timeout of a pending sequence ran out: runs the command bound to its
    /// start, if any, and forgets the rest.
    pub fn timeout(&mut self) -> Vec<Resolved> {
        if let Some(sender) = &self.sender
            && sender.upgrade().is_none_or(|owner| owner.cancelled())
        {
            self.reset();
            return Vec::new();
        }
        let resolved = self.fallback.take().map(|(command, _)| self.resolve(command));
        self.reset();
        resolved.into_iter().collect()
    }

    /// Whether keys or a count are waiting.
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty() || self.count.is_some()
    }

    /// A count alone still allows a key local to the view. Once a binding
    /// has started, its next key belongs to that binding.
    pub(crate) fn allows_local_key(&self, context: Context) -> bool {
        self.context != Some(context) || self.pending.is_empty()
    }

    /// The keys of a sequence typed so far, with the context they were typed in: what
    /// a which-key popup lists the continuations of.
    pub fn pending(&self) -> Option<(Context, &[KeyStroke])> {
        let context = self.context?;
        (!self.pending.is_empty()).then_some((context, self.pending.as_slice()))
    }

    fn resolve(&mut self, command: Command) -> Resolved {
        let count = self.count.take();
        Resolved { command, count: count.unwrap_or(1), count_specified: count.is_some() }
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
                self.readings.clear();
                self.fallback = None;
                let resolved = self.resolve(command);
                run.push(resolved);
                Extended::Done { sequence: keys.len() > 1 }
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
        alternate: Option<KeyStroke>,
        run: &mut Vec<Resolved>,
    ) -> Extended {
        if self.pending.is_empty() {
            // An unbound key also drops a count typed before it.
            self.count = None;
            return Extended::None;
        }
        self.pending.clear();
        let readings = std::mem::take(&mut self.readings);
        match self.fallback.take() {
            Some((command, length)) => {
                let resolved = self.resolve(command);
                run.push(resolved);
                for (key, alternate) in readings.into_iter().skip(length) {
                    self.process(keymap, context, key, alternate, run);
                }
            }
            None => {
                // An incomplete sequence is dropped, with its count.
                self.count = None;
            }
        }
        self.process(keymap, context, stroke, alternate, run)
    }
}

/// What adding a key to the pending ones did.
enum Extended {
    /// It continues no binding.
    None,
    /// It completed a binding, possibly after one or more prefix keys.
    Done { sequence: bool },
    /// It started or continued a longer binding.
    Waiting,
}

fn digit(stroke: KeyStroke) -> Option<u32> {
    match stroke {
        KeyStroke { modifiers: Modifiers::NONE, key: Key::Char(c) } => c.to_digit(10),
        _ => None,
    }
}

/// Commands that change a setting, open a menu or act on a selection once per press.
pub(crate) fn single_press_action(command: &Command) -> bool {
    matches!(
        command,
        Command::PlayPause
            | Command::ToggleMute
            | Command::Shuffle(None)
            | Command::Repeat(None)
            | Command::QueueRandomAlbum
            | Command::QueueClear
            | Command::ToggleFormatInfo
            | Command::TogglePanel(_)
            | Command::ToggleLyricsFullscreen
            | Command::ToggleFullscreen
            | Command::ToggleWaveform
            | Command::ToggleSpectrum
            | Command::ForceInstrumental
            | Command::LyricsVisual(None)
            | Command::LyricsSync(None)
            | Command::Instrumental(None)
            | Command::Power(None)
            | Command::FilterOrder(None)
            | Command::LyricsBars(Switch::Toggle)
            | Command::Network(Switch::Toggle)
            | Command::DataSaver(Switch::Toggle)
            | Command::MusicbrainzWarnings(Switch::Toggle)
            | Command::ArtistPictures(Switch::Toggle)
            | Command::LaunchAtLogin(Switch::Toggle)
            | Command::SelectionOrder
            | Command::TrackWave
            | Command::Like
            | Command::LikePlaying
            | Command::ContextMenu
            | Command::CopyFile
            | Command::Download
            | Command::CopyOriginal
            | Command::CopySelection
            | Command::OpenFolder
            | Command::Visual
            | Command::VisualRange
            | Command::QueueRemove
    )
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
/// Cyrillic layout for the `j` key).
pub fn alternate_stroke(keystroke: &gpui::Keystroke) -> Option<KeyStroke> {
    let held = &keystroke.modifiers;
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

/// The keyboard layout in use, as the platform names it.
pub fn layout(cx: &gpui::App) -> KeyboardLayout {
    let layout = cx.keyboard_layout();
    KeyboardLayout::identify(layout.id(), layout.name())
}

/// How the keymap reads a keystroke typed with `layout`: the stroke to look up, and
/// another to try when that one means nothing. `None` for a modifier key alone.
///
/// Outside text input (`text_input` false) the key counts by its place: the US key
/// there comes first ([`positional_stroke`]) and what it typed second. In text input
/// a character is text and is read as typed; only a shortcut with Control, Alt or
/// Command, which types nothing, is still read by its place.
pub fn read(
    keystroke: &gpui::Keystroke,
    layout: KeyboardLayout,
    text_input: bool,
) -> Option<(KeyStroke, Option<KeyStroke>)> {
    let typed = key_stroke(keystroke)?;
    let modifiers = typed.modifiers;
    if text_input && !(modifiers.ctrl || modifiers.alt || modifiers.cmd) {
        return Some((typed, None));
    }
    // Some backends report a lower-case letter and Shift separately.
    // Do not fall back to the unshifted command when the shortcut is unavailable.
    let held = &keystroke.modifiers;
    if held.shift
        && !(held.control || held.alt || held.platform)
        && let Some(letter) = typed_char(keystroke).map(|c| layout.us_key(c).unwrap_or(c))
        && letter.is_ascii_lowercase()
    {
        return Some((KeyStroke::new(Modifiers::NONE, Key::Char(letter.to_ascii_uppercase())), None));
    }
    match chord_symbol(typed, layout).or_else(|| positional_stroke(keystroke, layout, text_input)) {
        Some(positional) if positional != typed => Some((positional, Some(typed))),
        _ => Some((typed, alternate_stroke(keystroke))),
    }
}

/// Main-window fields keep modified tab and filter shortcuts. The popup
/// reserves the number keys for links from its selected result.
pub(crate) fn source_tab_key(map: &Keymap, context: Context, stroke: KeyStroke) -> Option<Command> {
    let mods = stroke.modifiers;
    if context != Context::Filter || !(mods.ctrl || mods.alt || mods.cmd) || !map.allows_fallback(context, stroke) {
        return None;
    }
    match map.lookup(Context::Global, &[stroke]) {
        KeyMatch::Command(cmd @ (Command::View(_) | Command::Filter(None))) => Some(cmd.clone()),
        _ => None,
    }
}

/// Quit remains available above setup and settings, even when a text field
/// owns focus. Plain characters still belong to navigation or text input.
pub(crate) fn modal_quit(map: &Keymap, stroke: KeyStroke, alternate: Option<KeyStroke>) -> bool {
    let mods = stroke.modifiers;
    if !(mods.ctrl || mods.cmd || mods.alt) {
        return false;
    }
    for key in std::iter::once(stroke).chain(alternate) {
        match map.lookup(Context::Grid, &[key]) {
            KeyMatch::None => continue,
            KeyMatch::Command(Command::Quit) | KeyMatch::CommandOrPending(Command::Quit) => return true,
            _ => return false,
        }
    }
    false
}

/// A shortcut over the number row may arrive as a symbol with Shift folded into
/// it. Keep the reported key as a second reading for explicit symbol bindings.
fn chord_symbol(stroke: KeyStroke, layout: KeyboardLayout) -> Option<KeyStroke> {
    let Key::Char(key) = stroke.key else { return None };
    let held = stroke.modifiers;
    if !(held.ctrl || held.alt || held.cmd) {
        return None;
    }
    if held.shift && (key == '+' || key == '=' && layout != KeyboardLayout::GermanPc) {
        return Some(KeyStroke::new(Modifiers { shift: false, ..held }, Key::Char('+')));
    }
    let us = layout.us_key(key).unwrap_or(key);
    let index = |row: &str| row.chars().position(|symbol| symbol == us);
    let (at, shift) = if layout == KeyboardLayout::GermanPc {
        (index("!\"§$%&/()=")?, true)
    } else if let Some(at) = index("!@#$%^&*()") {
        (at, true)
    } else if held.alt && !held.ctrl && !held.cmd {
        // US macOS Option, then Option-Shift, on the number row.
        index("¡™£¢∞§¶•ªº").map(|at| (at, false)).or_else(|| index("⁄€‹›ﬁﬂ‡°·‚").map(|at| (at, true)))?
    } else {
        return None;
    };
    let digit = "1234567890".as_bytes()[at] as char;
    Some(KeyStroke::new(Modifiers { shift: shift || held.shift, ..held }, Key::Char(digit)))
}

/// The keystroke read as the US key at the place of the key pressed, when that is
/// another key than the one typed: `[` for the key that types `х`, `{` for `Х`, `/`
/// for the full stop of the Russian PC layout.
///
/// A character the layout table knows comes first (it is right on every platform);
/// then the key GPUI reports, which on macOS under a layout without Latin letters is
/// already the US key at that place, and on Linux is for keys that type no ASCII.
fn positional_stroke(keystroke: &gpui::Keystroke, layout: KeyboardLayout, text_input: bool) -> Option<KeyStroke> {
    let held = &keystroke.modifiers;
    if held.control || held.alt || held.platform {
        // With these the key is read by its name. Only a name no US key has is moved:
        // an ASCII one may already be the US key (macOS reports Command shortcuts that
        // way), and moving it again would be wrong.
        let name = single_char(&keystroke.key)?;
        let us = if name.is_ascii() { None } else { layout.us_key(name) }?;
        let modifiers = Modifiers { ctrl: held.control, alt: held.alt, shift: held.shift, cmd: held.platform };
        return Some(KeyStroke::new(modifiers, Key::Char(us)));
    }
    if text_input {
        return None;
    }
    let typed = typed_char(keystroke)?;
    let us = layout.us_key(typed).or_else(|| {
        let reported = single_char(&keystroke.key).filter(char::is_ascii_graphic)?;
        if reported.eq_ignore_ascii_case(&typed) {
            return None;
        }
        // GPUI keeps Shift apart for letters only.
        Some(if held.shift { reported.to_ascii_uppercase() } else { reported })
    })?;
    Some(KeyStroke::new(Modifiers::NONE, Key::Char(us)))
}

/// The one character of `text`, if it has exactly one.
fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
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
        // GPUI on Linux uses XKB names and strips the keypad's KP_ prefix.
        "add" => Key::Char('+'),
        "subtract" => Key::Char('-'),
        "numerosign" => Key::Char('№'),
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
    use honeyamp_core::command::{Area, Direction, Panel, Vertical};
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
        Resolved { command, count: 1, count_specified: false }
    }

    fn keymap_with(bindings: &str) -> Keymap {
        Config::from_toml(bindings).expect("valid config").config.keymap
    }

    #[test]
    fn provider_fields_keep_numbered_tabs_and_leave_plain_digits_to_the_editor() {
        let map = keymap_with("[keymap]\ncommand-modifier = \"super\"\n");
        for context in [Context::Filter, Context::Search] {
            for number in 1..=7 {
                let key = stroke(&format!("<D-{number}>"));
                assert_eq!(
                    source_tab_key(&map, context, key),
                    (context == Context::Filter).then(|| Command::View(number.to_string()))
                );
            }
            assert_eq!(source_tab_key(&map, context, stroke("1")), None);
            assert_eq!(source_tab_key(&map, context, stroke("<D-Enter>")), None);
        }
    }

    #[test]
    fn filter_chord_switches_back_to_the_list_without_stealing_text() {
        let map = keymap_with("[keymap]\ncommand-modifier = \"super\"\n");
        assert_eq!(source_tab_key(&map, Context::Filter, stroke("<D-f>")), Some(Command::Filter(None)));
        assert_eq!(source_tab_key(&map, Context::Filter, stroke("/")), None);
        assert_eq!(source_tab_key(&map, Context::Search, stroke("<D-f>")), None);
        let map = keymap_with("[keymap]\ncommand-modifier = \"super\"\n[keymap.filter]\n\"<D-f>\" = \"\"\n");
        assert_eq!(source_tab_key(&map, Context::Filter, stroke("<D-f>")), None);
    }

    #[test]
    fn setup_and_settings_leave_the_quit_chord_available() {
        let map = keymap_with(
            "[keymap]\ncommand-modifier = \"super\"\n[keymap.global]\n\"<C-q>\" = \"quit\"\n\"q\" = \"quit\"\n",
        );
        assert!(modal_quit(&map, stroke("<D-q>"), None));
        assert!(modal_quit(&map, stroke("<C-q>"), None));
        assert!(!modal_quit(&map, stroke("q"), None));
        assert!(!modal_quit(&map, stroke("<Space>"), None));
        let remapped = keymap_with("[keymap]\ncommand-modifier = \"super\"\n[keymap.grid]\n\"<D-q>\" = \"pause\"\n");
        assert!(!modal_quit(&remapped, stroke("<D-q>"), None));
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
    fn only_a_fresh_press_can_continue_or_restart_a_sequence() {
        let map = keymap_with("[keymap.queue]\n\"qq\" = \"queue-remove\"\n");
        let mut keys = KeySequencer::new();
        for (context, first, last, command) in [
            (Context::Queue, "d", "d", Command::QueueRemove),
            (Context::Queue, "q", "q", Command::QueueRemove),
            (Context::Grid, ",", "w", Command::ToggleWaveform),
            (Context::Grid, "g", "g", Command::Top),
        ] {
            assert_eq!(keys.feed_press(&map, context, stroke(first), None), (Step::Pending, true));
            assert_eq!(keys.feed_press(&map, context, stroke(last), None), (Step::Run(vec![once(command)]), true));
        }
        // An unrelated j starts an ordinary, repeatable move. Counts work too.
        for first in ["d", "5"] {
            let (_, capture) = keys.feed_press(&map, Context::Queue, stroke(first), None);
            assert_eq!(capture, first == "d");
            let (step, capture) = keys.feed_press(&map, Context::Queue, stroke("j"), None);
            assert!(matches!(step, Step::Run(_)));
            assert!(!capture);
        }
    }

    #[test]
    fn a_held_close_shortcut_cannot_close_a_second_window() {
        let map = keymap_with(
            "[keymap.search]\n'<F9>' = 'close-window'\n[keymap.command-line]\n'<F9>' = 'close-window'\n'<F10>' = 'quit'\n",
        );
        let mut keys = KeySequencer::new();
        for (context, key, command) in [
            (Context::Search, "<F9>", Command::CloseWindow),
            (Context::CommandLine, "<F9>", Command::CloseWindow),
            (Context::CommandLine, "<F10>", Command::Quit),
        ] {
            assert_eq!(keys.feed_press(&map, context, stroke(key), None), (Step::Run(vec![once(command)]), true));
        }
    }

    #[test]
    fn a_space_leader_keeps_its_timeout_and_leaves_spaces_in_text_fields_alone() {
        let map = keymap_with("[keymap]\nleader = \"<Space>\"\n");
        let space = stroke("<Space>");
        for context in [Context::Grid, Context::Album, Context::Queue, Context::Lyrics, Context::LyricsFullscreen] {
            let mut keys = KeySequencer::new();
            assert_eq!(keys.feed_press(&map, context, space, None), (Step::Pending, true));
            assert_eq!(keys.timeout(), [once(Command::PlayPause)]);
            assert!(keys.timeout().is_empty());
            assert_eq!(type_keys(&mut keys, &map, context, "<Space>x"), [once(Command::Stop)]);
        }
        for context in [Context::Filter, Context::CommandLine, Context::Search] {
            let mut keys = KeySequencer::new();
            assert_eq!(keys.feed_press(&map, context, space, None), (Step::Unhandled, false));
        }
    }

    #[test]
    fn toggles_and_queue_additions_do_not_repeat_but_volume_seek_and_navigation_do() {
        let map = Keymap::default();
        for key in ["<Space>", "m", "s", "R", "r", "f", ",w", ",c"] {
            let actions = type_keys(&mut KeySequencer::new(), &map, Context::Grid, key);
            assert_eq!(actions.len(), 1);
            assert!(single_press_action(&actions[0].command), "{key}");
        }
        for key in ["j", "k", "w", "e", "+", "-", "]", "["] {
            let actions = type_keys(&mut KeySequencer::new(), &map, Context::Grid, key);
            assert_eq!(actions.len(), 1);
            assert!(!single_press_action(&actions[0].command), "{key}");
        }
    }

    #[test]
    fn counts_allow_playlist_rename_and_undo_but_sequences_keep_their_keys() {
        let map = keymap_with(
            "[keymap]\ncommand-modifier = \"super\"\n[keymap.global]\n\"q r\" = \"top\"\n\"q <C-z>\" = \"top\"\n\"q <D-z>\" = \"top\"\n",
        );
        for context in [Context::Grid, Context::Album] {
            for shortcut in ["r", "<C-z>", "<D-z>"] {
                let mut keys = KeySequencer::new();
                assert_eq!(keys.feed(&map, context, stroke("2"), None), Step::Pending);
                assert!(keys.allows_local_key(context));
                keys.reset();
                assert_eq!(type_keys(&mut keys, &map, context, "j"), [once(Command::Move(Direction::Down))]);
                type_keys(&mut keys, &map, context, "2q");
                assert!(!keys.allows_local_key(context));
                assert_eq!(
                    type_keys(&mut keys, &map, context, shortcut),
                    [Resolved { command: Command::Top, count: 2, count_specified: true }]
                );
            }
        }
    }

    #[test]
    fn seek_letters_take_counts_and_respect_custom_bindings() {
        use honeyamp_core::command::Change;
        let map = Keymap::default();
        let mut keys = KeySequencer::new();
        for (typed, millis) in [("3w", -10_000), ("3e", 10_000)] {
            assert_eq!(
                type_keys(&mut keys, &map, Context::Queue, typed),
                [Resolved { command: Command::Seek(Change::By(millis)), count: 3, count_specified: true }]
            );
        }
        assert_eq!(russian("ц", "ц", false), Some(Command::Seek(Change::By(-10_000))));
        assert_eq!(russian("у", "у", false), Some(Command::Seek(Change::By(10_000))));
        let custom = keymap_with("[keymap.global]\nw = \"stop\"\ne = \"\"\n");
        assert_eq!(type_keys(&mut keys, &custom, Context::Grid, "w"), [once(Command::Stop)]);
        assert!(type_keys(&mut keys, &custom, Context::Grid, "e").is_empty());
        assert_eq!(
            type_keys(&mut keys, &custom, Context::Grid, "<S-Right>"),
            [once(Command::Seek(Change::By(10_000)))]
        );
    }

    #[test]
    fn counts_go_with_the_command() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "5j"),
            vec![Resolved { command: Command::Move(Direction::Down), count: 5, count_specified: true }]
        );
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "10<C-d>"),
            vec![Resolved { command: Command::HalfPage(Vertical::Down), count: 10, count_specified: true }]
        );
        // The count is used up.
        assert_eq!(type_keys(&mut keys, &keymap, Context::Grid, "k"), vec![once(Command::Move(Direction::Up))]);
        // A count survives the keys of a sequence.
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "3gg"),
            vec![Resolved { command: Command::Top, count: 3, count_specified: true }]
        );
        // `0` alone is no count, and huge counts are capped.
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("0"), None), Step::Unhandled);
        let run = type_keys(&mut keys, &keymap, Context::Grid, "123456j");
        assert_eq!(run[0].count, MAX_COUNT);
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "1gt"),
            [Resolved { command: Command::NextView, count: 1, count_specified: true }]
        );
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
    fn track_links_leave_the_second_key_of_panel_shortcuts_alone() {
        let context = Context::LyricsFullscreen;
        for (leader, keymap) in [(",", Keymap::default()), (";", keymap_with("[keymap]\nleader = \";\"\n"))] {
            let mut keys = KeySequencer::new();
            for (key, panel) in [("l", Panel::Right), ("h", Panel::Left)] {
                assert!(keys.allows_local_key(context));
                assert_eq!(keys.feed(&keymap, context, stroke(leader), None), Step::Pending);
                assert!(!keys.allows_local_key(context));
                assert_eq!(type_keys(&mut keys, &keymap, context, key), [once(Command::TogglePanel(panel))]);
            }
        }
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
    fn only_the_same_input_session_can_finish_a_shortcut() {
        let map = Keymap::default();
        let mut keys = KeySequencer::new();
        let pad = Arc::new(ActionStop::default());
        let next = Arc::new(ActionStop::default());
        let press = |keys: &mut KeySequencer| keys.feed(&map, Context::Queue, stroke("d"), None);

        assert!(!keys.begin_key(None));
        assert_eq!(press(&mut keys), Step::Pending);
        assert!(!keys.wants_timeout());
        assert!(keys.begin_key(Some(&pad)));
        assert_eq!(press(&mut keys), Step::Pending);
        assert!(keys.wants_timeout());
        assert!(keys.begin_key(None));
        assert_eq!(press(&mut keys), Step::Pending);
        assert!(keys.begin_key(Some(&pad)));
        assert_eq!(press(&mut keys), Step::Pending);
        assert!(keys.begin_key(Some(&next)));
        assert_eq!(press(&mut keys), Step::Pending);
        assert!(!keys.begin_key(Some(&next)));
        assert_eq!(press(&mut keys), Step::Run(vec![once(Command::QueueRemove)]));
        assert!(!keys.wants_timeout());
    }

    #[test]
    fn interrupted_controller_prefixes_and_counts_expire() {
        let map = Keymap::default();
        let pad = Arc::new(ActionStop::default());
        let mut keys = KeySequencer::new();
        for key in ["g", "3"] {
            assert!(!keys.begin_key(Some(&pad)));
            assert_eq!(keys.feed(&map, Context::Grid, stroke(key), None), Step::Pending);
            assert!(keys.wants_timeout());
            assert!(keys.timeout().is_empty());
            assert!(!keys.is_pending());
            assert!(!keys.begin_key(None));
            assert_eq!(keys.feed(&map, Context::Grid, stroke(key), None), Step::Pending);
            assert!(!keys.wants_timeout());
            assert!(keys.begin_key(Some(&pad)));
            assert_eq!(type_keys(&mut keys, &map, Context::Grid, "j"), vec![once(Command::Move(Direction::Down))]);
        }
    }

    #[test]
    fn a_stopped_input_plugin_cannot_run_a_delayed_command() {
        let map = keymap_with("[keymap.grid]\ng = \"top\"\n");
        let mut keys = KeySequencer::new();
        let pad = Arc::new(ActionStop::default());
        keys.begin_key(Some(&pad));
        assert_eq!(keys.feed(&map, Context::Grid, stroke("g"), None), Step::Pending);
        assert_eq!(keys.timeout(), vec![once(Command::Top)]);
        assert_eq!(keys.feed(&map, Context::Grid, stroke("g"), None), Step::Pending);
        pad.cancel();
        assert!(keys.timeout().is_empty());
        assert!(!keys.is_pending());
        assert!(!keys.begin_key(None));
        assert_eq!(keys.feed(&map, Context::Grid, stroke("g"), None), Step::Pending);
        assert_eq!(keys.timeout(), vec![once(Command::Top)]);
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
        assert_eq!(keys.timeout(), vec![Resolved { command: Command::Top, count: 2, count_specified: true }]);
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

    #[test]
    fn a_failed_sequence_retries_counts_and_alternate_layout_readings() {
        let keymap = keymap_with("[keymap.grid]\ng = \"top\"\n\"g б x\" = \"stop\"");
        let mut keys = KeySequencer::new();
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("g"), None), Step::Pending);
        assert_eq!(keys.feed(&keymap, Context::Grid, stroke("б"), Some(stroke("j"))), Step::Pending);
        assert_eq!(
            keys.feed(&keymap, Context::Grid, stroke("я"), Some(stroke("k"))),
            Step::Run(vec![
                once(Command::Top),
                once(Command::Move(Direction::Down)),
                once(Command::Move(Direction::Up))
            ])
        );
        assert_eq!(
            type_keys(&mut keys, &keymap, Context::Grid, "g3gt"),
            [once(Command::Top), Resolved { command: Command::NextView, count: 3, count_specified: true }]
        );
    }

    fn gpui_keystroke(key: &str, key_char: Option<&str>, modifiers: gpui::Modifiers) -> gpui::Keystroke {
        gpui::Keystroke { modifiers, key: key.into(), key_char: key_char.map(Into::into) }
    }

    #[test]
    fn windows_close_passes_alt_f4_once_even_if_focus_changes() {
        let alt = gpui::Modifiers { alt: true, ..Default::default() };
        let keystroke = gpui_keystroke("f4", None, alt);
        assert_eq!(native_close_key(&keystroke), cfg!(windows));
        let mut event = gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false };
        for held in [false, true, true, false] {
            event.is_held = held;
            let mut stopped = false;
            assert!(pass_close(&event, true, || stopped = true));
            assert_eq!(stopped, held);
            assert!(!pass_close(&event, false, || panic!("another platform")));
        }
    }

    #[test]
    fn windows_close_leaves_other_shortcuts_to_the_keymap() {
        let alt = gpui::Modifiers { alt: true, ..Default::default() };
        for (key, modifiers) in [
            ("f4", gpui::Modifiers::default()),
            ("f4", gpui::Modifiers { shift: true, ..alt }),
            ("f4", gpui::Modifiers { control: true, ..alt }),
            ("f4", gpui::Modifiers { platform: true, ..alt }),
            ("f4", gpui::Modifiers { function: true, ..alt }),
            ("f5", alt),
            ("w", alt),
            ("w", gpui::Modifiers { control: true, ..Default::default() }),
        ] {
            let keystroke = gpui_keystroke(key, None, modifiers);
            let event = gpui::KeyDownEvent { keystroke, is_held: true, prefer_character_input: false };
            assert!(!pass_close(&event, true, || panic!("consumed {event:?}")));
        }
    }

    #[test]
    fn windows_close_respects_the_focused_keymap_and_its_sequences() {
        let close = stroke("<A-F4>");
        let mut keys = KeySequencer::new();
        let defaults = Keymap::default();
        for context in Context::ALL {
            assert!(!keys.binds(&defaults, context, close));
        }
        let map = keymap_with(
            "[keymap.global]\n'<A-F4>' = 'pause'\n[keymap.search]\n'<F9>' = 'quit'\n'<F9> <A-F4>' = 'close-window'",
        );
        assert!(keys.binds(&map, Context::Grid, close));
        assert_eq!(keys.feed(&map, Context::Grid, close, None), Step::Run(vec![once(Command::Pause)]));
        assert!(!keys.binds(&map, Context::Search, close));
        assert_eq!(keys.feed(&map, Context::Search, stroke("<F9>"), None), Step::Pending);
        assert!(!keys.binds(&map, Context::CommandLine, close));
        assert!(keys.binds(&map, Context::Search, close));
        assert_eq!(keys.feed(&map, Context::Search, close, None), Step::Run(vec![once(Command::CloseWindow)]));
        let unrelated = keymap_with("[keymap.global]\n'<F9>' = 'quit'\n'<F9> q' = 'close-window'");
        assert_eq!(keys.feed(&unrelated, Context::Grid, stroke("<F9>"), None), Step::Pending);
        assert!(!keys.binds(&unrelated, Context::Grid, close));
    }

    #[test]
    fn a_key_that_focused_an_editor_only_types_after_release() {
        for key in ["r", "n", "/", "h", "р", "space"] {
            let mut press = ShortcutPress::default();
            press.entering_field(&gpui_keystroke(key, None, Default::default()));
            assert!(press.consume_repeat(key), "{key}");
            assert!(press.consume_repeat(key), "{key}");
            press.release(key);
            assert!(!press.consume_repeat(key), "{key}");
        }
        let mut press = ShortcutPress::default();
        press.entering_field(&gpui_keystroke("down", None, Default::default()));
        assert!(!press.consume_repeat("down"));
    }

    #[test]
    fn a_single_key_bound_to_new_playlist_does_not_type_into_the_name() {
        let map = keymap_with("[keymap.grid]\n\"b\" = \"new-playlist\"\n");
        let (step, capture) = KeySequencer::new().feed_press(&map, Context::Grid, stroke("b"), None);
        assert_eq!(step, Step::Run(vec![once(Command::NewPlaylist)]));
        assert!(capture);
    }

    #[test]
    fn releasing_shift_first_does_not_type_punctuation_into_the_new_field() {
        let map = Keymap::default();
        for (key, unshifted) in [(":", ";"), ("?", "/"), ("/", "/")] {
            let (_, capture) = KeySequencer::new().feed_press(&map, Context::Grid, stroke(key), None);
            assert!(capture);
            let mut press = ShortcutPress::default();
            press.capture(key);
            assert!(press.consume_repeat(unshifted));
            press.release(unshifted);
            assert!(!press.consume_repeat(key));
        }
    }

    #[test]
    fn search_does_not_type_the_last_key_of_its_own_shortcut() {
        let mut press = ShortcutPress::default();
        press.capture("f");
        press.release(",");
        assert!(press.consume_repeat("f"));
        press.release("f");
        assert!(!press.consume_repeat("f"));
        assert!(!press.consume_repeat("f"));
        press.capture("f");
        assert!(!press.consume_repeat("a"));
        assert!(!press.consume_repeat("f"));
    }

    #[test]
    fn typing_a_new_query_recovers_after_a_lost_enter_release() {
        let mut enter = ShortcutPress::default();
        assert!(!enter.consume_repeat("enter"));
        assert!(enter.consume_repeat("enter"));
        assert!(!enter.consume_repeat("a"));
        assert!(!enter.consume_repeat("enter"));
        enter.release("enter");
        enter.enter_released = Some(std::time::Instant::now() - std::time::Duration::from_millis(50));
        assert!(!enter.consume_repeat("enter"));
        assert!(enter.consume_repeat("enter"));
    }

    #[test]
    fn shifted_letter_commands_preserve_shift_when_the_backend_reports_lowercase() {
        let shift = gpui::Modifiers { shift: true, ..Default::default() };
        for (c, layout) in [("l", KeyboardLayout::Other), ("д", KeyboardLayout::RussianPc)] {
            let key = gpui_keystroke(c, Some(c), shift);
            assert_eq!(read(&key, layout, false), Some((stroke("L"), None)));
            assert_eq!(read(&key, layout, true), Some((stroke(c), None)));
        }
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

    #[test]
    fn modified_digits_are_read_by_position_with_the_reported_symbol_as_an_alternative() {
        let control = gpui::Modifiers { control: true, ..Default::default() };
        let alt = gpui::Modifiers { alt: true, ..Default::default() };
        for (layout, modifiers, key, expected) in [
            (KeyboardLayout::Other, control, "!", "<C-S-1>"),
            (KeyboardLayout::Other, control, "#", "<C-S-3>"),
            (KeyboardLayout::Other, control, "&", "<C-S-7>"),
            (KeyboardLayout::GermanPc, control, "&", "<C-S-6>"),
            (KeyboardLayout::GermanPc, control, "/", "<C-S-7>"),
            (KeyboardLayout::GermanPc, alt, "(", "<A-S-8>"),
            (KeyboardLayout::Other, alt, "(", "<A-S-9>"),
            (KeyboardLayout::Other, alt, "™", "<A-2>"),
            (KeyboardLayout::Other, alt, "‹", "<A-S-3>"),
            (KeyboardLayout::RussianPc, control, "\"", "<C-S-2>"),
            (KeyboardLayout::RussianPc, control, "№", "<C-S-3>"),
            (KeyboardLayout::RussianPc, control, ";", "<C-S-4>"),
            (KeyboardLayout::RussianPc, control, ":", "<C-S-6>"),
            (KeyboardLayout::RussianPc, control, "?", "<C-S-7>"),
        ] {
            let event = gpui_keystroke(key, None, modifiers);
            assert_eq!(read(&event, layout, true), Some((stroke(expected), key_stroke(&event))), "{key}");
        }
        let ctrl_shift = gpui::Modifiers { shift: true, ..control };
        assert_eq!(
            read(&gpui_keystroke("=", None, ctrl_shift), KeyboardLayout::Other, false).unwrap().0,
            stroke("<C-+>")
        );
        let text = gpui_keystroke("№", Some("№"), gpui::Modifiers { shift: true, ..Default::default() });
        assert_eq!(read(&text, KeyboardLayout::RussianPc, true), Some((stroke("№"), None)));
    }

    #[test]
    fn linux_numero_sign_preserves_text_and_resolves_the_shifted_digit() {
        let shift = gpui::Modifiers { shift: true, ..Default::default() };
        let text = gpui_keystroke("numerosign", Some("№"), shift);
        assert_eq!(read(&text, KeyboardLayout::RussianPc, true), Some((stroke("№"), None)));
        for held_shift in [true, false] {
            let modifiers = gpui::Modifiers { control: true, shift: held_shift, ..Default::default() };
            let key = gpui_keystroke("numerosign", Some("№"), modifiers);
            assert_eq!(read(&key, KeyboardLayout::RussianPc, true).unwrap().0, stroke("<C-S-3>"));
        }
    }

    #[test]
    fn linux_keypad_operators_preserve_text_and_match_zoom_shortcuts() {
        let control = gpui::Modifiers { control: true, ..Default::default() };
        let alt = gpui::Modifiers { alt: true, ..Default::default() };
        for (name, symbol, ctrl_key, alt_key) in [("add", "+", "<C-+>", "<A-+>"), ("subtract", "-", "<C-->", "<A-->")] {
            let text = gpui_keystroke(name, Some(symbol), Default::default());
            assert_eq!(read(&text, KeyboardLayout::Other, true), Some((stroke(symbol), None)));
            for (modifiers, expected) in [(control, ctrl_key), (alt, alt_key)] {
                let key = gpui_keystroke(name, Some(symbol), modifiers);
                assert_eq!(read(&key, KeyboardLayout::Other, false), Some((stroke(expected), None)));
            }
        }
    }

    /// What a key typed on the Russian PC layout runs in the grid, from the keystroke
    /// GPUI reports for it.
    fn russian(key: &str, typed: &str, shift: bool) -> Option<Command> {
        let modifiers = gpui::Modifiers { shift, ..gpui::Modifiers::default() };
        let (stroke, alternate) =
            read(&gpui_keystroke(key, Some(typed), modifiers), KeyboardLayout::RussianPc, false).expect("a key");
        match KeySequencer::new().feed(&Keymap::default(), Context::Grid, stroke, alternate) {
            Step::Run(mut run) => Some(run.remove(0).command),
            _ => None,
        }
    }

    #[test]
    fn russian_punctuation_keys_do_what_their_us_keys_do() {
        use honeyamp_core::command::Change;
        // The key GPUI reports differs by platform: the character itself, or the US key
        // at its place. Both are read the same.
        for key in ["х", "["] {
            assert_eq!(russian(key, "х", false), Some(Command::Previous), "{key}");
        }
        assert_eq!(russian("ъ", "ъ", false), Some(Command::Next));
        for key in ["Х", "{"] {
            assert_eq!(russian(key, "Х", false), Some(Command::PreviousAlbum), "{key}");
        }
        assert_eq!(russian("Ъ", "Ъ", false), Some(Command::NextAlbum));
        assert_eq!(russian("Ж", "Ж", false), Some(Command::CommandLine));
        // The full stop of the Russian layout is on the US slash key, the comma on `?`.
        for key in [".", "/"] {
            assert_eq!(russian(key, ".", false), Some(Command::Filter(None)), "{key}");
        }
        for key in [",", "?"] {
            assert_eq!(russian(key, ",", false), Some(Command::Help(None)), "{key}");
        }
        // Letters stay what they were; `!` and `+` are where they are on a US keyboard.
        assert_eq!(russian("j", "о", false), Some(Command::Move(Direction::Down)));
        assert_eq!(russian("g", "П", true), Some(Command::Bottom));
        assert_eq!(russian("+", "+", false), Some(Command::Volume(Change::By(5))));
        assert_eq!(russian("!", "!", false), Some(Command::TagNotes));
    }

    #[test]
    fn russian_keys_continue_sequences_and_the_leader() {
        let keymap = Keymap::default();
        let none = gpui::Modifiers::default();
        let mut keys = KeySequencer::new();
        // `б` is the comma key: the leader, then `x` (`ч`) stops.
        for (key, typed) in [("б", "б"), ("x", "ч")] {
            let (read_as, alternate) =
                read(&gpui_keystroke(key, Some(typed), none), KeyboardLayout::RussianPc, false).expect("a key");
            let step = keys.feed(&keymap, Context::Grid, read_as, alternate);
            if typed == "б" {
                assert_eq!(step, Step::Pending);
                // The which-key panel lists what follows the leader, not `б`.
                assert_eq!(keys.pending().map(|(_, typed)| typed.to_vec()), Some(vec![stroke(",")]));
            } else {
                assert_eq!(step, Step::Run(vec![once(Command::Stop)]));
            }
        }
        // `ю` is the full stop key.
        let (read_as, _) = read(&gpui_keystroke("ю", Some("ю"), none), KeyboardLayout::RussianPc, false).unwrap();
        assert_eq!(read_as, stroke("."));
    }

    #[test]
    fn text_input_gets_what_was_typed() {
        let none = gpui::Modifiers::default();
        for (key, typed) in [("х", "х"), ("[", "х"), (".", "."), ("j", "о"), (",", ",")] {
            let (read_as, alternate) =
                read(&gpui_keystroke(key, Some(typed), none), KeyboardLayout::RussianPc, true).expect("a key");
            let typed = typed.chars().next().unwrap();
            assert_eq!(read_as, KeyStroke::plain(Key::Char(typed)), "{key} {typed}");
            assert_eq!(alternate, None);
        }
        // A shortcut types nothing: it is read by its place there too.
        let command = gpui::Modifiers { platform: true, ..none };
        let (read_as, _) = read(&gpui_keystroke("б", None, command), KeyboardLayout::RussianPc, true).unwrap();
        assert_eq!(read_as, stroke("<D-,>"));
    }

    #[test]
    fn other_layouts_keep_their_punctuation() {
        let none = gpui::Modifiers::default();
        let read_us = |key: &str, typed: &str| {
            read(&gpui_keystroke(key, Some(typed), none), KeyboardLayout::Other, false).expect("a key").0
        };
        assert_eq!(read_us(".", "."), stroke("."));
        assert_eq!(read_us(":", ":"), stroke(":"));
        assert_eq!(read_us("j", "j"), stroke("j"));
        // A Cyrillic letter can only be a Russian key, whatever layout is reported.
        assert_eq!(read_us("х", "х"), stroke("["));
        // With Command, an ASCII name is left alone: macOS may have moved it already.
        let command = gpui::Modifiers { platform: true, ..none };
        let (read_as, _) = read(&gpui_keystroke(".", None, command), KeyboardLayout::RussianPc, false).unwrap();
        assert_eq!(read_as, stroke("<D-.>"));
    }
}
