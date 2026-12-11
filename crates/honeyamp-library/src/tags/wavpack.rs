use std::io::{Read, Seek, SeekFrom};

const INITIAL: u32 = 0x800;
const FINAL: u32 = 0x1000;
const MONO: u32 = 4;

// Lofty skips the channel metadata at standard sample rates. Count the mono
// and stereo blocks for a single sample range without reading their payloads.
pub(super) fn channels(reader: &mut (impl Read + Seek)) -> Option<u8> {
    let end = reader.seek(SeekFrom::End(0)).ok()?;
    let mut offset = 0;
    let mut group = None;
    let mut count = 0u8;
    for _ in 0..256 {
        reader.seek(SeekFrom::Start(offset)).ok()?;
        let mut bytes = [0; 32];
        reader.read_exact(&mut bytes).ok()?;
        let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let size = word(4);
        offset += u64::from(size) + 8;
        if &bytes[..4] != b"wvpk" || size < 24 || !size.is_multiple_of(2) || offset > end {
            return None;
        }
        let samples = word(20);
        if samples == 0 && group.is_none() {
            continue;
        }
        let flags = word(24);
        let range = (bytes[10], word(16), samples);
        if (flags & INITIAL != 0) != group.is_none() || *group.get_or_insert(range) != range {
            return None;
        }
        count = count.checked_add(if flags & MONO != 0 { 1 } else { 2 })?;
        if flags & FINAL != 0 {
            return Some(count);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn block(flags: u32) -> [u8; 36] {
        let mut bytes = [0; 36];
        bytes[..4].copy_from_slice(b"wvpk");
        bytes[4] = 28;
        bytes[20] = 100;
        bytes[24..28].copy_from_slice(&flags.to_le_bytes());
        bytes
    }

    #[test]
    fn counts_only_a_complete_matching_group() {
        let blocks = [block(INITIAL), block(MONO), block(MONO), block(FINAL)].concat();
        assert_eq!(channels(&mut Cursor::new(&blocks)), Some(6));
        assert_eq!(channels(&mut Cursor::new(&blocks[..143])), None);
        assert_eq!(channels(&mut Cursor::new(&blocks[36..])), None);
        for offset in [0, 4, 36 + 10, 36 + 16, 36 + 20, 36 + 25, 108 + 25] {
            let mut bad = blocks.clone();
            bad[offset] ^= if offset == 36 + 25 { 8 } else { 16 };
            assert_eq!(channels(&mut Cursor::new(bad)), None);
        }
    }
}
