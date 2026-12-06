//! Transliteration between Cyrillic and Latin.
//!
//! People romanize Russian in many ways (`я` as `ya`, `ja` or `ia`; `х` as `kh` or `h`; `ц`
//! as `ts` or `c`), so a Cyrillic name is not compared with one transliteration. Instead
//! both the name and the Latin query are reduced to a coarse *key* in which those spellings
//! coincide, and the keys are matched. The key of a Cyrillic string is the key of its
//! canonical romanization, so both sides always go through the same rules.

use crate::text::is_cyrillic;

/// Canonical romanization of a folded Cyrillic letter. Hard and soft signs have none.
fn latin(c: char) -> Option<&'static str> {
    Some(match c {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' | 'ґ' | 'ѓ' => "g",
        'д' | 'ђ' => "d",
        'е' | 'э' | 'ѐ' => "e",
        'є' => "ye",
        'ж' => "zh",
        'з' => "z",
        'и' | 'і' | 'ѝ' => "i",
        'й' | 'ы' | 'ј' => "y",
        'ї' => "yi",
        'к' | 'ќ' => "k",
        'л' | 'љ' => "l",
        'м' => "m",
        'н' | 'њ' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' | 'ў' => "u",
        'ф' => "f",
        'х' => "kh",
        'ц' => "ts",
        'ч' | 'ћ' => "ch",
        'ш' => "sh",
        'щ' => "shch",
        'ъ' | 'ь' => "",
        'ю' => "yu",
        'я' => "ya",
        'ѕ' => "dz",
        'џ' => "dzh",
        _ => return None,
    })
}

/// Receives key characters together with the range of input characters each stands for.
pub(crate) trait KeyOut {
    fn put(&mut self, c: char, from: u32, to: u32);
}

impl KeyOut for String {
    fn put(&mut self, c: char, _: u32, _: u32) {
        self.push(c);
    }
}

/// A key with, for every character, the range of input characters it came from.
#[derive(Default)]
pub(crate) struct KeyMapped {
    pub(crate) chars: Vec<char>,
    pub(crate) spans: Vec<(u32, u32)>,
}

impl KeyOut for KeyMapped {
    fn put(&mut self, c: char, from: u32, to: u32) {
        self.chars.push(c);
        self.spans.push((from, to));
    }
}

/// Letter groups that are spelling variants of one sound, longest first. The sounds that
/// Latin has no single letter for get an upper-case letter, which folded text never has.
const GROUPS: [(&str, char); 9] = [
    ("shch", 'S'),
    ("sch", 'S'),
    ("tch", 'C'),
    ("sh", 'S'),
    ("zh", 'Z'),
    ("kh", 'h'),
    ("ch", 'C'),
    ("ts", 'c'),
    ("tz", 'c'),
];

/// Holds back the last key letter so that the next one can merge with it.
struct Normalizer<'a, O: KeyOut> {
    out: &'a mut O,
    held: Option<(char, u32, u32)>,
}

impl<O: KeyOut> Normalizer<'_, O> {
    fn flush(&mut self) {
        if let Some((c, from, to)) = self.held.take() {
            self.out.put(c, from, to);
        }
    }

    fn letter(&mut self, c: char, from: u32, to: u32) {
        match self.held {
            // `iy`, `ij`, `yi` and `ii` are one glide.
            Some(('i', start, _)) if c == 'i' => self.held = Some((c, start, to)),
            // A glide before a vowel is part of the vowel: `ya`, `ia` and `a` coincide.
            Some(('i', start, _)) if matches!(c, 'a' | 'e' | 'o' | 'u') => self.held = Some((c, start, to)),
            _ => {
                self.flush();
                self.held = Some((c, from, to));
            }
        }
    }

    fn other(&mut self, c: char, from: u32, to: u32) {
        self.flush();
        self.out.put(c, from, to);
    }
}

/// Writes the transliteration key of folded text to `out`.
///
/// The key keeps spaces and digits, turns Cyrillic into its romanization, and then rewrites
/// Latin letters so that the common romanization variants give the same key. It is lossy on
/// purpose and only ever compared with other keys.
pub(crate) fn key_to<O: KeyOut>(folded: impl Iterator<Item = char>, out: &mut O) {
    // Step one: one Latin alphabet, each letter remembering the input character it is from.
    let mut letters: Vec<(char, u32)> = Vec::new();
    for (at, c) in folded.enumerate() {
        match latin(c) {
            Some(spelling) => letters.extend(spelling.chars().map(|l| (l, at as u32))),
            None => letters.push((c, at as u32)),
        }
    }
    // Step two: spelling variants collapse.
    let mut n = Normalizer { out, held: None };
    let mut i = 0;
    while i < letters.len() {
        let (c, from) = letters[i];
        if !c.is_ascii_lowercase() {
            n.other(c, from, from + 1);
            i += 1;
            continue;
        }
        let group = GROUPS.iter().find(|(spelling, _)| {
            letters.len() - i >= spelling.len() && spelling.chars().zip(&letters[i..]).all(|(a, b)| a == b.0)
        });
        if let Some((spelling, sound)) = group {
            let last = letters[i + spelling.len() - 1].1;
            n.letter(*sound, from, last + 1);
            i += spelling.len();
            continue;
        }
        match c {
            'y' | 'j' => n.letter('i', from, from + 1),
            'x' => {
                n.letter('k', from, from + 1);
                n.letter('s', from, from + 1);
            }
            _ => n.letter(c, from, from + 1),
        }
        i += 1;
    }
    n.flush();
}

/// The transliteration key of folded text, see [`key_to`].
pub(crate) fn key(folded: &str) -> String {
    let mut out = String::with_capacity(folded.len());
    key_to(folded.chars(), &mut out);
    out
}

/// Whether the key of folded Latin text keeps every letter's sound: only letter groups
/// (`sh`, `kh`, `ts`…) are merged, no glide is dropped (`pie` keys as `pe`, `ya` as `a`).
/// A key that dropped a glide is a looser guess.
pub(crate) fn keeps_every_sound(folded: &str) -> bool {
    let mut mapped = KeyMapped::default();
    key_to(folded.chars(), &mut mapped);
    mapped
        .chars
        .iter()
        .zip(&mapped.spans)
        .all(|(c, (from, to))| to - from == 1 || !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u'))
}

/// Plain romanization of folded Cyrillic text, for finding Latin names typed in Cyrillic
/// (`нирвана` reads `nirvana`). `None` when the text has no Cyrillic letter.
pub(crate) fn romanize(folded: &str) -> Option<String> {
    if !folded.chars().any(is_cyrillic) {
        return None;
    }
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        match (c, latin(c)) {
            ('х', _) => out.push('h'),
            (_, Some(spelling)) => out.push_str(spelling),
            (_, None) => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every Latin spelling must give the key of the Cyrillic original.
    fn same(cyrillic: &str, spellings: &[&str]) {
        for spelling in spellings {
            assert_eq!(key(&crate::fold(spelling)), key(&crate::fold(cyrillic)), "{spelling} for {cyrillic}");
        }
    }

    #[test]
    fn romanization_variants_share_a_key() {
        same("тихая вода", &["tikhaya voda", "tihaya voda", "tihaja voda", "tikhaia voda"]);
        same("цой", &["tsoy", "tsoi", "coj", "tzoy"]);
        same("юла", &["yula", "jula", "iula"]);
        same("чаща", &["chashcha", "chascha", "tchashcha"]);
        same("жук", &["zhuk"]);
        same("синий", &["siniy", "sinij", "sinii", "siny", "sini"]);
        same("король и шут", &["korol i shut", "korol' i shut"]);
        same("фильмы", &["filmy", "filmi", "fil'my"]);
        same("егор", &["egor", "yegor", "jegor"]);
        same("алла", &["alla"]);
        same("счастье", &["schastye", "schastie", "shchastye"]);
        same("александр", &["aleksandr", "alexandr"]);
    }

    #[test]
    fn different_words_keep_different_keys() {
        assert_ne!(key("кот"), key("кит"));
        assert_ne!(key("жар"), key("зар"));
        assert_ne!(key("час"), key("цас"));
        assert_ne!(key("суп"), key("шуп"));
    }

    #[test]
    fn spaces_digits_and_other_scripts_pass() {
        assert_eq!(key("би 2"), "bi 2");
        assert_eq!(key("光 дом"), "光 dom");
        assert_eq!(key(""), "");
    }

    #[test]
    fn key_spans_point_at_the_input() {
        let folded = "щи да каша";
        let mut mapped = KeyMapped::default();
        key_to(folded.chars(), &mut mapped);
        assert_eq!(mapped.chars.iter().collect::<String>(), key(folded));
        assert_eq!(mapped.chars.len(), mapped.spans.len());
        // `щ` is one input character and one key character.
        assert_eq!((mapped.chars[0], mapped.spans[0]), ('S', (0, 1)));
        let count = folded.chars().count() as u32;
        assert!(mapped.spans.iter().all(|&(from, to)| from < to && to <= count));
        // A dropped glide extends the span of the vowel after it: `ия` is one key letter.
        let mut mapped = KeyMapped::default();
        key_to("мария".chars(), &mut mapped);
        assert_eq!(mapped.chars.iter().collect::<String>(), "mara");
        assert_eq!(mapped.spans[3], (3, 5));
    }

    #[test]
    fn dropped_glides_are_told_from_merged_groups() {
        for word in ["kr", "krovostok", "khimera", "shchedrin", "tsoi", "zhanna", "ddt"] {
            assert!(keeps_every_sound(word), "{word}");
        }
        for word in ["pie", "yaroslav", "fyodor", "siniy", "iulia"] {
            assert!(!keeps_every_sound(word), "{word}");
        }
    }

    #[test]
    fn romanize_reads_cyrillic_as_latin() {
        assert_eq!(romanize("нирвана").as_deref(), Some("nirvana"));
        assert_eq!(romanize("хор 7").as_deref(), Some("hor 7"));
        assert_eq!(romanize("ночь").as_deref(), Some("noch"));
        assert_eq!(romanize("nirvana"), None);
    }
}
