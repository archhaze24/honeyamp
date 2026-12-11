//! Musepack's synthesis history and noise generator survive packet boundaries.
//! Seeking replays from a saved state or the start, preserving both exactly.

mod sv7;
mod sv8;

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use oxideav_musepack::synthesis::SYNTHESIS_PRIME_SAMPLES;

use super::{Codec, DecodeError, TrackInfo};
use sv7::Sv7;
use sv8::Sv8;

enum Stream {
    Seven(Box<Sv7>),
    Eight(Box<Sv8>),
}

struct Checkpoint {
    sample: u64,
    offset: u64,
    stream: Box<Sv8>,
}

pub(super) struct Musepack {
    input: BufReader<File>,
    stream: Stream,
    start: u64,
    channels: usize,
    delay: u64,
    decoded: u64,
    target: u64,
    interval: u64,
    checkpoints: Vec<Checkpoint>,
}

fn malformed(error: impl std::fmt::Display) -> DecodeError {
    DecodeError::Malformed(format!("Musepack: {error}"))
}

fn guarded<T>(f: impl FnOnce() -> Result<T, DecodeError>) -> Result<T, DecodeError> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| malformed("invalid bitstream"))?
}

fn header(input: &mut BufReader<File>) -> Result<(u64, Stream), DecodeError> {
    let mut magic = [0; 4];
    input.read_exact(&mut magic).map_err(malformed)?;
    let mut start = 0;
    if &magic[..3] == b"ID3" {
        let mut tail = [0; 6];
        input.read_exact(&mut tail).map_err(malformed)?;
        if tail[2..].iter().any(|b| b & 0x80 != 0) {
            return Err(malformed("invalid ID3 size"));
        }
        let bytes = tail[2..].iter().fold(0u64, |n, &b| (n << 7) | u64::from(b));
        let footer = magic[3] == 4 && tail[1] & 0x10 != 0;
        start = 10 + bytes + if footer { 10 } else { 0 };
        input.seek(SeekFrom::Start(start)).map_err(malformed)?;
        input.read_exact(&mut magic).map_err(malformed)?;
    }
    input.seek(SeekFrom::Start(start)).map_err(malformed)?;
    let stream = match &magic {
        b"MPCK" => Stream::Eight(Box::new(Sv8::open(input)?)),
        [b'M', b'P', b'+', version] if version & 15 == 7 => Stream::Seven(Box::new(Sv7::open(input)?)),
        _ => return Err(DecodeError::Unsupported("expected Musepack SV7 or SV8".into())),
    };
    Ok((start, stream))
}

impl Musepack {
    pub(super) fn open(_path: &Path, file: File) -> Result<(Self, TrackInfo), DecodeError> {
        let mut input = BufReader::new(file);
        let (start, stream) = guarded(|| header(&mut input))?;
        let (rate, channels, frames, silence) = match &stream {
            Stream::Seven(s) => (s.rate(), 2, s.samples(), 0),
            Stream::Eight(s) => (s.rate(), s.channels(), s.samples(), s.silence()),
        };
        let delay = silence.checked_add(SYNTHESIS_PRIME_SAMPLES as u64).ok_or_else(|| malformed("invalid delay"))?;
        if frames == 0 || frames.checked_add(delay).is_none() {
            return Err(malformed("invalid sample count"));
        }
        let info = TrackInfo {
            codec: Codec::Musepack,
            sample_rate: rate,
            channels,
            bits_per_sample: None,
            frames: Some(frames),
            opus_head: None,
            md5: None,
        };
        let interval = (frames / 32).max(u64::from(rate) * 5);
        let decoder = Self {
            input,
            stream,
            start,
            channels,
            delay,
            decoded: 0,
            target: delay,
            interval,
            checkpoints: Vec::new(),
        };
        Ok((decoder, info))
    }

    pub(super) fn seek(&mut self, frame: u64) -> Result<(), DecodeError> {
        self.target = self.delay + frame;
        let checkpoint = self.checkpoints.iter().rev().find(|c| c.sample <= self.target);
        if let Some(c) = checkpoint.filter(|c| self.target < self.decoded || c.sample > self.decoded) {
            self.input.seek(SeekFrom::Start(c.offset)).map_err(malformed)?;
            self.stream = Stream::Eight(c.stream.clone());
            self.decoded = c.sample;
        } else if self.target < self.decoded {
            self.input.seek(SeekFrom::Start(self.start)).map_err(malformed)?;
            self.stream = guarded(|| match self.stream {
                Stream::Seven(_) => Ok(Stream::Seven(Box::new(Sv7::open(&mut self.input)?))),
                Stream::Eight(_) => Ok(Stream::Eight(Box::new(Sv8::open(&mut self.input)?))),
            })?;
            self.decoded = 0;
        }
        Ok(())
    }

    pub(super) fn read(&mut self, out: &mut Vec<i32>) -> Result<(), DecodeError> {
        out.clear();
        loop {
            let pcm = guarded(|| match &mut self.stream {
                Stream::Seven(s) => s.next(&mut self.input),
                Stream::Eight(s) => s.next(&mut self.input),
            })?;
            if pcm.is_empty() {
                return Ok(());
            }
            let skip = self.target.saturating_sub(self.decoded);
            let frames = (pcm.len() / self.channels) as u64;
            self.decoded += frames;
            if let Stream::Eight(stream) = &self.stream
                && stream.at_packet_boundary()
                && self.checkpoints.len() < 32
                && self.decoded.saturating_sub(self.checkpoints.last().map_or(0, |c| c.sample)) >= self.interval
            {
                self.checkpoints.push(Checkpoint {
                    sample: self.decoded,
                    offset: self.input.stream_position().map_err(malformed)?,
                    stream: stream.clone(),
                });
            }
            if skip < frames {
                // Native float blocks carry their IEEE bits in the shared i32 buffer.
                for &sample in &pcm[skip as usize * self.channels..] {
                    let value = (sample / 32768.0) as f32;
                    if !value.is_finite() {
                        return Err(malformed("non-finite sample"));
                    }
                    out.push(value.to_bits() as i32);
                }
                return Ok(());
            }
        }
    }
}
