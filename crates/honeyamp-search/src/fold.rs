//! Text folding: the form in which names, lyrics and queries are compared.
//!
//! Indexed text and queries go through the same [`fold`], so matching ignores case,
//! diacritics and punctuation. Folding can also report which bytes of the original each
//! folded character came from, which is how matches are mapped back for highlighting.

use unicode_normalization::char::{compose, decompose_compatible, is_combining_mark};

/// Folds `text` for matching.
///
/// - Letters are lower-cased.
/// - Latin letters lose their diacritics (`ó` becomes `o`, `ß` becomes `ss`, `ø` becomes
///   `o`), and compatibility forms are unfolded (full-width letters, ligatures).
/// - Cyrillic keeps `й` as a letter of its own and maps `ё` to `е`.
/// - Other scripts are kept, lower-cased.
/// - Apostrophes and single full stops disappear (`don't` becomes `dont`, `R.E.M.` becomes
///   `rem`).
/// - `&` and a free-standing `+` (spaces around it, or nothing else in the text) read as
///   the word `and`; `$` next to a letter reads as `s`
///   and `!` between two letters as `i`.
/// - Every other punctuation mark or symbol separates words; runs of separators collapse
///   into one space, and there is none at either end.
///
/// A name made only of symbols would fold to nothing, so it is kept as its lower-cased,
/// whitespace-collapsed self instead and stays findable.
///
/// ```
/// use honeyamp_search::fold;
///
/// assert_eq!(fold("Écailles of Winter"), "ecailles of winter");
/// assert_eq!(fold("Salt & Honey"), "salt and honey");
/// assert_eq!(fold("Ёлка, Йод"), "елка йод");
/// assert_eq!(fold("( )"), "( )");
/// ```
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    fold_to(text, &mut out);
    out
}

/// Receives folded characters together with the byte range of the original they stand for.
pub(crate) trait FoldOut {
    fn put(&mut self, c: char, start: usize, end: usize);
}

impl FoldOut for String {
    #[inline]
    fn put(&mut self, c: char, _: usize, _: usize) {
        self.push(c);
    }
}

/// Folded text with, for every character, the byte range of the original it came from.
#[derive(Default)]
pub(crate) struct Mapped {
    pub(crate) chars: Vec<char>,
    pub(crate) spans: Vec<(u32, u32)>,
}

impl Mapped {
    pub(crate) fn clear(&mut self) {
        self.chars.clear();
        self.spans.clear();
    }

    /// The original bytes covered by the folded characters `from..to`.
    pub(crate) fn original(&self, from: usize, to: usize) -> Option<std::ops::Range<usize>> {
        let spans = self.spans.get(from..to)?;
        let start = spans.first()?.0 as usize;
        let end = spans.iter().map(|span| span.1).max()? as usize;
        Some(start..end.max(start))
    }
}

impl FoldOut for Mapped {
    #[inline]
    fn put(&mut self, c: char, start: usize, end: usize) {
        self.chars.push(c);
        self.spans.push((start as u32, end as u32));
    }
}

/// Collapses separators: a space is written only between two emitted characters.
struct Emitter<'a, O: FoldOut> {
    out: &'a mut O,
    any: bool,
    gap: Option<(usize, usize)>,
}

impl<O: FoldOut> Emitter<'_, O> {
    #[inline]
    fn ch(&mut self, c: char, start: usize, end: usize) {
        if let Some((gap_start, gap_end)) = self.gap.take() {
            self.out.put(' ', gap_start, gap_end);
        }
        self.out.put(c, start, end);
        self.any = true;
    }

    #[inline]
    fn sep(&mut self, start: usize, end: usize) {
        if self.any {
            match &mut self.gap {
                Some(gap) => gap.1 = end,
                None => self.gap = Some((start, end)),
            }
        }
    }

    fn word(&mut self, word: &str, start: usize, end: usize) {
        self.sep(start, end);
        for c in word.chars() {
            self.ch(c, start, end);
        }
        self.sep(end, end);
    }
}

/// Folds `text` into `out`, see [`fold`].
pub(crate) fn fold_to<O: FoldOut>(text: &str, out: &mut O) {
    let bytes = text.as_bytes();
    let mut e = Emitter { out, any: false, gap: None };
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b >= 0x80 {
            let (c, end) = composed_at(text, i);
            fold_wide(c, i, end, &mut e);
            i = end;
            continue;
        }
        let prev = if i > 0 { bytes[i - 1] } else { 0 };
        let next = bytes.get(i + 1).copied().unwrap_or(0);
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
                // Decomposed text (macOS file names) puts accents after the letter: they
                // fold away, but belong to the letter's span so that a highlight never
                // cuts a letter from its accent.
                let end = marks_end(text, i + 1);
                e.ch(b.to_ascii_lowercase() as char, i, end);
                i = end;
                continue;
            }
            b'\'' | b'`' => {}
            // An ellipsis separates words, an abbreviation's full stop does not.
            b'.' if prev == b'.' || next == b'.' => e.sep(i, i + 1),
            b'.' => {}
            b'$' if prev.is_ascii_alphabetic() || next.is_ascii_alphabetic() => e.ch('s', i, i + 1),
            b'!' if prev.is_ascii_alphabetic() && next.is_ascii_alphabetic() => e.ch('i', i, i + 1),
            b'&' => e.word("and", i, i + 1),
            // Free-standing: spaces on both sides, or nothing else in the text (a query of
            // a lone `+` reads like the `+` of a name).
            b'+' if (prev == b' ' && next == b' ') || text.trim() == "+" => e.word("and", i, i + 1),
            _ => e.sep(i, i + 1),
        }
        i += 1;
    }
    if e.any {
        return;
    }
    // Nothing searchable survived: keep the visible characters.
    let mut any = false;
    let mut pending = false;
    for (at, c) in text.char_indices() {
        if c.is_whitespace() || c.is_control() {
            pending = any;
            continue;
        }
        if pending {
            out.put(' ', at, at);
            pending = false;
        }
        for lower in c.to_lowercase() {
            out.put(lower, at, at + c.len_utf8());
        }
        any = true;
    }
}

/// The byte where the combining marks that follow byte `at` end.
fn marks_end(text: &str, at: usize) -> usize {
    match text.as_bytes().get(at) {
        Some(&b) if b >= 0x80 => {
            text[at..].chars().take_while(|c| is_combining_mark(*c)).map(char::len_utf8).sum::<usize>() + at
        }
        _ => at,
    }
}

/// Reads the character at byte `at` and joins it with the combining marks that follow, so
/// that decomposed input folds like composed input. Returns the character and the byte where
/// the next one starts.
fn composed_at(text: &str, at: usize) -> (char, usize) {
    let mut rest = text[at..].chars();
    let Some(mut c) = rest.next() else {
        return (' ', text.len());
    };
    let mut end = at + c.len_utf8();
    // Half-width kana and their voicing marks need their full-width forms before
    // composition. Keep the span in bytes of the original, including the mark.
    if ('ｦ'..='ﾝ').contains(&c) {
        decompose_compatible(c, |base| c = base);
    }
    for next in rest {
        if next.is_ascii() {
            break;
        }
        let mark = match next {
            'ﾞ' => '\u{3099}',
            'ﾟ' => '\u{309a}',
            _ => next,
        };
        match compose(c, mark) {
            Some(joined) => c = joined,
            // A mark that does not combine with its base is dropped.
            None if is_combining_mark(mark) => {}
            None => break,
        }
        end += next.len_utf8();
    }
    (c, end)
}

/// Latin letters with a non-ASCII base.
fn special_latin(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' | 'ẞ' => "ss",
        'æ' | 'Æ' | 'ǽ' | 'Ǽ' | 'ǣ' | 'Ǣ' => "ae",
        'œ' | 'Œ' => "oe",
        'ø' | 'Ø' | 'ǿ' | 'Ǿ' => "o",
        'đ' | 'Đ' | 'ð' | 'Ð' => "d",
        'ł' | 'Ł' => "l",
        'þ' | 'Þ' => "th",
        'ħ' | 'Ħ' => "h",
        'ı' => "i",
        'ŋ' | 'Ŋ' => "n",
        _ => return None,
    })
}

fn fold_wide<O: FoldOut>(c: char, start: usize, end: usize, e: &mut Emitter<'_, O>) {
    match c {
        // Apostrophe look-alikes vanish like the ASCII apostrophe.
        '’' | '‘' | 'ʼ' | '´' | 'ʻ' | '′' | 'ʹ' | '‛' | 'ʽ' | '＇' => {}
        // The Russian alphabet, without going through the Unicode tables.
        'а'..='я' => e.ch(c, start, end),
        'А'..='Я' => e.ch(char::from_u32(c as u32 + 0x20).unwrap_or(c), start, end),
        'ё' | 'Ё' => e.ch('е', start, end),
        // Final sigma has the same uppercase form as σ.
        'ς' => e.ch('σ', start, end),
        '\u{0400}'..='\u{052f}' => {
            if c.is_alphabetic() {
                for lower in c.to_lowercase() {
                    e.ch(if lower == 'ё' { 'е' } else { lower }, start, end);
                }
            } else {
                e.sep(start, end);
            }
        }
        _ => {
            if let Some(replacement) = special_latin(c) {
                for l in replacement.chars() {
                    e.ch(l, start, end);
                }
                return;
            }
            if is_combining_mark(c) {
                return;
            }
            if !c.is_alphanumeric() {
                e.sep(start, end);
                return;
            }
            // Compatibility decomposition: `é` is `e` + accent, `ﬁ` is `f` + `i`, `Ａ` is `A`.
            let mut parts = ['\0'; 4];
            let mut count = 0;
            let mut overflow = false;
            decompose_compatible(c, |part| {
                if count < parts.len() {
                    parts[count] = part;
                    count += 1;
                } else {
                    overflow = true;
                }
            });
            if count > 0 && parts[0].is_ascii_alphanumeric() {
                for part in &parts[..count] {
                    if part.is_ascii_alphanumeric() {
                        e.ch(part.to_ascii_lowercase(), start, end);
                    }
                }
            } else {
                // A character that only has another form of itself (half-width kana).
                let base = if count == 1 && !overflow { parts[0] } else { c };
                if is_combining_mark(base) {
                    return;
                }
                for lower in base.to_lowercase() {
                    e.ch(lower, start, end);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use unicode_normalization::UnicodeNormalization;

    use super::*;

    #[test]
    fn case_and_diacritics() {
        assert_eq!(fold("Sigur Rós"), "sigur ros");
        assert_eq!(fold("Mötley Crüe"), "motley crue");
        assert_eq!(fold("Écailles de Lune"), "ecailles de lune");
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(fold("Ørsted Ænima Œuvre"), "orsted aenima oeuvre");
        assert_eq!(fold("Ǿ ǽ Ǣ"), "o ae ae");
        assert_eq!(fold("Łódź"), "lodz");
    }

    #[test]
    fn decomposed_input_folds_like_composed() {
        for composed in ["Rós é", "Йод", "Ёлка", "ガラス", "한국"] {
            let decomposed: String = composed.nfd().collect();
            assert_ne!(composed, decomposed);
            assert_eq!(fold(composed), fold(&decomposed), "{composed}");
        }
    }

    #[test]
    fn punctuation() {
        assert_eq!(fold("Rain, Rain! Go Away?"), "rain rain go away");
        assert_eq!(fold("Don’t Stop"), "dont stop");
        assert_eq!(fold("don't stop"), "dont stop");
        assert_eq!(fold("T.I.N. Foxes"), "tin foxes");
        assert_eq!(fold("Half-Light / Dawn"), "half light dawn");
        assert_eq!(fold("  spaced   out  "), "spaced out");
        assert_eq!(fold("Waiting…"), "waiting");
        assert_eq!(fold("Wait...What"), "wait what");
        assert_eq!(fold("Mr. Fox"), "mr fox");
    }

    #[test]
    fn symbols_that_read_as_letters_or_words() {
        assert_eq!(fold("Ca$h Only"), "cash only");
        assert_eq!(fold("$100"), "100");
        assert_eq!(fold("P!nk Noise"), "pink noise");
        assert_eq!(fold("Hey! You"), "hey you");
        assert_eq!(fold("Salt & Honey"), "salt and honey");
        assert_eq!(fold("Salt&Honey"), "salt and honey");
        assert_eq!(fold("Salt and Honey"), "salt and honey");
        assert_eq!(fold("Moss + Stone"), "moss and stone");
        assert_eq!(fold("C+C"), "c c");
        // A query of a lone `+` reads like the free-standing `+` of a name.
        assert_eq!(fold("+"), "and");
        assert_eq!(fold(" + "), "and");
        assert_eq!(fold("+44"), "44");
        assert_eq!(fold("x +"), "x");
    }

    #[test]
    fn accents_after_a_latin_letter_belong_to_its_span() {
        let text = "Bjo\u{308}rk Cafe\u{301}\u{302}";
        let m = mapped(text);
        assert_eq!(m.chars.iter().collect::<String>(), "bjork cafe");
        assert_eq!(&text[m.original(0, 3).unwrap()], "Bjo\u{308}");
        assert_eq!(&text[m.original(6, 10).unwrap()], "Cafe\u{301}\u{302}");
        assert_eq!(fold(text), fold("Björk Café"));
    }

    #[test]
    fn symbol_only_names_survive() {
        assert_eq!(fold("( )"), "( )");
        assert_eq!(fold("!!!"), "!!!");
        assert_eq!(fold("÷"), "÷");
        assert_eq!(fold("   "), "");
        assert_eq!(fold(""), "");
    }

    #[test]
    fn cyrillic() {
        assert_eq!(fold("Тихий Свет"), "тихий свет");
        assert_eq!(fold("Ёлка"), "елка");
        assert_eq!(fold("ещё"), fold("еще"));
        // й is a letter of its own, not и with an accent.
        assert_eq!(fold("Йод"), "йод");
        assert_ne!(fold("Йод"), fold("Иод"));
        // A stress mark is dropped.
        assert_eq!(fold("за\u{301}мок"), "замок");
    }

    #[test]
    fn other_scripts_are_kept() {
        assert_eq!(fold("静かな光"), "静かな光");
        assert_eq!(fold("ガラス"), "ガラス");
        assert_eq!(fold("ＡＢＣ　１２３"), "abc 123");
        assert_eq!(fold("ﬁnal"), "final");
        assert_eq!(fold("Ωmega"), "ωmega");
        assert_eq!(fold("ΦΩΣ"), fold("φως"));
    }

    #[test]
    fn half_width_kana_keep_their_voicing_and_span() {
        let text = "ｶﾞﾗｽとﾊﾟﾝ";
        assert_eq!(fold(text), "ガラスとパン");
        let m = mapped(text);
        assert_eq!(&text[m.original(0, 1).unwrap()], "ｶﾞ");
        assert_eq!(&text[m.original(4, 5).unwrap()], "ﾊﾟ");
    }

    fn mapped(text: &str) -> Mapped {
        let mut out = Mapped::default();
        fold_to(text, &mut out);
        out
    }

    #[test]
    fn mapping_points_back_into_the_original() {
        let text = "Écailles — Don’t";
        let m = mapped(text);
        assert_eq!(m.chars.iter().collect::<String>(), fold(text));
        assert_eq!(&text[m.original(0, 8).unwrap()], "Écailles");
        // "dont" covers the apostrophe that folding dropped.
        assert_eq!(&text[m.original(9, 13).unwrap()], "Don’t");
        assert_eq!(m.original(3, 3), None);
        assert_eq!(m.original(0, 99), None);
    }

    #[test]
    fn mapping_of_expansions_and_fallback() {
        let text = "Salt & Honey";
        let m = mapped(text);
        assert_eq!(&text[m.original(5, 8).unwrap()], "&");
        let text = "Straße";
        let m = mapped(text);
        assert_eq!(&text[m.original(4, 6).unwrap()], "ß");
        let text = " ( ) ";
        let m = mapped(text);
        assert_eq!(m.chars, vec!['(', ' ', ')']);
        assert_eq!(&text[m.original(0, 3).unwrap()], "( )");
    }

    #[test]
    fn mapped_and_plain_folding_agree() {
        for text in
            ["Sigur Rós – ( )", "Ещё один день…", "a\u{301}\u{302}b", "x\u{0}y\u{feff}z", "１２３ ½ ²", "ǅ İ ŉ ﬃ"]
        {
            let m = mapped(text);
            assert_eq!(m.chars.iter().collect::<String>(), fold(text), "{text:?}");
            assert_eq!(m.chars.len(), m.spans.len());
            for &(start, end) in &m.spans {
                assert!(start <= end && end as usize <= text.len());
                assert!(text.is_char_boundary(start as usize) && text.is_char_boundary(end as usize));
            }
        }
    }
}
