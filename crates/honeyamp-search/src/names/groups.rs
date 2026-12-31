//! Reject groups of names before visiting the individual items.
//!
//! The masks in `Hays` give the letters present in one item. Transposing
//! them here gives the items containing one letter. Each bit represents
//! the same item in the title, artist, album and transliteration masks.
//! This is a conservative test. Only `score_variant` decides a match.

use std::ops::Range;

use rayon::prelude::*;

use super::{FieldWords, Interpretation, Kind, NO_KEY, Pass, SCAN_CHUNK, Section, Variant};

const LETTERS: usize = u64::BITS as usize;
const WIDTH: usize = u128::BITS as usize;

struct LetterGroup {
    letters: [[u128; LETTERS]; 3],
    initials: [[u128; LETTERS]; 3],
    own_artist: u128,
    valid: u128,
}

impl LetterGroup {
    fn build(section: &Section, range: Range<usize>, keys: bool) -> Self {
        let mut group = Self { letters: [[0; LETTERS]; 3], initials: [[0; LETTERS]; 3], own_artist: 0, valid: 0 };
        for (i, item) in range.enumerate() {
            let (hays, record) = if keys {
                let key = section.key_of[item];
                if key == NO_KEY {
                    continue;
                }
                (&section.key, key as usize)
            } else {
                (&section.main, item)
            };
            let add = |bits: &mut [u128; LETTERS], mut letters: u64| {
                while letters != 0 {
                    bits[letters.trailing_zeros() as usize] |= 1 << i;
                    letters &= letters - 1;
                }
            };
            for region in 0..3 {
                add(&mut group.letters[region], hays.masks[record][region]);
                add(&mut group.initials[region], hays.inits[record][region]);
            }
            group.valid |= 1 << i;
            if section.artist_differs[item] {
                group.own_artist |= 1 << i;
            }
        }
        group
    }

    fn possible(&self, kind: Kind, variant: &Variant, fields: Option<&FieldWords>) -> u128 {
        // A year or genre can satisfy a whole word. Check the actual field on the
        // surviving items, even if none of its letters appear in the text.
        let alone = kind.title_or_guest_only(variant);
        let fieldable = if !kind.allows_fields(variant) { 0 } else { fields.map_or(0, |f| f.fieldable) };
        let layout = variant.interpretation == Interpretation::OtherLayout;
        let mut usable = self.valid;
        for (at, atom) in variant.atoms.iter().enumerate() {
            if fieldable & (1 << at) != 0 {
                continue;
            }
            // Each word needs one spelling in one region. Intersect the letters
            // within a region, then take the union across spellings and regions.
            let mut found = 0;
            for form in &atom.forms {
                let boundary = form.needs_initial() || layout;
                let fit = |region: usize, mut candidates: u128| {
                    if boundary {
                        if form.first == 0 {
                            return 0;
                        }
                        candidates &= self.initials[region][form.first.trailing_zeros() as usize];
                    }
                    let mut need = form.mask;
                    while need != 0 && candidates != 0 {
                        candidates &= self.letters[region][need.trailing_zeros() as usize];
                        need &= need - 1;
                    }
                    candidates
                };
                found |= fit(0, usable);
                if form.len() >= 2 {
                    if alone {
                        found |= fit(1, usable & self.own_artist);
                    } else {
                        found |= fit(1, usable);
                        found |= fit(2, usable);
                    }
                }
            }
            if found == 0 {
                return 0;
            }
            usable = found;
        }
        usable
    }
}

struct Group {
    main: LetterGroup,
    key: Option<Box<LetterGroup>>,
}

impl Group {
    fn build(section: &Section, group: usize) -> Self {
        let start = group * WIDTH;
        let range = start..(start + WIDTH).min(section.len());
        let main = LetterGroup::build(section, range.clone(), false);
        let key = section.key_of[range.clone()]
            .iter()
            .any(|&key| key != NO_KEY)
            .then(|| Box::new(LetterGroup::build(section, range, true)));
        Self { main, key }
    }

    fn candidates(&self, kind: Kind, pass: &Pass<'_>) -> u128 {
        if !pass.has_text() {
            return self.main.valid;
        }
        let mut possible = 0;
        for (i, variant) in pass.main.iter().enumerate() {
            possible |= self.main.possible(kind, variant, pass.main_fields.get(i));
        }
        if let Some(key) = &self.key {
            for variant in pass.key {
                possible |= key.possible(kind, variant, None);
            }
        }
        possible
    }
}

#[derive(Default)]
pub(super) struct Groups(Vec<Group>);

impl Groups {
    pub(super) fn build(section: &Section) -> Self {
        let count = section.len().div_ceil(WIDTH);
        Self(
            (0..count)
                .into_par_iter()
                .with_min_len(SCAN_CHUNK / WIDTH)
                .map(|group| Group::build(section, group))
                .collect(),
        )
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.0.capacity() * size_of::<Group>()
            + self.0.iter().filter(|g| g.key.is_some()).count() * size_of::<LetterGroup>()
    }

    /// Keep section order, including for a scan with only filters. Chunk boundaries
    /// align with groups, and the final group's valid bits stop at the section end.
    pub(super) fn candidates(&self, kind: Kind, range: Range<usize>, pass: &Pass<'_>) -> impl Iterator<Item = usize> {
        const { assert!(SCAN_CHUNK.is_multiple_of(WIDTH)) };
        debug_assert!(range.start.is_multiple_of(WIDTH));
        range.step_by(WIDTH).flat_map(move |start| {
            let mut candidates = self.0[start / WIDTH].candidates(kind, pass);
            std::iter::from_fn(move || {
                if candidates == 0 {
                    return None;
                }
                let item = start + candidates.trailing_zeros() as usize;
                candidates &= candidates - 1;
                Some(item)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Cancel, SearchOptions};
    use crate::names::{Item, NameIndex};
    use crate::query::Query;

    #[test]
    fn grouped_search_matches_a_full_scan() {
        let items: Vec<_> = Kind::ALL
            .into_iter()
            .flat_map(|kind| {
                (0..=2 * WIDTH).map(move |id| {
                    let edge = matches!(id % WIDTH, 0 | 63 | 64 | 127);
                    Item {
                        artist: Some(if edge { "Свет" } else { "Café" }),
                        artist_differs: id % 2 == 0,
                        album: Some("Ocean"),
                        year: Some(if edge { 1998 } else { 2019 }),
                        genres: if edge { &["Night jazz"] } else { &["Pop"] },
                        ..Item::new(kind, id as u64, if edge { "Путь" } else { "Blue 一" })
                    }
                })
            })
            .collect();

        let index = NameIndex::build(&items).unwrap();
        let mut full = NameIndex::build(&items).unwrap();
        // Admit every item with a valid record. The ordinary scorer still checks
        // word boundaries, regions, alternate spellings and the item's fields.
        for section in &mut full.sections {
            for group in &mut section.groups.0 {
                for masks in std::iter::once(&mut group.main).chain(group.key.as_deref_mut()) {
                    masks.letters.fill([masks.valid; LETTERS]);
                    masks.initials.fill([masks.valid; LETTERS]);
                    masks.own_artist = masks.valid;
                }
            }
        }

        let cancel = Cancel::new();
        let options = SearchOptions::default();
        for input in [
            "п",
            "путь",
            "genm",
            "put",
            "svet",
            "свет",
            "blue cafe",
            "ocean blue",
            "путь 1998",
            "night jazz",
            "jazz путь",
            "1998",
            "year:1998",
            "genre:pop",
            "一",
            "bule",
            "not present",
        ] {
            let query = Query::parse(input);
            assert_eq!(index.matching(&query, &cancel).unwrap(), full.matching(&query, &cancel).unwrap(), "{input}");
            assert_eq!(
                index.search(&query, &options, &cancel).unwrap(),
                full.search(&query, &options, &cancel).unwrap(),
                "{input}"
            );
        }
    }
}
