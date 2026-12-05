//! Text folding for search and keyboard-layout conversion.
//!
//! Both the indexed text and the query go through [`fold`], so matching ignores case,
//! diacritics and punctuation. A query is additionally tried as if it had been typed on the
//! other keyboard layout (Russian ЙЦУКЕН <-> US QWERTY).

use unicode_normalization::char::{decompose_compatible, is_combining_mark};
use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

/// Folds `s` for matching:
///
/// - lower case;
/// - Latin letters lose their diacritics (`ó` -> `o`, `ß` -> `ss`, `ø` -> `o`), compatibility
///   forms are unfolded (full-width letters, ligatures);
/// - Cyrillic keeps `й` but maps `ё` to `е`;
/// - other scripts (kana, CJK, Greek, ...) are kept as they are, lower-cased;
/// - apostrophes and full stops disappear (`don't` -> `dont`, `R.E.M.` -> `rem`);
/// - every other punctuation mark or symbol becomes a space; runs of spaces collapse.
///
/// A string made only of punctuation (an album called `( )`) would fold to nothing, so it is
/// kept as its lower-cased, whitespace-collapsed self instead.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    fold_into(s, &mut out);
    out
}

/// Appends the folded form of `s` to `out`.
pub fn fold_into(s: &str, out: &mut String) {
    let start = out.len();
    if s.is_ascii() {
        for b in s.bytes() {
            fold_ascii(b, out, start);
        }
    } else if is_nfc_quick(s.chars()) == IsNormalized::Yes {
        for c in s.chars() {
            fold_char(c, out, start);
        }
    } else {
        for c in s.nfc() {
            fold_char(c, out, start);
        }
    }
    if out.len() > start && out.ends_with(' ') {
        out.pop();
    }
    if out.len() == start {
        // Nothing searchable survived: keep the visible characters.
        for word in s.split_whitespace() {
            if out.len() > start {
                out.push(' ');
            }
            for c in word.chars().flat_map(char::to_lowercase) {
                out.push(c);
            }
        }
    }
}

#[inline]
fn push_space(out: &mut String, start: usize) {
    if out.len() > start && !out.ends_with(' ') {
        out.push(' ');
    }
}

#[inline]
fn fold_ascii(b: u8, out: &mut String, start: usize) {
    match b {
        b'a'..=b'z' | b'0'..=b'9' => out.push(b as char),
        b'A'..=b'Z' => out.push(b.to_ascii_lowercase() as char),
        b'\'' | b'`' | b'.' => {}
        b'$' => out.push('s'),
        _ => push_space(out, start),
    }
}

/// Latin letters that have no canonical decomposition.
fn special_latin(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' | 'ẞ' => "ss",
        'æ' | 'Æ' => "ae",
        'œ' | 'Œ' => "oe",
        'ø' | 'Ø' => "o",
        'đ' | 'Đ' | 'ð' | 'Ð' => "d",
        'ł' | 'Ł' => "l",
        'þ' | 'Þ' => "th",
        'ħ' | 'Ħ' => "h",
        'ı' => "i",
        'ŋ' | 'Ŋ' => "n",
        _ => return None,
    })
}

fn fold_char(c: char, out: &mut String, start: usize) {
    if c.is_ascii() {
        fold_ascii(c as u8, out, start);
        return;
    }
    match c {
        // Apostrophe look-alikes vanish like the ASCII apostrophe.
        '’' | '‘' | 'ʼ' | '´' | 'ʻ' | '′' | 'ʹ' | '‛' => {}
        '\u{0400}'..='\u{04ff}' => {
            if c.is_alphabetic() {
                for l in c.to_lowercase() {
                    out.push(if l == 'ё' { 'е' } else { l });
                }
            } else {
                push_space(out, start);
            }
        }
        _ => {
            if let Some(rep) = special_latin(c) {
                out.push_str(rep);
                return;
            }
            if is_combining_mark(c) {
                return;
            }
            // Compatibility decomposition: `é` -> `e` + accent, `ﬁ` -> `f` + `i`, `Ａ` -> `A`.
            let mut parts = ['\0'; 8];
            let mut n = 0;
            decompose_compatible(c, |d| {
                if n < parts.len() {
                    parts[n] = d;
                    n += 1;
                }
            });
            if n > 0 && parts[0].is_ascii_alphanumeric() {
                for &d in &parts[..n] {
                    if d.is_ascii_alphanumeric() {
                        out.push(d.to_ascii_lowercase());
                    }
                }
            } else if c.is_alphanumeric() {
                for l in c.to_lowercase() {
                    out.push(l);
                }
            } else {
                push_space(out, start);
            }
        }
    }
}

const LAYOUT_EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>~";
const LAYOUT_RU: &str = "йцукенгшщзхъфывапролджэячсмитьбюёЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮЁ";

fn convert(s: &str, from: &str, to: &str) -> Option<String> {
    let mut changed = false;
    let out: String = s
        .chars()
        .map(|c| match from.chars().position(|f| f == c) {
            Some(i) => {
                changed = true;
                to.chars().nth(i).unwrap_or(c)
            }
            None => c,
        })
        .collect();
    changed.then_some(out)
}

/// What the same key presses produce on the Russian layout. `None` when nothing changes.
pub fn en_to_ru(s: &str) -> Option<String> {
    convert(s, LAYOUT_EN, LAYOUT_RU)
}

/// What the same key presses produce on the US layout. `None` when nothing changes.
pub fn ru_to_en(s: &str) -> Option<String> {
    convert(s, LAYOUT_RU, LAYOUT_EN)
}

/// Folded forms of the query to search for: as typed, and as typed on the other layout.
/// The conversion runs on the raw query because punctuation keys are letters on the Russian
/// layout (`,` is `б`, `;` is `ж`).
pub fn query_variants(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(3);
    let mut add = |text: &str| {
        let folded = fold(text);
        if !folded.is_empty() && !out.contains(&folded) {
            out.push(folded);
        }
    };
    add(raw);
    if let Some(ru) = en_to_ru(raw) {
        add(&ru);
    }
    if let Some(en) = ru_to_en(raw) {
        add(&en);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_tables_have_the_same_length() {
        assert_eq!(LAYOUT_EN.chars().count(), LAYOUT_RU.chars().count());
    }

    #[test]
    fn case_and_diacritics() {
        assert_eq!(fold("Sigur Rós"), "sigur ros");
        assert_eq!(fold("Mötley Crüe"), "motley crue");
        assert_eq!(fold("Écailles de Lune"), "ecailles de lune");
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(fold("Ørsted Ænima Œuvre"), "orsted aenima oeuvre");
        assert_eq!(fold("Łódź"), "lodz");
    }

    #[test]
    fn decomposed_input_folds_like_composed() {
        let composed = "Rós é";
        let decomposed: String = composed.nfd().collect();
        assert_ne!(composed, decomposed);
        assert_eq!(fold(composed), fold(&decomposed));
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
        assert_eq!(fold("Ca$h Only"), "cash only");
        assert_eq!(fold("Salt & Honey"), "salt honey");
    }

    #[test]
    fn punctuation_only_names_survive() {
        assert_eq!(fold("( )"), "( )");
        assert_eq!(fold("!!!"), "!!!");
        assert_eq!(fold("   "), "");
        assert_eq!(fold(""), "");
    }

    #[test]
    fn cyrillic() {
        assert_eq!(fold("Тихий Свет"), "тихий свет");
        assert_eq!(fold("Ёлка"), "елка");
        // й is a letter of its own, not и with an accent.
        assert_eq!(fold("Йод"), "йод");
        let decomposed: String = "Йод".nfd().collect();
        assert_eq!(fold(&decomposed), "йод");
    }

    #[test]
    fn other_scripts_are_kept() {
        assert_eq!(fold("静かな光"), "静かな光");
        assert_eq!(fold("ガラス"), "ガラス");
        assert_eq!(fold("ＡＢＣ　１２３"), "abc 123");
        assert_eq!(fold("ﬁnal"), "final");
    }

    #[test]
    fn layout_conversion_both_ways() {
        assert_eq!(en_to_ru("ghbdtn").as_deref(), Some("привет"));
        assert_eq!(ru_to_en("руддщ").as_deref(), Some("hello"));
        assert_eq!(ru_to_en("ыщтшс нщгер").as_deref(), Some("sonic youth"));
        assert_eq!(en_to_ru(",f,eirf").as_deref(), Some("бабушка"));
        assert_eq!(en_to_ru("1997"), None);
        assert_eq!(ru_to_en("hello"), None);
    }

    #[test]
    fn variants_cover_both_layouts() {
        assert_eq!(query_variants("ыщтшс нщгер"), vec!["ыщтшс нщгер", "sonic youth"]);
        assert_eq!(query_variants("Ghbdtn"), vec!["ghbdtn", "привет"]);
        assert_eq!(query_variants("1997"), vec!["1997"]);
        assert!(query_variants("  ").is_empty());
        // `б` sits on the comma key, which folding alone would throw away.
        assert_eq!(query_variants(",f,eirf"), vec!["f eirf", "бабушка"]);
    }
}
