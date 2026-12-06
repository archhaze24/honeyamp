//! Character-level helpers shared by the index and the matchers.

use nucleo_matcher::Utf32Str;

/// Longest folded name or context kept in the index, in characters. Longer text is cut.
pub(crate) const MAX_REGION_CHARS: usize = 480;

/// True for characters of scripts written without spaces: every such character counts as a
/// word of its own, so a query can start matching at any of them.
pub(crate) fn is_solo(c: char) -> bool {
    matches!(
        c as u32,
        0x0E00..=0x0E7F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF66..=0xFF9F
            | 0x20000..=0x2FA1F
    )
}

/// True for Cyrillic letters, the script that gets a transliteration key.
pub(crate) fn is_cyrillic(c: char) -> bool {
    ('\u{0400}'..='\u{052f}').contains(&c)
}

/// Index of the mask bit of a folded character: a Latin letter and a digit each have their
/// own, everything else shares the remaining 28. `None` for the space.
#[inline]
pub(crate) fn bit_index(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 - b'a',
        '0'..='9' => 26 + c as u8 - b'0',
        ' ' => return None,
        _ => 36 + (c as u32 % 28) as u8,
    })
}

/// The mask bit of a folded character, see [`bit_index`]. A query can only match text whose
/// mask has every bit of the query's mask.
#[inline]
pub(crate) fn char_bit(c: char) -> u64 {
    bit_index(c).map_or(0, |i| 1 << i)
}

/// A code unit of folded text: a byte of ASCII-only text or a `char` of any other text.
pub(crate) trait Unit: Copy + Eq + Send + Sync + 'static {
    fn is_space(self) -> bool;
    fn solo(self) -> bool;
    /// First occurrence of `needle` in `hay` at or after `from`.
    fn find(hay: &[Self], needle: &[Self], from: usize) -> Option<usize>;
    fn utf32(text: &[Self]) -> Utf32Str<'_>;
}

impl Unit for u8 {
    #[inline]
    fn is_space(self) -> bool {
        self == b' '
    }

    #[inline]
    fn solo(self) -> bool {
        false
    }

    /// Names are a few dozen bytes long: looking for the first byte and comparing the rest
    /// beats a substring searcher, which spends longer preparing than searching.
    #[inline]
    fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
        let rest = hay.get(from..)?;
        let (&first, tail) = needle.split_first()?;
        memchr::memchr_iter(first, rest).find(|&at| rest[at + 1..].starts_with(tail)).map(|at| at + from)
    }

    #[inline]
    fn utf32(text: &[u8]) -> Utf32Str<'_> {
        Utf32Str::Ascii(text)
    }
}

impl Unit for char {
    #[inline]
    fn is_space(self) -> bool {
        self == ' '
    }

    #[inline]
    fn solo(self) -> bool {
        !self.is_ascii() && is_solo(self)
    }

    fn find(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
        let rest = hay.get(from..)?;
        let (&first, tail) = needle.split_first()?;
        let last_start = rest.len().checked_sub(needle.len())?;
        (0..=last_start).find(|&at| rest[at] == first && rest[at + 1..at + needle.len()] == *tail).map(|at| at + from)
    }

    #[inline]
    fn utf32(text: &[char]) -> Utf32Str<'_> {
        Utf32Str::Unicode(text)
    }
}

/// One stretch of folded text to match against: an item's name or one of its contexts.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Hay<'a> {
    Ascii(&'a [u8]),
    Wide(&'a [char]),
}

impl Hay<'_> {
    pub(crate) fn len(self) -> usize {
        match self {
            Hay::Ascii(text) => text.len(),
            Hay::Wide(text) => text.len(),
        }
    }

    /// Characters that are not spaces.
    pub(crate) fn letters(self) -> usize {
        match self {
            Hay::Ascii(text) => text.len() - memchr::memchr_iter(b' ', text).count(),
            Hay::Wide(text) => text.iter().filter(|c| **c != ' ').count(),
        }
    }
}

/// Whether a word starts at `at`.
#[inline]
pub(crate) fn word_start<T: Unit>(hay: &[T], at: usize) -> bool {
    at == 0 || hay[at - 1].is_space() || hay[at].solo() || hay[at - 1].solo()
}

/// Whether a word ends just before `end`.
#[inline]
pub(crate) fn word_end<T: Unit>(hay: &[T], end: usize) -> bool {
    end == hay.len() || hay[end].is_space() || hay[end].solo() || hay[end - 1].solo()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_have_their_own_bits() {
        let mut seen = 0u64;
        for c in ('a'..='z').chain('0'..='9') {
            let bit = char_bit(c);
            assert_eq!(bit.count_ones(), 1);
            assert_eq!(seen & bit, 0, "{c} shares a bit");
            seen |= bit;
        }
        assert_eq!(char_bit(' '), 0);
        assert_ne!(char_bit('я') & !seen, 0);
    }

    #[test]
    fn find_works_for_both_units() {
        let hay: Vec<char> = "тихий свет".chars().collect();
        let needle: Vec<char> = "свет".chars().collect();
        assert_eq!(char::find(&hay, &needle, 0), Some(6));
        assert_eq!(char::find(&hay, &needle, 7), None);
        assert_eq!(char::find(&hay, &needle, 99), None);
        assert_eq!(u8::find(b"quiet water", b"water", 0), Some(6));
        assert_eq!(u8::find(b"quiet water", b"water", 7), None);
        assert_eq!(u8::find(b"wa water", b"wat", 0), Some(3));
        assert_eq!(u8::find(b"quiet", b"t", 4), Some(4));
        assert_eq!(u8::find(b"quiet", b"quiet!", 0), None);
        assert_eq!(u8::find(b"quiet", b"", 0), None);
    }

    #[test]
    fn word_boundaries() {
        let hay = b"quiet water";
        assert!(word_start(hay, 0) && word_start(hay, 6) && !word_start(hay, 1));
        assert!(word_end(hay, 5) && word_end(hay, 11) && !word_end(hay, 3));
        let cjk: Vec<char> = "静かな光".chars().collect();
        assert!((0..4).all(|i| word_start(&cjk, i)));
        assert!((1..=4).all(|i| word_end(&cjk, i)));
    }
}
