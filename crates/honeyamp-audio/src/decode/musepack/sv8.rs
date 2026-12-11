//! Musepack SV8 packets. Decode one frame at a time even for the largest block power.

use std::io::{Read, Seek};
use std::sync::Arc;

use oxideav_musepack::SAMPLES_PER_FRAME_PER_CHANNEL;
use oxideav_musepack::cns::CnsPrng;
use oxideav_musepack::frame_reconstruct::zero_subband_matrix;
use oxideav_musepack::framing::{PacketKey, SV8_MAGIC, parse_packet_header};
use oxideav_musepack::huffman::Sv7BitReader;
use oxideav_musepack::ms_stereo::{StereoSubbandMatrix, undo_ms_stereo_pinned};
use oxideav_musepack::sh_header::StreamHeaderFields;
use oxideav_musepack::sv8_crc::sv8_crc32;
use oxideav_musepack::sv8_stereo_frame::{Sv8FrameState, decode_sv8_stereo_frame, reconstruct_sv8_stereo_frame};
use oxideav_musepack::synthesis::{
    MultiChannelSynthesis, SYNTHESIS_PRIME_SAMPLES, synthesize_stereo_frame_interleaved,
};

use super::malformed;
use crate::error::DecodeError;

const MAX_PACKET: u64 = 8 * 1024 * 1024;
const FRAME: u64 = SAMPLES_PER_FRAME_PER_CHANNEL as u64;
// Huffman decoding peeks 16 bits even for shorter codes. Never consume the lookahead.
const LOOKAHEAD: usize = 2;

#[derive(Clone)]
pub(super) struct Sv8 {
    header: StreamHeaderFields,
    rate: u32,
    frames_left: u64,
    needs_tail: bool,
    packet: Arc<[u8]>,
    bit: usize,
    packet_frames: u64,
    state: Sv8FrameState,
    noise: CnsPrng,
    synthesis: MultiChannelSynthesis,
}

impl Sv8 {
    pub(super) fn open(input: &mut impl Read) -> Result<Self, DecodeError> {
        let mut magic = [0; 4];
        input.read_exact(&mut magic).map_err(malformed)?;
        let (key, size) = packet_header(input)?;
        // CRC, version, two varints (up to nine bytes each), packed flags.
        if magic != SV8_MAGIC || key != PacketKey::StreamHeader || !(9..=25).contains(&size) {
            return Err(malformed("invalid SV8 stream header"));
        }
        let mut bytes = vec![0; size as usize];
        input.read_exact(&mut bytes).map_err(malformed)?;
        let header = StreamHeaderFields::parse(&bytes).map_err(malformed)?;
        if header.crc != sv8_crc32(&bytes[4..]) {
            return Err(malformed("SV8 stream header checksum mismatch"));
        }
        if header.max_band > 31 || header.sample_count <= header.beginning_silence {
            return Err(malformed("invalid SV8 stream parameters"));
        }
        let rate = header.sample_rate_hz().ok_or_else(|| malformed("invalid SV8 sample rate"))?;
        if header.channels > 2 {
            return Err(DecodeError::UnsupportedChannels(header.channels.into()));
        }
        let frames_left = header.sample_count.div_ceil(FRAME);
        Ok(Self {
            header,
            rate,
            frames_left,
            needs_tail: frames_left * FRAME < header.sample_count + SYNTHESIS_PRIME_SAMPLES as u64,
            packet: Arc::default(),
            bit: 0,
            packet_frames: 0,
            state: Sv8FrameState::new(),
            noise: CnsPrng::new(),
            synthesis: MultiChannelSynthesis::new(header.channels.into()).map_err(malformed)?,
        })
    }

    pub(super) fn rate(&self) -> u32 {
        self.rate
    }

    pub(super) fn channels(&self) -> usize {
        self.header.channels.into()
    }

    pub(super) fn samples(&self) -> u64 {
        self.header.sample_count - self.header.beginning_silence
    }

    pub(super) fn silence(&self) -> u64 {
        self.header.beginning_silence
    }

    pub(super) fn at_packet_boundary(&self) -> bool {
        self.packet_frames == 0
    }

    pub(super) fn next(&mut self, input: &mut (impl Read + Seek)) -> Result<Vec<f64>, DecodeError> {
        let tail = self.frames_left == 0;
        if tail && !self.needs_tail {
            return Ok(Vec::new());
        }
        // Some encoders write a final flush frame. Otherwise drain the synthesis overlap once,
        // and only after every frame promised by the stream header has been decoded.
        let available = if self.at_packet_boundary() {
            self.load_packet(input)?
        } else {
            !tail || self.bit + 8 <= (self.packet.len() - LOOKAHEAD) * 8
        };
        let bands = if available {
            self.decode_frame()?
        } else if tail {
            [zero_subband_matrix(); 2]
        } else {
            return Err(malformed("missing SV8 audio frames"));
        };
        if tail {
            self.needs_tail = false;
        } else {
            self.frames_left -= 1;
        }
        if self.channels() == 1 {
            Ok(self.synthesis.synthesize_channel_frame(0, &bands[0]).map_err(malformed)?.to_vec())
        } else {
            synthesize_stereo_frame_interleaved(&mut self.synthesis, &bands[0], &bands[1]).map_err(malformed)
        }
    }

    fn load_packet(&mut self, input: &mut (impl Read + Seek)) -> Result<bool, DecodeError> {
        loop {
            let (key, size) = packet_header(input)?;
            match key {
                PacketKey::AudioPacket => {
                    if !(1..=MAX_PACKET).contains(&size) {
                        return Err(malformed("invalid SV8 audio packet size"));
                    }
                    let mut packet = vec![0; size as usize + LOOKAHEAD];
                    input.read_exact(&mut packet[..size as usize]).map_err(malformed)?;
                    self.packet = packet.into();
                    self.bit = 0;
                    self.packet_frames = self.header.frames_per_audio_packet();
                    self.state.reset();
                    return Ok(true);
                }
                PacketKey::StreamEnd => return Ok(false),
                PacketKey::StreamHeader => return Err(malformed("duplicate SV8 stream header")),
                _ => input.seek_relative(size as i64).map_err(malformed)?,
            }
        }
    }

    fn decode_frame(&mut self) -> Result<StereoSubbandMatrix, DecodeError> {
        let mut bits = Sv7BitReader::new(&self.packet[self.bit / 8..]);
        bits.consume_bits((self.bit % 8) as u8).map_err(malformed)?;
        let frame = decode_sv8_stereo_frame(
            &mut bits,
            self.header.max_band,
            self.bit == 0,
            self.header.mid_side,
            &mut self.state,
            &mut self.noise,
        )
        .map_err(malformed)?;
        let remaining = bits.bits_remaining() as usize;
        if remaining < LOOKAHEAD * 8 {
            return Err(malformed("truncated SV8 audio packet"));
        }
        self.bit = self.packet.len() * 8 - remaining;
        self.packet_frames -= 1;
        if self.at_packet_boundary() {
            if remaining >= (LOOKAHEAD + 1) * 8 {
                return Err(malformed("excess data in SV8 audio packet"));
            }
            self.packet = Arc::default();
        }
        let mut bands = reconstruct_sv8_stereo_frame(&frame).map_err(malformed)?;
        undo_ms_stereo_pinned(&mut bands, &frame.ms_flags).map_err(malformed)?;
        Ok(bands)
    }
}

fn packet_header(input: &mut impl Read) -> Result<(PacketKey, u64), DecodeError> {
    let mut bytes = [0; 11];
    input.read_exact(&mut bytes[..2]).map_err(malformed)?;
    for byte in &mut bytes[2..] {
        input.read_exact(std::slice::from_mut(byte)).map_err(malformed)?;
        if *byte < 128 {
            break;
        }
    }
    let header = parse_packet_header(&bytes).map_err(malformed)?;
    let size = header.payload_len_inclusive().ok_or_else(|| malformed("invalid SV8 packet size"))?;
    Ok((header.key, size))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    // One nominal frame (1152 samples), a 12-sample gapless offset and 28 as the highest band.
    fn stream(flags: u8, packets: &[u8]) -> Cursor<Vec<u8>> {
        let fields = [8, 0x89, 0, 12, 27, flags];
        let mut bytes = b"MPCKSH\x0d".to_vec();
        bytes.extend(sv8_crc32(&fields).to_be_bytes());
        bytes.extend(fields);
        bytes.extend(packets);
        Cursor::new(bytes)
    }

    #[test]
    fn checks_crc_and_channel_count() {
        let mut input = stream(0, &[]);
        input.get_mut()[7] ^= 1;
        assert!(matches!(Sv8::open(&mut input), Err(DecodeError::Malformed(_))));
        assert!(matches!(Sv8::open(&mut stream(0x20, &[])), Err(DecodeError::UnsupportedChannels(3))));
    }

    #[test]
    fn drains_once_after_a_complete_frame_and_releases_packet_at_boundary() {
        // A zero used-band count is a silent key frame. Skip the unknown metadata.
        let mut input = stream(0x10, b"ZZ\x05xxAP\x04\x00SE\x03");
        let mut decoder = Sv8::open(&mut input).unwrap();
        assert_eq!((decoder.rate(), decoder.channels()), (44100, 2));
        assert_eq!((decoder.samples(), decoder.silence()), (1140, 12));
        assert_eq!(decoder.next(&mut input).unwrap(), vec![0.0; 2304]);
        assert!(decoder.at_packet_boundary());
        assert!(decoder.packet.is_empty());
        assert_eq!(decoder.next(&mut input).unwrap(), vec![0.0; 2304]);
        assert!(decoder.next(&mut input).unwrap().is_empty());
    }

    #[test]
    fn reads_flush_frame_in_separate_packet() {
        let mut input = stream(0, b"AP\x04\x00AP\x04\x00SE\x03");
        let mut decoder = Sv8::open(&mut input).unwrap();
        for _ in 0..2 {
            assert_eq!(decoder.next(&mut input).unwrap().len(), 1152);
        }
        assert_eq!(input.position(), 25);
        assert!(decoder.next(&mut input).unwrap().is_empty());
    }

    #[test]
    fn rejects_missing_truncated_and_oversized_packets() {
        let invalid: &[&[u8]] = &[
            b"SE\x03",
            b"AP\x02",
            b"AP\x04",
            b"AP\x04\xff",
            b"AP\x05\x00\x00", // a full byte left after the only frame
            b"AP\x85\x80\x80\x00",
            b"AP\xff\xff\xff\xff\xff\xff\xff\xff\xff\x00",
        ];
        for packets in invalid {
            let mut input = stream(0, packets);
            let mut decoder = Sv8::open(&mut input).unwrap();
            assert!(decoder.next(&mut input).is_err());
        }
    }

    #[test]
    fn maximum_block_power_still_yields_one_frame_at_a_time() {
        let mut input = stream(7, b"AP\x04\x00SE\x03");
        let mut decoder = Sv8::open(&mut input).unwrap();
        assert_eq!(decoder.next(&mut input).unwrap().len(), 1152);
        assert!(!decoder.at_packet_boundary());
        assert_eq!(decoder.next(&mut input).unwrap().len(), 1152);
        assert!(decoder.next(&mut input).unwrap().is_empty());
    }
}
