//! AAC priming and padding in MP4. Symphonia 0.6 reads the media timeline without
//! applying the edit list or the iTunSMPB tag.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

use symphonia::core::formats::FormatReader;
use symphonia::core::meta::RawValue;
use symphonia::core::units::TimeBase;

use super::rescale;

pub(super) fn playable_range(
    format: &mut dyn FormatReader,
    path: Option<&Path>,
    track_id: u32,
    time_base: TimeBase,
    sample_rate: u32,
    media_end: Option<i64>,
) -> Option<(i64, i64)> {
    let smpb = format.metadata().current().and_then(|revision| {
        revision.media.tags.iter().find_map(|tag| {
            if tag.raw.key.eq_ignore_ascii_case("com.apple.iTunes:iTunSMPB")
                && let RawValue::String(value) = &tag.raw.value
            {
                return smpb_range(value, media_end);
            }
            None
        })
    });
    if smpb.is_some() {
        return smpb;
    }

    let file = File::open(path?).ok()?;
    let file_end = file.metadata().ok()?.len();
    let (media_start, duration, movie_scale) = read_edit(&mut BufReader::new(file), file_end, track_id)?;
    let rate = u64::from(sample_rate);
    let start = rescale(media_start, rate * u64::from(time_base.numer.get()), u64::from(time_base.denom.get()));
    let movie_scale = u64::from(movie_scale);
    let mut end = start.checked_add(rescale(duration, rate, movie_scale))?;
    if let Some(media_end) = media_end {
        // A movie timescale (often 1 kHz) cannot always represent the exact duration.
        // Preserve the more precise media end when it agrees within one movie tick.
        let tick = rate.div_ceil(movie_scale);
        if end.abs_diff(media_end) <= tick {
            end = media_end;
        }
        end = end.min(media_end);
    }
    (end > start).then_some((start, end))
}

fn smpb_range(value: &str, media_end: Option<i64>) -> Option<(i64, i64)> {
    let mut fields = value.split_ascii_whitespace().skip(1);
    let mut hex = || i64::from_str_radix(fields.next()?, 16).ok().filter(|&value| value >= 0);
    let start = hex()?;
    let _padding = hex()?;
    let frames = hex()?;
    let end = start.checked_add(frames)?;
    (frames > 0 && media_end.is_none_or(|media_end| end <= media_end)).then_some((start, end))
}

/// Finds a direct child box, validating its bounds before seeking or reading its payload.
fn find_box(reader: &mut (impl Read + Seek), parent: Range<u64>, kind: &[u8; 4]) -> Option<Range<u64>> {
    let mut offset = parent.start;
    while parent.end.saturating_sub(offset) >= 8 {
        reader.seek(SeekFrom::Start(offset)).ok()?;
        let [a, b, c, d, k, l, m, n] = read_bytes(reader)?;
        let size = u32::from_be_bytes([a, b, c, d]);
        let (size, header) = match size {
            0 => (parent.end - offset, 8),
            1 if parent.end - offset >= 16 => (u64::from_be_bytes(read_bytes(reader)?), 16),
            1 => return None,
            _ => (u64::from(size), 8),
        };
        let end = offset.checked_add(size)?;
        if size < header || end > parent.end {
            return None;
        }
        if &[k, l, m, n] == kind {
            return Some(offset + header..end);
        }
        offset = end;
    }
    None
}

fn read_bytes<const N: usize>(reader: &mut impl Read) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Reads the track ID or movie timescale, at the same offset in tkhd and mvhd.
fn read_header_field(reader: &mut (impl Read + Seek), payload: Range<u64>) -> Option<u32> {
    if payload.end == payload.start {
        return None;
    }
    reader.seek(SeekFrom::Start(payload.start)).ok()?;
    let skip = match read_bytes::<1>(reader)?[0] {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    if payload.end - payload.start < skip + 4 {
        return None;
    }
    reader.seek(SeekFrom::Start(payload.start + skip)).ok()?;
    Some(u32::from_be_bytes(read_bytes(reader)?))
}

fn read_edit(reader: &mut (impl Read + Seek), file_end: u64, track_id: u32) -> Option<(i64, i64, u32)> {
    let movie = find_box(reader, 0..file_end, b"moov")?;
    let header = find_box(reader, movie.clone(), b"mvhd")?;
    let movie_scale = read_header_field(reader, header)?;
    if movie_scale == 0 {
        return None;
    }
    let mut children = movie;
    while let Some(track) = find_box(reader, children.clone(), b"trak") {
        children.start = track.end;
        let Some(header) = find_box(reader, track.clone(), b"tkhd") else { continue };
        if read_header_field(reader, header) != Some(track_id) {
            continue;
        }
        let edit_container = find_box(reader, track, b"edts")?;
        let edits = find_box(reader, edit_container, b"elst")?;
        if edits.end - edits.start < 8 {
            return None;
        }
        reader.seek(SeekFrom::Start(edits.start)).ok()?;
        let [version, _, _, _] = read_bytes(reader)?;
        let count = u32::from_be_bytes(read_bytes(reader)?);
        // A single, normal-rate media edit is enough to express encoder delay and padding.
        // An arbitrary edit timeline (gaps, repeats, rate edits) needs a different playback model.
        if count != 1 {
            return None;
        }
        let (duration, start) = match version {
            0 if edits.end - edits.start >= 20 => {
                (i64::from(u32::from_be_bytes(read_bytes(reader)?)), i64::from(i32::from_be_bytes(read_bytes(reader)?)))
            }
            1 if edits.end - edits.start >= 28 => {
                (i64::try_from(u64::from_be_bytes(read_bytes(reader)?)).ok()?, i64::from_be_bytes(read_bytes(reader)?))
            }
            _ => return None,
        };
        let rate = read_bytes::<4>(reader)?;
        return (rate == [0, 1, 0, 0] && start >= 0 && duration > 0).then_some((start, duration, movie_scale));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::smpb_range;

    #[test]
    fn itunes_priming_and_playable_length() {
        let tag = " 00000000 00000840 000001C0 0000000000003000 00000000";
        assert_eq!(smpb_range(tag, Some(0x3a00)), Some((0x840, 0x3840)));
        assert_eq!(smpb_range(tag, Some(0x3800)), None);
        assert_eq!(smpb_range("00000000 bad-tag", None), None);
        assert_eq!(smpb_range("0 -840 100 3000", None), None);
    }
}
