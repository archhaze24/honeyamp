//! Typo tolerance: correcting a query word against the words of the library.
//!
//! When a query matches nothing, its words are compared with the vocabulary of the indexed
//! names. The closest words (one edit for short words, two for long ones; a swap of
//! neighbours counts as one) become alternative spellings, and the search runs again with
//! them. Comparing against the *beginnings* of vocabulary words keeps this working while the
//! word is still being typed.

use std::collections::HashMap;

use memchr::memchr_iter;

use crate::matching::Form;
use crate::text::bit_index;
use crate::vocab::Vocabulary;

/// Words shorter than this are never corrected: one edit changes too much of them.
pub(crate) const MIN_LEN: usize = 4;
/// Longest word that is corrected.
const MAX_LEN: usize = 32;
/// Words of this length and more may differ by two edits.
const TWO_EDITS_FROM: usize = 8;
/// Corrections kept per word.
const MAX_CORRECTIONS: usize = 3;

/// Edits allowed for a word of `len` characters.
fn allowed(len: usize) -> u8 {
    if len >= TWO_EDITS_FROM { 2 } else { 1 }
}

/// Distance between `typed` and the closest beginning of `word`, where an insertion, a
/// deletion, a substitution and a swap of two neighbours each count as one edit. Returns the
/// distance and the length of that beginning; of several equally close ones the longest.
fn prefix_distance(typed: &[char], word: &[char]) -> (u8, usize) {
    let (n, m) = (typed.len().min(MAX_LEN), word.len().min(MAX_LEN));
    let mut older = [0u8; MAX_LEN + 1];
    let mut previous = [0u8; MAX_LEN + 1];
    let mut current = [0u8; MAX_LEN + 1];
    for (j, cell) in previous.iter_mut().enumerate().take(m + 1) {
        *cell = j as u8;
    }
    for i in 1..=n {
        current[0] = i as u8;
        for j in 1..=m {
            let substitution = previous[j - 1] + u8::from(typed[i - 1] != word[j - 1]);
            let mut best = substitution.min(previous[j] + 1).min(current[j - 1] + 1);
            if i > 1 && j > 1 && typed[i - 1] == word[j - 2] && typed[i - 2] == word[j - 1] {
                best = best.min(older[j - 2] + 1);
            }
            current[j] = best;
        }
        older = previous;
        previous = current;
    }
    let mut best = (previous[0], 0);
    for (j, &distance) in previous.iter().enumerate().take(m + 1).skip(1) {
        if distance <= best.0 {
            best = (distance, j);
        }
    }
    best
}

/// Alternative spellings of `form` taken from `vocabulary`, best first, or nothing when no
/// word is close enough. When some vocabulary word begins with `form` itself, `form` comes
/// first: the word is real, but the query as a whole matched nothing, so one of its words
/// is misspelled and this may be the one (`noise` for `noize`).
pub(crate) fn corrections(vocabulary: &Vocabulary, form: &Form) -> Vec<Form> {
    let n = form.len();
    // A number is meant as typed: `2021` is no typo of `2012`.
    if !(MIN_LEN..=MAX_LEN).contains(&n) || form.is_number() {
        return Vec::new();
    }
    let limit = allowed(n);
    let typed = &form.wide[..];
    // The first letter is trusted, except that the first two may be swapped.
    let (Some(first), Some(second)) = (bit_index(typed[0]), bit_index(typed[1])) else {
        return Vec::new();
    };
    let starts = [Some(first), (second != first).then_some(second)];

    // Spelling, its distance, and how many names have a word that begins with it.
    let mut found: HashMap<&[char], (u8, u32)> = HashMap::new();
    let mut known = false;
    for start in starts.into_iter().flatten() {
        for at in memchr_iter(start, &vocabulary.first) {
            if (vocabulary.len[at] as usize) + (limit as usize) < n
                || (form.mask & !vocabulary.mask[at]).count_ones() > limit as u32
            {
                continue;
            }
            let word = vocabulary.word(at);
            let same_start = word[0] == typed[0];
            let swapped_start = word.len() > 1 && word[0] == typed[1] && word[1] == typed[0];
            if !same_start && !swapped_start {
                continue;
            }
            let (distance, len) = prefix_distance(typed, word);
            if distance == 0 {
                known = true;
            } else if distance <= limit && len >= MIN_LEN - 1 {
                let entry = found.entry(&word[..len]).or_insert((distance, 0));
                entry.0 = entry.0.min(distance);
                entry.1 = entry.1.saturating_add(vocabulary.count[at]);
            }
        }
    }
    let Some(closest) = found.values().map(|entry| entry.0).min() else {
        return Vec::new();
    };
    let mut best: Vec<(&[char], u32)> =
        found.into_iter().filter(|(_, entry)| entry.0 == closest).map(|(text, entry)| (text, entry.1)).collect();
    // Most frequent first; the text breaks ties so that the outcome does not depend on
    // the order of the hash map.
    best.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    best.truncate(MAX_CORRECTIONS);
    let typed = known.then(|| form.clone());
    typed.into_iter().chain(best.into_iter().map(|(text, _)| Form::new(text, closest))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vocab::vocabulary_of;

    fn distance(typed: &str, word: &str) -> (u8, usize) {
        prefix_distance(&typed.chars().collect::<Vec<_>>(), &word.chars().collect::<Vec<_>>())
    }

    #[test]
    fn one_edit_of_each_kind() {
        assert_eq!(distance("lantern", "lantern"), (0, 7));
        assert_eq!(distance("lanterm", "lantern"), (1, 7), "substitution");
        assert_eq!(distance("lanern", "lantern"), (1, 7), "missing letter");
        assert_eq!(distance("lanttern", "lantern"), (1, 7), "doubled letter");
        assert_eq!(distance("lantenr", "lantern"), (1, 7), "swapped neighbours");
        assert_eq!(distance("lnatren", "lantern"), (2, 7), "two swaps");
    }

    #[test]
    fn the_beginning_of_a_word_is_enough() {
        // Still typing "lanterns": the typo is already there.
        assert_eq!(distance("lamte", "lanterns"), (1, 5));
        assert_eq!(distance("lant", "lanterns"), (0, 4));
        // Of equally close beginnings the longest one is taken.
        assert_eq!(distance("lantx", "lanterns"), (1, 5));
    }

    #[test]
    fn unrelated_words_are_far() {
        assert!(distance("copper", "lantern").0 > 2);
        assert_eq!(distance("abc", ""), (3, 0));
    }

    fn corrected(vocabulary: &Vocabulary, typed: &str) -> Vec<String> {
        let form = Form::new(&typed.chars().collect::<Vec<_>>(), 0);
        corrections(vocabulary, &form).iter().map(|form| form.wide.iter().collect()).collect()
    }

    #[test]
    fn corrections_come_from_the_vocabulary() {
        let vocabulary = vocabulary_of(&["paper lanterns", "lantern light", "winter", "тихий свет"]);
        assert_eq!(corrected(&vocabulary, "lantenr"), ["lantern"]);
        assert_eq!(corrected(&vocabulary, "lanern"), ["lantern"]);
        assert_eq!(corrected(&vocabulary, "wintter"), ["winter"]);
        assert_eq!(corrected(&vocabulary, "тхий"), ["тихий"]);
        // The first two letters may be swapped, the first one may not be wrong.
        assert_eq!(corrected(&vocabulary, "apper"), ["paper"]);
        assert!(corrected(&vocabulary, "caper").is_empty());
    }

    #[test]
    fn a_real_word_is_kept_next_to_its_neighbours() {
        let vocabulary = vocabulary_of(&["noise floor", "noize band", "noize parade"]);
        assert_eq!(corrected(&vocabulary, "noise"), ["noise", "noize"]);
        assert_eq!(corrected(&vocabulary, "nois"), ["nois", "noiz"]);
    }

    #[test]
    fn no_correction_when_the_word_is_fine_or_hopeless() {
        let vocabulary = vocabulary_of(&["paper lanterns", "winter"]);
        assert!(corrected(&vocabulary, "lantern").is_empty(), "a vocabulary word begins with it, none is near");
        assert!(corrected(&vocabulary, "zzqxjk").is_empty());
        assert!(corrected(&vocabulary, "pap").is_empty(), "too short to correct");
        assert!(corrected(&vocabulary, "wxnyer").is_empty(), "two edits are too many for six letters");
    }

    #[test]
    fn the_most_common_correction_comes_first() {
        let vocabulary = vocabulary_of(&["winder", "winter", "winter sun", "winter moon", "wander", "wintry"]);
        // "winter" by a substitution, in three names; "wintr(y)" by a deletion, in one.
        assert_eq!(corrected(&vocabulary, "wintxr"), ["winter", "wintr"]);
    }

    #[test]
    fn long_words_allow_two_edits() {
        let vocabulary = vocabulary_of(&["constellation"]);
        assert_eq!(corrected(&vocabulary, "constelation"), ["constellation"]);
        assert_eq!(corrected(&vocabulary, "constelaton"), ["constellation"]);
    }
}
