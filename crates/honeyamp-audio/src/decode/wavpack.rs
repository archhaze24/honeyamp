//! Read one WavPack block group at a time. A group holds a window of audio for all channels.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use oxideav_wavpack::{
    HEADER_LEN, MAGIC, WavPackBlockHeader, decode_multichannel_stream_muted_bounded, parse_block, parse_block_header,
};

use super::{Codec, DecodeError, StereoMapper, TrackInfo};

const MAX_BLOCK_BYTES: usize = 1 << 20;
const MAX_GROUP_SAMPLES: u64 = 1 << 22;
const DSD_FLAG: u32 = 0x8000_0000;

struct BlockHeader {
    parsed: WavPackBlockHeader,
    bytes: [u8; HEADER_LEN],
}

impl BlockHeader {
    fn read(reader: &mut BufReader<File>) -> Result<Option<Self>, DecodeError> {
        let mut bytes = [0; HEADER_LEN];
        if reader.fill_buf().map_err(malformed)?.is_empty() {
            return Ok(None);
        }
        reader.read_exact(&mut bytes[..4]).map_err(malformed)?;
        if matches!(&bytes[..4], b"APET" | b"TAG+") || &bytes[..3] == b"TAG" {
            return Ok(None);
        }
        if &bytes[..4] != MAGIC {
            return Err(malformed("invalid block signature"));
        }
        reader.read_exact(&mut bytes[4..]).map_err(malformed)?;
        let (parsed, _) = parse_block_header(&bytes).map_err(malformed)?;
        if parsed.payload_bytes() as usize > MAX_BLOCK_BYTES - HEADER_LEN {
            return Err(malformed("block exceeds size limit"));
        }
        if parsed.flags.raw & DSD_FLAG != 0 {
            return Err(DecodeError::Unsupported("WavPack DSD".into()));
        }
        Ok(Some(Self { parsed, bytes }))
    }

    fn index(&self) -> u64 {
        (u64::from(self.bytes[10]) << 32) | u64::from(self.parsed.block_index)
    }

    fn total(&self) -> Option<u64> {
        let high = u64::from(self.bytes[11]);
        self.parsed.total_samples_in_file().map(|low| (high << 32) + u64::from(low) - high)
    }

    fn append(self, reader: &mut BufReader<File>, data: &mut Vec<u8>) -> Result<(), DecodeError> {
        data.extend_from_slice(&self.bytes);
        let start = data.len();
        data.resize(start + self.parsed.payload_bytes() as usize, 0);
        reader.read_exact(&mut data[start..]).map_err(malformed)
    }
}

pub(super) struct WavPack {
    reader: BufReader<File>,
    path: PathBuf,
    data: Vec<u8>,
    // The offset of each group we have passed, for subsequent seeks.
    offsets: BTreeMap<u64, u64>,
    index: u64,
    origin: u64,
    skip: usize,
    channels: usize,
    channel_mask: u32,
    float: bool,
    bits: u8,
    shift: u8,
}

impl WavPack {
    pub(super) fn open(path: &Path, file: File) -> Result<(Self, TrackInfo), DecodeError> {
        let mut reader = BufReader::new(file);
        let mut data = Vec::new();
        let (first, offset) = next_audio_header(&mut reader)?.ok_or(DecodeError::NoAudioTrack)?;
        let origin = first.index();
        let frames = first.total().filter(|&total| total >= origin).map(|total| total - origin);
        let float = first.parsed.flags.float_data;
        let bits = first.parsed.flags.effective_bit_depth();
        let shift = first.parsed.flags.left_shift;
        first.append(&mut reader, &mut data)?;
        let (block, _) = parse_block(&data).map_err(malformed)?;
        let sample_rate = block
            .sample_rate()
            .map_err(malformed)?
            .filter(|&rate| rate != 0)
            .ok_or(DecodeError::MissingParameter("sample rate"))?;
        let (channels, channel_mask) = block.channel_info().map_err(malformed)?.map_or_else(
            || (usize::from(block.header.flags.channels_in_block()), 0),
            |layout| (usize::from(layout.count), layout.mask),
        );
        StereoMapper::from_wave_mask(channels, channel_mask)?;
        if bits == 0 {
            return Err(malformed("invalid PCM bit depth"));
        }
        reader.seek(SeekFrom::Start(offset)).map_err(|error| DecodeError::io(path, &error))?;
        let decoder = Self {
            reader,
            path: path.to_path_buf(),
            data,
            offsets: BTreeMap::from([(origin, offset)]),
            index: origin,
            origin,
            skip: 0,
            channels,
            channel_mask,
            float,
            bits,
            shift,
        };
        let info = TrackInfo {
            codec: Codec::WavPack,
            sample_rate,
            channels,
            bits_per_sample: (!float).then_some(u32::from(bits)),
            frames,
            opus_head: None,
            md5: None,
        };
        Ok((decoder, info))
    }

    pub(super) fn stereo_mapper(&self, channels: usize) -> Result<StereoMapper, DecodeError> {
        StereoMapper::from_wave_mask(channels, self.channel_mask)
    }

    pub(super) fn seek(&mut self, frame: u64) -> Result<(), DecodeError> {
        let target =
            self.origin.checked_add(frame).ok_or_else(|| DecodeError::Seek("WavPack index overflow".into()))?;
        let (_, &offset) = self.offsets.range(..=target).next_back().expect("first group is indexed at open");
        self.reposition(offset)?;
        while let Some((header, offset)) = next_audio_header(&mut self.reader)? {
            let index = header.index();
            if header.parsed.flags.is_first_block() {
                self.offsets.insert(index, offset);
                if (index..index + u64::from(header.parsed.block_samples)).contains(&target) {
                    self.reposition(offset)?;
                    self.index = index;
                    self.skip = (target - index) as usize;
                    return Ok(());
                }
                if index > target {
                    break;
                }
            }
            self.reader.seek_relative(i64::from(header.parsed.payload_bytes())).map_err(malformed)?;
        }
        Err(DecodeError::Seek(format!("WavPack sample {frame}")))
    }

    fn reposition(&mut self, offset: u64) -> Result<(), DecodeError> {
        self.reader.seek(SeekFrom::Start(offset)).map_err(|e| DecodeError::io(&self.path, &e))?;
        Ok(())
    }

    pub(super) fn read(&mut self, out: &mut Vec<i32>) -> Result<(), DecodeError> {
        out.clear();
        let Some((mut header, offset)) = next_audio_header(&mut self.reader)? else { return Ok(()) };
        let index = header.index();
        let frames = header.parsed.block_samples;
        if index != self.index || !header.parsed.flags.is_first_block() {
            return Err(malformed("non-contiguous block group"));
        }
        self.data.clear();
        let mut channels = 0;
        loop {
            let flags = header.parsed.flags;
            channels += usize::from(flags.channels_in_block());
            if channels > self.channels
                || header.index() != index
                || header.parsed.block_samples != frames
                || flags.float_data != self.float
                || flags.effective_bit_depth() != self.bits
                || flags.left_shift != self.shift
            {
                return Err(malformed("inconsistent block group"));
            }
            header.append(&mut self.reader, &mut self.data)?;
            if flags.is_final_block() {
                break;
            }
            header = BlockHeader::read(&mut self.reader)?.ok_or_else(|| malformed("incomplete block group"))?;
        }
        let (decoded, valid) =
            decode_multichannel_stream_muted_bounded(&self.data, MAX_GROUP_SAMPLES).map_err(malformed)?;
        if !valid || decoded.channels != self.channels || decoded.samples.len() != frames as usize * self.channels {
            return Err(malformed("invalid block group"));
        }
        self.offsets.insert(index, offset);
        self.index += u64::from(frames);
        let skip = std::mem::take(&mut self.skip) * self.channels;
        let samples = decoded.samples.get(skip..).ok_or_else(|| malformed("block is shorter than the seek offset"))?;
        let shift = if self.float { 0 } else { self.shift };
        out.extend(samples.iter().map(|&sample| sample >> shift));
        Ok(())
    }
}

fn next_audio_header(reader: &mut BufReader<File>) -> Result<Option<(BlockHeader, u64)>, DecodeError> {
    loop {
        let offset = reader.stream_position().map_err(malformed)?;
        let Some(header) = BlockHeader::read(reader)? else { return Ok(None) };
        if header.parsed.is_audio_block() {
            return Ok(Some((header, offset)));
        }
        reader.seek_relative(i64::from(header.parsed.payload_bytes())).map_err(malformed)?;
    }
}

fn malformed(error: impl std::fmt::Display) -> DecodeError {
    DecodeError::Malformed(format!("WavPack: {error}"))
}
