//! Covers: thumbnails, dominant colours and blurred backdrops, made in the background and
//! cached on disk.
//!
//! An album's cover is the cover file in its folder, or, when there is none, the picture
//! embedded in one of its tracks ([`CoverSource::of_album`]). From it three images are
//! derived, each a square:
//!
//! - [`Variant::Small`]: the thumbnail of an album grid;
//! - [`Variant::Large`]: the cover of an open album;
//! - [`Variant::Backdrop`]: a tiny, heavily blurred image for tinting a window. Scaled up
//!   by the user interface it gives a soft wash of the cover's colours without any blur at
//!   run time.
//!
//! The images are cached in a folder of the caller's choice, outside the library, under
//! the cover's [`CoverKey`] (a hash of path, size and modification time), so a replaced
//! cover gets new ones. The dominant colour of a cover is computed from its small
//! thumbnail; store it with [`LibraryStore::set_cover_colours`] to have it at the next
//! start.
//!
//! [`CoverCache`] does the work on the calling thread. [`CoverPool`] runs it on worker
//! threads with two queues: what is on screen now, and everything else.
//!
//! [`LibraryStore::set_cover_colours`]: crate::LibraryStore::set_cover_colours

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{Cursor, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, RgbImage};

use crate::model::{AlbumId, CoverKey, FileFormat, Library, Rgb};
use crate::snapshot::write_atomic;
use crate::tags;

/// Quality of the cached JPEG thumbnails.
const JPEG_QUALITY: u8 = 90;

/// The colour reported for an image without any pixels.
const FALLBACK_COLOUR: Rgb = Rgb { r: 40, g: 40, b: 40 };

/// Which image of a cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    /// The grid thumbnail.
    Small,
    /// The cover of an open album.
    Large,
    /// The tiny blurred image for tinting.
    Backdrop,
}

/// Byte order of the pixels handed out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum PixelFormat {
    /// Red, green, blue, alpha.
    #[default]
    Rgba8,
    /// Blue, green, red, alpha.
    Bgra8,
}

/// Sizes and location of the cover cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverOptions {
    /// Folder for the cached images. It must not lie inside a library folder.
    pub cache_dir: PathBuf,
    /// Edge of the small thumbnail in pixels.
    pub small_px: u32,
    /// Edge of the large cover in pixels.
    pub large_px: u32,
    /// Edge of the backdrop in pixels.
    pub backdrop_px: u32,
    /// Byte order of decoded images.
    pub pixel_format: PixelFormat,
}

impl CoverOptions {
    /// Options with common sizes: 320, 1024 and 48 pixels.
    pub fn new(cache_dir: impl Into<PathBuf>) -> CoverOptions {
        CoverOptions {
            cache_dir: cache_dir.into(),
            small_px: 320,
            large_px: 1024,
            backdrop_px: 48,
            pixel_format: PixelFormat::default(),
        }
    }
}

/// Where a cover image comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CoverSource {
    /// Key of this version of the image.
    pub key: CoverKey,
    /// The image file, or the audio file that carries the picture.
    pub path: PathBuf,
    /// Whether `path` is an audio file with an embedded picture.
    pub embedded: bool,
}

impl CoverSource {
    /// The cover of an album, if it has one.
    pub fn of_album(library: &Library, album: AlbumId) -> Option<CoverSource> {
        let cover = library.album(album)?.cover.as_ref()?;
        Some(CoverSource { key: cover.key, path: library.cover_path(album)?, embedded: cover.embedded })
    }
}

/// A decoded square image, four bytes per pixel, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Byte order of `pixels`.
    pub format: PixelFormat,
    /// `width * height * 4` bytes; alpha is always 255.
    pub pixels: Vec<u8>,
}

/// Why a cover could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum CoverError {
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The image does not decode.
    #[error("{path}: not a usable image: {message}")]
    Decode {
        /// The file the image came from.
        path: PathBuf,
        /// What the decoder said.
        message: String,
    },
    /// The audio file that should carry the picture could not be read, or has none.
    #[error("{path}: no embedded picture: {message}")]
    NoPicture {
        /// The audio file.
        path: PathBuf,
        /// Why.
        message: String,
    },
    /// A thumbnail could not be encoded.
    #[error("cannot encode a thumbnail: {0}")]
    Encode(String),
}

/// An image from the cache, with what was learnt on the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedCover {
    /// The decoded image.
    pub image: CoverImage,
    /// The dominant colour. Present when the small thumbnail was loaded or the images
    /// were just made.
    pub colour: Option<Rgb>,
    /// Whether the images were made now (`true`) or found in the cache.
    pub generated: bool,
}

/// What preparing a cover found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedCover {
    /// The dominant colour, when asked for or when the images were just made.
    pub colour: Option<Rgb>,
    /// Whether the images were made now.
    pub generated: bool,
}

/// Colours of recent square thumbnails in a single pixel format. Retain the
/// measurements when the grid releases the pixels. A repaired cache file can
/// contain different pixels under the same library key.
#[derive(Debug)]
pub struct ThumbnailColours<T> {
    slots: Mutex<Vec<Option<(u128, T)>>>,
}

impl<T> Default for ThumbnailColours<T> {
    fn default() -> Self {
        Self { slots: Mutex::new(Vec::new()) }
    }
}

impl<T: Copy> ThumbnailColours<T> {
    /// Measure outside the lock so both cover workers can keep decoding.
    pub fn measure(&self, pixels: &[u8], calculate: impl FnOnce() -> T) -> T {
        const SLOTS: usize = 4096;
        let hash = xxhash_rust::xxh3::xxh3_128(pixels);
        let index = hash as usize % SLOTS;
        let lock = || self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let mut slots = lock();
            if slots.is_empty() {
                slots.resize(SLOTS, None);
            }
            if let Some((saved, value)) = slots[index]
                && saved == hash
            {
                return value;
            }
        }
        let value = calculate();
        lock()[index] = Some((hash, value));
        value
    }
}

/// The cover cache on disk. Cheap to clone; all work happens on the calling thread.
#[derive(Clone, Debug)]
pub struct CoverCache {
    options: Arc<CoverOptions>,
    colours: Arc<ThumbnailColours<Rgb>>,
}

/// The three images of one cover, as made from the original, and its colour.
struct Generated {
    small: RgbImage,
    large: RgbImage,
    backdrop: RgbImage,
    /// The dominant colour, computed from the small thumbnail exactly as it is cached, so
    /// that it is the same whether the images were just made or read from the cache.
    colour: Rgb,
}

impl CoverCache {
    /// A cache with the given sizes and location. The folder is created when the first
    /// image is written.
    pub fn new(options: CoverOptions) -> CoverCache {
        CoverCache { options: Arc::new(options), colours: Arc::default() }
    }

    /// The options the cache was made with.
    pub fn options(&self) -> &CoverOptions {
        &self.options
    }

    fn edge(&self, variant: Variant) -> u32 {
        match variant {
            Variant::Small => self.options.small_px,
            Variant::Large => self.options.large_px,
            Variant::Backdrop => self.options.backdrop_px,
        }
        .max(1)
    }

    /// Where the cached image of a cover lies. The file exists once the cover has been
    /// loaded or prepared.
    pub fn cached_path(&self, key: CoverKey, variant: Variant) -> PathBuf {
        let name = key.to_string();
        let (letter, extension) = match variant {
            Variant::Small => ('s', "jpg"),
            Variant::Large => ('l', "jpg"),
            Variant::Backdrop => ('b', "png"),
        };
        let shard = name.get(..2).unwrap_or("00");
        self.options.cache_dir.join(shard).join(format!("{name}-{letter}{}.{extension}", self.edge(variant)))
    }

    // The encoder writes RGB with no user metadata. Allow for headers,
    // small images and even a poor compression ratio.
    fn encoded_limit(&self, variant: Variant) -> u64 {
        let edge = u64::from(self.edge(variant));
        (edge * edge).saturating_mul(8).saturating_add(64 * 1024)
    }

    /// Quick disk check for cache estimates. Decoding still validates the
    /// image when a view actually needs it.
    pub fn has_cached(&self, key: CoverKey, variant: Variant) -> bool {
        fs::metadata(self.cached_path(key, variant))
            .is_ok_and(|meta| meta.is_file() && (64..=self.encoded_limit(variant)).contains(&meta.len()))
    }

    fn read_cached(&self, key: CoverKey, variant: Variant) -> Option<RgbImage> {
        let file = fs::File::open(self.cached_path(key, variant)).ok()?;
        let limit = self.encoded_limit(variant);
        let size = file.metadata().ok()?.len();
        if size > limit {
            return None;
        }
        // Leave room for read_to_end to check for EOF without growing the buffer.
        let mut bytes = Vec::with_capacity(size.min(128 * 1024) as usize + 1);
        file.take(limit.saturating_add(1)).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > limit {
            return None;
        }
        let format = if variant == Variant::Backdrop { ImageFormat::Png } else { ImageFormat::Jpeg };
        let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format().ok()?;
        if reader.format() != Some(format) {
            return None;
        }
        let mut decoder = reader.into_decoder().ok()?;
        let (width, height) = decoder.dimensions();
        if width != height || width == 0 || width > self.edge(variant) {
            return None;
        }
        // Keep ImageReader's allocation limit while using the decoder whose
        // dimensions were checked above.
        let mut limits = image::Limits::default();
        limits.reserve(decoder.total_bytes()).ok()?;
        decoder.set_limits(limits).ok()?;
        Some(DynamicImage::from_decoder(decoder).ok()?.into_rgb8())
    }

    fn colour(&self, thumbnail: &RgbImage) -> Rgb {
        self.colours.measure(thumbnail.as_raw(), || dominant_colour(thumbnail))
    }

    /// Read only from the cache. A missing or damaged file never sends
    /// a search worker to the original on a possibly slow drive.
    pub fn load_cached(&self, key: CoverKey, variant: Variant) -> Option<LoadedCover> {
        let cached = self.read_cached(key, variant)?;
        let colour = (variant == Variant::Small).then(|| self.colour(&cached));
        Some(LoadedCover { image: self.pixels(&cached), colour, generated: false })
    }

    /// Loads one image of a cover: from the cache if it is there, otherwise by decoding
    /// the original, which also fills the cache with all three variants.
    pub fn load(&self, source: &CoverSource, variant: Variant) -> Result<LoadedCover, CoverError> {
        if let Some(cached) = self.load_cached(source.key, variant) {
            return Ok(cached);
        }
        let generated = self.generate(source)?;
        let colour = Some(generated.colour);
        let wanted = match variant {
            Variant::Small => &generated.small,
            Variant::Large => &generated.large,
            Variant::Backdrop => &generated.backdrop,
        };
        Ok(LoadedCover { image: self.pixels(wanted), colour, generated: true })
    }

    /// Makes sure all three images of a cover are in the cache, without handing any out.
    /// With `need_colour`, the dominant colour is computed even when nothing had to be
    /// made.
    pub fn prepare(&self, source: &CoverSource, need_colour: bool) -> Result<PreparedCover, CoverError> {
        let cached =
            [Variant::Small, Variant::Large, Variant::Backdrop].iter().all(|v| self.has_cached(source.key, *v));
        if cached {
            if !need_colour {
                return Ok(PreparedCover { colour: None, generated: false });
            }
            // A cached thumbnail that does not decode is made again below.
            if let Some(small) = self.read_cached(source.key, Variant::Small) {
                return Ok(PreparedCover { colour: Some(self.colour(&small)), generated: false });
            }
        }
        let generated = self.generate(source)?;
        Ok(PreparedCover { colour: Some(generated.colour), generated: true })
    }

    /// Deletes the cached images of every cover whose key is not in `live`. Returns how
    /// many files were removed.
    pub fn prune(&self, live: &HashSet<CoverKey>) -> std::io::Result<usize> {
        let mut removed = 0;
        let shards = match fs::read_dir(&self.options.cache_dir) {
            Ok(shards) => shards,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        for shard in shards.flatten() {
            let Ok(files) = fs::read_dir(shard.path()) else { continue };
            for file in files.flatten() {
                let name = file.file_name();
                let Some(key) = name.to_str().and_then(|name| name.get(..32)).and_then(parse_cover_key) else {
                    continue;
                };
                if !live.contains(&key) && fs::remove_file(file.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    /// Decodes the original and writes all three variants to the cache.
    fn generate(&self, source: &CoverSource) -> Result<Generated, CoverError> {
        let bytes = if source.embedded {
            let no_picture = |message: String| CoverError::NoPicture { path: source.path.clone(), message };
            let extension = source.path.extension().and_then(|extension| extension.to_str());
            let format = extension
                .and_then(FileFormat::from_extension)
                .ok_or_else(|| no_picture("not an audio file the library reads".to_string()))?;
            tags::read_embedded_picture(&source.path, format)
                .map_err(|error| no_picture(error.to_string()))?
                .ok_or_else(|| no_picture("the file has none".to_string()))?
        } else {
            fs::read(&source.path).map_err(|error| CoverError::Io { path: source.path.clone(), source: error })?
        };
        let decode_error = |message: String| CoverError::Decode { path: source.path.clone(), message };
        let original = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|error| decode_error(error.to_string()))?
            .decode()
            .map_err(|error| decode_error(error.to_string()))?;

        let square = centre_square(original);
        let large = scale_down(&square, self.edge(Variant::Large));
        // The small thumbnail is made from whichever of the two is closer to it in size.
        let small = if large.width() >= self.edge(Variant::Small) && large.width() < square.width() {
            scale_down(&large, self.edge(Variant::Small))
        } else {
            scale_down(&square, self.edge(Variant::Small))
        };
        drop(square);
        let backdrop = backdrop(&small, self.edge(Variant::Backdrop));

        let small_jpeg = encode_jpeg(&small)?;
        // The thumbnail handed out, and its colour, are the thumbnail as a later load
        // decodes it from the cache.
        let small = match image::load_from_memory_with_format(&small_jpeg, ImageFormat::Jpeg) {
            Ok(cached) => cached.into_rgb8(),
            Err(error) => return Err(CoverError::Encode(error.to_string())),
        };
        let colour = self.colour(&small);
        self.write(source.key, Variant::Small, &small_jpeg)?;
        self.write(source.key, Variant::Large, &encode_jpeg(&large)?)?;
        self.write(source.key, Variant::Backdrop, &encode_png(&backdrop)?)?;
        Ok(Generated { small, large, backdrop, colour })
    }

    fn write(&self, key: CoverKey, variant: Variant, bytes: &[u8]) -> Result<(), CoverError> {
        let path = self.cached_path(key, variant);
        let io_error = |source| CoverError::Io { path: path.clone(), source };
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(io_error)?;
        }
        write_atomic(&path, bytes).map_err(io_error)
    }

    fn pixels(&self, image: &RgbImage) -> CoverImage {
        let format = self.options.pixel_format;
        let rgb = image.as_raw().as_chunks::<3>().0;
        let pixels: Vec<[u8; 4]> = match format {
            PixelFormat::Rgba8 => rgb.iter().map(|&[r, g, b]| [r, g, b, 255]).collect(),
            PixelFormat::Bgra8 => rgb.iter().map(|&[r, g, b]| [b, g, r, 255]).collect(),
        };
        CoverImage { width: image.width(), height: image.height(), format, pixels: pixels.into_flattened() }
    }
}

fn parse_cover_key(hex: &str) -> Option<CoverKey> {
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(CoverKey(key))
}

/// Crops the largest centred square out of an image.
fn centre_square(image: DynamicImage) -> RgbImage {
    let (width, height) = (image.width(), image.height());
    let side = width.min(height);
    if width == height {
        image.into_rgb8()
    } else {
        image.crop_imm((width - side) / 2, (height - side) / 2, side, side).into_rgb8()
    }
}

/// Resamples a square image to `edge` pixels with the given filter.
fn resample(square: &RgbImage, edge: u32, filter: FilterType) -> RgbImage {
    let resized = (|| {
        let source = ImageRef::new(square.width(), square.height(), square.as_raw(), PixelType::U8x3).ok()?;
        let mut target = Image::new(edge, edge, PixelType::U8x3);
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter));
        Resizer::new().resize(&source, &mut target, &options).ok()?;
        RgbImage::from_raw(edge, edge, target.into_vec())
    })();
    // The resizer only refuses images it cannot address; the plain one takes anything.
    resized.unwrap_or_else(|| image::imageops::thumbnail(square, edge, edge))
}

/// Scales a square image down to `edge` pixels. An image that is already smaller is
/// returned as it is: thumbnails are never scaled up.
fn scale_down(square: &RgbImage, edge: u32) -> RgbImage {
    if square.width() <= edge { square.clone() } else { resample(square, edge, FilterType::Lanczos3) }
}

/// A tiny, strongly blurred copy of a thumbnail.
fn backdrop(small: &RgbImage, edge: u32) -> RgbImage {
    let edge = edge.min(small.width().max(1));
    let tiny = if small.width() == edge { small.clone() } else { resample(small, edge, FilterType::Bilinear) };
    image::imageops::blur(&tiny, edge as f32 / 8.0)
}

fn encode_jpeg(image: &RgbImage) -> Result<Vec<u8>, CoverError> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY)
        .write_image(image.as_raw(), image.width(), image.height(), ExtendedColorType::Rgb8)
        .map_err(|error| CoverError::Encode(error.to_string()))?;
    Ok(bytes)
}

fn encode_png(image: &RgbImage) -> Result<Vec<u8>, CoverError> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(image.as_raw(), image.width(), image.height(), ExtendedColorType::Rgb8)
        .map_err(|error| CoverError::Encode(error.to_string()))?;
    Ok(bytes)
}

/// The most common colour of an image, biased towards saturated, bright pixels so that a
/// black or white background does not win over the artwork.
pub fn dominant_colour(image: &RgbImage) -> Rgb {
    // Three bits per channel: 512 buckets of (weight, weighted colour sum).
    let mut buckets = vec![(0.0f32, [0.0f32; 3]); 512];
    for pixel in image.pixels().step_by(3) {
        let [r, g, b] = pixel.0;
        let max = f32::from(r.max(g).max(b));
        let min = f32::from(r.min(g).min(b));
        let saturation = if max > 0.0 { (max - min) / max } else { 0.0 };
        let weight = 0.1 + saturation * (max / 255.0);
        let index = (usize::from(r >> 5) << 6) | (usize::from(g >> 5) << 3) | usize::from(b >> 5);
        if let Some(bucket) = buckets.get_mut(index) {
            bucket.0 += weight;
            bucket.1[0] += weight * f32::from(r);
            bucket.1[1] += weight * f32::from(g);
            bucket.1[2] += weight * f32::from(b);
        }
    }
    match buckets.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)) {
        Some((weight, sum)) if weight > 0.0 => {
            let [r, g, b] = sum.map(|channel| (channel / weight).round().clamp(0.0, 255.0) as u8);
            Rgb { r, g, b }
        }
        _ => FALLBACK_COLOUR,
    }
}

/// A piece of work for the [`CoverPool`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CoverRequest {
    /// Load one image and hand out its pixels.
    Image {
        /// The cover.
        source: CoverSource,
        /// Which image of it.
        variant: Variant,
    },
    /// Make sure the cover's images are cached; hand out no pixels.
    Prepare {
        /// The cover.
        source: CoverSource,
        /// Report the dominant colour even when the images were cached already. Set it
        /// for covers whose colour is not stored yet.
        need_colour: bool,
    },
}

impl CoverRequest {
    fn source(&self) -> &CoverSource {
        match self {
            CoverRequest::Image { source, .. } | CoverRequest::Prepare { source, .. } => source,
        }
    }

    fn failed(&self, reason: String) -> CoverEvent {
        let variant = match self {
            Self::Image { variant, .. } => Some(*variant),
            Self::Prepare { .. } => None,
        };
        CoverEvent::Failed { key: self.source().key, variant, reason }
    }
}

/// What a [`CoverPool`] reports, on one of its worker threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoverEvent {
    /// An image is ready.
    Image {
        /// The cover.
        key: CoverKey,
        /// Which image of it.
        variant: Variant,
        /// The image with its colour.
        loaded: LoadedCover,
    },
    /// A cover's images are in the cache.
    Prepared {
        /// The cover.
        key: CoverKey,
        /// Its colour, if computed.
        prepared: PreparedCover,
    },
    /// A request failed: the cover is missing or broken.
    Failed {
        /// The cover.
        key: CoverKey,
        /// The requested image, or `None` if background preparation failed.
        variant: Option<Variant>,
        /// Why, in plain words.
        reason: String,
    },
}

#[derive(Default)]
struct Queues {
    /// What the caller needs now, most wanted first. Replaced as a whole.
    urgent: VecDeque<CoverRequest>,
    /// Everything else, in order of arrival.
    background: VecDeque<CoverRequest>,
    /// Covers a worker is busy with. A cover is never worked on twice at a time: the
    /// second worker would decode the same original again.
    busy: HashSet<CoverKey>,
    /// Viewport requests, including results the UI has yet to consume.
    thumbnails: HashSet<CoverKey>,
    shutdown: bool,
}

impl Queues {
    fn replace_thumbnails(&mut self, sources: Vec<CoverSource>) {
        // Only requests still in this queue can be cancelled. Keep the others
        // outstanding even if the user scrolls past them and back.
        for request in self.urgent.drain(..) {
            self.thumbnails.remove(&request.source().key);
        }
        for source in sources {
            if self.thumbnails.insert(source.key) {
                self.urgent.push_back(CoverRequest::Image { source, variant: Variant::Small });
            }
        }
    }

    /// The next request to serve, and whether it is urgent.
    fn take(&mut self) -> Option<(CoverRequest, bool)> {
        for (queue, urgent) in [(&mut self.urgent, true), (&mut self.background, false)] {
            if let Some(at) = queue.iter().position(|request| !self.busy.contains(&request.source().key)) {
                let request = queue.remove(at)?;
                self.busy.insert(request.source().key);
                return Some((request, urgent));
            }
        }
        None
    }
}

struct Shared {
    cache: CoverCache,
    queues: Mutex<Queues>,
    wake: Condvar,
    on_event: Box<dyn Fn(CoverEvent) + Send + Sync>,
    /// How often `on_event` panicked.
    callback_panics: AtomicUsize,
}

impl Shared {
    fn queues(&self) -> MutexGuard<'_, Queues> {
        // The queues stay consistent even if a worker panicked while holding the lock.
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Worker threads that load and make cover images.
///
/// Requests in the urgent queue ([`CoverPool::prioritize`]) are served before those in
/// the background queue ([`CoverPool::enqueue`]). Results arrive as [`CoverEvent`]s on the
/// worker threads. Dropping the pool stops the workers after the request each is busy
/// with.
pub struct CoverPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl CoverPool {
    /// Starts `workers` threads (at least one) over `cache`. `on_event` is called on those
    /// threads and should hand the event on quickly.
    ///
    /// # Errors
    ///
    /// Fails when a thread cannot be started.
    pub fn new(
        cache: CoverCache,
        workers: usize,
        on_event: impl Fn(CoverEvent) + Send + Sync + 'static,
    ) -> std::io::Result<CoverPool> {
        let shared = Arc::new(Shared {
            cache,
            queues: Mutex::new(Queues::default()),
            wake: Condvar::new(),
            on_event: Box::new(on_event),
            callback_panics: AtomicUsize::new(0),
        });
        let mut pool = CoverPool { shared: shared.clone(), workers: Vec::new() };
        for number in 0..workers.max(1) {
            let shared = shared.clone();
            let worker = thread::Builder::new().name(format!("ha-cover-{number}")).spawn(move || work(&shared))?;
            pool.workers.push(worker);
        }
        Ok(pool)
    }

    /// Replaces the urgent queue: "these are visible now", most wanted first. Requests
    /// from an earlier call that have not been started are dropped, so this can be called
    /// on every scroll step.
    pub fn prioritize(&self, requests: Vec<CoverRequest>) {
        let mut queues = self.shared.queues();
        queues.thumbnails.clear();
        queues.urgent = requests.into();
        drop(queues);
        self.shared.wake.notify_all();
    }

    /// Replace the viewport without decoding a thumbnail again while it is
    /// on a worker or its result is waiting for the UI thread. Use this instead
    /// of [`Self::prioritize`] when the urgent queue only serves small images.
    pub fn prioritize_thumbnails(&self, sources: Vec<CoverSource>) {
        let mut queues = self.shared.queues();
        queues.replace_thumbnails(sources);
        let work = !queues.urgent.is_empty();
        drop(queues);
        if work {
            self.shared.wake.notify_all();
        }
    }

    /// Acknowledge a thumbnail result, including a failure or a late arrival.
    pub fn thumbnail_received(&self, key: CoverKey) {
        self.shared.queues().thumbnails.remove(&key);
    }

    /// Adds requests to the background queue, skipping those already waiting in it.
    pub fn enqueue(&self, requests: Vec<CoverRequest>) {
        let mut queues = self.shared.queues();
        let waiting: HashSet<CoverRequest> = queues.background.iter().cloned().collect();
        queues.background.extend(requests.into_iter().filter(|request| !waiting.contains(request)));
        drop(queues);
        self.shared.wake.notify_all();
    }

    /// Number of requests waiting or being worked on.
    pub fn backlog(&self) -> usize {
        let queues = self.shared.queues();
        queues.urgent.len() + queues.background.len() + queues.busy.len()
    }

    /// The cache the pool works on.
    pub fn cache(&self) -> &CoverCache {
        &self.shared.cache
    }

    /// How often the event callback panicked. Such a panic is caught: the worker goes on
    /// with the next request.
    pub fn callback_panics(&self) -> usize {
        self.shared.callback_panics.load(Ordering::Relaxed)
    }
}

impl Drop for CoverPool {
    fn drop(&mut self) {
        self.shared.queues().shutdown = true;
        self.shared.wake.notify_all();
        for worker in self.workers.drain(..) {
            // A worker that panicked has nothing left to clean up.
            let _ = worker.join();
        }
    }
}

/// Carries out one request.
fn serve(cache: &CoverCache, request: &CoverRequest) -> CoverEvent {
    let key = request.source().key;
    match request {
        CoverRequest::Image { source, variant } => match cache.load(source, *variant) {
            Ok(loaded) => CoverEvent::Image { key, variant: *variant, loaded },
            Err(error) => request.failed(error.to_string()),
        },
        CoverRequest::Prepare { source, need_colour } => match cache.prepare(source, *need_colour) {
            Ok(prepared) => CoverEvent::Prepared { key, prepared },
            Err(error) => request.failed(error.to_string()),
        },
    }
}

/// The message a panic carried, if it was text.
pub(crate) fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    match (panic.downcast_ref::<&str>(), panic.downcast_ref::<String>()) {
        (Some(text), _) => (*text).to_string(),
        (None, Some(text)) => text.clone(),
        (None, None) => "an unexpected failure".to_string(),
    }
}

fn work(shared: &Shared) {
    // The workers yield to the interface and the audio (see the priority module).
    crate::priority::worker_started();
    loop {
        let (request, urgent) = {
            let mut queues = shared.queues();
            loop {
                if queues.shutdown {
                    return;
                }
                if let Some(taken) = queues.take() {
                    break taken;
                }
                queues = shared.wake.wait(queues).unwrap_or_else(PoisonError::into_inner);
            }
        };
        crate::priority::serving(urgent);
        let key = request.source().key;
        // A decoder that panics on a strange image must not take the worker down, nor
        // leave the cover marked as busy for ever.
        let event = catch_unwind(AssertUnwindSafe(|| serve(&shared.cache, &request))).unwrap_or_else(|panic| {
            request.failed(format!("the image could not be processed: {}", panic_message(&panic)))
        });
        // Report first, then release the cover: a request for it queued meanwhile then
        // finds the images in the cache.
        let lost = catch_unwind(AssertUnwindSafe(|| (shared.on_event)(event))).is_err();
        let mut queues = shared.queues();
        if lost {
            // No acknowledgement will arrive for this request.
            if urgent && matches!(request, CoverRequest::Image { variant: Variant::Small, .. }) {
                queues.thumbnails.remove(&key);
            }
            shared.callback_panics.fetch_add(1, Ordering::Relaxed);
        }
        queues.busy.remove(&key);
        drop(queues);
        // A request for the same cover may have been waiting for this one to finish.
        shared.wake.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    fn write_image(path: &Path, width: u32, height: u32, paint: impl Fn(u32, u32) -> [u8; 3]) {
        let image = RgbImage::from_fn(width, height, |x, y| image::Rgb(paint(x, y)));
        let bytes = if path.extension().is_some_and(|e| e == "png") { encode_png(&image) } else { encode_jpeg(&image) };
        fs::write(path, bytes.expect("encode")).expect("write");
    }

    fn source(path: &Path, id: u8) -> CoverSource {
        CoverSource { key: CoverKey([id; 16]), path: path.to_path_buf(), embedded: false }
    }

    fn options(dir: &Path) -> CoverOptions {
        CoverOptions { small_px: 32, large_px: 96, backdrop_px: 8, ..CoverOptions::new(dir.join("cache")) }
    }

    #[test]
    fn thumbnails_are_square_and_never_scaled_up() {
        let wide = DynamicImage::ImageRgb8(RgbImage::from_pixel(800, 400, image::Rgb([10, 20, 30])));
        let square = centre_square(wide);
        assert_eq!(square.dimensions(), (400, 400));
        assert_eq!(scale_down(&square, 320).dimensions(), (320, 320));
        assert_eq!(scale_down(&square, 64).dimensions(), (64, 64));
        assert_eq!(scale_down(&square, 400).dimensions(), (400, 400));
        assert_eq!(scale_down(&square, 1000).dimensions(), (400, 400));
        let tall = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 120, image::Rgb([10, 20, 30])));
        assert_eq!(scale_down(&centre_square(tall), 320).dimensions(), (100, 100));
    }

    #[test]
    fn artwork_wins_over_a_black_background() {
        // Two thirds black, one third orange: the orange is the dominant colour.
        let image = RgbImage::from_fn(90, 90, |x, _| image::Rgb(if x < 60 { [0, 0, 0] } else { [230, 120, 20] }));
        let colour = dominant_colour(&image);
        assert!(colour.r > 200 && colour.g > 90 && colour.b < 60, "{colour:?}");
        assert_eq!(dominant_colour(&RgbImage::new(0, 0)), FALLBACK_COLOUR);
    }

    #[test]
    fn thumbnail_colours_survive_pixel_eviction_and_allow_other_workers_to_measure() {
        let colours = ThumbnailColours::default();
        let pixels = vec![223, 57, 57];
        let first = colours.measure(&pixels, || {
            assert!(colours.slots.try_lock().is_ok());
            7
        });
        drop(pixels);
        assert_eq!(colours.measure(&[223, 57, 57], || panic!("already measured")), first);
        assert_eq!(colours.measure(&[223, 57, 58], || 8), 8);
    }

    #[test]
    fn a_repaired_jpeg_replaces_the_colours_under_the_same_key() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        write_image(&cover, 32, 32, |_, _| [240, 20, 10]);
        let source = source(&cover, 1);
        let cache = CoverCache::new(options(dir.path()));
        let red = cache.load(&source, Variant::Small).unwrap();
        assert!(red.colour.unwrap().r > 200);
        let jpeg = cache.cached_path(source.key, Variant::Small);
        write_image(&jpeg, 32, 32, |_, _| [10, 20, 240]);
        let blue = cache.clone().load_cached(source.key, Variant::Small).unwrap();
        assert!(blue.colour.unwrap().b > 200);
        assert_eq!(blue.colour, cache.prepare(&source, true).unwrap().colour);
        fs::write(&jpeg, b"broken").unwrap();
        assert!(cache.load_cached(source.key, Variant::Small).is_none());
        assert_eq!(cache.load(&source, Variant::Small).unwrap(), red);
    }

    #[test]
    fn a_cover_is_generated_once_and_then_served_from_the_cache() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.jpg");
        write_image(&cover, 300, 200, |x, _| if x < 150 { [200, 30, 30] } else { [30, 30, 200] });
        let cache = CoverCache::new(options(dir.path()));
        let source = source(&cover, 1);

        let first = cache.load(&source, Variant::Small).expect("load");
        assert!(first.generated);
        assert_eq!((first.image.width, first.image.height), (32, 32));
        assert_eq!(first.image.pixels.len(), 32 * 32 * 4);
        assert!(first.colour.is_some());
        for variant in [Variant::Small, Variant::Large, Variant::Backdrop] {
            assert!(cache.cached_path(source.key, variant).is_file(), "{variant:?} is cached");
        }

        // The original can go away now: the cache answers.
        fs::remove_file(&cover).expect("remove");
        let again = cache.load(&source, Variant::Small).expect("cached");
        assert!(!again.generated);
        assert_eq!(again.colour, first.colour, "the colour is the same from the cache");
        let large = cache.load(&source, Variant::Large).expect("cached");
        assert_eq!((large.image.width, large.colour, large.generated), (96, None, false));
        let backdrop = cache.load(&source, Variant::Backdrop).expect("cached");
        assert_eq!((backdrop.image.width, backdrop.image.height), (8, 8));

        assert_eq!(cache.prepare(&source, false).expect("prepare"), PreparedCover { colour: None, generated: false });
        assert_eq!(cache.prepare(&source, true).expect("prepare").colour, first.colour);
    }

    #[test]
    fn an_empty_cached_cover_is_rebuilt_even_with_a_known_colour() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        write_image(&cover, 128, 128, |_, _| [240, 90, 50]);
        let cache = CoverCache::new(options(dir.path()));
        let source = source(&cover, 2);
        cache.prepare(&source, true).expect("prepare");
        for variant in [Variant::Large, Variant::Small, Variant::Backdrop] {
            fs::write(cache.cached_path(source.key, variant), []).expect("truncate");
            assert!(cache.prepare(&source, false).expect("repair").generated);
            assert!(!cache.load(&source, variant).expect("read").generated);
        }
    }

    #[test]
    fn a_misplaced_large_cover_cannot_be_loaded_as_a_thumbnail() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        write_image(&cover, 128, 128, |_, _| [240, 90, 50]);
        let cache = CoverCache::new(options(dir.path()));
        let source = source(&cover, 2);
        cache.prepare(&source, true).expect("prepare");
        let small = cache.cached_path(source.key, Variant::Small);
        fs::copy(cache.cached_path(source.key, Variant::Large), small).expect("replace");
        assert!(cache.load_cached(source.key, Variant::Small).is_none());
        let thumb = cache.load(&source, Variant::Small).expect("repair");
        assert!(thumb.generated);
        assert_eq!((thumb.image.width, thumb.image.height), (32, 32));
    }

    #[test]
    fn the_colour_is_the_same_when_made_and_when_cached() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = CoverCache::new(options(dir.path()));
        // Detailed images, where the thumbnail's compression shifts the colour a little.
        for (id, seed) in [(10u8, 3u32), (11, 7), (12, 11), (13, 13)] {
            let cover = dir.path().join(format!("cover-{id}.jpg"));
            write_image(&cover, 300, 300, |x, y| {
                let noise = (x * seed + y * 31 + x * y) % 97;
                [(x % 200) as u8 + noise as u8 / 2, (y % 150) as u8 + 40, (noise * 2) as u8]
            });
            let source = source(&cover, id);
            let made = cache.prepare(&source, true).expect("prepare");
            assert!(made.generated);
            let cached = cache.prepare(&source, true).expect("prepare");
            let loaded = cache.load(&source, Variant::Small).expect("load");
            assert_eq!((cached.generated, loaded.generated), (false, false));
            assert_eq!(made.colour, cached.colour, "cover {id}");
            assert_eq!(made.colour, loaded.colour, "cover {id}");
        }
    }

    #[test]
    fn a_panicking_callback_does_not_jam_the_pool() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        write_image(&cover, 64, 64, |x, y| [x as u8, y as u8, 90]);
        let source = source(&cover, 0x42);
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        let first = std::sync::atomic::AtomicBool::new(true);
        let pool = CoverPool::new(CoverCache::new(options(dir.path())), 2, move |event| {
            if first.swap(false, Ordering::SeqCst) {
                panic!("the callback fails once");
            }
            let _ = sender.lock().map(|sender| sender.send(event));
        })
        .expect("pool");

        pool.enqueue(vec![CoverRequest::Prepare { source: source.clone(), need_colour: true }]);
        let waited = std::time::Instant::now();
        while pool.callback_panics() == 0 && waited.elapsed() < Duration::from_secs(30) {
            thread::yield_now();
        }
        assert_eq!(pool.callback_panics(), 1);
        // The same cover again: served, so it was released after the panic.
        pool.prioritize(vec![CoverRequest::Image { source: source.clone(), variant: Variant::Small }]);
        let event = receiver.recv_timeout(Duration::from_secs(30)).expect("the next request is served");
        assert!(matches!(event, CoverEvent::Image { key, .. } if key == source.key), "{event:?}");
        while pool.backlog() > 0 && waited.elapsed() < Duration::from_secs(30) {
            thread::yield_now();
        }
        assert_eq!(pool.backlog(), 0);
    }

    #[test]
    fn panic_messages_are_kept() {
        let text: Box<dyn std::any::Any + Send> = Box::new("plain");
        let owned: Box<dyn std::any::Any + Send> = Box::new(String::from("owned"));
        let other: Box<dyn std::any::Any + Send> = Box::new(7u8);
        assert_eq!(panic_message(text.as_ref()), "plain");
        assert_eq!(panic_message(owned.as_ref()), "owned");
        assert_eq!(panic_message(other.as_ref()), "an unexpected failure");
    }

    #[test]
    fn pixel_order_follows_the_options() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        write_image(&cover, 16, 16, |_, _| [250, 128, 5]);
        let source = source(&cover, 2);
        let rgba = CoverCache::new(options(dir.path())).load(&source, Variant::Large).expect("load");
        assert_eq!((rgba.image.width, rgba.image.format), (16, PixelFormat::Rgba8));
        let pixel = &rgba.image.pixels[..4];
        assert!(pixel[0] > 240 && pixel[2] < 15 && pixel[3] == 255, "{pixel:?}");

        let bgra_options = CoverOptions { pixel_format: PixelFormat::Bgra8, ..options(dir.path()) };
        let bgra = CoverCache::new(bgra_options).load(&source, Variant::Large).expect("load");
        let pixel = &bgra.image.pixels[..4];
        assert!(pixel[0] < 15 && pixel[2] > 240 && pixel[3] == 255, "{pixel:?}");
    }

    #[test]
    fn the_backdrop_is_blurred() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        // A hard edge between black and white.
        write_image(&cover, 256, 256, |x, _| if x < 128 { [0, 0, 0] } else { [255, 255, 255] });
        let cache = CoverCache::new(CoverOptions { backdrop_px: 16, ..options(dir.path()) });
        let backdrop = cache.load(&source(&cover, 3), Variant::Backdrop).expect("load").image;
        let row: Vec<u8> = (0..16).map(|x| backdrop.pixels[(8 * 16 + x) * 4]).collect();
        assert!(row[0] < 40 && row[15] > 215, "{row:?}");
        let middle_steps = row.windows(2).filter(|pair| pair[1] > pair[0]).count();
        assert!(middle_steps >= 4, "the edge is spread over several pixels: {row:?}");
    }

    #[test]
    fn missing_and_broken_covers_are_errors() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = CoverCache::new(options(dir.path()));
        let missing = cache.load(&source(&dir.path().join("none.jpg"), 4), Variant::Small);
        assert!(matches!(missing, Err(CoverError::Io { .. })));

        let broken = dir.path().join("cover.jpg");
        fs::write(&broken, b"not an image").expect("write");
        assert!(matches!(cache.load(&source(&broken, 5), Variant::Small), Err(CoverError::Decode { .. })));
        assert!(matches!(cache.prepare(&source(&broken, 5), true), Err(CoverError::Decode { .. })));

        let truncated = dir.path().join("half.jpg");
        write_image(&truncated, 200, 200, |x, y| [x as u8, y as u8, 0]);
        let bytes = fs::read(&truncated).expect("read");
        fs::write(&truncated, &bytes[..bytes.len() / 3]).expect("write");
        // Half a JPEG either fails or decodes to something; it must not panic.
        let _ = cache.load(&source(&truncated, 6), Variant::Small);

        let not_audio = CoverSource { embedded: true, ..source(&broken, 7) };
        assert!(matches!(cache.load(&not_audio, Variant::Small), Err(CoverError::NoPicture { .. })));
    }

    #[test]
    fn prune_removes_only_dead_covers() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        write_image(&cover, 64, 64, |_, _| [9, 9, 9]);
        let cache = CoverCache::new(options(dir.path()));
        assert_eq!(cache.prune(&HashSet::new()).expect("prune an absent cache"), 0);
        let (kept, dead) = (source(&cover, 0xaa), source(&cover, 0xbb));
        cache.prepare(&kept, false).expect("prepare");
        cache.prepare(&dead, false).expect("prepare");

        let live: HashSet<CoverKey> = [kept.key].into();
        assert_eq!(cache.prune(&live).expect("prune"), 3);
        assert!(cache.cached_path(kept.key, Variant::Small).is_file());
        assert!(!cache.cached_path(dead.key, Variant::Small).exists());
        assert_eq!(cache.prune(&live).expect("prune"), 0);
    }

    #[test]
    fn failed_preparation_is_distinct_from_a_missing_thumbnail() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cover = dir.path().join("cover.png");
        write_image(&cover, 128, 128, |x, y| [x as u8, 33, y as u8]);
        let source = source(&cover, 4);
        let cache = CoverCache::new(options(dir.path()));
        cache.prepare(&source, true).expect("cache the original");
        fs::remove_file(cache.cached_path(source.key, Variant::Large)).expect("remove the large image");
        fs::remove_file(cover).expect("disconnect the original");
        let background = CoverRequest::Prepare { source: source.clone(), need_colour: true };
        let thumbnail = CoverRequest::Image { source: source.clone(), variant: Variant::Small };
        assert!(matches!(serve(&cache, &background), CoverEvent::Failed { variant: None, .. }));
        assert!(matches!(serve(&cache, &thumbnail), CoverEvent::Image { variant: Variant::Small, .. }));
        fs::remove_file(cache.cached_path(source.key, Variant::Small)).expect("remove the small image");
        assert!(matches!(serve(&cache, &thumbnail), CoverEvent::Failed { variant: Some(Variant::Small), .. }));
    }

    #[test]
    fn only_a_lost_callback_reopens_its_thumbnail_request() {
        let dir = tempfile::tempdir().expect("temp dir");
        let sources: Vec<_> = (1..=3).map(|id| source(&dir.path().join("offline.png"), id)).collect();
        let [a, b, c] = [sources[0].key, sources[1].key, sources[2].key];
        let (sender, receiver) = mpsc::channel();
        let first = std::sync::atomic::AtomicBool::new(true);
        let pool = CoverPool::new(CoverCache::new(options(dir.path())), 1, move |event| {
            let CoverEvent::Failed { key, .. } = event else { return };
            if key == b && first.swap(false, Ordering::SeqCst) {
                panic!("lose the middle callback");
            }
            sender.send(key).expect("send failure");
        })
        .expect("cover pool");
        pool.prioritize_thumbnails(sources.clone());
        let next = || receiver.recv_timeout(Duration::from_secs(30)).expect("receive a result");
        assert_eq!([next(), next()], [a, c]);
        assert_eq!(pool.callback_panics(), 1);
        // Neither A nor C has been acknowledged. Only B may run again.
        pool.prioritize_thumbnails(sources);
        assert_eq!(next(), b);
        for key in [a, b, c] {
            pool.thumbnail_received(key);
        }
        assert!(pool.shared.queues().thumbnails.is_empty());
    }

    #[test]
    fn scrolling_only_replaces_thumbnails_a_worker_has_not_started() {
        let a = source(Path::new("a"), 1);
        let b = source(Path::new("b"), 2);
        let c = source(Path::new("c"), 3);
        let mut queues = Queues::default();
        queues.replace_thumbnails(vec![a.clone(), b.clone()]);
        assert_eq!(queues.take().unwrap().0.source(), &a);

        // A is being decoded. Replace B, then turn around before A arrives.
        queues.replace_thumbnails(vec![c.clone()]);
        queues.replace_thumbnails(vec![a.clone(), b.clone(), c.clone()]);
        assert_eq!(queues.take().unwrap().0.source(), &b);
        assert_eq!(queues.take().unwrap().0.source(), &c);
        queues.busy.clear();
        // The channel holds all three results but the UI has read none.
        queues.replace_thumbnails(vec![c.clone(), a.clone(), b.clone()]);
        assert!(queues.take().is_none());

        // A failed or was evicted. It can now be requested again.
        queues.thumbnails.remove(&a.key);
        queues.replace_thumbnails(vec![b, a.clone(), c]);
        assert_eq!(queues.take().unwrap().0, CoverRequest::Image { source: a, variant: Variant::Small });
        assert!(queues.take().is_none());
    }

    #[test]
    fn the_pool_serves_urgent_requests_first() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cache = CoverCache::new(options(dir.path()));
        let sources: Vec<CoverSource> = (0..12u8)
            .map(|id| {
                let path = dir.path().join(format!("cover-{id}.png"));
                write_image(&path, 128, 128, |x, y| [id * 20, x as u8, y as u8]);
                source(&path, id + 1)
            })
            .collect();
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        // One worker, so that the order of events is the order of work.
        let pool = CoverPool::new(cache, 1, move |event| {
            let _ = sender.lock().map(|sender| sender.send(event));
        })
        .expect("pool");

        // Queue everything while the worker cannot start: it needs the queue lock.
        {
            let mut queues = pool.shared.queues();
            let prepare = |source: &CoverSource| CoverRequest::Prepare { source: source.clone(), need_colour: false };
            queues.background.extend(sources.iter().map(prepare));
            queues.background.extend(sources.iter().take(2).map(prepare));
            let urgent = &sources[9];
            queues.urgent.push_back(CoverRequest::Image { source: urgent.clone(), variant: Variant::Small });
        }
        pool.shared.wake.notify_all();

        let events: Vec<CoverEvent> =
            (0..15).map(|_| receiver.recv_timeout(Duration::from_secs(30)).expect("an event")).collect();
        assert!(
            matches!(&events[0], CoverEvent::Image { key, variant: Variant::Small, loaded } if *key == sources[9].key && loaded.generated),
            "the urgent request comes first: {:?}",
            events[0]
        );
        let generated = events
            .iter()
            .filter(|event| matches!(event, CoverEvent::Prepared { prepared, .. } if prepared.generated))
            .count();
        assert_eq!(generated, 11, "every other cover is made exactly once");
        // The worker releases a cover right after reporting it.
        let waited = std::time::Instant::now();
        while pool.backlog() > 0 && waited.elapsed() < Duration::from_secs(30) {
            thread::yield_now();
        }
        assert_eq!(pool.backlog(), 0);

        // Duplicates are not queued twice, and failures are reported.
        let broken = CoverSource { key: CoverKey([0xee; 16]), path: dir.path().join("none.jpg"), embedded: false };
        let request = CoverRequest::Image { source: broken.clone(), variant: Variant::Large };
        pool.enqueue(vec![request.clone()]);
        let event = receiver.recv_timeout(Duration::from_secs(30)).expect("an event");
        assert!(matches!(event, CoverEvent::Failed { key, .. } if key == broken.key));
        pool.prioritize(vec![request]);
        assert!(matches!(receiver.recv_timeout(Duration::from_secs(30)), Ok(CoverEvent::Failed { .. })));
        drop(pool);
        assert!(receiver.recv_timeout(Duration::from_millis(50)).is_err(), "the workers are gone");
    }
}
