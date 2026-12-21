//! Key notation in the style of vim: `j`, `gg`, `G`, `<C-f>`, `<S-Enter>`, `<leader>f`.
//!
//! A key sequence is written as a run of keys. A key is either one printable character
//! or a name in angle brackets with optional modifiers: `<C-…>` Control, `<S-…>` Shift,
//! `<A-…>` or `<M-…>` Alt (Option on macOS). In the window keymap `<D-…>` uses Command
//! on macOS or the configured app modifier on a PC. Global hotkeys use the physical
//! Command or Super key for `<D-…>`. Spaces between keys are ignored, so `g g` and `gg`
//! are the same sequence. Write `<Space>` for the space bar and `<lt>` for `<`.
//!
//! An upper-case letter means Shift and the letter: `G` and `<S-g>` are the same key. With
//! other modifiers the case of a letter does not matter, as in vim: `<C-F>` is `<C-f>`;
//! write `<C-S-f>` for Control and Shift.
//!
//! `<leader>` stands for the configurable leader key; [`KeyToken`] keeps it apart until
//! [`resolve`](KeyTokens::resolve) replaces it.
//!
//! A [`KeyStroke`] is a set of [`Modifiers`] plus a key whose [`name`](KeyStroke::key_name)
//! follows the usual conventions of GUI toolkits (`a`, `space`, `enter`, `pageup`, `f5`),
//! so it maps one to one onto the keystrokes of the UI layer.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

/// The modifier keys held with a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Modifiers {
    /// Control.
    pub ctrl: bool,
    /// Alt, also called Option on macOS and Meta in vim.
    pub alt: bool,
    /// Shift.
    pub shift: bool,
    /// Command on macOS, Super on Linux.
    pub cmd: bool,
}

impl Modifiers {
    /// No modifier held.
    pub const NONE: Modifiers = Modifiers { ctrl: false, alt: false, shift: false, cmd: false };

    /// Whether any modifier is held.
    pub fn any(self) -> bool {
        self.ctrl || self.alt || self.shift || self.cmd
    }
}

/// A key without its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    /// A printable character. Letters are always lower case; Shift is a modifier.
    Char(char),
    /// The space bar.
    Space,
    /// Enter (Return).
    Enter,
    /// Escape.
    Escape,
    /// Tab.
    Tab,
    /// Backspace.
    Backspace,
    /// Forward delete.
    Delete,
    /// Insert.
    Insert,
    /// Arrow up.
    Up,
    /// Arrow down.
    Down,
    /// Arrow left.
    Left,
    /// Arrow right.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// A function key, `F1` to `F24`.
    F(u8),
}

/// Named keys: the vim-style names accepted in angle brackets (lower case) and the key.
const NAMED_KEYS: &[(&str, Key)] = &[
    ("space", Key::Space),
    ("cr", Key::Enter),
    ("enter", Key::Enter),
    ("return", Key::Enter),
    ("esc", Key::Escape),
    ("escape", Key::Escape),
    ("tab", Key::Tab),
    ("bs", Key::Backspace),
    ("backspace", Key::Backspace),
    ("del", Key::Delete),
    ("delete", Key::Delete),
    ("ins", Key::Insert),
    ("insert", Key::Insert),
    ("up", Key::Up),
    ("down", Key::Down),
    ("left", Key::Left),
    ("right", Key::Right),
    ("home", Key::Home),
    ("end", Key::End),
    ("pageup", Key::PageUp),
    ("pagedown", Key::PageDown),
    ("lt", Key::Char('<')),
    ("bar", Key::Char('|')),
    ("bslash", Key::Char('\\')),
];

impl Key {
    /// The name in the notation of this module, without brackets: `Space`, `PageUp`, `F5`.
    /// `None` for characters that are written as themselves.
    fn notation_name(self) -> Option<Cow<'static, str>> {
        let name = match self {
            Key::Char('<') => "lt",
            Key::Char('|') => "Bar",
            Key::Char('\\') => "Bslash",
            Key::Char(_) => return None,
            Key::Space => "Space",
            Key::Enter => "Enter",
            Key::Escape => "Esc",
            Key::Tab => "Tab",
            Key::Backspace => "BS",
            Key::Delete => "Del",
            Key::Insert => "Insert",
            Key::Up => "Up",
            Key::Down => "Down",
            Key::Left => "Left",
            Key::Right => "Right",
            Key::Home => "Home",
            Key::End => "End",
            Key::PageUp => "PageUp",
            Key::PageDown => "PageDown",
            Key::F(n) => return Some(Cow::Owned(format!("F{n}"))),
        };
        Some(Cow::Borrowed(name))
    }
}

/// One key pressed with its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyStroke {
    /// The modifiers held.
    pub modifiers: Modifiers,
    /// The key.
    pub key: Key,
}

impl KeyStroke {
    /// A key without modifiers. An upper-case letter becomes Shift and the letter.
    pub fn plain(key: Key) -> KeyStroke {
        KeyStroke::new(Modifiers::NONE, key)
    }

    /// A key with modifiers. An upper-case letter becomes Shift and the letter.
    pub fn new(mut modifiers: Modifiers, key: Key) -> KeyStroke {
        let key = match key {
            Key::Char(c) if c.is_uppercase() => {
                modifiers.shift = true;
                Key::Char(lower(c))
            }
            other => other,
        };
        KeyStroke { modifiers, key }
    }

    /// The key's name as GUI toolkits spell it: the character itself (`a`, `/`), or one
    /// of `space`, `enter`, `escape`, `tab`, `backspace`, `delete`, `insert`, `up`,
    /// `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`, `f1` … `f24`.
    pub fn key_name(&self) -> Cow<'static, str> {
        let name = match self.key {
            Key::Char(c) => return Cow::Owned(c.to_string()),
            Key::Space => "space",
            Key::Enter => "enter",
            Key::Escape => "escape",
            Key::Tab => "tab",
            Key::Backspace => "backspace",
            Key::Delete => "delete",
            Key::Insert => "insert",
            Key::Up => "up",
            Key::Down => "down",
            Key::Left => "left",
            Key::Right => "right",
            Key::Home => "home",
            Key::End => "end",
            Key::PageUp => "pageup",
            Key::PageDown => "pagedown",
            Key::F(n) => return Cow::Owned(format!("f{n}")),
        };
        Cow::Borrowed(name)
    }
}

fn lower(c: char) -> char {
    let mut lowered = c.to_lowercase();
    match (lowered.next(), lowered.next()) {
        (Some(single), None) => single,
        // A letter whose lower case is several characters keeps its own form.
        _ => c,
    }
}

impl fmt::Display for KeyStroke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Modifiers { ctrl, alt, shift, cmd } = self.modifiers;
        if let Key::Char(c) = self.key
            && !ctrl
            && !alt
            && !cmd
            && self.key.notation_name().is_none()
        {
            let upper = c.to_uppercase().collect::<String>();
            let has_case = upper != c.to_string();
            match (shift, has_case) {
                (false, _) => return write!(f, "{c}"),
                (true, true) => return f.write_str(&upper),
                (true, false) => {}
            }
        }
        f.write_str("<")?;
        for (held, prefix) in [(ctrl, "C-"), (alt, "A-"), (shift, "S-"), (cmd, "D-")] {
            if held {
                f.write_str(prefix)?;
            }
        }
        match self.key.notation_name() {
            Some(name) => f.write_str(&name)?,
            None => write!(f, "{}", self.key_name())?,
        }
        f.write_str(">")
    }
}

/// One element of a written key sequence: a key, or the leader placeholder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyToken {
    /// A key with its modifiers.
    Stroke(KeyStroke),
    /// `<leader>`, replaced by the configured leader key.
    Leader,
}

/// A written key sequence that may still contain `<leader>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyTokens(pub Vec<KeyToken>);

impl KeyTokens {
    /// Replaces every `<leader>` with `leader`.
    pub fn resolve(&self, leader: KeyStroke) -> KeySequence {
        KeySequence(
            self.0
                .iter()
                .map(|token| match token {
                    KeyToken::Stroke(stroke) => *stroke,
                    KeyToken::Leader => leader,
                })
                .collect(),
        )
    }
}

/// A key sequence that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// Nothing but spaces.
    #[error("empty key sequence")]
    Empty,
    /// A `<` without its `>`.
    #[error("`<` without a closing `>` in {0:?}; write `<lt>` for the `<` key")]
    Unclosed(String),
    /// A name in angle brackets that is not a key.
    #[error("unknown key name `<{0}>`")]
    UnknownKey(String),
    /// A modifier prefix that is not one of `C-`, `S-`, `A-`, `M-`, `D-`.
    #[error(
        "unknown modifier `{0}-`; use C- (Control), S- (Shift), A- or M- (Alt), or D- (the app modifier in the keymap, Command/Super in hotkeys)"
    )]
    UnknownModifier(String),
    /// `<leader>` with modifiers, such as `<C-leader>`.
    #[error("`<leader>` cannot take modifiers")]
    LeaderWithModifiers,
    /// `<leader>` where a single concrete key is needed, such as the leader itself.
    #[error("`<leader>` is not allowed here")]
    LeaderNotAllowed,
    /// More than one key where exactly one is needed.
    #[error("expected a single key, found {0:?}")]
    NotSingle(String),
}

impl FromStr for KeyTokens {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<KeyTokens, KeyError> {
        let mut tokens = Vec::new();
        let mut chars = text.char_indices();
        while let Some((start, c)) = chars.next() {
            if c.is_whitespace() {
                continue;
            }
            if c != '<' {
                tokens.push(KeyToken::Stroke(KeyStroke::plain(Key::Char(c))));
                continue;
            }
            let rest = &text[start + 1..];
            // The name is never empty, and `>` may itself be the key, as in `<C->>`.
            let end = rest
                .char_indices()
                .skip(1)
                .find(|&(i, c)| c == '>' && !(rest[..i].ends_with('-') && rest[i + 1..].starts_with('>')))
                .map(|(i, _)| i)
                .ok_or_else(|| KeyError::Unclosed(text.to_string()))?;
            tokens.push(parse_bracketed(&rest[..end])?);
            // Skip the characters consumed, including the closing `>`.
            let consumed = rest[..=end].chars().count();
            for _ in 0..consumed {
                chars.next();
            }
        }
        if tokens.is_empty() {
            return Err(KeyError::Empty);
        }
        Ok(KeyTokens(tokens))
    }
}

/// Parses the inside of `<…>`.
fn parse_bracketed(inner: &str) -> Result<KeyToken, KeyError> {
    let mut modifiers = Modifiers::NONE;
    let mut rest = inner;
    // A modifier is one letter and a dash, followed by at least one more character.
    while let Some((prefix, after)) = rest.split_once('-')
        && !after.is_empty()
        && prefix.chars().count() == 1
    {
        match prefix.to_ascii_lowercase().as_str() {
            "c" => modifiers.ctrl = true,
            "s" => modifiers.shift = true,
            "a" | "m" => modifiers.alt = true,
            "d" => modifiers.cmd = true,
            _ => return Err(KeyError::UnknownModifier(prefix.to_string())),
        }
        rest = after;
    }
    let lower_name = rest.to_lowercase();
    if lower_name == "leader" {
        return if modifiers.any() { Err(KeyError::LeaderWithModifiers) } else { Ok(KeyToken::Leader) };
    }
    let mut chars = rest.chars();
    let key = match (chars.next(), chars.next()) {
        (Some(c), None) => {
            if modifiers.any() {
                // With modifiers the case of a letter does not matter; Shift is explicit.
                return Ok(KeyToken::Stroke(KeyStroke { modifiers, key: Key::Char(lower(c)) }));
            }
            Key::Char(c)
        }
        _ => named_key(&lower_name).ok_or_else(|| KeyError::UnknownKey(inner.to_string()))?,
    };
    Ok(KeyToken::Stroke(KeyStroke::new(modifiers, key)))
}

fn named_key(lower_name: &str) -> Option<Key> {
    if let Some(&(_, key)) = NAMED_KEYS.iter().find(|(name, _)| *name == lower_name) {
        return Some(key);
    }
    let number: u8 = lower_name.strip_prefix('f')?.parse().ok()?;
    (1..=24).contains(&number).then_some(Key::F(number))
}

impl FromStr for KeyStroke {
    type Err = KeyError;

    /// Parses exactly one key, without `<leader>`.
    fn from_str(text: &str) -> Result<KeyStroke, KeyError> {
        let tokens: KeyTokens = text.parse()?;
        match tokens.0.as_slice() {
            [KeyToken::Stroke(stroke)] => Ok(*stroke),
            [KeyToken::Leader] => Err(KeyError::LeaderNotAllowed),
            _ => Err(KeyError::NotSingle(text.to_string())),
        }
    }
}

/// A sequence of keys pressed one after another, as bound in the keymap.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeySequence(pub Vec<KeyStroke>);

impl KeySequence {
    /// The keys in order.
    pub fn strokes(&self) -> &[KeyStroke] {
        &self.0
    }
}

impl std::borrow::Borrow<[KeyStroke]> for KeySequence {
    fn borrow(&self) -> &[KeyStroke] {
        &self.0
    }
}

impl fmt::Display for KeySequence {
    /// Writes the notation of this module, keys separated by spaces: `g g`, `<Space> f`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, stroke) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{stroke}")?;
        }
        Ok(())
    }
}

/// The keyboard layout keys are typed with, as far as reading bindings goes.
///
/// Bindings name keys by what they type on a US keyboard, and vim habits are about
/// where keys are, not what they type: on a Russian layout the `[` key types `х` and
/// the `/` key a full stop, and both should still do what `[` and `/` do.
/// [`KeyboardLayout::us_key`] reads a typed character back as the US key at the same
/// place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardLayout {
    /// The US layout, a layout with the same punctuation, or one not known here.
    #[default]
    Other,
    /// Standard German number row on Windows and Linux.
    GermanPc,
    /// Russian as on Windows and Linux, and "Russian – PC" on macOS.
    RussianPc,
    /// The macOS "Russian" layout.
    RussianMac,
}

impl KeyboardLayout {
    /// The layout a platform names: by its identifier (`com.apple.keylayout.RussianWin`
    /// on macOS, `00000419` on Windows) or its name (`Russian` on Linux).
    pub fn identify(id: &str, name: &str) -> KeyboardLayout {
        match id {
            "00000407" => KeyboardLayout::GermanPc,
            "com.apple.keylayout.RussianWin" | "00000419" => KeyboardLayout::RussianPc,
            "com.apple.keylayout.Russian" => KeyboardLayout::RussianMac,
            // macOS names its layouts in the user's language: only the identifier counts.
            _ if id.starts_with("com.apple.") => KeyboardLayout::Other,
            // Linux gives the XKB name of the layout as both.
            _ => match name {
                "German" => KeyboardLayout::GermanPc,
                "Russian" => KeyboardLayout::RussianPc,
                "Russian (Macintosh)" => KeyboardLayout::RussianMac,
                _ => KeyboardLayout::Other,
            },
        }
    }

    /// The US key at the place of the key that typed `c` on this layout, Shift included
    /// (`{` for `Х`), when that is another character.
    ///
    /// A Cyrillic letter (or `ё`, `№`) can only come from a Russian layout, so it is read
    /// back whatever layout is reported; a character the US layout types too (`.`, `"`,
    /// `:`) is moved only on a layout known to put it elsewhere, since elsewhere it means
    /// itself.
    pub fn us_key(self, c: char) -> Option<char> {
        let russian = match self {
            KeyboardLayout::RussianPc => honeyamp_search::RussianLayout::Pc,
            KeyboardLayout::RussianMac => honeyamp_search::RussianLayout::Mac,
            KeyboardLayout::Other | KeyboardLayout::GermanPc if !c.is_ascii() => honeyamp_search::RussianLayout::Pc,
            KeyboardLayout::Other | KeyboardLayout::GermanPc => return None,
        };
        honeyamp_search::us_key(c, russian).filter(|us| *us != c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_characters_read_as_the_us_keys_at_their_place() {
        let pc = KeyboardLayout::RussianPc;
        for (typed, us) in [
            ('х', '['),
            ('ъ', ']'),
            ('Х', '{'),
            ('Ъ', '}'),
            ('Ж', ':'),
            ('ж', ';'),
            ('э', '\''),
            ('Э', '"'),
            ('б', ','),
            ('ю', '.'),
            ('Б', '<'),
            ('Ю', '>'),
            ('ё', '`'),
            ('.', '/'),
            (',', '?'),
            ('"', '@'),
            ('№', '#'),
            (';', '$'),
            (':', '^'),
            ('?', '&'),
            ('о', 'j'),
            ('П', 'G'),
        ] {
            assert_eq!(pc.us_key(typed), Some(us), "{typed}");
        }
        // The same characters on both layouts.
        for same in ['1', '!', '%', '*', '-', '=', '+', 'j'] {
            assert_eq!(pc.us_key(same), None, "{same}");
        }
        // Without a known Russian layout, only what no US key types is moved.
        assert_eq!(KeyboardLayout::Other.us_key('х'), Some('['));
        assert_eq!(KeyboardLayout::Other.us_key('.'), None);
        assert_eq!(KeyboardLayout::Other.us_key(':'), None);
        assert_eq!(KeyboardLayout::RussianMac.us_key('ё'), Some('\\'));
    }

    #[test]
    fn layouts_are_known_by_their_platform_names() {
        assert_eq!(
            KeyboardLayout::identify("com.apple.keylayout.RussianWin", "Russian – PC"),
            KeyboardLayout::RussianPc
        );
        assert_eq!(KeyboardLayout::identify("com.apple.keylayout.Russian", "Russian"), KeyboardLayout::RussianMac);
        assert_eq!(KeyboardLayout::identify("Russian", "Russian"), KeyboardLayout::RussianPc);
        assert_eq!(KeyboardLayout::identify("00000419", "Русская"), KeyboardLayout::RussianPc);
        assert_eq!(KeyboardLayout::identify("com.apple.keylayout.US", "U.S."), KeyboardLayout::Other);
        assert_eq!(KeyboardLayout::identify("English (US)", "English (US)"), KeyboardLayout::Other);
        assert_eq!(KeyboardLayout::identify("German", "German"), KeyboardLayout::GermanPc);
        assert_eq!(KeyboardLayout::identify("00000407", "Deutsch"), KeyboardLayout::GermanPc);
    }

    fn seq(text: &str) -> Vec<KeyToken> {
        text.parse::<KeyTokens>().unwrap_or_else(|e| panic!("{text:?}: {e}")).0
    }

    fn stroke(modifiers: Modifiers, key: Key) -> KeyToken {
        KeyToken::Stroke(KeyStroke { modifiers, key })
    }

    const CTRL: Modifiers = Modifiers { ctrl: true, ..Modifiers::NONE };
    const SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::NONE };

    #[test]
    fn plain_characters_and_sequences() {
        assert_eq!(seq("j"), vec![stroke(Modifiers::NONE, Key::Char('j'))]);
        assert_eq!(seq("gg"), seq("g g"));
        assert_eq!(seq(" g  g "), vec![stroke(Modifiers::NONE, Key::Char('g')); 2]);
        assert_eq!(seq("/"), vec![stroke(Modifiers::NONE, Key::Char('/'))]);
        assert_eq!(seq("й"), vec![stroke(Modifiers::NONE, Key::Char('й'))]);
    }

    #[test]
    fn upper_case_means_shift() {
        assert_eq!(seq("G"), vec![stroke(SHIFT, Key::Char('g'))]);
        assert_eq!(seq("G"), seq("<S-g>"));
        assert_eq!(seq("G"), seq("<S-G>"));
        assert_eq!(seq("Й"), vec![stroke(SHIFT, Key::Char('й'))]);
    }

    #[test]
    fn modifiers_and_named_keys() {
        assert_eq!(seq("<C-f>"), vec![stroke(CTRL, Key::Char('f'))]);
        assert_eq!(seq("<C-F>"), seq("<c-f>"));
        assert_eq!(
            seq("<C-S-f>"),
            vec![stroke(Modifiers { ctrl: true, shift: true, ..Modifiers::NONE }, Key::Char('f'))]
        );
        assert_eq!(seq("<S-Enter>"), vec![stroke(SHIFT, Key::Enter)]);
        assert_eq!(seq("<s-cr>"), seq("<S-Return>"));
        assert_eq!(seq("<Space>"), vec![stroke(Modifiers::NONE, Key::Space)]);
        assert_eq!(seq("<M-x>"), seq("<A-x>"));
        assert_eq!(seq("<D-q>"), vec![stroke(Modifiers { cmd: true, ..Modifiers::NONE }, Key::Char('q'))]);
        assert_eq!(seq("<F12>"), vec![stroke(Modifiers::NONE, Key::F(12))]);
        assert_eq!(seq("<PageDown>"), vec![stroke(Modifiers::NONE, Key::PageDown)]);
        assert_eq!(seq("<lt>"), vec![stroke(Modifiers::NONE, Key::Char('<'))]);
        assert_eq!(seq("<C-->"), vec![stroke(CTRL, Key::Char('-'))]);
        assert_eq!(seq("<C->>"), vec![stroke(CTRL, Key::Char('>'))]);
        assert_eq!(seq(">"), vec![stroke(Modifiers::NONE, Key::Char('>'))]);
    }

    #[test]
    fn leader_placeholder() {
        let tokens = seq("<leader>f");
        assert_eq!(tokens[0], KeyToken::Leader);
        let resolved = KeyTokens(tokens).resolve(KeyStroke::plain(Key::Space));
        assert_eq!(resolved.to_string(), "<Space> f");
        assert_eq!(seq("<Leader> f"), seq("<leader>f"));
    }

    #[test]
    fn bad_notation() {
        assert_eq!("".parse::<KeyTokens>(), Err(KeyError::Empty));
        assert_eq!("   ".parse::<KeyTokens>(), Err(KeyError::Empty));
        assert!(matches!("<C-f".parse::<KeyTokens>(), Err(KeyError::Unclosed(_))));
        assert!(matches!("<".parse::<KeyTokens>(), Err(KeyError::Unclosed(_))));
        assert!(matches!("<>".parse::<KeyTokens>(), Err(KeyError::Unclosed(_))));
        assert_eq!("<Foo>".parse::<KeyTokens>(), Err(KeyError::UnknownKey("Foo".into())));
        assert_eq!("<F25>".parse::<KeyTokens>(), Err(KeyError::UnknownKey("F25".into())));
        assert_eq!("<X-f>".parse::<KeyTokens>(), Err(KeyError::UnknownModifier("X".into())));
        assert_eq!("<C-leader>".parse::<KeyTokens>(), Err(KeyError::LeaderWithModifiers));
        assert_eq!("<leader>".parse::<KeyStroke>(), Err(KeyError::LeaderNotAllowed));
        assert!(matches!("gg".parse::<KeyStroke>(), Err(KeyError::NotSingle(_))));
    }

    #[test]
    fn display_round_trips() {
        for text in [
            "j",
            "G",
            "<C-f>",
            "<C-S-f>",
            "<S-Enter>",
            "<Space>",
            "<lt>",
            "<C-->",
            "<F5>",
            "<A-D-Left>",
            "<Bar>",
            "й",
            "Й",
        ] {
            let parsed: KeyStroke = text.parse().unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(parsed.to_string(), text);
            assert_eq!(parsed.to_string().parse::<KeyStroke>(), Ok(parsed));
        }
        // Shift on a key without case keeps the bracket form.
        let shifted: KeyStroke = "<S-1>".parse().expect("valid");
        assert_eq!(shifted.to_string(), "<S-1>");
    }

    #[test]
    fn toolkit_names() {
        let names: Vec<String> = ["a", "G", "<Space>", "<CR>", "<Esc>", "<PageUp>", "<F3>", "/"]
            .iter()
            .map(|t| t.parse::<KeyStroke>().expect("valid").key_name().into_owned())
            .collect();
        assert_eq!(names, ["a", "g", "space", "enter", "escape", "pageup", "f3", "/"]);
        let shift_g: KeyStroke = "G".parse().expect("valid");
        assert!(shift_g.modifiers.shift);
    }
}
