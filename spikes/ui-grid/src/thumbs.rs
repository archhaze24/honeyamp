//! Background cover loading.
//!
//! A few worker threads turn `cover.jpg` files into square thumbnails. A thumbnail is
//! cached on disk as a small JPEG whose name is a hash of the cover's path, modification
//! time and size, so a changed cover gets a new cache entry. The dominant color of each
//! cover is kept in a small text index next to the thumbnails: it is read in one go at
//! startup, which lets a cell show its color before its thumbnail is decoded.
//!
//! The UI thread never waits: every frame it replaces the queue with what it wants now
//! (visible covers first), and results come back over a channel.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Instant, UNIX_EPOCH},
};

use futures::channel::mpsc::UnboundedSender;
use gpui::RenderImage;
use image::{DynamicImage, ExtendedColorType, Frame, ImageEncoder, RgbImage, RgbaImage, codecs::jpeg::JpegEncoder};

const COLOR_INDEX: &str = "colors.tsv";
const JPEG_QUALITY: u8 = 88;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    /// The thumbnail of a grid cell.
    Grid,
    /// The large cover of an open album.
    Large,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Job {
    pub album: usize,
    pub kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    DiskCache,
    Generated,
    Failed,
}

pub enum Event {
    /// Dominant colors known from the index, sent once shortly after startup.
    Colors(Vec<(usize, [u8; 3])>),
    Loaded {
        job: Job,
        image: Option<Arc<RenderImage>>,
        color: Option<[u8; 3]>,
        source: Source,
        millis: f32,
    },
}

struct Queue {
    pending: VecDeque<Job>,
    in_flight: HashSet<Job>,
    shutdown: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    covers: Vec<PathBuf>,
    cache_dir: PathBuf,
    grid_px: u32,
    large_px: u32,
    /// Cover keys whose color is already in the index file.
    indexed: Mutex<HashSet<u64>>,
}

pub struct ThumbLoader {
    shared: Arc<Shared>,
}

impl ThumbLoader {
    pub fn new(
        covers: Vec<PathBuf>,
        cache_dir: PathBuf,
        grid_px: u32,
        large_px: u32,
        workers: usize,
        events: UnboundedSender<Event>,
    ) -> Self {
        if let Err(error) = fs::create_dir_all(&cache_dir) {
            eprintln!("thumbnail cache disabled, cannot create {cache_dir:?}: {error}");
        }
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue { pending: VecDeque::new(), in_flight: HashSet::new(), shutdown: false }),
            wake: Condvar::new(),
            covers,
            cache_dir,
            grid_px,
            large_px,
            indexed: Mutex::new(HashSet::new()),
        });

        {
            let shared = shared.clone();
            let events = events.clone();
            spawn_named("cover-colors", move || send_known_colors(&shared, &events));
        }
        for index in 0..workers.max(1) {
            let shared = shared.clone();
            let events = events.clone();
            spawn_named(&format!("cover-worker-{index}"), move || worker(&shared, &events));
        }
        Self { shared }
    }

    /// Replaces the queue with `jobs`, most wanted first. Jobs already being worked on
    /// are not queued twice; jobs no longer listed are dropped.
    pub fn want(&self, jobs: &[Job]) {
        let mut queue = self.shared.queue.lock().unwrap();
        let in_flight = &queue.in_flight;
        let pending: VecDeque<Job> = jobs.iter().filter(|job| !in_flight.contains(job)).copied().collect();
        let wake = !pending.is_empty();
        queue.pending = pending;
        drop(queue);
        if wake {
            self.shared.wake.notify_all();
        }
    }

    /// Jobs waiting or in progress.
    pub fn backlog(&self) -> usize {
        let queue = self.shared.queue.lock().unwrap();
        queue.pending.len() + queue.in_flight.len()
    }
}

impl Drop for ThumbLoader {
    fn drop(&mut self) {
        self.shared.queue.lock().unwrap().shutdown = true;
        self.shared.wake.notify_all();
    }
}

fn spawn_named(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = thread::Builder::new().name(name.to_string()).spawn(work) {
        eprintln!("cannot start thread {name}: {error}");
    }
}

fn worker(shared: &Shared, events: &UnboundedSender<Event>) {
    loop {
        let job = {
            let mut queue = shared.queue.lock().unwrap();
            loop {
                if queue.shutdown {
                    return;
                }
                if let Some(job) = queue.pending.pop_front() {
                    queue.in_flight.insert(job);
                    break job;
                }
                queue = shared.wake.wait(queue).unwrap();
            }
        };

        let started = Instant::now();
        let (image, color, source) = match load(shared, job) {
            Some((image, color, source)) => (Some(Arc::new(image)), color, source),
            None => (None, None, Source::Failed),
        };
        let event = Event::Loaded { job, image, color, source, millis: started.elapsed().as_secs_f32() * 1000.0 };
        // Report first, then release the job: this keeps the window in which the UI
        // could queue the same job again as small as possible.
        let receiver_gone = events.unbounded_send(event).is_err();
        shared.queue.lock().unwrap().in_flight.remove(&job);
        if receiver_gone {
            return;
        }
    }
}

fn load(shared: &Shared, job: Job) -> Option<(RenderImage, Option<[u8; 3]>, Source)> {
    let cover = shared.covers.get(job.album)?;
    let key = cover_key(cover)?;
    let pixels = match job.kind {
        Kind::Grid => shared.grid_px,
        Kind::Large => shared.large_px,
    };
    let cache_path = shared.cache_dir.join(format!("{key:016x}-{pixels}.jpg"));

    let (thumbnail, source) = match read_cached(&cache_path) {
        Some(thumbnail) => (thumbnail, Source::DiskCache),
        None => {
            let bytes = fs::read(cover).ok()?;
            let decoded = image::load_from_memory(&bytes).ok()?;
            let thumbnail = square_thumbnail(decoded, pixels);
            write_cached(&cache_path, &thumbnail);
            (thumbnail, Source::Generated)
        }
    };

    let color = (job.kind == Kind::Grid).then(|| {
        let color = dominant_color(&thumbnail);
        remember_color(shared, key, color);
        color
    });
    Some((render_image(&thumbnail), color, source))
}

/// Hash of what identifies one version of a cover file: path, mtime and size.
/// FNV-1a, written out here because the hash must stay the same between runs.
fn cover_key(cover: &Path) -> Option<u64> {
    let metadata = fs::metadata(cover).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).unwrap_or_default();

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(cover.as_os_str().as_encoded_bytes());
    feed(&modified.as_nanos().to_le_bytes());
    feed(&metadata.len().to_le_bytes());
    Some(hash)
}

fn read_cached(path: &Path) -> Option<RgbImage> {
    let bytes = fs::read(path).ok()?;
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?;
    Some(decoded.into_rgb8())
}

/// Writes through a temporary file so that a reader never sees half a thumbnail.
fn write_cached(path: &Path, thumbnail: &RgbImage) {
    let mut encoded = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut encoded, JPEG_QUALITY);
    if encoder.write_image(thumbnail.as_raw(), thumbnail.width(), thumbnail.height(), ExtendedColorType::Rgb8).is_err()
    {
        return;
    }
    let temporary = path.with_extension(format!("tmp-{:?}", thread::current().id()));
    if fs::write(&temporary, &encoded).is_ok() && fs::rename(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
    }
}

/// Center-crops to a square and scales down to `pixels`. Never scales up.
fn square_thumbnail(image: DynamicImage, pixels: u32) -> RgbImage {
    let (width, height) = (image.width(), image.height());
    let side = width.min(height).max(1);
    let cropped = image.crop_imm((width - side) / 2, (height - side) / 2, side, side);
    if side <= pixels { cropped.into_rgb8() } else { cropped.thumbnail_exact(pixels, pixels).into_rgb8() }
}

/// GPUI wants BGRA frames.
fn render_image(thumbnail: &RgbImage) -> RenderImage {
    let mut bgra = Vec::with_capacity(thumbnail.as_raw().len() / 3 * 4);
    for [r, g, b] in thumbnail.as_raw().as_chunks::<3>().0 {
        bgra.extend_from_slice(&[*b, *g, *r, 255]);
    }
    let buffer =
        RgbaImage::from_raw(thumbnail.width(), thumbnail.height(), bgra).expect("buffer holds four bytes per pixel");
    RenderImage::new(vec![Frame::new(buffer)])
}

/// The most common color of the cover, biased towards saturated, mid-bright pixels so
/// that a black or white background does not win over the actual artwork.
pub fn dominant_color(image: &RgbImage) -> [u8; 3] {
    // 3 bits per channel: 512 buckets of (weight, weighted color sum).
    let mut buckets = vec![(0.0f32, [0.0f32; 3]); 512];
    for pixel in image.pixels().step_by(3) {
        let [r, g, b] = pixel.0;
        let max = f32::from(r.max(g).max(b));
        let min = f32::from(r.min(g).min(b));
        let saturation = if max > 0.0 { (max - min) / max } else { 0.0 };
        let value = max / 255.0;
        let weight = 0.1 + saturation * value;
        let index = (usize::from(r >> 5) << 6) | (usize::from(g >> 5) << 3) | usize::from(b >> 5);
        let bucket = &mut buckets[index];
        bucket.0 += weight;
        bucket.1[0] += weight * f32::from(r);
        bucket.1[1] += weight * f32::from(g);
        bucket.1[2] += weight * f32::from(b);
    }
    let (weight, sum) = buckets.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((0.0, [0.0; 3]));
    if weight <= 0.0 {
        return [40, 40, 40];
    }
    sum.map(|channel| (channel / weight).round().clamp(0.0, 255.0) as u8)
}

fn color_index_path(shared: &Shared) -> PathBuf {
    shared.cache_dir.join(COLOR_INDEX)
}

/// Appends a color to the index unless it is already there.
fn remember_color(shared: &Shared, key: u64, color: [u8; 3]) {
    let mut indexed = shared.indexed.lock().unwrap();
    if !indexed.insert(key) {
        return;
    }
    // Held across the write on purpose: one short line per cover, appended whole.
    let line = format!("{key:016x}\t{:02x}{:02x}{:02x}\n", color[0], color[1], color[2]);
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(color_index_path(shared)) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Reads the color index and reports the colors of the covers that are in it.
fn send_known_colors(shared: &Shared, events: &UnboundedSender<Event>) {
    let Ok(text) = fs::read_to_string(color_index_path(shared)) else {
        return;
    };
    let mut index: HashMap<u64, [u8; 3]> = HashMap::new();
    for line in text.lines() {
        let Some((key, color)) = line.split_once('\t') else {
            continue;
        };
        let (Ok(key), Ok(color)) = (u64::from_str_radix(key, 16), u32::from_str_radix(color, 16)) else {
            continue;
        };
        let [_, r, g, b] = color.to_be_bytes();
        index.insert(key, [r, g, b]);
    }
    shared.indexed.lock().unwrap().extend(index.keys().copied());

    let known: Vec<(usize, [u8; 3])> = shared
        .covers
        .iter()
        .enumerate()
        .filter_map(|(album, cover)| Some((album, *index.get(&cover_key(cover)?)?)))
        .collect();
    if !known.is_empty() {
        let _ = events.unbounded_send(Event::Colors(known));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn thumbnails_are_square_and_never_scaled_up() {
        let wide = DynamicImage::ImageRgb8(RgbImage::from_pixel(800, 400, Rgb([10, 20, 30])));
        let thumbnail = square_thumbnail(wide, 320);
        assert_eq!(thumbnail.dimensions(), (320, 320));

        let small = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 120, Rgb([10, 20, 30])));
        assert_eq!(square_thumbnail(small, 320).dimensions(), (100, 100));
    }

    #[test]
    fn frames_are_bgra() {
        let image = render_image(&RgbImage::from_pixel(2, 2, Rgb([1, 2, 3])));
        assert_eq!(image.as_bytes(0).map(|bytes| &bytes[..4]), Some(&[3, 2, 1, 255][..]));
    }

    #[test]
    fn artwork_wins_over_a_black_background() {
        // Two thirds black, one third orange: the orange is the dominant color.
        let image = RgbImage::from_fn(90, 90, |x, _| if x < 60 { Rgb([0, 0, 0]) } else { Rgb([230, 120, 20]) });
        let [r, g, b] = dominant_color(&image);
        assert!(r > 200 && g > 90 && b < 60, "got {r} {g} {b}");
    }

    #[test]
    fn cover_key_changes_with_the_file() {
        let dir = std::env::temp_dir().join(format!("honeyamp-spike-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cover = dir.join("cover.jpg");
        assert_eq!(cover_key(&cover), None);
        fs::write(&cover, b"one").unwrap();
        let first = cover_key(&cover).unwrap();
        assert_eq!(cover_key(&cover), Some(first));
        fs::write(&cover, b"longer").unwrap();
        assert_ne!(cover_key(&cover), Some(first));
        fs::remove_dir_all(&dir).unwrap();
    }
}
