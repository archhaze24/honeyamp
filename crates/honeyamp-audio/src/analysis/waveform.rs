//! Waveform peaks of a whole file, for a seek bar that shows the track.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::decode::TrackDecoder;
use crate::error::AnalysisError;

/// Minimum and maximum sample value of each bucket, over all channels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peaks {
    /// The lowest sample of each bucket.
    pub min: Vec<f32>,
    /// The highest sample of each bucket.
    pub max: Vec<f32>,
    /// Frames in the track.
    pub frames: u64,
    /// Sample rate of the track.
    pub sample_rate: u32,
}

/// Frames per first-stage block. Small enough that a few thousand buckets stay accurate for
/// any track longer than a few seconds, large enough that the first stage is tiny.
const STAGE_FRAMES: usize = 256;

/// Compute `buckets` min/max pairs that cover a whole track evenly.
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
/// assert_eq!(peaks.max.len(), 2000);
/// # Ok::<(), honeyamp_audio::AnalysisError>(())
/// ```
pub fn waveform_peaks(path: &Path, buckets: usize, cancel: &AtomicBool) -> Result<Peaks, AnalysisError> {
    let mut decoder = TrackDecoder::open(path)?;
    let channels = decoder.info().channels.max(1);
    let stage = STAGE_FRAMES * channels;

    // The track length is not trusted up front: the first stage reduces the audio to one
    // min/max pair per 256 frames while decoding, the second stage folds those into the
    // requested number of buckets once the real length is known.
    let mut mins: Vec<f32> = Vec::new();
    let mut maxs: Vec<f32> = Vec::new();
    let mut carry: Vec<f32> = Vec::with_capacity(stage);
    let mut block = Vec::new();

    let fold = |samples: &[f32], mins: &mut Vec<f32>, maxs: &mut Vec<f32>| {
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for &s in samples {
            lo = lo.min(s);
            hi = hi.max(s);
        }
        mins.push(lo);
        maxs.push(hi);
    };

    while decoder.next_block(&mut block)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(AnalysisError::Cancelled);
        }
        let mut rest: &[f32] = &block;
        if !carry.is_empty() {
            let need = (stage - carry.len()).min(rest.len());
            carry.extend_from_slice(&rest[..need]);
            rest = &rest[need..];
            if carry.len() == stage {
                fold(&carry, &mut mins, &mut maxs);
                carry.clear();
            }
        }
        let mut chunks = rest.chunks_exact(stage);
        for chunk in &mut chunks {
            fold(chunk, &mut mins, &mut maxs);
        }
        carry.extend_from_slice(chunks.remainder());
    }
    if !carry.is_empty() {
        fold(&carry, &mut mins, &mut maxs);
    }

    let stages = mins.len();
    let mut peaks = Peaks {
        min: Vec::with_capacity(buckets),
        max: Vec::with_capacity(buckets),
        frames: decoder.position(),
        sample_rate: decoder.info().sample_rate,
    };
    for b in 0..buckets {
        // A bucket narrower than a stage shares the stage it falls into.
        let from = b * stages / buckets;
        let to = ((b + 1) * stages / buckets).max(from + 1).min(stages);
        let (lo, hi) = if from < to {
            (
                mins[from..to].iter().copied().fold(f32::INFINITY, f32::min),
                maxs[from..to].iter().copied().fold(f32::NEG_INFINITY, f32::max),
            )
        } else {
            (0.0, 0.0)
        };
        peaks.min.push(lo);
        peaks.max.push(hi);
    }
    Ok(peaks)
}
