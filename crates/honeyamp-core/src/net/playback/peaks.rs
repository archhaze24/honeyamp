//! Accumulate only frames delivered by the stream decoder, including after seeks.
use crate::{player::Waveform, queue::EntryId};
use std::time::{Duration, Instant};

const COLUMNS: usize = 1024;

#[derive(Default, Clone, Copy)]
struct Bucket {
    low: f32,
    high: f32,
    squares: f64,
    count: u64,
}

#[derive(Default)]
pub(super) struct Peaks {
    buckets: Vec<Bucket>,
    dirty: bool,
    published: Option<Instant>,
}

impl Peaks {
    pub(super) fn record(&mut self, start: u64, total: u64, channels: usize, samples: &[f32]) {
        // A malformed frame count must not overflow the column boundaries.
        if total == 0 || total > u64::MAX / COLUMNS as u64 || channels == 0 {
            return;
        }
        self.buckets.resize(COLUMNS, Bucket::default());
        let mut offset = 0;
        while offset < samples.len() / channels {
            let frame = start + offset as u64;
            if frame >= total {
                break;
            }
            let index = (frame * COLUMNS as u64 / total) as usize;
            let end = ((index + 1) as u64 * total).div_ceil(COLUMNS as u64);
            let stop = ((end - start) as usize).min(samples.len() / channels);
            let bucket = &mut self.buckets[index];
            for &value in &samples[offset * channels..stop * channels] {
                if value.is_finite() {
                    bucket.low = bucket.low.min(value);
                    bucket.high = bucket.high.max(value);
                    bucket.squares += f64::from(value).powi(2);
                    bucket.count += 1;
                }
            }
            offset = stop;
            self.dirty = true;
        }
    }

    pub(super) fn snapshot(&mut self, entry: EntryId) -> Option<Waveform> {
        if !self.dirty || self.published.is_some_and(|at| at.elapsed() < Duration::from_millis(350)) {
            return None;
        }
        self.dirty = false;
        self.published = Some(Instant::now());
        Some(Waveform {
            entry,
            path: Default::default(),
            min: self.buckets.iter().map(|b| b.low).collect(),
            max: self.buckets.iter().map(|b| b.high).collect(),
            // Unknown buckets have no measured loudness. Never average gaps into the RMS.
            rms: self
                .buckets
                .iter()
                .map(|b| if b.count == 0 { f32::NAN } else { (b.squares / b.count as f64).sqrt() as f32 })
                .collect(),
        })
    }
}

#[test]
fn offsets_keep_seek_gaps_distinct_from_silence() {
    let mut peaks = Peaks::default();
    peaks.record(0, u64::MAX, 1, &[1.]);
    assert!(peaks.snapshot(EntryId(7)).is_none());
    peaks.record(0, 2048, 2, &[0., 0., 0., 0., -0.5, 0.5]);
    peaks.record(1536, 2048, 2, &[1., -1.]);
    let wave = peaks.snapshot(EntryId(7)).unwrap();
    assert_eq!(wave.rms[0], 0.);
    assert_eq!(wave.rms[1], 0.5);
    assert!(wave.rms[512].is_nan());
    assert_eq!(wave.rms[768], 1.);
    assert_eq!(wave.min[768], -1.);
    assert_eq!(wave.max[768], 1.);
    assert!(peaks.snapshot(EntryId(7)).is_none());
}
