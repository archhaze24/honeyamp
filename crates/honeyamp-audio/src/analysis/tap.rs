//! A tap on the output for a spectrum visualizer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// Samples the tap remembers. A power of two.
const CAPACITY: usize = 16_384;

/// How long the tap keeps recording after the last read, in seconds of played audio.
const DEMAND_SECONDS: u64 = 1;

struct Shared {
    /// Mono samples as `f32` bits, written round-robin.
    samples: Box<[AtomicU32]>,
    /// Samples written since the tap was created.
    written: AtomicUsize,
    /// Frames the output has played since the engine started.
    clock: AtomicU64,
    /// Value of `clock` up to which the output keeps recording.
    wanted_until: AtomicU64,
    sample_rate: AtomicU32,
}

/// The most recent output samples, for drawing a spectrum.
///
/// The tap records a mono mix of what is being played, after the pause and seek ramps and
/// before the volume, so a visualizer does not shrink when the volume is turned down.
///
/// It costs nothing while nobody reads: the audio thread records only for a second after the
/// last [`read`](Self::read) and otherwise skips the tap after a look at two counters. A
/// visualizer that reads once per frame while it is visible keeps the tap running, and hiding
/// the visualizer stops it.
///
/// Reading never blocks the audio thread. A read that races with a write may see a few samples
/// of the newer block, which a visualizer cannot show.
#[derive(Clone)]
pub struct SpectrumTap {
    shared: Arc<Shared>,
}

impl SpectrumTap {
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                samples: (0..CAPACITY).map(|_| AtomicU32::new(0)).collect(),
                written: AtomicUsize::new(0),
                clock: AtomicU64::new(0),
                wanted_until: AtomicU64::new(0),
                sample_rate: AtomicU32::new(0),
            }),
        }
    }

    /// The largest number of samples [`read`](Self::read) can return.
    pub const fn capacity() -> usize {
        CAPACITY
    }

    /// Sample rate of the recorded samples: the rate of the output device. 0 before the first
    /// playback.
    pub fn sample_rate(&self) -> u32 {
        self.shared.sample_rate.load(Ordering::Relaxed)
    }

    /// Copy the most recent samples into `out`, oldest first, and keep the tap recording.
    /// Returns the number of samples written to the front of `out`: `out.len()` or
    /// [`capacity`](Self::capacity), whichever is smaller.
    ///
    /// The first read after a pause in reading returns what was recorded before the pause;
    /// while playback is paused the samples do not change.
    pub fn read(&self, out: &mut [f32]) -> usize {
        let shared = &self.shared;
        let rate = u64::from(shared.sample_rate.load(Ordering::Relaxed)).max(1);
        let until = shared.clock.load(Ordering::Relaxed).saturating_add(rate * DEMAND_SECONDS);
        shared.wanted_until.store(until, Ordering::Relaxed);

        let n = out.len().min(CAPACITY);
        let end = shared.written.load(Ordering::Acquire);
        let start = end.wrapping_sub(n);
        for (i, slot) in out[..n].iter_mut().enumerate() {
            let index = start.wrapping_add(i) & (CAPACITY - 1);
            *slot = f32::from_bits(shared.samples[index].load(Ordering::Relaxed));
        }
        n
    }

    pub(crate) fn set_sample_rate(&self, rate: u32) {
        self.shared.sample_rate.store(rate, Ordering::Relaxed);
    }

    /// Audio thread: account for `frames` played frames and say whether to record them.
    pub(crate) fn advance(&self, frames: usize) -> bool {
        let clock = self.shared.clock.load(Ordering::Relaxed);
        self.shared.clock.store(clock + frames as u64, Ordering::Relaxed);
        clock < self.shared.wanted_until.load(Ordering::Relaxed)
    }

    /// Audio thread: record interleaved stereo samples, each frame scaled by `gain`.
    pub(crate) fn record(&self, stereo: &[f32], gain: f32) {
        let shared = &self.shared;
        let mut index = shared.written.load(Ordering::Relaxed);
        for frame in stereo.as_chunks::<2>().0 {
            let mono = (frame[0] + frame[1]) * 0.5 * gain;
            shared.samples[index & (CAPACITY - 1)].store(mono.to_bits(), Ordering::Relaxed);
            index = index.wrapping_add(1);
        }
        shared.written.store(index, Ordering::Release);
    }
}

impl std::fmt::Debug for SpectrumTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpectrumTap").field("sample_rate", &self.sample_rate()).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_only_while_somebody_reads() {
        let tap = SpectrumTap::new();
        tap.set_sample_rate(48_000);
        // Nobody asked yet.
        assert!(!tap.advance(480));
        let mut out = [1.0f32; 4];
        assert_eq!(tap.read(&mut out), 4);
        assert_eq!(out, [0.0; 4]);
        // Now the audio thread records, for one second of audio.
        assert!(tap.advance(480));
        tap.record(&[0.2, 0.4, -1.0, -0.5, 0.5, 0.5], 1.0);
        assert!(tap.advance(48_000));
        assert!(!tap.advance(480), "the demand must expire a second after the last read");
        assert_eq!(tap.read(&mut out), 4);
        assert!((out[1] - 0.3).abs() < 1e-6 && out[2] == -0.75 && out[3] == 0.5);
        assert_eq!(out[0], 0.0);
        assert!(tap.advance(1));
    }

    #[test]
    fn returns_the_latest_samples_across_the_wrap() {
        let tap = SpectrumTap::new();
        let block: Vec<f32> = (0..CAPACITY + 10).flat_map(|i| [i as f32, i as f32]).collect();
        tap.record(&block, 0.5);
        let mut out = vec![0.0f32; CAPACITY + 100];
        assert_eq!(tap.read(&mut out), CAPACITY);
        assert_eq!(out[0], 10.0 * 0.5);
        assert_eq!(out[CAPACITY - 1], (CAPACITY + 9) as f32 * 0.5);
        let mut last = [0.0f32; 3];
        tap.read(&mut last);
        assert_eq!(last, [(CAPACITY + 7) as f32 * 0.5, (CAPACITY + 8) as f32 * 0.5, (CAPACITY + 9) as f32 * 0.5]);
    }
}
