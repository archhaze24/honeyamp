//! Opening, decoding and seeking one file.
//!
//! [`TrackDecoder`] delivers exactly the frames a file is meant to play, numbered from 0, and
//! can jump to any of them. It hides what the containers and codecs do differently:
//!
//! - **Trimming is done here, not by the decoders.** Every packet carries the timestamp of its
//!   first frame. Decoders are asked for whole packets, and the part inside the playable range
//!   is cut out afterwards. That gives one code path for encoder delay and padding (MP3, from
//!   the LAME header, or AAC in MP4), for Ogg end trim and Opus pre-skip, and for the frames
//!   in front of a seek target.
//! - **Opus pre-skip.** The pre-skip may span several packets, and a decoder that was reset by a
//!   seek must not drop it again. The libopus adapter removes pre-skip frames only from the
//!   first packet it ever decodes; how many is read off the length of that packet.
//! - **MP3 without a LAME header** (also with a Xing or Info header alone). Nothing states the
//!   encoder delay and padding, and the length is only an estimate: every frame is played
//!   except the 529 frames of the decoder's own delay, as LAME's decoder does, and
//!   [`TrackInfo::frames`] is `None`.
//! - **Opus length.** The Ogg demuxer reports the final granule position as the track length.
//!   That count includes the pre-skip, which is subtracted here.
//! - **Opus output gain.** The gain in the identification header is applied to the samples, as
//!   the reference decoder does.
//! - **Seeking.** A decoder needs audio in front of the target to be in the state it would have
//!   reached by decoding from the start: 80 ms for Opus (more is used), a few frames for the
//!   MP3 bit reservoir and overlap, nothing for FLAC. The pre-roll is decoded and dropped.
//! - **FLAC** comes out of the decoder as left-justified 32-bit integers. As `f32` every sample
//!   of a file with up to 24 bits is exact; [`TrackDecoder::next_block_i32`] gives the integers.
//!   Files with more than 24 bits are refused with [`DecodeError::Unsupported`]: the decoder
//!   gets their stereo decorrelation wrong.
//! - **Not supported:** Opus files with more than two channels, which the Opus decoder refuses
//!   when they are opened, and streams that change their format partway, such as chained Ogg
//!   streams: their first part plays, and decoding then ends with
//!   [`DecodeError::Unsupported`], which the engine reports as a [`TrackError`] followed by
//!   [`TrackSkipped`].
//!
//! [`TrackError`]: crate::Event::TrackError
//! [`TrackSkipped`]: crate::Event::TrackSkipped

mod caf;
mod mp4;
mod musepack;
mod native;
mod opus;
mod stereo;
mod wavpack;

use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use symphonia::core::audio::{Audio, GenericAudioBufferRef};
use symphonia::core::codecs::audio::well_known::{
    CODEC_ID_AAC, CODEC_ID_ALAC, CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_OPUS, CODEC_ID_PCM_F32BE, CODEC_ID_PCM_F32LE,
    CODEC_ID_PCM_F64BE, CODEC_ID_PCM_F64LE, CODEC_ID_PCM_S16BE, CODEC_ID_PCM_S16LE, CODEC_ID_PCM_S24BE,
    CODEC_ID_PCM_S24LE, CODEC_ID_PCM_S32BE, CODEC_ID_PCM_S32LE, CODEC_ID_VORBIS,
};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions, VerificationCheck};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::well_known::{FORMAT_ID_AIFF, FORMAT_ID_CAF, FORMAT_ID_ISOMP4, FORMAT_ID_WAVE};
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Duration as TsDuration, TimeBase, Timestamp};
use symphonia_adapter_libopus::OpusDecoder;

pub use self::opus::OpusHead;
pub use self::stereo::StereoMapper;
use crate::error::DecodeError;

/// A factory for independent, seekable readers of the same encoded audio. Opens, reads
/// and seeks run on worker threads. Bound all waits and keep credentials out of errors
/// and debug output.
pub trait StreamSource: Send + Sync + std::fmt::Debug {
    /// Open a new reader at byte zero, including when a seek restarts the decoder.
    fn open(&self) -> std::io::Result<Box<dyn MediaSource>>;

    /// File extension without a leading dot, used as a hint for format detection.
    fn extension(&self) -> &str;

    /// Observe interleaved PCM before gain or resampling. Called on the decoder
    /// thread, never the output callback. The frame offset follows seeks.
    fn decoded(&self, _frame: u64, _info: &TrackInfo, _samples: &[f32]) {}

    /// Recheck permission immediately before playback, including after preloading.
    /// This runs on the decode thread and must not perform network I/O.
    fn check_access(&self) -> std::io::Result<()> {
        Ok(())
    }

    /// Open one response for this playback, or return `None` to use independent readers.
    /// This runs once per play, including when a queue entry repeats.
    fn open_buffer(&self, _cancelled: Arc<AtomicBool>) -> std::io::Result<Option<Arc<dyn StreamBuffer>>> {
        Ok(None)
    }

    /// Long-running sources should check this flag while opening and reading. The engine
    /// sets it when stopped, dropped, given a replacement queue or abandoning a pending open.
    /// Never set it yourself.
    fn open_cancellable(&self, _cancelled: Arc<AtomicBool>) -> std::io::Result<Box<dyn MediaSource>> {
        self.open()
    }
}

/// A single response retained until the output has played this occurrence.
/// Rewinding a decoder must not repeat a request or switch to another recording.
pub trait StreamBuffer: Send + Sync {
    /// An independent cursor at the beginning of this response.
    fn reader(self: Arc<Self>) -> std::io::Result<Box<dyn MediaSource>>;

    /// Recheck the live grant after a queued open and before a seek.
    fn check_access(&self) -> std::io::Result<()>;

    /// Report the next frame after a decoded block, before resampling.
    fn decoded_to(&self, frame: u64);

    /// A complete response supports ordinary demuxer seeks.
    fn is_complete(&self) -> bool;

    /// Verify that reaching this frame does not require more network data.
    ///
    /// # Errors
    /// Return [`DecodeError::NotBuffered`] for an unread part or
    /// [`DecodeError::BufferLimit`] if the retained bytes had to be discarded.
    fn check_seek(&self, frame: u64) -> Result<(), DecodeError>;
}

#[derive(Clone)]
pub(crate) struct StreamInput {
    source: Arc<dyn StreamSource>,
    cancelled: Arc<AtomicBool>,
    buffer: Option<Arc<dyn StreamBuffer>>,
}

impl StreamInput {
    /// False once this response has discarded the bytes needed to start a fresh decoder.
    pub(crate) fn can_rewind(&self) -> bool {
        self.buffer.as_ref().is_some_and(|buffer| buffer.check_seek(0).is_ok())
    }
}

/// Frames decoded and dropped in front of an Opus seek target. RFC 7845 asks for at least
/// 80 ms (3840 frames); with one second the decoder state is indistinguishable from a decode
/// from the start, and it costs about two milliseconds.
const OPUS_PREROLL_FRAMES: i64 = 48_000;

/// MPEG frames decoded and dropped in front of an MP3 seek target: enough to refill the bit
/// reservoir and the overlap of the filter bank.
const MP3_PREROLL_MPEG_FRAMES: i64 = 10;
const MP3_FRAMES_PER_MPEG_FRAME: i64 = 1152;

/// Pre-roll for the AAC and Vorbis transform overlap after a seek.
const TRANSFORM_PREROLL_FRAMES: i64 = 4096;

/// The delay of the MP3 decoder's filter bank (528 + 1 frames). The demuxer includes it in the
/// delay it reads from a LAME header; for a file without one it is all that is known.
const MP3_DECODER_DELAY: i64 = 529;

/// The longest stretch of audio one Ogg page can hold: 255 packets of 120 ms at 48 kHz.
///
/// The Ogg demuxer cannot time the packets of the last page correctly when a seek lands in it
/// (the page's end position excludes the trimmed padding), so a seek never lands closer to the
/// end than this.
const OGG_PAGE_MAX_FRAMES: i64 = 255 * 5760;
const VORBIS_PAGE_MAX_FRAMES: i64 = 255 * 4096;

/// Demuxer errors in a row after which a file is given up on.
const MAX_CONSECUTIVE_DEMUX_ERRORS: u32 = 64;

/// What a file is reported as when a demuxer panics on it. The Core Audio Format demuxer does
/// unchecked arithmetic on header fields, which a damaged file can overflow.
const DEMUXER_PANIC: &str = "the container is damaged";

/// The linear PCM formats of a CAF file that are played.
const CAF_PCM: [symphonia::core::codecs::audio::AudioCodecId; 10] = [
    CODEC_ID_PCM_S16LE,
    CODEC_ID_PCM_S16BE,
    CODEC_ID_PCM_S24LE,
    CODEC_ID_PCM_S24BE,
    CODEC_ID_PCM_S32LE,
    CODEC_ID_PCM_S32BE,
    CODEC_ID_PCM_F32LE,
    CODEC_ID_PCM_F32BE,
    CODEC_ID_PCM_F64LE,
    CODEC_ID_PCM_F64BE,
];

/// The codec registry: the enabled Symphonia decoders plus libopus.
fn codecs() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder::<OpusDecoder>();
        registry
    })
}

/// The codecs the engine plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Codec {
    /// FLAC.
    Flac,
    /// Opus in an Ogg container.
    Opus,
    /// MPEG-1/2 Layer III.
    Mp3,
    /// AAC-LC.
    Aac,
    /// Apple Lossless.
    Alac,
    /// WAVE audio.
    Wav,
    /// AIFF or AIFF-C audio.
    Aiff,
    /// Ogg Vorbis.
    Vorbis,
    /// WavPack PCM.
    WavPack,
    /// Musepack SV7 or SV8.
    Musepack,
    /// Monkey's Audio.
    Ape,
    /// Linear PCM in a Core Audio Format file. ALAC and AAC in CAF are [`Codec::Alac`] and
    /// [`Codec::Aac`].
    Caf,
}

/// What is known about a track before decoding it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackInfo {
    /// The codec.
    pub codec: Codec,
    /// Sample rate of the decoded audio. Always 48 kHz for Opus.
    pub sample_rate: u32,
    /// Channel count of the decoded audio.
    pub channels: usize,
    /// Bits per sample, for lossless codecs.
    pub bits_per_sample: Option<u32>,
    /// Frames the track plays, after removing encoder delay and padding, when the container
    /// states it. `None` for an MP3 file without a LAME header, whose length is only
    /// estimated from its bitrate: the caller may know a better estimate from its tags.
    pub frames: Option<u64>,
    /// The Opus identification header.
    pub opus_head: Option<OpusHead>,
    /// MD5 of the unencoded audio from the FLAC stream information, when it was computed.
    pub md5: Option<[u8; 16]>,
}

impl TrackInfo {
    /// The playing time, when the container states the length.
    pub fn duration(&self) -> Option<Duration> {
        self.frames.map(|frames| frames_to_duration(frames, self.sample_rate))
    }
}

/// The time that `frames` frames take at `sample_rate`.
///
/// Rounded up to the next nanosecond, so that [`duration_to_frames`] gives back exactly
/// `frames`: a position reported as a time and handed back to a seek lands on the same frame.
pub(crate) fn frames_to_duration(frames: u64, sample_rate: u32) -> Duration {
    let rate = u64::from(sample_rate.max(1));
    Duration::new(frames / rate, ((frames % rate) * 1_000_000_000).div_ceil(rate) as u32)
}

/// The frame that is playing `time` into a track at `sample_rate`.
pub(crate) fn duration_to_frames(time: Duration, sample_rate: u32) -> u64 {
    let nanos = time.as_nanos() * u128::from(sample_rate) / 1_000_000_000;
    u64::try_from(nanos).unwrap_or(u64::MAX)
}

/// The demuxer and decoder of one file with the facts read from its headers.
struct Opened {
    backend: Backend,
    info: TrackInfo,
    /// Timestamp of the first frame that is played.
    origin: i64,
    /// Timestamp one past the last frame that is played, when known.
    end: Option<i64>,
}

enum Backend {
    Symphonia(Symphonia),
    Native(native::Decoder),
}

struct Symphonia {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    /// Demuxer timestamps converted to decoded frames.
    frames_per_tick: (u64, u64),
}

fn rescale(value: i64, numerator: u64, denominator: u64) -> i64 {
    if numerator == denominator {
        return value;
    }
    let scaled = i128::from(value) * i128::from(numerator);
    let rounded = (scaled + scaled.signum() * i128::from(denominator / 2)) / i128::from(denominator);
    rounded.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn open_input(path: &Path, stream: Option<&StreamInput>) -> Result<Opened, DecodeError> {
    if let Some(stream) = stream {
        if stream.cancelled.load(Ordering::Acquire) {
            return Err(DecodeError::io(path, &std::io::ErrorKind::Interrupted.into()));
        }
        let reader = match &stream.buffer {
            Some(buffer) => buffer.clone().reader(),
            None => stream.source.open_cancellable(Arc::clone(&stream.cancelled)),
        }
        .map_err(|e| DecodeError::io(path, &e))?;
        return probe(path, reader, Some(stream.source.extension()), false);
    }
    if let Some((decoder, info)) = native::Decoder::open(path)? {
        return Ok(Opened {
            end: info.frames.and_then(|n| i64::try_from(n).ok()),
            info,
            origin: 0,
            backend: Backend::Native(decoder),
        });
    }
    let file = File::open(path).map_err(|e| DecodeError::io(path, &e))?;
    let extension = path.extension().and_then(|ext| ext.to_str());
    let source = if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("caf")) {
        caf::media_source(file).map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidData => DecodeError::Malformed(error.to_string()),
            _ => DecodeError::io(path, &error),
        })?
    } else {
        Box::new(file)
    };
    probe(path, source, extension, true)
}

fn probe(
    path: &Path,
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    local: bool,
) -> Result<Opened, DecodeError> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(ext);
    }
    let probed = catch_unwind(AssertUnwindSafe(|| {
        symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
    }))
    .map_err(|_| DecodeError::Malformed(DEMUXER_PANIC.into()))?;
    let mut format = probed.map_err(|e| match e {
        SymphoniaError::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            DecodeError::Unsupported("not an audio file this player knows".into())
        }
        other => DecodeError::from_symphonia(path, other),
    })?;
    let track = format.default_track(TrackType::Audio).ok_or(DecodeError::NoAudioTrack)?;
    let track_id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or(DecodeError::NoAudioTrack)?;
    let container = format.format_info().format;
    let is_caf = container == FORMAT_ID_CAF;
    let codec = match params.codec {
        // Core Audio Format holds many codecs; only these are played. What FLAC, MP3 and Opus
        // need from their own containers (STREAMINFO, LAME header, Ogg headers) is not there.
        c if is_caf && c == CODEC_ID_ALAC => Codec::Alac,
        c if is_caf && c == CODEC_ID_AAC => Codec::Aac,
        c if is_caf && CAF_PCM.contains(&c) => Codec::Caf,
        other if is_caf => return Err(DecodeError::Unsupported(format!("codec {other} in a Core Audio Format file"))),
        c if c == CODEC_ID_FLAC => Codec::Flac,
        c if c == CODEC_ID_OPUS => Codec::Opus,
        c if c == CODEC_ID_MP3 => Codec::Mp3,
        c if c == CODEC_ID_AAC => Codec::Aac,
        c if c == CODEC_ID_ALAC => Codec::Alac,
        c if c == CODEC_ID_VORBIS => Codec::Vorbis,
        _ if container == FORMAT_ID_WAVE => Codec::Wav,
        _ if container == FORMAT_ID_AIFF => Codec::Aiff,
        other => return Err(DecodeError::Unsupported(format!("codec {other}"))),
    };
    let sample_rate = params.sample_rate.filter(|r| *r > 0).ok_or(DecodeError::MissingParameter("sample rate"))?;
    let channels = params.channels.as_ref().map(|c| c.count()).ok_or(DecodeError::MissingParameter("channels"))?;
    // Fail early on layouts that cannot be played.
    StereoMapper::for_codec(codec, channels)?;
    if is_caf && channels > 2 {
        // The order of the channels in a CAF file is given by its layout, and the demuxer does not
        // pass the order on.
        return Err(DecodeError::UnsupportedChannels(channels));
    }
    if let (Codec::Flac, Some(bits @ 25..)) = (codec, params.bits_per_sample) {
        // Symphonia decodes the side channel of such files, which needs one bit more than the
        // samples have, wrongly: refused instead of played distorted.
        return Err(DecodeError::Unsupported(format!("{bits}-bit FLAC (at most 24 bits are supported)")));
    }
    let opus_head = match codec {
        Codec::Opus => params.extra_data.as_deref().and_then(OpusHead::parse),
        _ => None,
    };

    // The playable range in timestamps. FLAC and MP3 count from 0 (the MP3 demuxer gives the
    // encoder delay negative timestamps). Ogg Opus counts every decoded frame from the start of
    // the stream, so playback starts `pre_skip` frames in, and the length the demuxer reports
    // is the final position on that scale.
    let time_base = track.time_base.or_else(|| TimeBase::try_from_recip(sample_rate)).expect("nonzero sample rate");
    let frames_per_tick = (u64::from(time_base.numer.get()) * u64::from(sample_rate), u64::from(time_base.denom.get()));
    let total_frames = track.num_frames.and_then(|n| i64::try_from(n).ok()).or_else(|| {
        let duration = i64::try_from(track.duration?.get()).ok()?;
        Some(rescale(duration, frames_per_tick.0, frames_per_tick.1))
    });
    let total_frames = if is_caf {
        // The packet table states the frames to play (the priming and remainder frames of the
        // encoder are not among them), and the packets start at minus the priming. Linear PCM
        // has no packet table to state it: its length is that of the data, which holds the
        // priming and remainder frames if the file gives any. A length of 0 is what a writer
        // that did not know the length leaves.
        let padding = if codec == Codec::Caf {
            i64::from(track.delay.unwrap_or(0)) + i64::from(track.padding.unwrap_or(0))
        } else {
            0
        };
        total_frames.map(|n| n.saturating_sub(padding)).filter(|&n| n > 0)
    } else {
        total_frames
    };
    let (origin, end) = match opus_head {
        Some(head) => {
            let origin = track.start_ts.get().max(0).saturating_add(i64::from(head.pre_skip));
            (origin, track.num_frames.and_then(|n| i64::try_from(n).ok()).map(|end| end.max(origin)))
        }
        // Without a LAME header nothing states the encoder delay and padding, and the length the
        // demuxer reports is an estimate from the bitrate that must not cut playback short.
        // Every frame is played except the decoder's own delay, as LAME's decoder does. A delay
        // of 0 does not come from a LAME header (its delay includes the decoder's 529 frames):
        // the demuxer reports it for a Xing or Info header without one.
        None if codec == Codec::Mp3 && track.delay.is_none_or(|delay| delay == 0) => (MP3_DECODER_DELAY, None),
        None => (0, total_frames),
    };

    // A CAF file states 0 bits for the compressed formats.
    let bits_per_sample = params.bits_per_sample.filter(|&bits| bits > 0);
    let md5 = match params.verification_check {
        // An all-zero MD5 means "not computed".
        Some(VerificationCheck::Md5(md5)) if md5.iter().any(|b| *b != 0) => Some(md5),
        _ => None,
    };
    // Trimming is done by `TrackDecoder`, see the module documentation.
    let decoder = codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default().gapless(false))
        .map_err(|e| DecodeError::from_symphonia(path, e))?;
    let (origin, end) = match codec {
        Codec::Aac if container == FORMAT_ID_ISOMP4 => {
            mp4::playable_range(&mut *format, local.then_some(path), track_id, time_base, sample_rate, end)
                .map_or((origin, end), |(start, stop)| (start, Some(stop)))
        }
        _ => (origin, end),
    };
    let info = TrackInfo {
        codec,
        sample_rate,
        channels,
        bits_per_sample,
        frames: end.map(|end| (end - origin) as u64),
        opus_head,
        md5,
    };
    let backend = Backend::Symphonia(Symphonia { format, decoder, track_id, frames_per_tick });
    Ok(Opened { backend, info, origin, end })
}

/// The part of the decoder's last buffer that is to be delivered.
struct Slice {
    /// Frames of the decoded buffer to drop at its start.
    skip: usize,
    /// Frames to deliver.
    take: usize,
    /// The packet could not be decoded: deliver silence instead of the buffer.
    silent: bool,
}

/// A demuxer and a decoder for one file, delivering the frames the file is meant to play.
///
/// ```no_run
/// use honeyamp_audio::decode::TrackDecoder;
///
/// let mut decoder = TrackDecoder::open("track.flac".as_ref())?;
/// let channels = decoder.info().channels;
/// decoder.seek(44_100)?;
/// let mut block = Vec::new();
/// while decoder.next_block(&mut block)? {
///     // `block` holds interleaved `f32` samples, `channels` per frame.
///     assert_eq!(block.len() % channels, 0);
/// }
/// # Ok::<(), honeyamp_audio::DecodeError>(())
/// ```
pub struct TrackDecoder {
    path: PathBuf,
    stream: Option<StreamInput>,
    opened: Opened,
    /// Linear factor of the Opus header gain; 1.0 for everything else.
    header_gain: f32,
    /// Frames with a timestamp below this are dropped: the playable start or a seek target.
    deliver_from: i64,
    /// Packets that end at or before this timestamp are not decoded at all.
    decode_from: i64,
    /// Index of the next frame to deliver.
    position: u64,
    finished: bool,
    decode_errors: u32,
    native_samples: Vec<i32>,
}

impl TrackDecoder {
    /// Open a file and read its headers.
    pub fn open(path: &Path) -> Result<Self, DecodeError> {
        Self::open_source(path, None)
    }

    pub(crate) fn open_track(track: &crate::Track, cancelled: &Arc<AtomicBool>) -> Result<Self, DecodeError> {
        let Some(source) = &track.stream else {
            return Self::open(&track.path);
        };
        if cancelled.load(Ordering::Acquire) {
            return Err(DecodeError::io(&track.path, &std::io::ErrorKind::Interrupted.into()));
        }
        let buffer = source.open_buffer(cancelled.clone()).map_err(|e| DecodeError::io(&track.path, &e))?;
        let stream = StreamInput { source: source.clone(), cancelled: cancelled.clone(), buffer };
        Self::open_source(&track.path, Some(stream))
    }

    pub(crate) fn retained_stream(&self) -> Option<StreamInput> {
        self.stream.as_ref().filter(|input| input.buffer.is_some()).cloned()
    }

    pub(crate) fn reopen(
        track: &crate::Track,
        cancelled: &Arc<AtomicBool>,
        retained: Option<&StreamInput>,
    ) -> Result<Self, DecodeError> {
        match retained {
            Some(stream) => {
                if let Some(buffer) = &stream.buffer {
                    buffer.check_seek(0)?;
                }
                Self::open_source(&track.path, Some(stream.clone()))
            }
            None => Self::open_track(track, cancelled),
        }
    }

    pub(crate) fn check_access(&self) -> Result<(), DecodeError> {
        if let Some(input) = &self.stream {
            input.source.check_access().map_err(|e| DecodeError::io(&self.path, &e))?;
            if let Some(buffer) = &input.buffer {
                buffer.check_access().map_err(|e| DecodeError::io(&self.path, &e))?;
            }
        }
        Ok(())
    }

    fn open_source(path: &Path, stream: Option<StreamInput>) -> Result<Self, DecodeError> {
        let opened = open_input(path, stream.as_ref())?;
        Ok(Self::from_opened(path, opened, stream))
    }

    pub(crate) fn for_analysis(reader: Box<dyn MediaSource>, extension: &str) -> Result<Self, DecodeError> {
        let path = Path::new("");
        Ok(Self::from_opened(path, probe(path, reader, Some(extension), false)?, None))
    }

    fn from_opened(path: &Path, opened: Opened, stream: Option<StreamInput>) -> Self {
        Self {
            header_gain: opened.info.opus_head.map_or(1.0, |head| head.output_gain_linear()),
            deliver_from: opened.origin,
            decode_from: i64::MIN,
            position: 0,
            finished: false,
            decode_errors: 0,
            native_samples: Vec::new(),
            path: path.to_path_buf(),
            stream,
            opened,
        }
    }

    /// The file this decoder reads.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn is_stream(&self) -> bool {
        self.stream.is_some()
    }

    /// What the headers say about the track.
    pub fn info(&self) -> &TrackInfo {
        &self.opened.info
    }

    /// Index of the next frame [`next_block`](Self::next_block) delivers.
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Frames still to come, when the container states the length.
    pub fn frames_left(&self) -> Option<u64> {
        self.opened.info.frames.map(|n| n.saturating_sub(self.position))
    }

    /// Packets that failed to decode and were replaced with silence.
    pub fn decode_errors(&self) -> u32 {
        self.decode_errors
    }

    pub(crate) fn stereo_mapper(&self) -> Result<StereoMapper, DecodeError> {
        if let Backend::Native(decoder) = &self.opened.backend {
            return decoder.stereo_mapper(self.opened.info.channels);
        }
        StereoMapper::for_codec(self.opened.info.codec, self.opened.info.channels)
    }

    /// Move to frame `frame`, so that the next block starts exactly there. Positions past the
    /// end are clamped to the end. Returns the position reached.
    ///
    /// On an error the decoder keeps its old position when it can; when it cannot, the next
    /// block reports the end of the track.
    pub fn seek(&mut self, frame: u64) -> Result<u64, DecodeError> {
        let frame = match self.opened.info.frames {
            Some(total) => frame.min(total),
            None => frame,
        };
        if let Some(buffer) = self.stream.as_ref().and_then(|s| s.buffer.as_ref()) {
            buffer.check_access().map_err(|e| DecodeError::io(&self.path, &e))?;
            buffer.check_seek(frame)?;
        }
        if self.opened.info.frames == Some(frame) {
            self.position = frame;
            self.finished = true;
            return Ok(frame);
        }
        if matches!(self.opened.backend, Backend::Native(_)) {
            if self.finished {
                self.opened = open_input(&self.path, self.stream.as_ref())?;
            }
            if let Backend::Native(decoder) = &mut self.opened.backend {
                if let Err(error) = decoder.seek(frame) {
                    self.finished = true;
                    return Err(error);
                }
                self.position = frame;
                self.finished = false;
                return Ok(frame);
            }
        }
        let origin = self.opened.origin;
        let target = origin.saturating_add(i64::try_from(frame).unwrap_or(i64::MAX));
        let preroll = match self.opened.info.codec {
            Codec::Opus => OPUS_PREROLL_FRAMES,
            Codec::Mp3 => MP3_PREROLL_MPEG_FRAMES * MP3_FRAMES_PER_MPEG_FRAME,
            Codec::Aac | Codec::Vorbis => TRANSFORM_PREROLL_FRAMES,
            _ => 0,
        };
        let decode_from = target - preroll;
        // Where the demuxer is asked to go.
        let land = match (self.opened.info.codec, self.opened.end) {
            (Codec::Opus, Some(end)) => decode_from.min(end - OGG_PAGE_MAX_FRAMES),
            (Codec::Vorbis, Some(end)) => decode_from.min(end - VORBIS_PAGE_MAX_FRAMES),
            // Without a known end the demuxer cannot bisect anyway.
            (Codec::Opus | Codec::Vorbis, None) => i64::MIN,
            _ => decode_from,
        };

        // Close to the start, decoding from the very beginning is both exact and cheap, and it
        // avoids every special case of the first packets.
        // A growing response has no stable byte length. Seek through its retained
        // packets instead of asking the demuxer to seek to an unread byte.
        let mut from_start = land <= origin
            || self.stream.as_ref().and_then(|input| input.buffer.as_ref()).is_some_and(|b| !b.is_complete());
        if !from_start {
            // Once the MP4 atom iterator reaches EOF, seeking only resets its track cursor.
            if self.finished && matches!(self.opened.info.codec, Codec::Aac | Codec::Alac) {
                self.opened = open_input(&self.path, self.stream.as_ref())?;
            }
            if let Backend::Symphonia(backend) = &mut self.opened.backend {
                let (numerator, denominator) = backend.frames_per_tick;
                let ts = Timestamp::new(rescale(land, denominator, numerator));
                let to = SeekTo::Timestamp { ts, track_id: backend.track_id };
                match catch_unwind(AssertUnwindSafe(|| backend.format.seek(SeekMode::Accurate, to))) {
                    Ok(Ok(_)) => backend.decoder.reset(),
                    // The demuxer may have moved already: start over.
                    Ok(Err(_)) | Err(_) => from_start = true,
                }
            }
        }
        if from_start {
            // A fresh demuxer and decoder. The old pair stays in place if the file is gone.
            self.opened = open_input(&self.path, self.stream.as_ref())?;
            self.header_gain = self.opened.info.opus_head.map_or(1.0, |head| head.output_gain_linear());
        }
        self.decode_from = decode_from;
        self.deliver_from = target;
        self.position = frame;
        self.finished = false;
        Ok(frame)
    }

    /// Read and decode packets until one has frames to deliver. Returns `None` at the end of
    /// the track. On `Some`, the frames are in the Symphonia decoder's last buffer.
    fn advance(&mut self) -> Result<Option<Slice>, DecodeError> {
        if self.finished {
            return Ok(None);
        }
        let Backend::Symphonia(backend) = &mut self.opened.backend else {
            unreachable!("native decoders supply their own blocks");
        };
        let mut demux_errors = 0;
        loop {
            let Ok(next) = catch_unwind(AssertUnwindSafe(|| backend.format.next_packet())) else {
                self.finished = true;
                return Err(DecodeError::Malformed(DEMUXER_PANIC.into()));
            };
            let mut packet = match next {
                Ok(Some(packet)) => packet,
                Ok(None) => break,
                // A file that ends in the middle of a packet has ended.
                Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                // The stream changes its format partway, as a chained Ogg stream does at the
                // start of its second part. That is not played: the file is reported as cut
                // short instead of ending as if it were complete.
                Err(SymphoniaError::ResetRequired) => {
                    self.finished = true;
                    return Err(DecodeError::Unsupported(
                        "a stream that changes its format partway, such as a chained Ogg stream: only its first \
                         part is played"
                            .into(),
                    ));
                }
                Err(SymphoniaError::DecodeError(msg)) => {
                    demux_errors += 1;
                    if demux_errors > MAX_CONSECUTIVE_DEMUX_ERRORS {
                        self.finished = true;
                        return Err(DecodeError::Malformed(msg.to_string()));
                    }
                    continue;
                }
                Err(e) => {
                    self.finished = true;
                    return Err(DecodeError::from_symphonia(&self.path, e));
                }
            };
            demux_errors = 0;
            if packet.track_id != backend.track_id {
                continue;
            }

            let codec = self.opened.info.codec;
            let (numerator, denominator) = backend.frames_per_tick;
            let to_frames = |ticks| rescale(ticks, numerator, denominator);
            let as_frames = |d: TsDuration| to_frames(i64::try_from(d.get()).unwrap_or(i64::MAX));
            let pts = to_frames(packet.pts.get());
            // May be too long for an MP3 packet with trimming, which only costs a decode.
            let stated_block = as_frames(packet.block_dur());
            if pts.saturating_add(stated_block) <= self.decode_from {
                continue;
            }
            // Where an Ogg stream ends is only known as the end trim of its last packets. The
            // other containers state the length, which is applied below.
            let trim_end = if matches!(codec, Codec::Opus | Codec::Vorbis) { as_frames(packet.trim_end) } else { 0 };
            let stated_frames = as_frames(packet.dur);

            // Ask the decoder for the whole packet.
            packet.trim_start = TsDuration::ZERO;
            packet.trim_end = TsDuration::ZERO;
            let decoded = match backend.decoder.decode(&packet) {
                Ok(buffer) => Some(buffer.frames() as i64),
                // A damaged packet: its place in the track is kept, filled with silence.
                Err(SymphoniaError::DecodeError(_)) => None,
                Err(e) => {
                    self.finished = true;
                    return Err(DecodeError::from_symphonia(&self.path, e));
                }
            };
            // The packet covers the timestamps `pts..block_end`. The Ogg demuxer knows the
            // length of an Opus packet from its header; for the others the decoder's output is
            // the measure (the MP3 demuxer overstates the length of trimmed packets).
            let block = match decoded {
                _ if codec == Codec::Opus => stated_block,
                Some(frames) => frames,
                None => stated_frames,
            };
            let block_end = pts.saturating_add(block);
            // Narrow it to the playable range and to what a seek asked for.
            let from = pts.max(self.deliver_from);
            let to = (block_end - trim_end).min(self.opened.end.unwrap_or(i64::MAX));
            if to <= from {
                // Nothing of this packet is played: encoder delay, padding or seek pre-roll.
                continue;
            }
            let Some(frames) = decoded else {
                self.decode_errors += 1;
                self.position = (to - self.opened.origin) as u64;
                return Ok(Some(Slice { skip: 0, take: (to - from) as usize, silent: true }));
            };
            // A buffer shorter than the packet lost frames at its start: the libopus adapter
            // dropped pre-skip frames from the first packet it decoded.
            let buffer_start = (block_end - frames).max(pts);
            let from = from.max(buffer_start);
            if to <= from {
                continue;
            }
            self.position = (to - self.opened.origin) as u64;
            return Ok(Some(Slice { skip: (from - buffer_start) as usize, take: (to - from) as usize, silent: false }));
        }
        self.finished = true;
        Ok(None)
    }

    fn advance_native(&mut self, out: &mut Vec<i32>) -> Result<bool, DecodeError> {
        let left = self.frames_left();
        if self.finished || left == Some(0) {
            return Ok(false);
        }
        let Backend::Native(decoder) = &mut self.opened.backend else {
            unreachable!("Symphonia decoders supply packet buffers");
        };
        match decoder.read(out) {
            Ok(()) if !out.is_empty() => {
                let channels = self.opened.info.channels;
                let frames = (out.len() / channels) as u64;
                let take = frames.min(left.unwrap_or(frames));
                out.truncate(take as usize * channels);
                self.position += take;
                Ok(true)
            }
            Ok(()) if self.opened.info.frames.is_none() => {
                self.finished = true;
                Ok(false)
            }
            Ok(()) => {
                self.finished = true;
                Err(DecodeError::Malformed("audio ended before the stated sample count".into()))
            }
            Err(error) => {
                self.finished = true;
                Err(error)
            }
        }
    }

    /// Decode the next block as interleaved `f32`, replacing the contents of `out`. Returns
    /// `false` at the end of the track.
    pub fn next_block(&mut self, out: &mut Vec<f32>) -> Result<bool, DecodeError> {
        let frame = self.position();
        let ready = self.read_block(out)?;
        if ready && let Some(input) = &self.stream {
            if let Some(buffer) = &input.buffer {
                buffer.decoded_to(self.position);
            }
            input.source.decoded(frame, self.info(), out);
        }
        Ok(ready)
    }

    fn read_block(&mut self, out: &mut Vec<f32>) -> Result<bool, DecodeError> {
        out.clear();
        if matches!(self.opened.backend, Backend::Native(_)) {
            let mut samples = std::mem::take(&mut self.native_samples);
            let result = self.advance_native(&mut samples);
            if matches!(result, Ok(true)) {
                if let Some(bits) = self.opened.info.bits_per_sample {
                    let scale = (1_u32 << (bits - 1)) as f32;
                    out.extend(samples.iter().map(|&sample| sample as f32 / scale));
                } else {
                    out.extend(samples.iter().map(|&sample| f32::from_bits(sample as u32)));
                }
            }
            self.native_samples = samples;
            return result;
        }
        let Some(slice) = self.advance()? else {
            return Ok(false);
        };
        let channels = self.opened.info.channels;
        if slice.silent {
            out.resize(slice.take * channels, 0.0);
            return Ok(true);
        }
        self.symphonia_samples().copy_to_vec_interleaved::<f32>(out);
        out.truncate((slice.skip + slice.take) * channels);
        out.drain(..slice.skip * channels);
        if self.header_gain != 1.0 {
            for sample in out.iter_mut() {
                *sample *= self.header_gain;
            }
        }
        Ok(true)
    }

    /// Decode the next block as interleaved integer samples, right-justified to the stream's
    /// bit depth (a 16-bit file yields values in the `i16` range), replacing the contents of
    /// `out`. Only for codecs that decode to integers. Returns `false` at the end of
    /// the track.
    pub fn next_block_i32(&mut self, out: &mut Vec<i32>) -> Result<bool, DecodeError> {
        out.clear();
        let bits = self.opened.info.bits_per_sample.ok_or(DecodeError::NotInteger)?;
        if matches!(self.opened.backend, Backend::Native(_)) {
            return self.advance_native(out);
        }
        let shift = 32u32.saturating_sub(bits);
        let Some(slice) = self.advance()? else {
            return Ok(false);
        };
        let channels = self.opened.info.channels;
        if slice.silent {
            out.resize(slice.take * channels, 0);
            return Ok(true);
        }
        match self.symphonia_samples() {
            GenericAudioBufferRef::S32(buffer) => {
                out.extend(
                    buffer
                        .iter_interleaved()
                        .skip(slice.skip * channels)
                        .take(slice.take * channels)
                        .map(|s| s >> shift),
                );
                Ok(true)
            }
            _ => Err(DecodeError::NotInteger),
        }
    }

    fn symphonia_samples(&self) -> GenericAudioBufferRef<'_> {
        let Backend::Symphonia(backend) = &self.opened.backend else {
            unreachable!("native decoders supply their own blocks");
        };
        backend.decoder.last_decoded()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_durations_convert_both_ways() {
        assert_eq!(frames_to_duration(44_100, 44_100), Duration::from_secs(1));
        assert_eq!(frames_to_duration(48_000 * 3600 * 5 + 24_000, 48_000), Duration::from_millis(5 * 3_600_000 + 500));
        assert_eq!(duration_to_frames(Duration::from_millis(1500), 48_000), 72_000);
        assert_eq!(duration_to_frames(Duration::from_secs(1), 44_100), 44_100);
        // A time from a frame position leads back to exactly that frame, at every rate.
        for rate in [8_000u32, 22_050, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 384_000] {
            for frames in [0u64, 1, 587, 44_099, 44_100, 123_456_789, u64::from(rate) - 1, u64::from(rate) * 3601 + 7] {
                assert_eq!(duration_to_frames(frames_to_duration(frames, rate), rate), frames, "{frames} at {rate} Hz");
            }
        }
    }

    #[test]
    fn a_missing_file_is_an_io_error() {
        let error = TrackDecoder::open(Path::new("/nonexistent/track.flac")).err().unwrap();
        assert!(matches!(error, DecodeError::Io { kind: std::io::ErrorKind::NotFound, .. }), "{error:?}");
    }
}
