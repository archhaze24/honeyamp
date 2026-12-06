//! The vocabulary of the indexed names: every distinct word and how often it occurs.
//!
//! Typos are corrected against it, see [`typo`](crate::typo).

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use rayon::prelude::*;

use crate::text::{bit_index, char_bit};

/// Shortest and longest word kept, in characters.
pub(crate) const WORD_LEN: std::ops::RangeInclusive<usize> = 3..=32;

/// Words are told apart by a 64-bit hash of their text. Two different words sharing a hash
/// would be counted as one, which costs a correction candidate and nothing else.
fn hash_of(word: &str) -> u64 {
    // FNV-1a.
    word.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Hasher for keys that are hashes already.
#[derive(Default)]
struct Identity(u64);

impl Hasher for Identity {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = self.0 << 8 | *byte as u64;
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

struct Entry {
    hash: u64,
    start: u32,
    len: u8,
    count: u32,
}

/// The words one worker saw while building.
#[derive(Default)]
pub(crate) struct VocabularyPart {
    seen: HashMap<u64, u32, BuildHasherDefault<Identity>>,
    entries: Vec<Entry>,
    text: Vec<char>,
}

impl VocabularyPart {
    /// Counts the words of a folded name.
    pub(crate) fn add(&mut self, folded: &str) {
        for word in folded.split(' ') {
            let len = if word.is_ascii() { word.len() } else { word.chars().count() };
            if !WORD_LEN.contains(&len) {
                continue;
            }
            let hash = hash_of(word);
            match self.seen.get(&hash) {
                Some(entry) => self.entries[*entry as usize].count += 1,
                None => {
                    self.seen.insert(hash, self.entries.len() as u32);
                    self.entries.push(Entry { hash, start: self.text.len() as u32, len: len as u8, count: 1 });
                    self.text.extend(word.chars());
                }
            }
        }
    }
}

/// Distinct words, ordered by their hash.
#[derive(Default)]
pub(crate) struct Vocabulary {
    /// Mask bit index of each word's first character.
    pub(crate) first: Vec<u8>,
    pub(crate) len: Vec<u8>,
    pub(crate) mask: Vec<u64>,
    /// How many names contain the word.
    pub(crate) count: Vec<u32>,
    start: Vec<u32>,
    text: Vec<char>,
}

impl Vocabulary {
    /// Joins what the workers saw. Runs a parallel sort on the current thread pool.
    pub(crate) fn merge(parts: &[VocabularyPart]) -> Vocabulary {
        let mut all: Vec<(u64, u32, u32)> = parts
            .iter()
            .enumerate()
            .flat_map(|(part, words)| {
                words.entries.iter().enumerate().map(move |(entry, word)| (word.hash, part as u32, entry as u32))
            })
            .collect();
        all.par_sort_unstable();
        let mut vocabulary = Vocabulary::default();
        let mut last = None;
        for (hash, part, entry) in all {
            let source = &parts[part as usize];
            let word = &source.entries[entry as usize];
            if last == Some(hash) {
                if let Some(count) = vocabulary.count.last_mut() {
                    *count = count.saturating_add(word.count);
                }
                continue;
            }
            last = Some(hash);
            let text = &source.text[word.start as usize..word.start as usize + word.len as usize];
            let Some(first) = text.first().and_then(|c| bit_index(*c)) else { continue };
            vocabulary.first.push(first);
            vocabulary.len.push(word.len);
            vocabulary.mask.push(text.iter().fold(0, |mask, c| mask | char_bit(*c)));
            vocabulary.count.push(word.count);
            vocabulary.start.push(vocabulary.text.len() as u32);
            vocabulary.text.extend_from_slice(text);
        }
        vocabulary
    }

    /// Number of distinct words.
    pub(crate) fn len(&self) -> usize {
        self.len.len()
    }

    pub(crate) fn word(&self, word: usize) -> &[char] {
        let start = self.start[word] as usize;
        &self.text[start..start + self.len[word] as usize]
    }

    /// Heap memory in use, in bytes.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.first.capacity()
            + self.len.capacity()
            + self.mask.capacity() * 8
            + (self.count.capacity() + self.start.capacity() + self.text.capacity()) * 4
    }
}

#[cfg(test)]
pub(crate) fn vocabulary_of(names: &[&str]) -> Vocabulary {
    let mut part = VocabularyPart::default();
    for name in names {
        part.add(name);
    }
    Vocabulary::merge(&[part])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(vocabulary: &Vocabulary) -> Vec<(String, u32)> {
        let mut words: Vec<(String, u32)> = (0..vocabulary.len())
            .map(|word| (vocabulary.word(word).iter().collect(), vocabulary.count[word]))
            .collect();
        words.sort();
        words
    }

    #[test]
    fn distinct_words_with_counts_across_parts() {
        let mut first = VocabularyPart::default();
        first.add("quiet water");
        first.add("quiet harbor");
        let mut second = VocabularyPart::default();
        second.add("белый шум");
        second.add("water of a to");
        let vocabulary = Vocabulary::merge(&[first, second]);
        assert_eq!(
            words(&vocabulary),
            [
                ("harbor".to_string(), 1),
                ("quiet".to_string(), 2),
                ("water".to_string(), 2),
                ("белый".to_string(), 1),
                ("шум".to_string(), 1)
            ]
        );
        let quiet = (0..vocabulary.len()).find(|word| vocabulary.word(*word) == ['q', 'u', 'i', 'e', 't']).unwrap();
        assert_eq!(vocabulary.first[quiet], bit_index('q').unwrap());
        assert_eq!(vocabulary.len[quiet], 5);
        assert_eq!(vocabulary.mask[quiet], "quiet".chars().fold(0, |mask, c| mask | char_bit(c)));
    }

    #[test]
    fn short_and_endless_words_stay_out() {
        let endless = "x".repeat(40);
        let vocabulary = vocabulary_of(&["a to the end", &endless, ""]);
        assert_eq!(words(&vocabulary), [("end".to_string(), 1), ("the".to_string(), 1)]);
    }

    #[test]
    fn the_order_does_not_depend_on_how_the_work_was_split() {
        let names = ["quiet water", "paper boats", "harbor lights", "quiet harbor"];
        let whole = vocabulary_of(&names);
        let mut parts = [VocabularyPart::default(), VocabularyPart::default()];
        for (at, name) in names.iter().enumerate() {
            parts[(at + 1) % 2].add(name);
        }
        let split = Vocabulary::merge(&parts);
        assert_eq!(whole.text, split.text);
        assert_eq!(whole.count, split.count);
    }
}
