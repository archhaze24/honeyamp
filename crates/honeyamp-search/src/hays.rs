//! Flat storage of folded names and their contexts.
//!
//! Every record has three regions: the name and up to two contexts. All text lives in two
//! buffers, bytes for records that are pure ASCII and characters for the rest, which is the
//! form the matchers want and costs no allocation per record. Next to the text each record
//! keeps the character masks that reject most records before any matcher runs.

use crate::text::{Hay, char_bit, is_solo};

/// Flag in a record's offset: its text is in the character buffer.
const WIDE: u32 = 1 << 31;

#[derive(Clone, Copy)]
struct Loc {
    off: u32,
    lens: [u16; 3],
    letters: [u16; 3],
}

/// Folded text of many records, see the module documentation.
#[derive(Default)]
pub(crate) struct Hays {
    ascii: Vec<u8>,
    wide: Vec<char>,
    locs: Vec<Loc>,
    /// Characters present anywhere in the record: the first thing a scan looks at.
    pub(crate) any: Vec<u64>,
    /// Characters present in each region.
    pub(crate) masks: Vec<[u64; 3]>,
    /// Characters that start a word in each region.
    pub(crate) inits: Vec<[u64; 3]>,
}

/// Mask of all characters and mask of the characters that start a word.
fn masks_of(text: &str) -> (u64, u64) {
    let (mut mask, mut initials) = (0, 0);
    let mut boundary = true;
    for c in text.chars() {
        if c == ' ' {
            boundary = true;
            continue;
        }
        let bit = char_bit(c);
        let solo = !c.is_ascii() && is_solo(c);
        if boundary || solo {
            initials |= bit;
        }
        mask |= bit;
        boundary = solo;
    }
    (mask, initials)
}

impl Hays {
    pub(crate) fn len(&self) -> usize {
        self.locs.len()
    }

    #[inline]
    pub(crate) fn letters(&self, rec: usize, region: usize) -> usize {
        self.locs[rec].letters[region] as usize
    }

    /// Region `region` of record `rec`: 0 is the name, 1 and 2 are the contexts.
    #[inline]
    pub(crate) fn region(&self, rec: usize, region: usize) -> Hay<'_> {
        let loc = self.locs[rec];
        let start = (loc.off & !WIDE) as usize + loc.lens[..region].iter().map(|len| *len as usize).sum::<usize>();
        let end = start + loc.lens[region] as usize;
        if loc.off & WIDE == 0 { Hay::Ascii(&self.ascii[start..end]) } else { Hay::Wide(&self.wide[start..end]) }
    }

    /// Adds a record. Each region must be folded and at most `u16::MAX` characters long.
    pub(crate) fn push(&mut self, regions: [&str; 3]) {
        let ascii = regions.iter().all(|region| region.is_ascii());
        let mut lens = [0u16; 3];
        let off = if ascii {
            let off = self.ascii.len() as u32;
            for (len, region) in lens.iter_mut().zip(regions) {
                self.ascii.extend_from_slice(region.as_bytes());
                *len = region.len() as u16;
            }
            off
        } else {
            let off = self.wide.len() as u32;
            for (len, region) in lens.iter_mut().zip(regions) {
                let before = self.wide.len();
                self.wide.extend(region.chars());
                *len = (self.wide.len() - before) as u16;
            }
            off | WIDE
        };
        let letters = std::array::from_fn(|region| {
            lens[region] - memchr::memchr_iter(b' ', regions[region].as_bytes()).count() as u16
        });
        self.locs.push(Loc { off, lens, letters });
        let masks = regions.map(masks_of);
        self.any.push(masks[0].0 | masks[1].0 | masks[2].0);
        self.masks.push(masks.map(|region| region.0));
        self.inits.push(masks.map(|region| region.1));
    }

    /// Allocate the final buffers once, after workers have folded the text.
    pub(crate) fn for_parts<'a>(parts: impl Iterator<Item = &'a Hays>) -> Option<Self> {
        let (mut ascii, mut wide, mut records) = (0, 0, 0);
        for part in parts {
            ascii += part.ascii.len();
            wide += part.wide.len();
            records += part.len();
            if ascii >= WIDE as usize || wide >= WIDE as usize || records >= WIDE as usize {
                return None;
            }
        }
        Some(Self {
            ascii: Vec::with_capacity(ascii),
            wide: Vec::with_capacity(wide),
            locs: Vec::with_capacity(records),
            any: Vec::with_capacity(records),
            masks: Vec::with_capacity(records),
            inits: Vec::with_capacity(records),
        })
    }

    /// Appends a part counted by [`Hays::for_parts`].
    pub(crate) fn append(&mut self, other: Hays) {
        let bases = [self.ascii.len() as u32, self.wide.len() as u32];
        let moved = |off: u32| off + if off & WIDE == 0 { bases[0] } else { bases[1] };
        self.ascii.extend_from_slice(&other.ascii);
        self.wide.extend_from_slice(&other.wide);
        self.locs.extend(other.locs.into_iter().map(|loc| Loc { off: moved(loc.off), ..loc }));
        self.any.extend_from_slice(&other.any);
        self.masks.extend_from_slice(&other.masks);
        self.inits.extend_from_slice(&other.inits);
    }

    /// Heap memory in use, in bytes.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.ascii.capacity()
            + self.wide.capacity() * 4
            + self.locs.capacity() * size_of::<Loc>()
            + self.any.capacity() * 8
            + (self.masks.capacity() + self.inits.capacity()) * 24
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(hay: Hay<'_>) -> String {
        match hay {
            Hay::Ascii(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            Hay::Wide(chars) => chars.iter().collect(),
        }
    }

    #[test]
    fn regions_round_trip_in_both_buffers() {
        let mut hays = Hays::default();
        hays.push(["quiet water", "the tin foxes", ""]);
        hays.push(["долгая зима", "тихий свет", "live"]);
        hays.push(["lanterns", "", ""]);
        assert_eq!(hays.len(), 3);
        assert_eq!(text(hays.region(0, 0)), "quiet water");
        assert_eq!(text(hays.region(0, 1)), "the tin foxes");
        assert_eq!(text(hays.region(0, 2)), "");
        assert!(matches!(hays.region(1, 0), Hay::Wide(_)));
        assert_eq!(text(hays.region(1, 1)), "тихий свет");
        assert_eq!(text(hays.region(1, 2)), "live");
        assert_eq!(text(hays.region(2, 0)), "lanterns");
        assert_eq!(hays.region(1, 0).len(), 11);
    }

    #[test]
    fn masks_tell_regions_apart_and_initials_from_the_rest() {
        let mut hays = Hays::default();
        hays.push(["quiet water", "foxes", "den"]);
        let [name, artist, album] = hays.masks[0];
        assert_ne!(name & char_bit('t'), 0);
        assert_eq!(name & char_bit('x'), 0);
        assert_ne!(artist & char_bit('x'), 0);
        assert_eq!(album, char_bit('d') | char_bit('e') | char_bit('n'));
        assert_eq!(hays.inits[0], [char_bit('q') | char_bit('w'), char_bit('f'), char_bit('d')]);
        // Every character of a script without spaces starts a word.
        assert_eq!(masks_of("静かな").1, masks_of("静かな").0);
    }

    #[test]
    fn append_keeps_the_text() {
        let mut first = Hays::default();
        first.push(["quiet water", "", ""]);
        first.push(["белый шум", "", ""]);
        let mut second = Hays::default();
        second.push(["paper boats", "", ""]);
        second.push(["долгая зима", "", ""]);
        let mut joined = Hays::for_parts([&first, &second].into_iter()).unwrap();
        joined.append(first);
        joined.append(second);
        assert_eq!(text(joined.region(1, 0)), "белый шум");
        assert_eq!(text(joined.region(2, 0)), "paper boats");
        assert_eq!(text(joined.region(3, 0)), "долгая зима");
    }
}
