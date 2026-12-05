//! Opening and decoding one track with Symphonia (plus the libopus adapter for Opus).

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use symphonia::core::audio::{Audio, GenericAudioBufferRef};
use symphonia::core::codecs::audio::well_known::{CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_OPUS};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions, VerificationCheck};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia_adapter_libopus::OpusDecoder;

use crate::Result;

/// The codec registry: everything Symphonia ships plus libopus.
fn codecs() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder::<OpusDecoder>();
        registry
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Flac,
    Opus,
    Mp3,
    Other,
}

/// The fields of the `OpusHead` identification header that the player needs (RFC 7845, 5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpusHead {
    pub channels: u8,
    /// Frames at 48 kHz to drop from the start of the decoded stream.
    pub pre_skip: u16,
    /// Sample rate of the encoder's input. Informational only: decoding is always at 48 kHz.
    pub input_sample_rate: u32,
    /// Q7.8 dB gain that a player must always apply.
    pub output_gain_q8: i16,
}

impl OpusHead {
    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < 19 || &buf[..8] != b"OpusHead" {
            return None;
        }
        Some(Self {
            channels: buf[9],
            pre_skip: u16::from_le_bytes([buf[10], buf[11]]),
            input_sample_rate: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
            output_gain_q8: i16::from_le_bytes([buf[16], buf[17]]),
        })
    }

    pub fn output_gain_db(&self) -> f64 {
        f64::from(self.output_gain_q8) / 256.0
    }
}

/// What the container says about a track, before decoding it.
#[derive(Clone, Debug)]
pub struct TrackInfo {
    pub path: PathBuf,
    pub codec: Codec,
    pub sample_rate: u32,
    pub channels: usize,
    pub bits_per_sample: Option<u32>,
    /// `Track::num_frames` exactly as Symphonia reports it.
    pub num_frames_raw: Option<u64>,
    /// `Track::delay` (encoder delay / Opus pre-skip) as Symphonia reports it.
    pub delay: Option<u32>,
    /// `Track::padding` as Symphonia reports it.
    pub padding: Option<u32>,
    pub opus_head: Option<OpusHead>,
    /// MD5 of the unencoded audio from FLAC STREAMINFO.
    pub md5: Option<[u8; 16]>,
}

impl TrackInfo {
    /// Number of frames the decoder is expected to deliver after gapless trimming.
    ///
    /// For Ogg Opus, Symphonia 0.6 reports the final granule position as `num_frames`. That
    /// count still includes the pre-skip, so it is subtracted here.
    pub fn playable_frames(&self) -> Option<u64> {
        let n = self.num_frames_raw?;
        match (self.codec, self.opus_head) {
            (Codec::Opus, Some(head)) => Some(n.saturating_sub(u64::from(head.pre_skip))),
            _ => Some(n),
        }
    }
}

/// A demuxer and a decoder for one file, delivering trimmed blocks of audio.
pub struct TrackDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    info: TrackInfo,
    first_packet: bool,
    /// Opus: pre-skip frames left over when the pre-skip is longer than the first packet. The
    /// adapter only trims inside the first packet and then forgets the rest.
    extra_skip: usize,
    frames_out: u64,
    decode_errors: u32,
}

impl TrackDecoder {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let format =
            symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())?;
        let track = format.default_track(TrackType::Audio).ok_or("no audio track")?;
        let track_id = track.id;
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("no audio codec parameters")?;
        let codec = match params.codec {
            c if c == CODEC_ID_FLAC => Codec::Flac,
            c if c == CODEC_ID_OPUS => Codec::Opus,
            c if c == CODEC_ID_MP3 => Codec::Mp3,
            _ => Codec::Other,
        };
        let info = TrackInfo {
            path: path.to_path_buf(),
            codec,
            sample_rate: params.sample_rate.ok_or("unknown sample rate")?,
            channels: params.channels.as_ref().map(|c| c.count()).ok_or("unknown channels")?,
            bits_per_sample: params.bits_per_sample,
            num_frames_raw: track.num_frames,
            delay: track.delay,
            padding: track.padding,
            opus_head: match codec {
                Codec::Opus => params.extra_data.as_deref().and_then(OpusHead::parse),
                _ => None,
            },
            md5: match params.verification_check {
                Some(VerificationCheck::Md5(md5)) => Some(md5),
                _ => None,
            },
        };
        // `gapless` is on by default: decoders drop the frames a packet marks as trim.
        let decoder = codecs().make_audio_decoder(params, &AudioDecoderOptions::default())?;
        Ok(Self { format, decoder, track_id, info, first_packet: true, extra_skip: 0, frames_out: 0, decode_errors: 0 })
    }

    pub fn info(&self) -> &TrackInfo {
        &self.info
    }

    /// Frames delivered so far.
    pub fn frames_out(&self) -> u64 {
        self.frames_out
    }

    /// Packets that failed to decode and were skipped.
    pub fn decode_errors(&self) -> u32 {
        self.decode_errors
    }

    /// Frames still to come, when the container knows the length.
    pub fn frames_left(&self) -> Option<u64> {
        self.info.playable_frames().map(|n| n.saturating_sub(self.frames_out))
    }

    /// Decode the next packet of the track. Returns `false` at the end of the stream. On `true`
    /// the result is available from `self.decoder.last_decoded()`.
    fn advance(&mut self) -> Result<bool> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(false),
                Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            if self.first_packet {
                self.first_packet = false;
                if let Some(head) = self.info.opus_head {
                    let block = packet.block_dur().get() as usize;
                    self.extra_skip = usize::from(head.pre_skip).saturating_sub(block);
                }
            }
            match self.decoder.decode(&packet) {
                Ok(_) => return Ok(true),
                Err(SymphoniaError::DecodeError(_)) => {
                    // A damaged packet: skip it and keep going, as Symphonia recommends.
                    self.decode_errors += 1;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Decode the next block as interleaved `f32` into `out` (replacing its contents).
    /// Returns `false` at the end of the track.
    pub fn next_f32(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        out.clear();
        loop {
            if !self.advance()? {
                return Ok(false);
            }
            let buf = self.decoder.last_decoded();
            let frames = buf.frames();
            if self.extra_skip >= frames {
                self.extra_skip -= frames;
                continue;
            }
            buf.copy_to_vec_interleaved::<f32>(out);
            if self.extra_skip > 0 {
                out.drain(..self.extra_skip * self.info.channels);
                self.extra_skip = 0;
            }
            self.frames_out += (out.len() / self.info.channels) as u64;
            if out.is_empty() {
                // A fully trimmed packet (end padding): nothing to deliver, look at the next.
                continue;
            }
            return Ok(true);
        }
    }

    /// Decode the next block as interleaved integer samples, right-justified to the stream's
    /// bit depth (so a 16-bit FLAC yields values in the `i16` range). Only for decoders that
    /// produce 32-bit integer buffers (FLAC). Returns `false` at the end of the track.
    pub fn next_i32(&mut self, out: &mut Vec<i32>) -> Result<bool> {
        out.clear();
        if !self.advance()? {
            return Ok(false);
        }
        let bits = self.info.bits_per_sample.ok_or("unknown bit depth")?;
        let shift = 32u32.saturating_sub(bits);
        match self.decoder.last_decoded() {
            GenericAudioBufferRef::S32(buf) => {
                out.extend(buf.iter_interleaved().map(|s| s >> shift));
                self.frames_out += buf.frames() as u64;
                Ok(true)
            }
            _ => Err("decoder does not produce 32-bit integer samples".into()),
        }
    }
}
