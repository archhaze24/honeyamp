//! Rewrite only the comment and setup pages of a single Opus or Vorbis stream.
//! Keep audio page boundaries intact so even the last packet's trim survives.

use std::io::{self, Read, Write};

const CONTINUED: u8 = 1;
const BOS: u8 = 2;
const EOS: u8 = 4;
const MAX_HEADERS: usize = 32 * 1024 * 1024;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid or unsupported Ogg stream")
}

fn crc(bytes: &[u8]) -> u32 {
    // Ogg uses the non-reflected polynomial with no initial or final XOR.
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut value = (i as u32) << 24;
            let mut bit = 0;
            while bit < 8 {
                value = (value << 1) ^ if value >> 31 == 0 { 0 } else { 0x04c1_1db7 };
                bit += 1;
            }
            table[i] = value;
            i += 1;
        }
        table
    };
    bytes.iter().fold(0, |sum, &byte| (sum << 8) ^ TABLE[((sum >> 24) as u8 ^ byte) as usize])
}

struct Page(Vec<u8>);

impl Page {
    fn lacing(&self) -> &[u8] {
        &self.0[27..27 + self.0[26] as usize]
    }

    fn body(&self) -> &[u8] {
        &self.0[27 + self.0[26] as usize..]
    }

    fn read(input: &mut impl Read, previous: Option<&Self>) -> io::Result<Self> {
        let mut bytes = vec![0; 27];
        input.read_exact(&mut bytes)?;
        let flags = bytes[5];
        if &bytes[..5] != b"OggS\0" || flags > 7 || bytes[26] == 0 {
            return Err(invalid());
        }
        let mut sequence = 0;
        if let Some(prev) = previous {
            let continued = prev.lacing().last() == Some(&255);
            if flags & BOS != 0 || (flags & CONTINUED != 0) != continued || prev.0[14..18] != bytes[14..18] {
                return Err(invalid());
            }
            sequence = u32::from_le_bytes(prev.0[18..22].try_into().unwrap()).wrapping_add(1);
        } else if flags != BOS {
            return Err(invalid());
        }
        if bytes[18..22] != sequence.to_le_bytes() {
            return Err(invalid());
        }
        let start = 27 + bytes[26] as usize;
        bytes.resize(start, 0);
        input.read_exact(&mut bytes[27..])?;
        let size: usize = bytes[27..].iter().map(|&n| n as usize).sum();
        bytes.resize(start + size, 0);
        input.read_exact(&mut bytes[start..])?;
        let checksum = u32::from_le_bytes(bytes[22..26].try_into().unwrap());
        bytes[22..26].fill(0);
        if crc(&bytes) != checksum {
            return Err(invalid());
        }
        bytes[22..26].copy_from_slice(&checksum.to_le_bytes());
        Ok(Self(bytes))
    }

    fn emit(&mut self, output: &mut impl Write, sequence: &mut u32) -> io::Result<()> {
        // The next input page must still follow the original sequence.
        let original: [u8; 8] = self.0[18..26].try_into().unwrap();
        self.0[18..22].copy_from_slice(&sequence.to_le_bytes());
        self.0[22..26].fill(0);
        let checksum = crc(&self.0);
        self.0[22..26].copy_from_slice(&checksum.to_le_bytes());
        *sequence = sequence.wrapping_add(1);
        output.write_all(&self.0)?;
        self.0[18..26].copy_from_slice(&original);
        Ok(())
    }
}

fn headers(input: &mut impl Read, page: &mut Page, vorbis: bool) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut tags = Vec::new();
    let mut setup = Vec::new();
    let mut in_setup = false;
    loop {
        *page = Page::read(input, Some(page))?;
        if page.0[5] & EOS != 0 || tags.len() + setup.len() + page.body().len() > MAX_HEADERS {
            return Err(invalid());
        }
        let mut body = page.body();
        for (index, &lace) in page.lacing().iter().enumerate() {
            let (part, rest) = body.split_at(lace as usize);
            body = rest;
            let packet = if in_setup { &mut setup } else { &mut tags };
            packet.extend_from_slice(part);
            if lace < 255 {
                if vorbis && !in_setup {
                    in_setup = true;
                } else {
                    if index + 1 != page.lacing().len() || (vorbis && !setup.starts_with(b"\x05vorbis")) {
                        return Err(invalid());
                    }
                    return Ok((tags, setup));
                }
            }
        }
    }
}

fn emit_headers(
    output: &mut impl Write,
    sequence: &mut u32,
    page: &Page,
    signature: &[u8],
    comments: &[u8],
    setup: &[u8],
) -> io::Result<()> {
    let mut lacing = Vec::new();
    for size in [signature.len() + comments.len(), setup.len()].into_iter().filter(|&n| n != 0) {
        lacing.extend(std::iter::repeat_n(255, size / 255));
        lacing.push((size % 255) as u8);
    }
    let mut body = signature.iter().chain(comments).chain(setup).copied();
    let mut flags = 0;
    for chunk in lacing.chunks(255) {
        let mut bytes = page.0[..27].to_vec();
        bytes[5] = flags;
        bytes[6..14].fill(if chunk.iter().all(|&n| n == 255) { 255 } else { 0 });
        bytes[26] = chunk.len() as u8;
        bytes.extend_from_slice(chunk);
        bytes.extend(body.by_ref().take(chunk.iter().map(|&n| n as usize).sum()));
        Page(bytes).emit(output, sequence)?;
        flags = if chunk.last() == Some(&255) { CONTINUED } else { 0 };
    }
    Ok(())
}

pub(super) fn write(
    input: &mut impl Read,
    output: &mut impl Write,
    lyrics: Option<&str>,
    picture: Option<&[u8]>,
) -> io::Result<bool> {
    let mut page = Page::read(input, None)?;
    if page.lacing().iter().position(|&n| n < 255) != Some(page.lacing().len() - 1) {
        return Err(invalid());
    }
    let signature: &[u8] = if page.body().starts_with(b"OpusHead") && page.body().len() >= 19 {
        b"OpusTags"
    } else if page.body().starts_with(b"\x01vorbis") && page.body().len() == 30 {
        b"\x03vorbis"
    } else {
        return Err(invalid());
    };
    output.write_all(&page.0)?;
    let (tags, setup) = headers(input, &mut page, signature == b"\x03vorbis")?;
    let data = tags.strip_prefix(signature).ok_or_else(invalid)?;
    if !setup.is_empty() && data.last().is_none_or(|b| b & 1 == 0) {
        return Err(invalid());
    }
    let Some(updated) = super::comments(data, lyrics, picture)? else {
        return Ok(false);
    };
    drop(tags);
    let mut sequence = 1;
    emit_headers(output, &mut sequence, &page, signature, &updated, &setup)?;
    let unchanged = page.0[18..22] == sequence.wrapping_sub(1).to_le_bytes();
    drop((updated, setup));
    loop {
        page = Page::read(input, Some(&page))?;
        if unchanged {
            output.write_all(&page.0)?;
        } else {
            page.emit(output, &mut sequence)?;
        }
        if page.0[5] & EOS != 0 {
            if page.lacing().last() == Some(&255) || input.read(&mut [0])? != 0 {
                return Err(invalid());
            }
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append(file: &mut Vec<u8>, mut number: u32, flags: u8, granule: u64, packets: &[&[u8]]) {
        let mut bytes = vec![0; 27];
        bytes[..4].copy_from_slice(b"OggS");
        bytes[5] = flags;
        bytes[6..14].copy_from_slice(&granule.to_le_bytes());
        bytes[14] = 71;
        bytes[26] = packets.len() as u8;
        bytes.extend(packets.iter().map(|p| u8::try_from(p.len()).unwrap()));
        for packet in packets {
            bytes.extend_from_slice(packet);
        }
        Page(bytes).emit(file, &mut number).unwrap();
    }

    fn stream(vorbis: bool) -> Vec<u8> {
        let mut file = Vec::new();
        if vorbis {
            let mut id = [0; 30];
            id[..7].copy_from_slice(b"\x01vorbis");
            append(&mut file, 0, BOS, 0, &[&id]);
            append(&mut file, 1, 0, 0, &[b"\x03vorbis\x01\0\0\0V\0\0\0\0\x01", b"\x05vorbis-setup"]);
        } else {
            let mut id = [0; 19];
            id[..10].copy_from_slice(b"OpusHead\x01\x02");
            append(&mut file, 0, BOS, 0, &[&id]);
            append(&mut file, 1, 0, 0, &[b"OpusTags\x01\0\0\0V\0\0\0\0\x01tail"]);
        }
        append(&mut file, 2, 0, 960, &[b"audio", &[42; 255]]);
        append(&mut file, 3, CONTINUED | EOS, 1731, &[b"end"]);
        file
    }

    #[test]
    fn large_picture_preserves_headers_and_audio_across_continuations() {
        assert_eq!(crc(b"123456789"), 0x89a1_897f);
        for vorbis in [false, true] {
            let original = stream(vorbis);
            let mut copy = Vec::new();
            let picture = vec![42; 100_000];
            assert!(write(&mut original.as_slice(), &mut copy, Some("words"), Some(&picture)).unwrap());
            let mut input = copy.as_slice();
            let mut page = Page::read(&mut input, None).unwrap();
            assert!(original.starts_with(&page.0));
            let (tags, setup) = headers(&mut input, &mut page, vorbis).unwrap();
            assert!(page.0[5] & CONTINUED != 0);
            assert!(tags.windows(5).any(|w| w == b"words"));
            assert!(tags.windows(5).any(|w| w == b"\x01\0\0\0V"));
            if vorbis {
                assert!(tags.ends_with(&[1]));
                assert_eq!(setup, b"\x05vorbis-setup");
            } else {
                assert!(tags.ends_with(b"\x01tail"));
            }
            let mut expected = Vec::new();
            append(&mut expected, 4, 0, 960, &[b"audio", &[42; 255]]);
            append(&mut expected, 5, CONTINUED | EOS, 1731, &[b"end"]);
            assert_eq!(input, expected);
            assert!(!write(&mut copy.as_slice(), &mut Vec::new(), Some("other"), Some(&picture)).unwrap());
        }
    }

    #[test]
    fn full_page_packet_ends_with_zero_length_segment_on_next_page() {
        let file = stream(false);
        let id = Page::read(&mut file.as_slice(), None).unwrap();
        let mut bytes = Vec::new();
        let comments = vec![0; 255 * 255 - 8];
        emit_headers(&mut bytes, &mut 1, &id, b"OpusTags", &comments, &[]).unwrap();
        let mut input = bytes.as_slice();
        let first = Page::read(&mut input, Some(&id)).unwrap();
        assert_eq!(&first.0[6..14], &[255; 8]);
        let second = Page::read(&mut input, Some(&first)).unwrap();
        assert_eq!(second.lacing(), &[0]);
        assert_eq!(&second.0[6..14], &[0; 8]);
        assert!(input.is_empty());
    }

    #[test]
    fn rejects_corrupt_truncated_out_of_sequence_and_chained_streams() {
        let file = stream(false);
        let mut corrupt = file.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        let mut gap = file[..file.len() - 31].to_vec();
        append(&mut gap, 4, CONTINUED | EOS, 1731, &[b"end"]);
        for bad in [corrupt, file[..file.len() - 1].to_vec(), gap, file.repeat(2)] {
            assert!(write(&mut bad.as_slice(), &mut Vec::new(), Some("words"), None).is_err());
        }
    }
}
