//! Measurements: single-thread decode speed and waveform peak extraction.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::Result;
use crate::decode::{Codec, TrackDecoder};

#[derive(Clone, Copy, Debug)]
pub struct DecodeTiming {
    pub codec: Codec,
    pub frames: u64,
    pub sample_rate: u32,
    /// Time to open the file (probe the container, create the decoder).
    pub open: Duration,
    /// Time to decode every packet to interleaved `f32`.
    pub decode: Duration,
}

impl DecodeTiming {
    pub fn audio_seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate)
    }

    /// Decode speed as a multiple of real time.
    pub fn realtime_factor(&self) -> f64 {
        self.audio_seconds() / self.decode.as_secs_f64()
    }
}

/// Decode a whole file on the calling thread and time it.
pub fn time_decode(path: &Path) -> Result<DecodeTiming> {
    let t0 = Instant::now();
    let mut decoder = TrackDecoder::open(path)?;
    let open = t0.elapsed();
    let mut block = Vec::new();
    let t1 = Instant::now();
    while decoder.next_f32(&mut block)? {
        std::hint::black_box(&block);
    }
    Ok(DecodeTiming {
        codec: decoder.info().codec,
        frames: decoder.frames_out(),
        sample_rate: decoder.info().sample_rate,
        open,
        decode: t1.elapsed(),
    })
}

/// Minimum and maximum sample value of each bucket, over all channels.
#[derive(Clone, Debug, Default)]
pub struct Peaks {
    pub min: Vec<f32>,
    pub max: Vec<f32>,
    pub frames: u64,
    pub sample_rate: u32,
}

/// Frames per first-stage block. Small enough that 2000 buckets stay accurate for any track
/// longer than about 12 seconds, large enough that the first stage is tiny.
const STAGE_FRAMES: usize = 256;

/// Compute `buckets` min/max pairs for a whole track.
///
/// The track length is not trusted up front: the first stage reduces the audio to one min/max
/// pair per 256 frames while decoding, the second stage folds those into the requested number
/// of buckets once the real length is known.
pub fn waveform_peaks(path: &Path, buckets: usize) -> Result<Peaks> {
    let mut decoder = TrackDecoder::open(path)?;
    let channels = decoder.info().channels;
    let stage = STAGE_FRAMES * channels;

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

    while decoder.next_f32(&mut block)? {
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
    let buckets = buckets.max(1);
    let mut peaks = Peaks {
        min: Vec::with_capacity(buckets),
        max: Vec::with_capacity(buckets),
        frames: decoder.frames_out(),
        sample_rate: decoder.info().sample_rate,
    };
    for b in 0..buckets {
        let from = b * stages / buckets;
        let to = ((b + 1) * stages / buckets).max(from + 1).min(stages.max(1));
        let (mut lo, mut hi) = (0.0f32, 0.0f32);
        if from < stages {
            lo = mins[from..to].iter().copied().fold(f32::INFINITY, f32::min);
            hi = maxs[from..to].iter().copied().fold(f32::NEG_INFINITY, f32::max);
        }
        peaks.min.push(lo);
        peaks.max.push(hi);
    }
    Ok(peaks)
}
