//! Add local metadata to a disposable copy without re-encoding the audio.
//! The caller owns both streams and discards the output on false or error.

mod flac;
mod mp3;

/// Write a tagged MP3, ignoring an unavailable or unsupported cover.
pub fn write_mp3(
    input: &mut impl Read,
    output: &mut impl Write,
    cover: Option<&[u8]>,
    fields: &[(&[u8; 4], String)],
) -> io::Result<bool> {
    let picture = cover.and_then(|bytes| {
        let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
        let mime = match reader.format() {
            Some(ImageFormat::Jpeg) => "image/jpeg",
            Some(ImageFormat::Png) => "image/png",
            _ => return None,
        };
        reader.into_dimensions().ok()?;
        Some((mime, bytes))
    });
    mp3::write_fields(input, output, None, picture, fields)
}
mod ogg;

use crate::model::Codec;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader};
use std::io::{self, Cursor, Read, Write};

/// Read the original picture from an already opened track on the same release.
pub fn embedded_cover(file: std::fs::File, extension: &str) -> io::Result<Vec<u8>> {
    let format = crate::model::FileFormat::from_extension(extension).ok_or_else(invalid)?;
    crate::tags::picture_from_file(file, format).map_err(io::Error::other)?.ok_or_else(invalid)
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unsupported metadata layout")
}

fn take_u32(data: &mut &[u8]) -> io::Result<u32> {
    Ok(u32::from_le_bytes(data.split_off(..4).ok_or_else(invalid)?.try_into().unwrap()))
}

fn field<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let len = take_u32(data)? as usize;
    data.split_off(..len).ok_or_else(invalid)
}

// Preserve even unknown, empty and repeated comments, the vendor string,
// Vorbis framing bit and any Opus padding after the counted entries.
struct Comments<'a> {
    count_at: usize,
    count: u32,
    has_lyrics: bool,
    has_picture: bool,
    rest: &'a [u8],
}

fn inspect(data: &[u8]) -> io::Result<Comments<'_>> {
    let mut rest = data;
    field(&mut rest)?;
    let count_at = data.len() - rest.len();
    let count = take_u32(&mut rest)?;
    let mut has_lyrics = false;
    let mut has_picture = false;
    for _ in 0..count {
        let bytes = field(&mut rest)?;
        let name = bytes.split(|&b| b == b'=').next().unwrap_or_default();
        has_lyrics |= ["LYRICS", "SYNCEDLYRICS", "UNSYNCEDLYRICS", "SYNCED LYRICS", "UNSYNCED LYRICS"]
            .iter()
            .any(|key| name.eq_ignore_ascii_case(key.as_bytes()));
        has_picture |= name.eq_ignore_ascii_case(b"METADATA_BLOCK_PICTURE") || name.eq_ignore_ascii_case(b"COVERART");
    }
    Ok(Comments { count_at, count, has_lyrics, has_picture, rest })
}

fn comments(data: &[u8], lyrics: Option<&str>, picture: Option<&[u8]>) -> io::Result<Option<Vec<u8>>> {
    let Comments { count_at, count, has_lyrics, has_picture, rest } = inspect(data)?;
    let lyrics = lyrics.filter(|_| !has_lyrics);
    let picture = picture.filter(|_| !has_picture);
    if lyrics.is_none() && picture.is_none() {
        return Ok(None);
    }
    let mut result = data[..data.len() - rest.len()].to_vec();
    let new_count = count + u32::from(lyrics.is_some()) + u32::from(picture.is_some());
    result[count_at..count_at + 4].copy_from_slice(&new_count.to_le_bytes());
    let mut append = |key: &[u8], value: &[u8]| {
        result.extend(((key.len() + value.len()) as u32).to_le_bytes());
        result.extend_from_slice(key);
        result.extend_from_slice(value);
    };
    if let Some(text) = lyrics {
        append(b"LYRICS=", text.as_bytes());
    }
    if let Some(bytes) = picture {
        append(b"METADATA_BLOCK_PICTURE=", STANDARD.encode(bytes).as_bytes());
    }
    result.extend_from_slice(rest);
    Ok(Some(result))
}

// The same FLAC picture block is stored raw in FLAC and base64 in Ogg.
// A zero depth and palette size indicate unknown values.
fn picture_block(mime: &str, data: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut block = Vec::with_capacity(32 + mime.len() + data.len());
    block.extend(3u32.to_be_bytes());
    block.extend((mime.len() as u32).to_be_bytes());
    block.extend_from_slice(mime.as_bytes());
    for value in [0, width, height, 0, 0, data.len() as u32] {
        block.extend(value.to_be_bytes());
    }
    block.extend_from_slice(data);
    block
}

/// Write a track with any missing artwork and words supplied by the caller.
/// Returns false when no addition was needed. Only an Ok(true) output is usable.
pub fn write(
    codec: Codec,
    input: &mut impl Read,
    output: &mut impl Write,
    sidecar: Option<&[u8]>,
    cover: Option<&[u8]>,
) -> io::Result<bool> {
    let decoded = sidecar.map(crate::lrc::decode_bytes).transpose().map_err(|_| invalid())?;
    let text = decoded
        .as_deref()
        .map(|s| s.trim_start_matches('\u{feff}').trim_matches('\0'))
        .filter(|s| !s.trim().is_empty());
    if text.is_some_and(|s| s.contains('\0') || s.len() > 4 * 1024 * 1024) {
        return Err(invalid());
    }
    let artwork = if let Some(bytes) = cover {
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(invalid());
        }
        let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mime = match reader.format() {
            Some(ImageFormat::Jpeg) => "image/jpeg",
            Some(ImageFormat::Png) => "image/png",
            _ => return Err(invalid()),
        };
        let (width, height) = reader.into_dimensions().map_err(|_| invalid())?;
        Some((mime, bytes, width, height))
    } else {
        None
    };
    if text.is_none() && artwork.is_none() {
        return Ok(false);
    }
    if codec == Codec::Mp3 {
        return mp3::write(input, output, text, artwork.map(|(mime, bytes, ..)| (mime, bytes)));
    }
    let picture = artwork.map(|(mime, bytes, w, h)| picture_block(mime, bytes, w, h));
    match codec {
        Codec::Opus | Codec::Vorbis => ogg::write(input, output, text, picture.as_deref()),
        Codec::Flac => flac::write(input, output, text, picture.as_deref()),
        _ => Err(io::Error::new(io::ErrorKind::Unsupported, "cannot add tags to this format")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_additions_preserve_repeated_fields_empty_values_and_padding() {
        let mut data = b"\x03\0\0\0abc\x05\0\0\0".to_vec();
        for entry in ["ARTISTS=One", "ARTISTS=Two", "Unknown=", "R128_TRACK_GAIN=-42", "coverart=old"] {
            data.extend((entry.len() as u32).to_le_bytes());
            data.extend_from_slice(entry.as_bytes());
        }
        let end = data.len();
        data.extend_from_slice(b"\x01tail");
        let copy = comments(&data, Some("words"), Some(b"new")).unwrap().unwrap();
        assert_eq!(&copy[11..end], &data[11..end]);
        assert_eq!(&copy[end..], b"\x0c\0\0\0LYRICS=words\x01tail");
        assert_eq!(inspect(&copy).unwrap().count, 6);
        assert!(comments(&copy, Some("new"), Some(b"new")).unwrap().is_none());
        assert!(comments(&data[..end - 1], Some("new"), None).is_err());
    }
}
