//! Waveforms of the playing track for the seek bar, computed on a worker thread and kept
//! in the cache folder.
//!
//! A waveform is cached under a hash of the file's path, size and modification time, so a
//! changed file gets a new one; a file written in an older format is computed again.
//! Asking for another track cancels the one being computed.
//!
//! The waveform also tells the track's sample peak: each bucket keeps its lowest and highest
//! sample over all channels, so the largest magnitude is the track's exact sample peak.
//! These are decoder samples, including the Opus header gain, before loudness normalisation.
//! The player bounds a positive loudness gain with this peak where the tags state none.
//! [`cached_peak`] recovers it from the existing cache format without decoding again.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::UNIX_EPOCH;

use honeyamp_audio::waveform_peaks;

use crate::queue::EntryId;

use super::Update;

/// The min/max peaks and the loudness of a whole track, evenly spaced over its length.
#[derive(Clone, Debug, PartialEq)]
pub struct Waveform {
    /// The queue entry it was made for.
    pub entry: EntryId,
    /// The audio file.
    pub path: PathBuf,
    /// The lowest sample of each bucket, -1 to 1.
    pub min: Vec<f32>,
    /// The highest sample of each bucket, -1 to 1.
    pub max: Vec<f32>,
    /// The root mean square of each bucket, linear, 0 to 1: how loud it sounds on average.
    /// On a loudly mastered track the peaks touch full scale almost everywhere while this
    /// still follows the quiet and loud parts. [`Waveform::levels`] makes bar heights of it.
    pub rms: Vec<f32>,
}

/// How far below the loudest bucket of a track [`Waveform::levels`] reaches before a
/// bucket counts as silent, in dB.
pub const LEVEL_RANGE_DB: f32 = 24.0;

impl Waveform {
    /// The loudness of each bucket as a bar height from 0 to 1, for the track on its own:
    /// the RMS level in dB, 1 at the loudest bucket of the track and 0 at
    /// [`LEVEL_RANGE_DB`] below it or quieter, linear in dB in between, which is closer to
    /// what the ear hears than linear amplitude. Quiet and loud tracks both reach full
    /// height; a track's quiet parts stay low even when its peaks are always at full scale.
    /// Empty when the waveform has no loudness (it never has one from an older cache).
    ///
    /// ```
    /// use honeyamp_core::player::Waveform;
    /// use honeyamp_core::queue::EntryId;
    ///
    /// let rms = vec![0.5, 0.25, 0.0, 0.5 / 15.85];
    /// let waveform = Waveform { entry: EntryId(1), path: "a.flac".into(), min: vec![0.0; 4], max: vec![0.0; 4], rms };
    /// let levels = waveform.levels();
    /// assert_eq!(levels[0], 1.0, "the loudest bucket");
    /// assert!((levels[1] - 0.75).abs() < 0.01, "6 dB down of 24");
    /// assert_eq!(levels[2], 0.0, "silence");
    /// assert!(levels[3].abs() < 0.01, "24 dB down");
    /// ```
    pub fn levels(&self) -> Vec<f32> {
        let decibels: Vec<f32> = self
            .rms
            .iter()
            .map(|&rms| if rms.is_finite() && rms > 0.0 { 20.0 * rms.log10() } else { f32::MIN })
            .collect();
        let loudest = decibels.iter().copied().fold(f32::MIN, f32::max);
        if loudest == f32::MIN {
            return vec![0.0; decibels.len()];
        }
        decibels.into_iter().map(|db| (1.0 - (loudest - db) / LEVEL_RANGE_DB).clamp(0.0, 1.0)).collect()
    }

    /// The sample peak of the whole track, linear, 1 is full scale: the largest magnitude
    /// among the buckets' extremes. The loudness gain is not applied.
    ///
    /// ```
    /// use honeyamp_core::player::Waveform;
    /// use honeyamp_core::queue::EntryId;
    ///
    /// let waveform = Waveform {
    ///     entry: EntryId(1),
    ///     path: "a.opus".into(),
    ///     min: vec![-0.25, -0.75],
    ///     max: vec![0.5, 0.25],
    ///     rms: vec![0.1, 0.2],
    /// };
    /// assert_eq!(waveform.peak(), 0.75);
    /// ```
    pub fn peak(&self) -> f32 {
        peak_of(&self.min, &self.max)
    }
}

/// The largest magnitude among the extremes; 0 for nothing, or for values that are not
/// numbers.
fn peak_of(min: &[f32], max: &[f32]) -> f32 {
    min.iter().chain(max).map(|value| value.abs()).filter(|value| value.is_finite()).fold(0.0, f32::max)
}

/// The cache files of the first format held min and max only: they are computed again.
const MAGIC: &[u8; 8] = b"HNYWAVE2";

struct Job {
    entry: EntryId,
    path: PathBuf,
    cancel: Arc<AtomicBool>,
}

/// The worker thread and the means to cancel what it does.
pub(crate) struct WaveformWorker {
    jobs: Option<Sender<Job>>,
    current: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
}

impl WaveformWorker {
    /// Starts the worker on the waveform cache folder `dir`. Waveforms go to `publish`, and
    /// the sample peak of every track whose waveform was read or computed goes to `peak`,
    /// also when the request was cancelled meanwhile: the work is done and kept in the cache
    /// either way. Failures are dropped silently, since a seek bar without a waveform still
    /// works.
    pub(crate) fn start(
        dir: PathBuf,
        buckets: usize,
        decoding: Arc<AtomicBool>,
        publish: impl Fn(Update) + Send + 'static,
        peak: impl Fn(PathBuf, f32) + Send + 'static,
    ) -> io::Result<WaveformWorker> {
        let (jobs, receiver) = mpsc::channel::<Job>();
        let thread = thread::Builder::new()
            .name("ha-waveform".into())
            .spawn(move || run(&receiver, &dir, buckets.max(1), &decoding, &publish, &peak))?;
        Ok(WaveformWorker { jobs: Some(jobs), current: None, thread: Some(thread) })
    }

    /// Asks for the waveform of a track, cancelling the one asked for before.
    pub(crate) fn request(&mut self, entry: EntryId, path: PathBuf) {
        self.cancel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.current = Some(cancel.clone());
        if let Some(jobs) = &self.jobs {
            // The worker only goes away in `drop`.
            let _ = jobs.send(Job { entry, path, cancel });
        }
    }

    /// Cancels the waveform being computed, if any.
    pub(crate) fn cancel(&mut self) {
        if let Some(cancel) = self.current.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for WaveformWorker {
    fn drop(&mut self) {
        self.cancel();
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    jobs: &Receiver<Job>,
    dir: &Path,
    buckets: usize,
    decoding: &AtomicBool,
    publish: &dyn Fn(Update),
    peak: &dyn Fn(PathBuf, f32),
) {
    while let Ok(mut job) = jobs.recv() {
        // Only the newest request matters.
        while let Ok(newer) = jobs.try_recv() {
            job = newer;
        }
        if job.cancel.load(Ordering::Relaxed) {
            continue;
        }
        let cache_file = cache_file(dir, &job.path);
        let cached = cache_file.as_deref().and_then(|file| read_cache(file, buckets));
        let columns = match cached {
            Some(columns) => columns,
            None => {
                decoding.store(true, Ordering::Relaxed);
                let result = waveform_peaks(&job.path, buckets, &job.cancel);
                decoding.store(false, Ordering::Relaxed);
                // Cancelled, or a file that cannot be decoded (the engine reports that).
                let Ok(peaks) = result else { continue };
                let columns = Columns { min: peaks.min, max: peaks.max, rms: peaks.rms };
                if let Some(file) = &cache_file {
                    // A cache that cannot be written only costs computing it again.
                    let _ = write_cache(file, &columns);
                }
                columns
            }
        };
        peak(job.path.clone(), peak_of(&columns.min, &columns.max));
        if !job.cancel.load(Ordering::Relaxed) {
            let Columns { min, max, rms } = columns;
            publish(Update::Waveform(Arc::new(Waveform { entry: job.entry, path: job.path, min, max, rms })));
        }
    }
}

/// The size of a cache file of `buckets` buckets, in bytes.
pub(crate) fn cache_file_len(buckets: usize) -> u64 {
    (MAGIC.len() + 4 + buckets * 12) as u64
}

/// Whether the waveform of `path`, as the file is now, is in the cache with `buckets`
/// buckets: two looks at file sizes, nothing read.
pub(crate) fn is_cached(dir: &Path, path: &Path, buckets: usize) -> bool {
    cache_file(dir, path)
        .and_then(|file| fs::metadata(file).ok())
        .is_some_and(|metadata| metadata.len() == cache_file_len(buckets))
}

/// Makes sure the waveform of `path` is in the cache, computing it if it is not, and
/// returns the track's sample peak. `None` when the file cannot be decoded or `cancel`
/// was set meanwhile.
pub(crate) fn cache_one(dir: &Path, path: &Path, buckets: usize, cancel: &AtomicBool) -> Option<f32> {
    let cache_file = cache_file(dir, path);
    if let Some(columns) = cache_file.as_deref().and_then(|file| read_cache(file, buckets)) {
        return Some(peak_of(&columns.min, &columns.max));
    }
    let peaks = waveform_peaks(path, buckets, cancel).ok()?;
    let columns = Columns { min: peaks.min, max: peaks.max, rms: peaks.rms };
    if let Some(file) = &cache_file {
        // A cache that cannot be written only costs computing it again.
        let _ = write_cache(file, &columns);
    }
    Some(peak_of(&columns.min, &columns.max))
}

/// The cache file of an audio file: a hash of its path, size and modification time.
fn cache_file(dir: &Path, path: &Path) -> Option<PathBuf> {
    let metadata = fs::metadata(path).ok()?;
    let mtime = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
    let mut hash = Fnv::default();
    hash.write(path.as_os_str().as_encoded_bytes());
    hash.write(&metadata.len().to_le_bytes());
    hash.write(&mtime.to_le_bytes());
    Some(dir.join(format!("{:016x}.peaks", hash.0)))
}

/// What a cache file holds: the values of every bucket, column by column.
#[derive(Clone, Debug, PartialEq)]
struct Columns {
    min: Vec<f32>,
    max: Vec<f32>,
    rms: Vec<f32>,
}

/// The sample peak of the audio file `path` from its cached waveform, whatever its number of
/// buckets, without decoding anything: `None` when no waveform was computed for the file as
/// it is now. A few kilobytes are read.
pub(crate) fn cached_peak(dir: &Path, path: &Path) -> Option<f32> {
    let columns = parse_cache(&fs::read(cache_file(dir, path)?).ok()?)?;
    Some(peak_of(&columns.min, &columns.max))
}

/// Reads a cache file of `buckets` buckets.
fn read_cache(file: &Path, buckets: usize) -> Option<Columns> {
    parse_cache(&fs::read(file).ok()?).filter(|columns| columns.min.len() == buckets)
}

/// The contents of a cache file: the magic, the bucket count, then the minima, the maxima
/// and the RMS values of the buckets as little-endian `f32`s.
fn parse_cache(bytes: &[u8]) -> Option<Columns> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let (count, rest) = rest.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count) as usize;
    if rest.len() != count.checked_mul(12)? {
        return None;
    }
    let values: Vec<f32> = rest.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();
    let (min, rest) = values.split_at(count);
    let (max, rms) = rest.split_at(count);
    Some(Columns { min: min.to_vec(), max: max.to_vec(), rms: rms.to_vec() })
}

fn write_cache(file: &Path, columns: &Columns) -> io::Result<()> {
    let Columns { min, max, rms } = columns;
    if max.len() != min.len() || rms.len() != min.len() {
        return Err(io::Error::other("columns of different lengths"));
    }
    let count = u32::try_from(min.len()).map_err(|_| io::Error::other("too many buckets"))?;
    let mut bytes = Vec::with_capacity(12 + min.len() * 12);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&count.to_le_bytes());
    for value in min.iter().chain(max).chain(rms) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = file.with_extension("tmp");
    fs::write(&temporary, &bytes)?;
    fs::rename(&temporary, file)
}

/// 64-bit FNV-1a: stable across builds, unlike the standard library's hasher.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_round_trip_and_checks() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("sub").join("x.peaks");
        let columns = Columns { min: vec![-0.5, -1.0], max: vec![0.25, 1.0], rms: vec![0.1, 0.6] };
        write_cache(&file, &columns).expect("written");
        assert_eq!(read_cache(&file, 2), Some(columns));
        assert_eq!(read_cache(&file, 3), None, "another bucket count");
        fs::write(&file, b"HNYWAVE2\x02\x00\x00\x00short").expect("written");
        assert_eq!(read_cache(&file, 2), None);
        // A file of the first format, without the RMS column, is computed again.
        let audio = dir.path().join("a.flac");
        fs::write(&audio, b"x").expect("written");
        let first = cache_file(dir.path(), &audio).expect("hashed");
        let mut old = b"HNYWAVE1\x02\x00\x00\x00".to_vec();
        for value in [-0.5_f32, -1.0, 0.25, 1.0] {
            old.extend_from_slice(&value.to_le_bytes());
        }
        fs::write(&first, &old).expect("written");
        assert_eq!(read_cache(&first, 2), None, "an old waveform is refreshed on play");
        assert_eq!(cached_peak(dir.path(), &audio), None, "an old waveform has no usable peak");
        assert!(!is_cached(dir.path(), &audio, 2), "cache-build also refreshes old waveforms");
        let uneven = Columns { min: vec![0.0; 2], max: vec![0.0; 2], rms: vec![0.0] };
        assert!(write_cache(&file, &uneven).is_err());
        assert_eq!(cache_file(dir.path(), &dir.path().join("missing.flac")), None);
        fs::write(&audio, b"xy").expect("written");
        assert_ne!(cache_file(dir.path(), &audio), Some(first), "a changed file gets a new cache");
    }

    #[test]
    fn the_peak_is_read_from_a_cached_waveform_of_any_size() {
        let dir = tempfile::tempdir().expect("temp dir");
        let audio = dir.path().join("a.opus");
        fs::write(&audio, b"audio").expect("written");
        assert_eq!(cached_peak(dir.path(), &audio), None, "nothing cached");
        let file = cache_file(dir.path(), &audio).expect("hashed");
        let columns = Columns { min: vec![-0.5, -0.875, 0.0], max: vec![0.25, 0.75, 0.0], rms: vec![0.1, 0.3, 0.0] };
        write_cache(&file, &columns).expect("written");
        assert_eq!(cached_peak(dir.path(), &audio), Some(0.875));
        assert_eq!(read_cache(&file, 1024), None, "the waveform needs its own bucket count");
        // A changed file has no peak until its waveform is computed again.
        fs::write(&audio, b"other audio").expect("written");
        assert_eq!(cached_peak(dir.path(), &audio), None);
        assert_eq!(peak_of(&[f32::NAN, -0.5], &[f32::INFINITY]), 0.5, "garbage is no peak");
    }
}
