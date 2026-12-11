//! Core Audio Format (`.caf`): the audio properties and the `info` strings of one file.
//!
//! `lofty` cannot read the format, and what the library needs is small: the audio description
//! chunk, the length from the packet table, the size of the audio and the key and value
//! strings of the information chunk. Nothing else is read, and every size taken from the file
//! is checked against the length of the file before it is used.

use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

/// The longest information chunk that is read. Tags are a few hundred bytes; a bigger chunk is
/// skipped as if it were not there.
const MAX_INFO_BYTES: u64 = 1 << 20;

/// Size of a chunk's header: four bytes of type and a 64-bit size.
const CHUNK_HEADER_BYTES: u64 = 12;

/// What one CAF file says about its audio.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Caf {
    /// The four characters that name the codec: `lpcm`, `alac`, `aac `, `ima4`, ...
    pub format: [u8; 4],
    pub sample_rate: u32,
    pub channels: u32,
    /// Bits of one sample of linear PCM. 0 for the compressed formats.
    pub bits_per_channel: u32,
    /// The flags of the audio description. For `alac` they state the bit depth of the source.
    pub format_flags: u32,
    /// The frames that are played, when the file states them.
    pub frames: Option<u64>,
    /// Bytes of audio.
    pub audio_bytes: u64,
    /// The key and value strings of the information chunk, in file order.
    pub info: Vec<(String, String)>,
}

impl Caf {
    /// The playing time, zero when the file states no length.
    pub fn duration(&self) -> Duration {
        let Some(frames) = self.frames else { return Duration::ZERO };
        let rate = u128::from(self.sample_rate.max(1));
        let nanos = u128::from(frames) * 1_000_000_000 / rate;
        Duration::new((nanos / 1_000_000_000) as u64, (nanos % 1_000_000_000) as u32)
    }

    /// The average bitrate of the audio in kbit/s, zero when the length is not known.
    pub fn bitrate_kbps(&self) -> u32 {
        let millis = self.duration().as_millis();
        if millis == 0 {
            return 0;
        }
        u32::try_from(u128::from(self.audio_bytes) * 8 / millis).unwrap_or(u32::MAX)
    }

    /// The bits of one sample of the audio the file holds, when that is fixed: linear PCM, and
    /// Apple Lossless, which states the depth of its source in the format flags.
    pub fn bit_depth(&self) -> Option<u8> {
        match &self.format {
            b"lpcm" => u8::try_from(self.bits_per_channel).ok().filter(|&bits| bits > 0),
            b"alac" => match self.format_flags {
                1 => Some(16),
                2 => Some(20),
                3 => Some(24),
                4 => Some(32),
                _ => None,
            },
            _ => None,
        }
    }
}

fn big_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn big_i64(bytes: &[u8]) -> i64 {
    i64::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]])
}

/// Reads a CAF file. The error is a sentence for the user.
pub(crate) fn read<R: Read + Seek>(reader: &mut R) -> Result<Caf, String> {
    let io_error = |error: std::io::Error| error.to_string();
    let length = reader.seek(SeekFrom::End(0)).map_err(io_error)?;
    reader.seek(SeekFrom::Start(0)).map_err(io_error)?;

    let mut header = [0; 8];
    reader.read_exact(&mut header).map_err(|_| "the file is too short to be a CAF file".to_string())?;
    if &header[..4] != b"caff" {
        return Err("the file does not start with a CAF header".into());
    }
    if header[4..6] != [0, 1] {
        return Err(format!("CAF version {} is not known", u16::from_be_bytes([header[4], header[5]])));
    }

    let mut description = None;
    let mut frames = None;
    let mut priming_and_remainder = 0u64;
    let mut audio_bytes = None;
    let mut info = Vec::new();

    let mut position = 8u64;
    while length - position >= CHUNK_HEADER_BYTES {
        let mut chunk = [0; CHUNK_HEADER_BYTES as usize];
        reader.read_exact(&mut chunk).map_err(io_error)?;
        let size = big_i64(&chunk[4..]);
        let body = position + CHUNK_HEADER_BYTES;
        let left = length - body;
        // A data chunk can extend to the end of the file. A recording in progress
        // may also have an audio size larger than the bytes that have been written.
        let size = match u64::try_from(size) {
            Ok(size) if size <= left => size,
            _ if &chunk[..4] == b"data" && (size == -1 || size >= 0) => left,
            _ => return Err("a chunk extends past the end of the file".into()),
        };
        match &chunk[..4] {
            b"desc" if size >= 32 => {
                let mut fields = [0; 32];
                reader.read_exact(&mut fields).map_err(io_error)?;
                let rate = f64::from_be_bytes([
                    fields[0], fields[1], fields[2], fields[3], fields[4], fields[5], fields[6], fields[7],
                ]);
                if !rate.is_finite() || !(1.0..=f64::from(u32::MAX)).contains(&rate) {
                    return Err("the sample rate is not valid".into());
                }
                let channels = big_u32(&fields[24..]);
                if channels == 0 || channels > 1024 {
                    return Err("the channel count is not valid".into());
                }
                let (flags, bytes_per_packet, frames_per_packet) =
                    (big_u32(&fields[12..]), big_u32(&fields[16..]), big_u32(&fields[20..]));
                description = Some((
                    Caf {
                        format: [fields[8], fields[9], fields[10], fields[11]],
                        sample_rate: rate.round() as u32,
                        channels,
                        bits_per_channel: big_u32(&fields[28..]),
                        format_flags: flags,
                        frames: None,
                        audio_bytes: 0,
                        info: Vec::new(),
                    },
                    bytes_per_packet,
                    frames_per_packet,
                ));
                reader.seek(SeekFrom::Current((size - 32) as i64)).map_err(io_error)?;
            }
            b"pakt" if size >= 24 => {
                let mut fields = [0; 24];
                reader.read_exact(&mut fields).map_err(io_error)?;
                let valid_frames = u64::try_from(big_i64(&fields[8..])).unwrap_or(0);
                let priming = i32::from_be_bytes([fields[16], fields[17], fields[18], fields[19]]);
                let remainder = i32::from_be_bytes([fields[20], fields[21], fields[22], fields[23]]);
                if valid_frames > 0 {
                    frames = Some(valid_frames);
                }
                priming_and_remainder =
                    u64::from(priming.max(0).unsigned_abs()) + u64::from(remainder.max(0).unsigned_abs());
                reader.seek(SeekFrom::Current((size - 24) as i64)).map_err(io_error)?;
            }
            b"info" if (4..=MAX_INFO_BYTES).contains(&size) => {
                let mut bytes = vec![0; size as usize];
                reader.read_exact(&mut bytes).map_err(io_error)?;
                info = parse_info(&bytes);
            }
            b"data" if size >= 4 => {
                // The first four bytes are the edit count.
                audio_bytes = Some(size - 4);
                reader.seek(SeekFrom::Current(size as i64)).map_err(io_error)?;
            }
            _ => {
                reader.seek(SeekFrom::Current(size as i64)).map_err(io_error)?;
            }
        }
        position = body + size;
    }

    let (mut caf, bytes_per_packet, frames_per_packet) =
        description.ok_or_else(|| "the file has no audio description".to_string())?;
    let audio_bytes = audio_bytes.ok_or_else(|| "the file has no audio".to_string())?;
    // Without a packet table the length is that of the audio, which only has a fixed size per
    // frame in the formats without compression. The priming and remainder frames are part of
    // what is stored.
    if frames.is_none() && bytes_per_packet > 0 && frames_per_packet > 0 {
        let stored = (audio_bytes / u64::from(bytes_per_packet)).saturating_mul(u64::from(frames_per_packet));
        frames = Some(stored.saturating_sub(priming_and_remainder)).filter(|&frames| frames > 0);
    }
    caf.frames = frames;
    caf.audio_bytes = audio_bytes;
    caf.info = info;
    Ok(caf)
}

/// The information chunk: the number of entries, then a key and a value for each, both
/// strings ended by a zero byte.
fn parse_info(bytes: &[u8]) -> Vec<(String, String)> {
    let count = big_u32(bytes) as usize;
    let mut strings = bytes[4..].split(|&byte| byte == 0);
    let mut entries = Vec::new();
    for _ in 0..count {
        let (Some(key), Some(value)) = (strings.next(), strings.next()) else { break };
        entries.push((String::from_utf8_lossy(key).into_owned(), String::from_utf8_lossy(value).into_owned()));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn chunk(file: &mut Vec<u8>, kind: &[u8; 4], size: i64, body: &[u8]) {
        file.extend_from_slice(kind);
        file.extend_from_slice(&size.to_be_bytes());
        file.extend_from_slice(body);
    }

    fn description(format: &[u8; 4], bytes_per_packet: u32, frames_per_packet: u32, bits: u32) -> Vec<u8> {
        let mut body = 44_100f64.to_be_bytes().to_vec();
        body.extend_from_slice(format);
        for field in [2u32, bytes_per_packet, frames_per_packet, 2, bits] {
            body.extend_from_slice(&field.to_be_bytes());
        }
        body
    }

    fn file(chunks: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut bytes = b"caff\0\x01\0\0".to_vec();
        chunks(&mut bytes);
        bytes
    }

    #[test]
    fn pcm_length_comes_from_the_audio_and_the_packet_table_trims_it() {
        let pcm = file(|f| {
            chunk(f, b"desc", 32, &description(b"lpcm", 4, 1, 16));
            chunk(f, b"data", 4 + 4 * 1000, &[&[0; 4][..], &[0; 4000]].concat());
        });
        let caf = read(&mut Cursor::new(&pcm)).unwrap();
        assert_eq!((caf.frames, caf.audio_bytes, caf.bit_depth()), (Some(1000), 4000, Some(16)));

        let mut table = 0i64.to_be_bytes().to_vec();
        table.extend_from_slice(&900i64.to_be_bytes());
        table.extend_from_slice(&60i32.to_be_bytes());
        table.extend_from_slice(&40i32.to_be_bytes());
        let trimmed = file(|f| {
            chunk(f, b"desc", 32, &description(b"lpcm", 4, 1, 16));
            chunk(f, b"pakt", 24, &table);
            chunk(f, b"data", 4 + 4 * 1000, &[&[0; 4][..], &[0; 4000]].concat());
        });
        assert_eq!(read(&mut Cursor::new(&trimmed)).unwrap().frames, Some(900));
    }

    #[test]
    fn a_data_chunk_of_unknown_or_excessive_size_runs_to_the_end_of_the_file() {
        for size in [-1, i64::MAX] {
            let bytes = file(|f| {
                chunk(f, b"desc", 32, &description(b"lpcm", 4, 1, 16));
                chunk(f, b"data", size, &[&[0; 4][..], &[0; 400]].concat());
            });
            let caf = read(&mut Cursor::new(&bytes)).unwrap();
            assert_eq!((caf.frames, caf.audio_bytes), (Some(100), 400));
        }
    }

    #[test]
    fn info_strings_are_read_in_order() {
        let mut info = 2u32.to_be_bytes().to_vec();
        info.extend_from_slice(b"title\0A song\0artist\0Someone\0");
        let bytes = file(|f| {
            chunk(f, b"desc", 32, &description(b"alac", 0, 4096, 0));
            chunk(f, b"info", info.len() as i64, &info);
            chunk(f, b"data", 4, &[0; 4]);
        });
        let caf = read(&mut Cursor::new(&bytes)).unwrap();
        assert_eq!(caf.info, [("title".to_string(), "A song".to_string()), ("artist".into(), "Someone".into())]);
        assert_eq!(caf.frames, None);
    }

    #[test]
    fn an_entry_count_larger_than_the_strings_is_harmless() {
        let mut info = u32::MAX.to_be_bytes().to_vec();
        info.extend_from_slice(b"title\0A song\0artist");
        assert_eq!(parse_info(&info), [("title".to_string(), "A song".to_string())]);
    }

    #[test]
    fn files_that_are_not_caf_are_errors() {
        for bytes in [&b""[..], b"caff", b"RIFF\0\x01\0\0", b"caff\0\x02\0\0"] {
            assert!(read(&mut Cursor::new(bytes)).is_err());
        }
        let no_audio = file(|f| chunk(f, b"desc", 32, &description(b"lpcm", 4, 1, 16)));
        assert!(read(&mut Cursor::new(&no_audio)).is_err());
        let mut silent_rate = description(b"lpcm", 4, 1, 16);
        silent_rate[..8].copy_from_slice(&0f64.to_be_bytes());
        let bad_rate = file(|f| {
            chunk(f, b"desc", 32, &silent_rate);
            chunk(f, b"data", 4, &[0; 4]);
        });
        assert!(read(&mut Cursor::new(&bad_rate)).is_err());
    }
}
