//! Waveform peaks of a whole file, for a seek bar that shows the track.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::decode::TrackDecoder;
use crate::error::AnalysisError;

/// Minimum and maximum sample value and the loudness of each bucket, over all channels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peaks {
    /// The lowest sample of each bucket.
    pub min: Vec<f32>,
    /// The highest sample of each bucket.
    pub max: Vec<f32>,
    /// The root mean square of the samples of each bucket, linear, 0 to 1 (full scale):
    /// how loud the bucket sounds on average, where the peaks only show its loudest
    /// sample. `20 * log10(rms)` is its level in dBFS.
    pub rms: Vec<f32>,
    /// Frames in the track.
    pub frames: u64,
    /// Sample rate of the track.
    pub sample_rate: u32,
}

/// Frames per first-stage block. Small enough that a few thousand buckets stay accurate for
/// any track longer than a few seconds, large enough that the first stage is tiny.
const STAGE_FRAMES: usize = 256;

/// The extremes and the energy of a stretch of samples.
#[derive(Clone, Copy, Debug)]
struct Stage {
    min: f32,
    max: f32,
    /// The sum of the squares of the samples, and how many there are.
    squares: f64,
    samples: u32,
}

impl Stage {
    fn of(samples: &[f32]) -> Stage {
        // Independent accumulators let the compiler vectorize the scan and shorten
        // the chain of rounded additions for the RMS.
        let (chunks, tail) = samples.as_chunks::<8>();
        let mut lows = [f32::INFINITY; 8];
        let mut highs = [f32::NEG_INFINITY; 8];
        let mut sums = [0.0; 8];
        for chunk in chunks {
            for i in 0..8 {
                let s = chunk[i];
                lows[i] = lows[i].min(s);
                highs[i] = highs[i].max(s);
                sums[i] += s * s;
            }
        }
        let mut min = lows.into_iter().fold(f32::INFINITY, f32::min);
        let mut max = highs.into_iter().fold(f32::NEG_INFINITY, f32::max);
        let mut squares = sums.into_iter().sum::<f32>();
        for &s in tail {
            min = min.min(s);
            max = max.max(s);
            squares += s * s;
        }
        Stage { min, max, squares: f64::from(squares), samples: u32::try_from(samples.len()).unwrap_or(u32::MAX) }
    }
}

/// Compute `buckets` min/max pairs, with the RMS of each bucket, that cover a whole track
/// evenly.
///
/// The file is decoded once, on the calling thread: run it on a worker. Set `cancel` from
/// another thread to give up; the function then returns [`AnalysisError::Cancelled`] within one
/// decoded block. A five-minute track takes a few tenths of a second.
///
/// The samples are the file's own: the loudness gain the engine plays a track with is not
/// applied (the Opus header gain, which is part of the stream, is).
///
/// ```no_run
/// use std::sync::atomic::AtomicBool;
///
/// let cancel = AtomicBool::new(false);
/// let peaks = honeyamp_audio::waveform_peaks("track.opus".as_ref(), 2000, &cancel)?;
/// assert_eq!((peaks.max.len(), peaks.rms.len()), (2000, 2000));
/// # Ok::<(), honeyamp_audio::AnalysisError>(())
/// ```
pub fn waveform_peaks(path: &Path, buckets: usize, cancel: &AtomicBool) -> Result<Peaks, AnalysisError> {
    analyse(&mut TrackDecoder::open(path)?, buckets, cancel, |_| {})
}

/// Analyse an already authorized stream without resolving or opening it again.
///
/// # Errors
/// Returns an error if probing, decoding or reading fails, or the job is cancelled.
pub fn stream_peaks(
    reader: Box<dyn crate::MediaSource>,
    extension: &str,
    buckets: usize,
    cancel: &AtomicBool,
) -> Result<Peaks, AnalysisError> {
    stream_peaks_with_progress(reader, extension, buckets, cancel, |_| {})
}

/// As [`stream_peaks`], reporting the end of each decoded block in source frames.
/// This gives variable-bitrate streams a seek boundary without guessing from byte counts.
///
/// # Errors
/// Returns an error if probing, decoding or reading fails, or the job is cancelled.
pub fn stream_peaks_with_progress(
    reader: Box<dyn crate::MediaSource>,
    extension: &str,
    buckets: usize,
    cancel: &AtomicBool,
    progress: impl FnMut(u64),
) -> Result<Peaks, AnalysisError> {
    let mut decoder = TrackDecoder::for_analysis(reader, extension)?;
    let peaks = analyse(&mut decoder, buckets, cancel, progress)?;
    if decoder.decode_errors() != 0 || decoder.info().frames.is_some_and(|frames| peaks.frames < frames) {
        return Err(crate::DecodeError::Malformed("incomplete stream".into()).into());
    }
    Ok(peaks)
}

#[test]
fn stage_preserves_extrema_and_energy_including_partial_chunks() {
    let data: Vec<_> = (0..STAGE_FRAMES * 2).map(|i| ((i * 43 % 193) as f32 - 60.0) / 137.0).collect();
    for len in 1..=data.len() {
        let samples = &data[..len];
        let stage = Stage::of(samples);
        assert_eq!(stage.samples as usize, len);
        assert_eq!(stage.min, samples.iter().copied().fold(f32::INFINITY, f32::min));
        assert_eq!(stage.max, samples.iter().copied().fold(f32::NEG_INFINITY, f32::max));
        let energy: f64 = samples.iter().map(|&s| f64::from(s).powi(2)).sum();
        assert!((stage.squares - energy).abs() <= energy * 1e-6);
    }
}

fn analyse(
    decoder: &mut TrackDecoder,
    buckets: usize,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<Peaks, AnalysisError> {
    let channels = decoder.info().channels.max(1);
    let stage = STAGE_FRAMES * channels;

    // The track length is not trusted up front: the first stage reduces the audio to one
    // min/max pair and sum of squares per 256 frames while decoding, the second stage folds
    // those into the requested number of buckets once the real length is known.
    let mut stages: Vec<Stage> = Vec::new();
    let mut carry: Vec<f32> = Vec::with_capacity(stage);
    let mut block = Vec::new();

    while decoder.next_block(&mut block)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(AnalysisError::Cancelled);
        }
        progress(decoder.position());
        let mut rest: &[f32] = &block;
        if !carry.is_empty() {
            let need = (stage - carry.len()).min(rest.len());
            carry.extend_from_slice(&rest[..need]);
            rest = &rest[need..];
            if carry.len() == stage {
                stages.push(Stage::of(&carry));
                carry.clear();
            }
        }
        let mut chunks = rest.chunks_exact(stage);
        for chunk in &mut chunks {
            stages.push(Stage::of(chunk));
        }
        carry.extend_from_slice(chunks.remainder());
    }
    if !carry.is_empty() {
        stages.push(Stage::of(&carry));
    }

    let count = stages.len();
    let mut peaks = Peaks {
        min: Vec::with_capacity(buckets),
        max: Vec::with_capacity(buckets),
        rms: Vec::with_capacity(buckets),
        frames: decoder.position(),
        sample_rate: decoder.info().sample_rate,
    };
    for b in 0..buckets {
        // A bucket narrower than a stage shares the stage it falls into.
        let from = b * count / buckets;
        let to = ((b + 1) * count / buckets).max(from + 1).min(count);
        let (lo, hi, rms) = if from < to {
            let span = &stages[from..to];
            let squares: f64 = span.iter().map(|stage| stage.squares).sum();
            let samples: u64 = span.iter().map(|stage| u64::from(stage.samples)).sum();
            let rms = if samples > 0 { (squares / samples as f64).sqrt() as f32 } else { 0.0 };
            (
                span.iter().map(|stage| stage.min).fold(f32::INFINITY, f32::min),
                span.iter().map(|stage| stage.max).fold(f32::NEG_INFINITY, f32::max),
                rms,
            )
        } else {
            (0.0, 0.0, 0.0)
        };
        peaks.min.push(lo);
        peaks.max.push(hi);
        peaks.rms.push(rms);
    }
    Ok(peaks)
}
