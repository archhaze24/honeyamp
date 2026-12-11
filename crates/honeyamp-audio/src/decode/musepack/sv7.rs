use std::io::Read;

use oxideav_musepack::huffman::Sv7BitReader;
use oxideav_musepack::sv7_header::{SV7_SAMPLES_PER_FRAME, Sv7HeaderFields};
use oxideav_musepack::sv7_stream::Sv7StreamDecoder;
use oxideav_musepack::synthesis::SYNTHESIS_PRIME_SAMPLES;

use super::malformed;
use crate::error::DecodeError;

pub(super) struct Sv7 {
    header: Sv7HeaderFields,
    decoder: Sv7StreamDecoder,
    words: Vec<u8>,
    offset: u8,
    flush: bool,
}

impl Sv7 {
    pub(super) fn open(input: &mut impl Read) -> Result<Self, DecodeError> {
        let mut bytes = [0; 28];
        input.read_exact(&mut bytes).map_err(malformed)?;
        let header = Sv7HeaderFields::parse(&bytes).map_err(malformed)?;
        if header.frame_count == 0 || u64::from(header.last_frame_samples) > SV7_SAMPLES_PER_FRAME {
            return Err(malformed("invalid sample count"));
        }
        let decoder = Sv7StreamDecoder::from_header(&header).map_err(malformed)?;
        // The 200-bit header ends eight bits into the seventh little-endian word.
        let words = bytes[24..].iter().rev().copied().collect();
        let flush = header.true_gapless
            && header.effective_total_samples() + SYNTHESIS_PRIME_SAMPLES as u64 > header.total_samples();
        Ok(Self { header, decoder, words, offset: 8, flush })
    }

    pub(super) fn rate(&self) -> u32 {
        self.header.sample_rate_hz().expect("two-bit SV7 sample rate index")
    }

    pub(super) fn samples(&self) -> u64 {
        if self.header.true_gapless {
            self.header.effective_total_samples()
        } else {
            self.header.total_samples() - SYNTHESIS_PRIME_SAMPLES as u64
        }
    }

    pub(super) fn next(&mut self, input: &mut impl Read) -> Result<Vec<f64>, DecodeError> {
        if self.decoder.frames_decoded() < u64::from(self.header.frame_count) {
            let pcm = self.frame(input)?;
            if self.decoder.frames_decoded() == u64::from(self.header.frame_count) {
                let trailer = self.reader(input, 11)?.read_bits(11).map_err(malformed)?;
                if self.header.true_gapless && trailer != self.header.last_frame_samples {
                    return Err(malformed("inconsistent last frame length"));
                }
                self.advance(11);
            }
            return Ok(pcm);
        }
        if std::mem::take(&mut self.flush) {
            // Some encoders append an uncounted frame after the trailer. In its
            // absence only padding or tags remain, so drain the synthesis history.
            return self.frame(input).or_else(|_| self.decoder.drain_frame().map_err(malformed));
        }
        Ok(Vec::new())
    }

    fn frame(&mut self, input: &mut impl Read) -> Result<Vec<f64>, DecodeError> {
        let mut prefix = self.reader(input, 20)?;
        let high = usize::from(prefix.read_bits(16).map_err(malformed)?);
        let bits = high * 16 + usize::from(prefix.read_bits(4).map_err(malformed)?);
        // libmpcdec's maximum coded frame size, including high-resolution bands.
        if !(8..=4352 * 8).contains(&bits) {
            return Err(malformed("invalid frame length"));
        }
        self.advance(20);
        self.fill(input, bits)?;
        // Huffman lookahead can extend 15 bits past the last code. Never count
        // this slack as input when checking the frame or reading the next word.
        let size = self.words.len();
        self.words.extend_from_slice(&[0; 4]);
        let mut reader = Sv7BitReader::new(&self.words);
        reader.consume_bits(self.offset).map_err(malformed)?;
        let start = reader.bits_remaining();
        let pcm = self.decoder.decode_frame(&mut reader).map_err(malformed)?;
        if start - reader.bits_remaining() != bits as u64 {
            return Err(malformed("frame length mismatch"));
        }
        self.words.truncate(size);
        self.advance(bits);
        Ok(pcm)
    }

    fn reader(&mut self, input: &mut impl Read, bits: usize) -> Result<Sv7BitReader<'_>, DecodeError> {
        self.fill(input, bits)?;
        let mut reader = Sv7BitReader::new(&self.words);
        reader.consume_bits(self.offset).map_err(malformed)?;
        Ok(reader)
    }

    fn fill(&mut self, input: &mut impl Read, bits: usize) -> Result<(), DecodeError> {
        let size = (usize::from(self.offset) + bits).div_ceil(32) * 4;
        let start = self.words.len().min(size);
        self.words.resize(size, 0);
        let new = &mut self.words[start..];
        input.read_exact(new).map_err(malformed)?;
        for word in new.as_chunks_mut::<4>().0 {
            word.reverse();
        }
        Ok(())
    }

    fn advance(&mut self, bits: usize) {
        let end = usize::from(self.offset) + bits;
        self.words.drain(..end / 32 * 4);
        self.offset = (end % 32) as u8;
    }
}

#[cfg(test)]
mod tests {
    use oxideav_musepack::sv7_file_decode::decode_sv7_file;
    use oxideav_musepack::sv7_file_encode::{Sv7EncStereoFrame, Sv7FileWriter};
    use oxideav_musepack::sv7_frame_encode::Sv7EncBand;

    use super::*;

    fn stream(last: Option<u16>, flush: bool) -> Vec<u8> {
        let mut writer = Sv7FileWriter::new(Sv7HeaderFields { max_band: 2, ..Default::default() }).unwrap();
        let mut frame = Sv7EncStereoFrame::silent(3);
        frame.left[1] = Sv7EncBand::Cns { scf: [5; 3] };
        for _ in 0..7 {
            writer.push_frame(&frame).unwrap();
        }
        match last {
            Some(count) => writer.finish_gapless_with_flush(count, flush.then_some(&frame)).unwrap(),
            None => writer.finish().unwrap(),
        }
    }

    #[test]
    fn frame_boundaries_and_tail_match_whole_stream_decode() {
        for (last, flush) in [(Some(1152), true), (Some(0), false), (Some(321), false), (None, false)] {
            let bytes = stream(last, flush);
            let expected = decode_sv7_file(&bytes).unwrap();
            let mut input = bytes.as_slice();
            let mut stream = Sv7::open(&mut input).unwrap();
            let mut raw = Vec::new();
            loop {
                let frame = stream.next(&mut input).unwrap();
                if frame.is_empty() {
                    break;
                }
                raw.extend(frame);
            }
            let samples = 6 * 1152
                + match last {
                    None => 1152 - SYNTHESIS_PRIME_SAMPLES,
                    Some(0) => 1152,
                    Some(count) => usize::from(count),
                };
            assert_eq!(stream.samples(), samples as u64);
            let start = 2 * SYNTHESIS_PRIME_SAMPLES;
            assert_eq!(&raw[start..start + 2 * samples], &expected.pcm[..2 * samples]);
        }
    }

    #[test]
    fn rejects_mismatched_trailer_and_oversized_frame() {
        let mut bytes = stream(Some(321), false);
        // Change just the low bit of the 11-bit count in header word six.
        bytes[22] ^= 0x10;
        let mut input = bytes.as_slice();
        let mut decoder = Sv7::open(&mut input).unwrap();
        for _ in 0..6 {
            decoder.next(&mut input).unwrap();
        }
        assert!(decoder.next(&mut input).is_err());

        // All 20 length bits set in the word shared with the header.
        bytes[24..27].fill(0xff);
        let mut input = bytes.as_slice();
        let mut decoder = Sv7::open(&mut input).unwrap();
        assert!(decoder.next(&mut input).is_err());
        assert_eq!(input.len(), bytes.len() - 28);
    }

    #[test]
    fn truncated_frame_cannot_borrow_lookahead_bits() {
        let bytes = stream(Some(321), false);
        let mut input = &bytes[..bytes.len() - 4];
        let mut stream = Sv7::open(&mut input).unwrap();
        assert!((0..7).any(|_| stream.next(&mut input).is_err()));
    }
}
