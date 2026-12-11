//! Keyboard-layout conversion between US QWERTY and Russian ЙЦУКЕН.
//!
//! A query typed with the wrong layout active is the right key presses read through the
//! wrong table, so it is converted back key by key. This runs on the raw query, before
//! folding, because several punctuation keys of one layout are letters on the other
//! (`,` is `б`, `;` is `ж`).
//!
//! Three Russian layouts are in use. Windows, Linux and the macOS "Russian - PC" layout
//! agree with each other; the macOS "Russian" layout puts `ё` on the backslash key and its
//! punctuation on other digits. The letter keys are the same in all of them.

use unicode_normalization::UnicodeNormalization;

/// The keys that are letters on the Russian layout, as printed on a US keyboard.
const US_KEYS: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>";
/// What the same keys type on every Russian layout.
const RU_KEYS: &str = "йцукенгшщзхъфывапролджэячсмитьбюЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ";

/// The other keys, as (US, Russian) pairs, on the Windows, Linux and "Russian - PC" layout.
const PC_OTHER: [(char, char); 9] =
    [('`', 'ё'), ('~', 'Ё'), ('/', '.'), ('?', ','), ('@', '"'), ('#', '№'), ('$', ';'), ('^', ':'), ('&', '?')];
/// The other keys, as (US, Russian) pairs, on the macOS "Russian" layout.
const MAC_OTHER: [(char, char); 9] =
    [('\\', 'ё'), ('|', 'Ё'), ('@', '"'), ('#', '№'), ('$', '%'), ('%', ':'), ('^', ','), ('&', '.'), ('*', ';')];

/// A Russian keyboard layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RussianLayout {
    /// Windows, Linux and the macOS "Russian - PC" layout.
    Pc,
    /// The macOS "Russian" layout.
    Mac,
}

impl RussianLayout {
    fn other(self) -> &'static [(char, char)] {
        match self {
            RussianLayout::Pc => &PC_OTHER,
            RussianLayout::Mac => &MAC_OTHER,
        }
    }
}

fn us_letter_key(c: char) -> Option<char> {
    RU_KEYS.chars().position(|ru| ru == c).and_then(|at| US_KEYS.chars().nth(at))
}

fn ru_letter(c: char) -> Option<char> {
    if !c.is_ascii() {
        return None;
    }
    US_KEYS.chars().position(|us| us == c).and_then(|at| RU_KEYS.chars().nth(at))
}

/// The key that types `c` on a Russian layout, as the US layout prints it, Shift
/// included: `[` for `х`, `{` for `Х`, `j` for `о`, and on the PC layout `/` for `.`
/// and `^` for `:`. `None` for a character typed by the key that types it on the US
/// layout too (digits, `-`, `!`) or not typed at all.
pub fn us_key(c: char, layout: RussianLayout) -> Option<char> {
    us_letter_key(c).or_else(|| layout.other().iter().find(|pair| pair.1 == c).map(|pair| pair.0))
}

/// What the key presses that typed `text` on a Russian layout produce on the US layout.
/// `None` unless at least one Cyrillic letter was converted.
pub(crate) fn to_us(text: &str, layout: RussianLayout) -> Option<String> {
    if text.is_ascii() {
        return None;
    }
    let mut letters = false;
    // A pasted й or ё can be a base and a combining mark. Map the key of the whole letter.
    let out: String = text
        .nfc()
        .map(|c| {
            if let Some(us) = us_letter_key(c) {
                letters = true;
                return us;
            }
            match layout.other().iter().find(|pair| pair.1 == c) {
                Some(pair) => {
                    letters |= pair.1.is_alphabetic();
                    pair.0
                }
                None => c,
            }
        })
        .collect();
    letters.then_some(out)
}

/// What the key presses that typed `text` on the US layout produce on a Russian layout.
/// `None` unless at least one key that is a Russian letter was converted.
///
/// One table serves every Russian layout: the keys on which they differ either produce `ё`
/// on one of them and punctuation on the other, or punctuation on both, and punctuation
/// does not survive folding.
pub(crate) fn to_russian(text: &str) -> Option<String> {
    let mut letters = false;
    let out: String = text
        .chars()
        .map(|c| {
            if let Some(ru) = ru_letter(c) {
                letters = true;
                return ru;
            }
            match PC_OTHER.iter().chain(&MAC_OTHER[..2]).find(|pair| pair.0 == c) {
                Some(pair) => {
                    letters |= pair.1.is_alphabetic();
                    pair.1
                }
                None => c,
            }
        })
        .collect();
    letters.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_line_up() {
        assert_eq!(US_KEYS.chars().count(), RU_KEYS.chars().count());
        // Every Russian letter is reachable, in both cases.
        for c in ('а'..='я').chain('А'..='Я') {
            assert!(us_letter_key(c).is_some(), "{c}");
        }
        assert!(US_KEYS.is_ascii());
    }

    #[test]
    fn letters_convert_both_ways() {
        assert_eq!(to_russian("ghbdtn").as_deref(), Some("привет"));
        assert_eq!(to_us("руддщ", RussianLayout::Pc).as_deref(), Some("hello"));
        assert_eq!(to_us("ыщтшс нщгер", RussianLayout::Mac).as_deref(), Some("sonic youth"));
        assert_eq!(to_russian(",f,eirf").as_deref(), Some("бабушка"));
        assert_eq!(to_russian("{jhjij").as_deref(), Some("Хорошо"));
    }

    #[test]
    fn nothing_to_convert() {
        assert_eq!(to_russian("1997"), None);
        assert_eq!(to_russian("привет"), None);
        assert_eq!(to_us("hello", RussianLayout::Pc), None);
        assert_eq!(to_us("a.b, c", RussianLayout::Pc), None);
        assert_eq!(to_us("", RussianLayout::Mac), None);
    }

    #[test]
    fn yo_sits_on_different_keys() {
        assert_eq!(to_russian("`krf").as_deref(), Some("ёлка"));
        assert_eq!(to_russian("\\krf").as_deref(), Some("ёлка"));
        assert_eq!(to_us("ёлка", RussianLayout::Pc).as_deref(), Some("`krf"));
        assert_eq!(to_us("ёлка", RussianLayout::Mac).as_deref(), Some("\\krf"));
    }

    #[test]
    fn punctuation_differs_between_the_russian_layouts() {
        // "salt & honey" typed with a Russian layout active: `&` is Shift+7.
        assert_eq!(to_us("ыфде ? рщтун", RussianLayout::Pc).as_deref(), Some("salt & honey"));
        assert_eq!(to_us("ыфде . рщтун", RussianLayout::Mac).as_deref(), Some("salt & honey"));
        // The slash key is a full stop on the PC layout only.
        assert_eq!(to_us("фс.вс", RussianLayout::Pc).as_deref(), Some("ac/dc"));
        assert_eq!(to_us("фс/вс", RussianLayout::Mac).as_deref(), Some("ac/dc"));
    }

    #[test]
    fn single_keys_find_their_us_key() {
        assert_eq!(us_key('х', RussianLayout::Pc), Some('['));
        assert_eq!(us_key('Ъ', RussianLayout::Mac), Some('}'));
        assert_eq!(us_key('.', RussianLayout::Pc), Some('/'));
        assert_eq!(us_key('.', RussianLayout::Mac), Some('&'));
        assert_eq!(us_key('ё', RussianLayout::Mac), Some('\\'));
        assert_eq!(us_key('1', RussianLayout::Pc), None);
        assert_eq!(us_key('-', RussianLayout::Pc), None);
    }

    #[test]
    fn us_punctuation_never_becomes_a_word() {
        // `&` must not survive as "and" in the Russian reading.
        assert_eq!(to_russian("rnj nfv&").as_deref(), Some("кто там?"));
    }
}
