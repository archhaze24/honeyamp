//! Waveforms of the playing track for the seek bar, computed on a worker thread and kept
//! in the cache folder.
//!
//! A waveform is cached under a hash of the file's path, size and modification time, so a
//! changed file gets a new one. Asking for another track cancels the one being computed.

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

/// The min/max peaks of a whole track, evenly spaced over its length.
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
}

const MAGIC: &[u8; 8] = b"HNYWAVE1";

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
    /// Starts the worker. Waveforms go to `publish`; failures are dropped silently, since
    /// a seek bar without a waveform still works.
    pub(crate) fn start(
        cache_dir: PathBuf,
        buckets: usize,
        publish: impl Fn(Update) + Send + 'static,
    ) -> io::Result<WaveformWorker> {
        let (jobs, receiver) = mpsc::channel::<Job>();
        let thread = thread::Builder::new()
            .name("honeyamp-waveform".into())
            .spawn(move || run(&receiver, &cache_dir.join("waveforms"), buckets.max(1), &publish))?;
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

fn run(jobs: &Receiver<Job>, dir: &Path, buckets: usize, publish: &dyn Fn(Update)) {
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
        let peaks = match cached {
            Some(peaks) => peaks,
            None => match waveform_peaks(&job.path, buckets, &job.cancel) {
                Ok(peaks) => {
                    if let Some(file) = &cache_file {
                        // A cache that cannot be written only costs computing it again.
                        let _ = write_cache(file, &peaks.min, &peaks.max);
                    }
                    (peaks.min, peaks.max)
                }
                // Cancelled, or a file that cannot be decoded (the engine reports that).
                Err(_) => continue,
            },
        };
        if !job.cancel.load(Ordering::Relaxed) {
            let (min, max) = peaks;
            publish(Update::Waveform(Arc::new(Waveform { entry: job.entry, path: job.path, min, max })));
        }
    }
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

fn read_cache(file: &Path, buckets: usize) -> Option<(Vec<f32>, Vec<f32>)> {
    let bytes = fs::read(file).ok()?;
    let rest = bytes.strip_prefix(MAGIC)?;
    let (count, rest) = rest.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count) as usize;
    if count != buckets || rest.len() != count * 8 {
        return None;
    }
    let values: Vec<f32> = rest.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();
    let (min, max) = values.split_at(count);
    Some((min.to_vec(), max.to_vec()))
}

fn write_cache(file: &Path, min: &[f32], max: &[f32]) -> io::Result<()> {
    let count = u32::try_from(min.len()).map_err(|_| io::Error::other("too many buckets"))?;
    let mut bytes = Vec::with_capacity(12 + (min.len() + max.len()) * 4);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&count.to_le_bytes());
    for value in min.iter().chain(max) {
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
        write_cache(&file, &[-0.5, -1.0], &[0.25, 1.0]).expect("written");
        assert_eq!(read_cache(&file, 2), Some((vec![-0.5, -1.0], vec![0.25, 1.0])));
        assert_eq!(read_cache(&file, 3), None, "another bucket count");
        fs::write(&file, b"HNYWAVE1\x02\x00\x00\x00short").expect("written");
        assert_eq!(read_cache(&file, 2), None);
        assert_eq!(cache_file(dir.path(), &dir.path().join("missing.flac")), None);
        let audio = dir.path().join("a.flac");
        fs::write(&audio, b"x").expect("written");
        let first = cache_file(dir.path(), &audio).expect("hashed");
        fs::write(&audio, b"xy").expect("written");
        assert_ne!(cache_file(dir.path(), &audio), Some(first), "a changed file gets a new cache");
    }
}
