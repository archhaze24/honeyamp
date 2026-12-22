//! Append missing frames to a plain ID3v2 tag. Keep unknown frames and the entire
//! MPEG stream (including any trailing tags) byte for byte.

use std::io::{self, Read, Write};

const MAX_TAG: usize = 32 * 1024 * 1024;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unsupported MP3 or ID3 layout")
}

fn size(bytes: &[u8], version: u8) -> io::Result<usize> {
    let mut value = 0;
    for &byte in bytes {
        if version == 4 && byte >= 128 {
            return Err(invalid());
        }
        value = (value << if version == 4 { 7 } else { 8 }) | usize::from(byte);
    }
    Ok(value)
}

fn encode_size(mut value: usize, version: u8) -> [u8; 4] {
    if version == 3 {
        return (value as u32).to_be_bytes();
    }
    let mut bytes = [0; 4];
    for byte in bytes.iter_mut().rev() {
        *byte = (value & 127) as u8;
        value >>= 7;
    }
    bytes
}

// All aliases are ASCII. Read only the description, even for large TXXX values.
fn description(frame: &[u8]) -> io::Result<String> {
    let (encoding, data) = frame.split_first().ok_or_else(invalid)?;
    let mut name = String::new();
    let mut push = |unit: u16| {
        if let Ok(byte) = u8::try_from(unit)
            && byte.is_ascii_alphanumeric()
            && name.len() < 32
        {
            name.push(byte.to_ascii_uppercase() as char);
        }
    };
    match encoding {
        0 | 3 => {
            for &byte in data {
                if byte == 0 {
                    return Ok(name);
                }
                push(u16::from(byte));
            }
        }
        1 | 2 => {
            let little = *encoding == 1 && data.starts_with(&[0xff, 0xfe]);
            for &pair in data.as_chunks::<2>().0 {
                let unit = if little { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) };
                if unit == 0 {
                    return Ok(name);
                }
                push(unit);
            }
        }
        _ => return Err(invalid()),
    }
    Err(invalid())
}

fn scan(tag: &mut Vec<u8>, version: u8) -> io::Result<(bool, bool)> {
    let (mut lyrics, mut picture) = (false, false);
    let mut rest = tag.as_slice();
    while !rest.is_empty() && rest[0] != 0 {
        let (header, data) = rest.split_at_checked(10).ok_or_else(invalid)?;
        let id = &header[..4];
        let len = size(&header[4..8], version)?;
        if len == 0 || header[8..] != [0, 0] || !id.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return Err(invalid());
        }
        let (frame, next) = data.split_at_checked(len).ok_or_else(invalid)?;
        match id {
            b"APIC" => picture = true,
            b"USLT" | b"SYLT" => lyrics = true,
            b"TXXX" => match description(frame)?.as_str() {
                "LYRICS" | "UNSYNCEDLYRICS" | "SYNCEDLYRICS" => lyrics = true,
                "COVERART" | "METADATABLOCKPICTURE" => picture = true,
                _ => {}
            },
            // These may refer to absolute offsets, other tags or signed data.
            b"CHAP" | b"CTOC" | b"ASPI" | b"SEEK" | b"SIGN" => return Err(invalid()),
            _ => {}
        }
        rest = next;
    }
    if rest.iter().any(|&byte| byte != 0) {
        return Err(invalid());
    }
    tag.truncate(tag.len() - rest.len());
    Ok((lyrics, picture))
}

fn append(tag: &mut Vec<u8>, version: u8, id: &[u8; 4], parts: &[&[u8]]) -> io::Result<()> {
    let len = parts.iter().map(|part| part.len()).sum::<usize>();
    if tag.len() + 10 + len > MAX_TAG {
        return Err(invalid());
    }
    tag.extend(id);
    tag.extend(encode_size(len, version));
    tag.extend([0, 0]);
    for part in parts {
        tag.extend_from_slice(part);
    }
    Ok(())
}

pub(super) fn write(
    input: &mut impl Read,
    output: &mut impl Write,
    lyrics: Option<&str>,
    picture: Option<(&str, &[u8])>,
) -> io::Result<bool> {
    write_fields(input, output, lyrics, picture, &[])
}

/// Write service metadata without re-encoding audio or duplicating existing ID3 frames.
pub fn write_fields(
    input: &mut impl Read,
    output: &mut impl Write,
    lyrics: Option<&str>,
    picture: Option<(&str, &[u8])>,
    fields: &[(&[u8; 4], String)],
) -> io::Result<bool> {
    let mut prefix = [0; 10];
    input.read_exact(&mut prefix)?;
    let mut tag = Vec::new();
    let mut version = 4;
    if prefix.starts_with(b"ID3") {
        version = prefix[3];
        // Both versions use synchsafe tag sizes. Only v2.4 uses them for frames.
        let len = size(&prefix[6..], 4)?;
        if !matches!(version, 3 | 4) || prefix[4..6] != [0, 0] || len > MAX_TAG {
            return Err(invalid());
        }
        tag.resize(len, 0);
        input.read_exact(&mut tag)?;
        input.read_exact(&mut prefix)?;
    }
    // Require a Layer III header directly after the tag. In particular, never
    // prepend frames to a second, uninspected ID3 tag.
    if prefix[0] != 0xff
        || prefix[1] & 0xe6 != 0xe2
        || prefix[1] & 0x18 == 8
        || prefix[2] & 0xf0 == 0xf0
        || prefix[2] & 0x0c == 0x0c
    {
        return Err(invalid());
    }
    let (has_lyrics, has_picture) = scan(&mut tag, version)?;
    let before = tag.len();
    if !fields.is_empty() {
        let mut rest = tag.as_slice();
        let mut kept = Vec::new();
        // scan has already checked each frame boundary and removed padding.
        while !rest.is_empty() {
            let len = 10 + size(&rest[4..8], version)?;
            if !fields.iter().any(|(id, _)| rest[..4] == id[..] || (*id == b"TDRC" && &rest[..4] == b"TYER")) {
                kept.extend_from_slice(&rest[..len]);
            }
            rest = &rest[len..];
        }
        tag = kept;
        for (id, value) in fields {
            if value.contains('\0') {
                return Err(invalid());
            }
            if version == 3 {
                let bytes: Vec<_> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
                let id = if *id == b"TDRC" { b"TYER" } else { *id };
                append(&mut tag, version, id, &[b"\x01\xff\xfe", &bytes])?;
            } else {
                append(&mut tag, version, id, &[b"\x03", value.as_bytes()])?;
            }
        }
    }
    if let Some(text) = lyrics.filter(|_| !has_lyrics) {
        if text.len() > MAX_TAG / 2 || text.contains('\0') {
            return Err(invalid());
        }
        if version == 3 {
            let bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            append(&mut tag, version, b"USLT", &[b"\x01und\xff\xfe\0\0\xff\xfe", &bytes])?;
        } else {
            append(&mut tag, version, b"USLT", &[b"\x03und\0", text.as_bytes()])?;
        }
    }
    if let Some((mime, data)) = picture.filter(|_| !has_picture) {
        append(&mut tag, version, b"APIC", &[b"\0", mime.as_bytes(), b"\0\x03\0", data])?;
    }
    if fields.is_empty() && tag.len() == before {
        return Ok(false);
    }
    output.write_all(&[b'I', b'D', b'3', version, 0, 0])?;
    output.write_all(&encode_size(tag.len(), 4))?;
    output.write_all(&tag)?;
    output.write_all(&prefix)?;
    io::copy(input, output)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUDIO: &[u8] = b"\xff\xfb\x90\x64synthetic audio";

    #[test]
    fn service_fields_replace_old_values_and_keep_the_audio() {
        let mut first = Vec::new();
        write_fields(&mut &AUDIO[..], &mut first, None, None, &[(b"TIT2", "Old".into())]).unwrap();
        let mut tagged = Vec::new();
        let fields = [(b"TIT2", "Ночь".into()), (b"TRCK", "3".into()), (b"TDRC", "2020".into())];
        write_fields(&mut &first[..], &mut tagged, None, None, &fields).unwrap();
        assert_eq!(tagged.windows(4).filter(|v| *v == b"TIT2").count(), 1);
        assert!(!tagged.windows(3).any(|v| v == b"Old"));
        assert!(tagged.windows(8).any(|v| v == "Ночь".as_bytes()));
        assert!(tagged.ends_with(AUDIO));
    }

    #[test]
    fn untagged_gets_utf8_and_front_cover_once() {
        let cover = [42; 130];
        let picture = Some(("image/png", &cover[..]));
        let mut out = Vec::new();
        assert!(write(&mut &AUDIO[..], &mut out, Some("été"), picture).unwrap());
        assert!(out.starts_with(b"ID3\x04\0\0\0\0\x01\x2dUSLT\0\0\0\x0a\0\0\x03und\0"));
        assert_eq!(&out[25..30], "été".as_bytes());
        assert!(out[30..].starts_with(b"APIC\0\0\x01\x0f\0\0\0image/png\0\x03\0"));
        assert_eq!(&out[53..183], &cover);
        assert_eq!(&out[183..], AUDIO);
        assert!(!write(&mut out.as_slice(), &mut Vec::new(), Some("other"), picture).unwrap());
    }

    #[test]
    fn v23_keeps_frames_and_uses_utf16_and_binary_frame_sizes() {
        let title = b"TIT2\0\0\0\x02\0\0\0A";
        let source = [b"ID3\x03\0\0\0\0\0\x0e".as_slice(), title, b"\0\0", AUDIO].concat();
        let mut out = Vec::new();
        assert!(write(&mut source.as_slice(), &mut out, Some(&"Ж".repeat(60)), None).unwrap());
        assert_eq!(&out[..10], b"ID3\x03\0\0\0\0\x01\x18");
        assert_eq!(&out[10..22], title);
        assert!(out[22..].starts_with(b"USLT\0\0\0\x82\0\0\x01und\xff\xfe\0\0\xff\xfe\x16\x04"));
        assert_eq!(&out[162..], AUDIO);
    }

    #[test]
    fn user_lyrics_and_synchronized_lyrics_are_preserved() {
        for (id, value) in [
            (b"TXXX", b"\x03Synced Lyrics\0text".as_slice()),
            (b"TXXX", b"\x01\xff\xfeL\0y\0r\0i\0c\0s\0\0\0x\0"),
            (b"SYLT", b"existing"),
        ] {
            let mut tag = Vec::new();
            append(&mut tag, 4, id, &[value]).unwrap();
            assert_eq!(scan(&mut tag, 4).unwrap(), (true, false));
        }
    }

    #[test]
    fn refuses_unsafe_layouts() {
        for header in [
            b"ID3\x04\0\x80\0\0\0\0".as_slice(),
            b"ID3\x04\0\0\0\0\0\x80",
            b"ID3\x04\0\0\0\0\0\x0aAPIC\0\0\0\x01\0\0",
            b"ID3\x04\0\0\0\0\0\0ID3\x04\0\0\0\0\0\0",
        ] {
            let source = [header, AUDIO].concat();
            assert!(write(&mut source.as_slice(), &mut Vec::new(), Some("new"), None).is_err());
        }
    }
}
