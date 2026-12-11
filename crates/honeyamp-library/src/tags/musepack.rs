use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

use lofty::config::ParseOptions;
use lofty::file::AudioFile;
use lofty::musepack::{MpcFile, constants::MPC_OLD_GAIN_REF};
use oxideav_musepack::framing::{PacketKey, SV8_MAGIC};
use oxideav_musepack::packet_stream::{PacketSizeConvention, PacketStream};
use oxideav_musepack::rg_header::ReplayGainFields;
use oxideav_musepack::sh_header::StreamHeaderFields;
use oxideav_musepack::sv7_header::{SV7_MAX_BAND_INCLUSIVE, SV7_SAMPLES_PER_FRAME, Sv7HeaderFields};
use oxideav_musepack::sv8_crc::sv8_crc32;
use oxideav_musepack::synthesis::SYNTHESIS_PRIME_SAMPLES;

use super::{AudioInfo, Codec, Loudness, Parsed, ReadError, TagSet, parse_ape_tags};

struct Header {
    rate: u32,
    channels: u8,
    samples: u64,
    loudness: Loudness,
}

fn sv7(bytes: &[u8]) -> Option<Header> {
    let h = Sv7HeaderFields::parse(bytes).ok()?;
    if h.frame_count == 0
        || h.max_band > SV7_MAX_BAND_INCLUSIVE
        || u64::from(h.last_frame_samples) > SV7_SAMPLES_PER_FRAME
    {
        return None;
    }
    let samples =
        if h.true_gapless { h.effective_total_samples() } else { h.total_samples() - SYNTHESIS_PRIME_SAMPLES as u64 };
    // Signed hundredths of a dB and linear 16-bit peaks. Zero means unmeasured.
    let gain = |v: u16| (v != 0).then_some(f32::from(v as i16) / 100.0);
    let peak = |v: u16| (v != 0).then_some(f32::from(v) / 32768.0);
    let loudness = Loudness {
        replaygain_track_gain_db: gain(h.title_gain),
        replaygain_track_peak: peak(h.title_peak),
        replaygain_album_gain_db: gain(h.album_gain),
        replaygain_album_peak: peak(h.album_peak),
        ..Loudness::default()
    };
    Some(Header { rate: h.sample_rate_hz()?, channels: h.channels(), samples, loudness })
}

fn sv8(bytes: &[u8]) -> Option<Header> {
    let mut packets = PacketStream::new(bytes, PacketSizeConvention::Inclusive);
    let first = packets.next_packet().ok()??;
    if first.key != PacketKey::StreamHeader || !(9..=25).contains(&first.payload.len()) {
        return None;
    }
    let h = StreamHeaderFields::parse(first.payload).ok()?;
    if h.crc != sv8_crc32(&first.payload[4..])
        || h.max_band > 31
        || h.channels > 2
        || h.sample_count <= h.beginning_silence
    {
        return None;
    }
    let mut loudness = Loudness::default();
    while let Ok(Some(packet)) = packets.next_packet() {
        match packet.key {
            PacketKey::AudioPacket | PacketKey::StreamEnd => break,
            PacketKey::ReplayGain => {
                let Ok(rg) = ReplayGainFields::parse(packet.payload) else { break };
                // SV8 stores measured loudness and log peaks in Q8.8 dB.
                let gain = |v: u16| (v != 0).then_some(MPC_OLD_GAIN_REF - f32::from(v) / 256.0);
                let peak = |v: u16| (v != 0).then(|| 10f32.powf(f32::from(v) / (20.0 * 256.0)) / 32768.0);
                loudness.replaygain_track_gain_db = gain(rg.title_gain);
                loudness.replaygain_track_peak = peak(rg.title_peak);
                loudness.replaygain_album_gain_db = gain(rg.album_gain);
                loudness.replaygain_album_peak = peak(rg.album_peak);
                break;
            }
            _ => {}
        }
    }
    Some(Header {
        rate: h.sample_rate_hz()?,
        channels: h.channels,
        samples: h.sample_count - h.beginning_silence,
        loudness,
    })
}

// Exclude leading ID3v2 and trailing APE and ID3v1 tags from the bitrate,
// especially when a short track carries a large cover.
fn stream_bounds(reader: &mut (impl Read + Seek), file: &MpcFile) -> io::Result<(u64, u64)> {
    let mut end = reader.seek(SeekFrom::End(if file.id3v1().is_some() { -128 } else { 0 }))?;
    if file.ape().is_some() {
        reader.seek(SeekFrom::Current(-32))?;
        let mut footer = [0; 32];
        reader.read_exact(&mut footer)?;
        if &footer[..8] == b"APETAGEX" {
            let size = u32::from_le_bytes(footer[12..16].try_into().unwrap());
            let header = if footer[23] & 0x80 != 0 { 32 } else { 0 };
            end = end.saturating_sub(u64::from(size) + header);
        }
    }
    reader.rewind()?;
    let mut start = 0;
    if file.id3v2().is_some() {
        let mut tag = [0; 10];
        reader.read_exact(&mut tag)?;
        let size = tag[6..].iter().fold(0u64, |n, &b| (n << 7) | u64::from(b));
        let footer = tag[3] == 4 && tag[5] & 0x10 != 0;
        start = 10 + size + if footer { 10 } else { 0 };
        reader.seek(SeekFrom::Start(start))?;
    }
    Ok((start, end))
}

fn malformed(error: impl std::fmt::Display) -> ReadError {
    ReadError::Parse { codec: Codec::Musepack.name(), message: error.to_string() }
}

pub(super) fn parse(reader: &mut (impl Read + Seek), mut options: ParseOptions) -> Result<Parsed, ReadError> {
    // Lofty's SV8 properties reader walks the entire audio stream. Use the
    // decoder's headers instead, including its gapless sample counts for SV7.
    let file = MpcFile::read_from(reader, options.read_properties(false)).map_err(malformed)?;
    let (start, end) = stream_bounds(reader, &file).map_err(malformed)?;
    let size = end.saturating_sub(start);
    let mut prefix = [0; 8192];
    let bytes = &mut prefix[..size.min(8192) as usize];
    reader.read_exact(bytes).map_err(malformed)?;
    let header = match bytes.strip_prefix(&SV8_MAGIC) {
        Some(packets) => sv8(packets),
        None => sv7(bytes),
    }
    .ok_or_else(|| malformed("expected a valid Musepack SV7 or mono/stereo SV8 stream"))?;
    let rate = u128::from(header.rate);
    let millis = (u128::from(header.samples) * 1000 + rate / 2) / rate;
    let duration = Duration::from_millis(millis as u64);
    let audio = AudioInfo {
        codec: Codec::Musepack,
        sample_rate: header.rate,
        channels: header.channels,
        bit_depth: None,
        bitrate_kbps: u32::try_from(u128::from(size) * 8 / millis.max(1)).unwrap_or_default(),
    };
    let mut parsed = parse_ape_tags(audio, duration, file.ape(), file.id3v2(), file.id3v1());
    let mut fallback = TagSet::new(audio);
    fallback.tags.loudness = header.loudness;
    parsed.set.fill_missing_from(fallback);
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn sv7_reads_signed_gain_valid_samples_and_both_id3_tags() {
        let mut bytes = b"ID3\x03\0\0\0\0\0\x0fTIT2\0\0\0\x05\0\0\0Tone".to_vec();
        let mut stream = [0; 256];
        stream[..4].copy_from_slice(b"MP+\x07");
        stream[4] = 20;
        stream[11] = 20;
        stream[12..14].copy_from_slice(&16384u16.to_le_bytes());
        stream[14..16].copy_from_slice(&(-350i16).to_le_bytes());
        assert_eq!(sv7(&stream).unwrap().samples, 20 * 1152 - 481);
        stream[20..24].copy_from_slice(&(0x80000000u32 | (162 << 20)).to_le_bytes());
        bytes.extend(stream);
        let mut tag = [0; 128];
        tag[..6].copy_from_slice(b"TAGOld");
        tag[33..39].copy_from_slice(b"Artist");
        bytes.extend(tag);
        let parsed = parse(&mut Cursor::new(bytes), ParseOptions::new()).unwrap();
        assert_eq!(parsed.duration, Duration::from_millis(500));
        let tags = parsed.set.tags;
        assert_eq!(tags.title.as_deref(), Some("Tone"));
        assert_eq!(tags.artist.as_deref(), Some("Artist"));
        assert_eq!(tags.loudness.replaygain_track_gain_db, Some(-3.5));
        assert_eq!(tags.loudness.replaygain_track_peak, Some(0.5));
    }

    #[test]
    fn sv8_reads_mono_silence_and_gain_and_rejects_bad_headers() {
        let packets = |flags| {
            let header = [8, 120, 10, 20, flags];
            let mut bytes = b"SH\x0c".to_vec();
            bytes.extend(sv8_crc32(&header).to_be_bytes());
            bytes.extend(header);
            bytes.extend(b"RG\x0c\x01\x45\0\x5a\0\0\0\0\0");
            bytes
        };
        let mut bytes = packets(0);
        let header = sv8(&bytes).unwrap();
        assert_eq!(header.samples, 110);
        assert_eq!(header.channels, 1);
        assert!((header.loudness.replaygain_track_gain_db.unwrap() + 4.18).abs() < 0.001);
        assert!((header.loudness.replaygain_track_peak.unwrap() - 0.965).abs() < 0.001);
        assert_eq!(header.loudness.replaygain_album_gain_db, None);
        bytes[3] ^= 1;
        assert!(sv8(&bytes).is_none());
        assert!(sv8(&packets(0x20)).is_none());
        assert!(sv8(&bytes[..8]).is_none());
    }
}
