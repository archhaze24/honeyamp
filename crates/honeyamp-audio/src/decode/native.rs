//! Streaming decoders that expose PCM directly.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use ape_decoder::{ApeDecoder, ApeError};

use super::musepack::Musepack;
use super::wavpack::WavPack;
use super::{Codec, DecodeError, StereoMapper, TrackInfo};

pub(super) enum Decoder {
    WavPack(WavPack),
    Ape(Box<Ape>),
    Musepack(Box<Musepack>),
}

impl Decoder {
    pub(super) fn open(path: &Path) -> Result<Option<(Self, TrackInfo)>, DecodeError> {
        let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
        let file = || File::open(path).map_err(|error| DecodeError::io(path, &error));
        if extension.eq_ignore_ascii_case("wv") {
            let (decoder, info) = WavPack::open(path, file()?)?;
            Ok(Some((Self::WavPack(decoder), info)))
        } else if extension.eq_ignore_ascii_case("mpc") {
            let (decoder, info) = Musepack::open(path, file()?)?;
            Ok(Some((Self::Musepack(Box::new(decoder)), info)))
        } else if extension.eq_ignore_ascii_case("ape") {
            let (decoder, info) = Ape::open(path, file()?)?;
            Ok(Some((Self::Ape(Box::new(decoder)), info)))
        } else {
            Ok(None)
        }
    }

    pub(super) fn seek(&mut self, frame: u64) -> Result<(), DecodeError> {
        match self {
            Self::WavPack(decoder) => decoder.seek(frame),
            Self::Ape(decoder) => decoder.seek(frame),
            Self::Musepack(decoder) => decoder.seek(frame),
        }
    }

    pub(super) fn read(&mut self, out: &mut Vec<i32>) -> Result<(), DecodeError> {
        match self {
            Self::WavPack(decoder) => decoder.read(out),
            Self::Ape(decoder) => decoder.read(out),
            Self::Musepack(decoder) => decoder.read(out),
        }
    }

    pub(super) fn stereo_mapper(&self, channels: usize) -> Result<StereoMapper, DecodeError> {
        match self {
            Self::WavPack(decoder) => decoder.stereo_mapper(channels),
            Self::Ape(_) | Self::Musepack(_) => StereoMapper::new(channels),
        }
    }
}

pub(super) struct Ape {
    decoder: ApeDecoder<BufReader<File>>,
    frame: u32,
    skip: u32,
}

impl Ape {
    fn open(path: &Path, file: File) -> Result<(Self, TrackInfo), DecodeError> {
        let decoder = std::panic::catch_unwind(|| ApeDecoder::new(BufReader::new(file)))
            .map_err(|_| DecodeError::Malformed("invalid Monkey's Audio header".into()))?
            .map_err(|err| match err {
                ApeError::Io(error) => DecodeError::io(path, &error),
                ApeError::UnsupportedVersion(version) => {
                    DecodeError::Unsupported(format!("Monkey's Audio version {version}"))
                }
                other => DecodeError::Malformed(other.to_string()),
            })?;
        let source = decoder.info();
        let channels = usize::from(source.channels);
        StereoMapper::new(channels)?;
        if source.sample_rate == 0 || source.total_samples == 0 {
            return Err(DecodeError::Malformed("invalid Monkey's Audio PCM parameters".into()));
        }
        // The decoder can open 32-bit files but fails CRC on valid reference-encoded samples.
        if source.is_floating_point || !matches!(source.bits_per_sample, 8 | 16 | 24) {
            return Err(DecodeError::Unsupported(format!("{}-bit Monkey's Audio", source.bits_per_sample)));
        }
        let info = TrackInfo {
            codec: Codec::Ape,
            sample_rate: source.sample_rate,
            channels,
            bits_per_sample: Some(u32::from(source.bits_per_sample)),
            frames: Some(source.total_samples),
            opus_head: None,
            md5: None,
        };
        Ok((Self { decoder, frame: 0, skip: 0 }, info))
    }

    fn seek(&mut self, position: u64) -> Result<(), DecodeError> {
        let seek = self.decoder.seek(position).map_err(|err| DecodeError::Seek(err.to_string()))?;
        self.frame = seek.frame_index;
        self.skip = seek.skip_samples;
        Ok(())
    }

    fn read(&mut self, out: &mut Vec<i32>) -> Result<(), DecodeError> {
        out.clear();
        if self.frame >= self.decoder.total_frames() {
            return Ok(());
        }
        let pcm = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.decoder.decode_frame(self.frame)))
            .map_err(|_| DecodeError::Malformed("invalid Monkey's Audio frame".into()))?
            .map_err(|err| DecodeError::Malformed(err.to_string()))?;
        let info = self.decoder.info();
        let width = usize::from(info.bytes_per_sample);
        let expected = self.decoder.file_info().frame_block_count(self.frame) as usize * usize::from(info.block_align);
        if pcm.len() != expected {
            return Err(DecodeError::Malformed("incorrect Monkey's Audio frame length".into()));
        }
        self.frame += 1;
        let offset = std::mem::take(&mut self.skip) as usize * usize::from(info.block_align);
        let pcm = pcm.get(offset..).ok_or_else(|| DecodeError::Malformed("short Monkey's Audio frame".into()))?;
        // ape-decoder produces little-endian PCM with unsigned 8-bit samples.
        out.extend(pcm.chunks_exact(width).map(|bytes| match bytes {
            [a] => i32::from(*a) - 128,
            [a, b] => i32::from(i16::from_le_bytes([*a, *b])),
            [a, b, c] => i32::from_le_bytes([0, *a, *b, *c]) >> 8,
            _ => unreachable!("validated PCM bit depth"),
        }));
        Ok(())
    }
}
