//! Preserve all FLAC metadata blocks and the audio frames that follow them.
use super::{comments, invalid};
use std::io::{self, Read, Write};

pub(super) fn write(
    input: &mut impl Read,
    output: &mut impl Write,
    lyrics: Option<&str>,
    picture: Option<&[u8]>,
) -> io::Result<bool> {
    let mut magic = [0; 4];
    input.read_exact(&mut magic)?;
    if &magic != b"fLaC" {
        return Err(invalid());
    }
    let mut blocks = Vec::new();
    let mut budget = 32 * 1024 * 1024_usize;
    let mut tags = None;
    let mut has_picture = false;
    loop {
        let mut header = [0; 4];
        input.read_exact(&mut header)?;
        let kind = header[0] & 127;
        let size = u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
        if blocks.len() >= 4096
            || size > budget
            || kind == 127
            || (kind == 0) != blocks.is_empty()
            || (kind == 0 && size != 34)
        {
            return Err(invalid());
        }
        budget -= size;
        if kind == 4 && tags.replace(blocks.len()).is_some() {
            return Err(invalid());
        }
        has_picture |= kind == 6;
        let mut data = vec![0; size];
        input.read_exact(&mut data)?;
        if kind == 4 && picture.is_some() {
            // Some encoders keep legacy cover art in a comment.
            has_picture |= super::inspect(&data)?.has_picture;
        }
        blocks.push((kind, data));
        if header[0] & 128 != 0 {
            break;
        }
    }

    let mut changed = false;
    if lyrics.is_some() {
        let idx = tags.unwrap_or_else(|| {
            blocks.push((4, b"\x08\0\0\0honeyamp\0\0\0\0".to_vec()));
            blocks.len() - 1
        });
        if let Some(updated) = comments(&blocks[idx].1, lyrics, None)? {
            blocks[idx].1 = updated;
            changed = true;
        }
    }
    if let Some(data) = picture.filter(|_| !has_picture) {
        blocks.push((6, data.to_vec()));
        changed = true;
    }
    if !changed {
        return Ok(false);
    }
    output.write_all(&magic)?;
    let last = blocks.len() - 1;
    for (index, (kind, data)) in blocks.into_iter().enumerate() {
        if data.len() > 0xff_ffff {
            return Err(invalid());
        }
        let mut header = (data.len() as u32).to_be_bytes();
        header[0] = kind | if index == last { 128 } else { 0 };
        output.write_all(&header)?;
        output.write_all(&data)?;
    }
    if io::copy(input, output)? == 0 {
        return Err(invalid());
    }
    Ok(true)
}
