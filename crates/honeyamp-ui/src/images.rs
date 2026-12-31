//! Pixel work on covers, and the lifetime of the textures they become.
//!
//! GPUI has no blur and no alpha masks, so two effects are baked into images:
//! the blurred, darkened [`backdrop`] of the window and the [`hero`] cover that melts
//! into its panel. Both are cheap: the backdrop is a 96 pixel image that the GPU
//! stretches over the window. All functions take straight RGBA with 8 bits per channel
//! and can run on any thread.
//!
//! An image that has been drawn keeps a texture on the GPU until it is explicitly
//! freed. The [`ImageStore`] is the one place that frees them: see its documentation
//! for the rules.

use std::{borrow::Cow, cell::RefCell, collections::HashMap, hash::Hash, sync::Arc};

use gpui::{App, Global, ImageId, RenderImage, Window, WindowId};
use image::{Frame, RgbaImage, imageops};

use crate::tint::{BACKDROP_MAX_LUMINANCE, CoverColors, Rgb, luminance};

mod cover;
pub(crate) use cover::{cover_canvas, strip_boundary};

/// Side of the square backdrop image, in pixels.
const BACKDROP_SIZE: usize = 96;
/// Blur radius as a share of the image side (a 80 px blur on a 1560 px wide layer).
const BACKDROP_BLUR: f32 = 0.051;
/// Side of the grid a cover is sampled on when looking for its colours.
const COLOR_SAMPLES: usize = 48;
/// The longest side of an image handed to GPUI. Larger pictures are scaled down:
/// no cover is shown bigger than this, and textures beyond the GPU's limit cannot
/// be drawn at all.
pub const MAX_IMAGE_SIDE: u32 = 2048;

/// The byte length of a `width` x `height` RGBA buffer, if it is not absurd.
fn rgba_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    (width as usize).checked_mul(height as usize)?.checked_mul(4)
}

/// Checks a buffer and scales it down so that neither side exceeds
/// [`MAX_IMAGE_SIDE`], keeping the aspect ratio.
fn bounded(width: u32, height: u32, rgba: Cow<'_, [u8]>) -> Option<(u32, u32, Cow<'_, [u8]>)> {
    if rgba_len(width, height)? != rgba.len() {
        return None;
    }
    let longest = width.max(height);
    if longest <= MAX_IMAGE_SIDE {
        return Some((width, height, rgba));
    }
    let scale = f64::from(MAX_IMAGE_SIDE) / f64::from(longest);
    let fit = |side: u32| ((f64::from(side) * scale).round() as u32).clamp(1, MAX_IMAGE_SIDE);
    let (new_width, new_height) = (fit(width), fit(height));
    let source = RgbaImage::from_raw(width, height, rgba.into_owned())?;
    let scaled = imageops::resize(&source, new_width, new_height, imageops::FilterType::Triangle);
    Some((new_width, new_height, Cow::Owned(scaled.into_raw())))
}

/// Wraps straight RGBA pixels into an image GPUI can draw, scaled down to at most
/// [`MAX_IMAGE_SIDE`]. Returns `None` if the buffer does not hold `width * height`
/// pixels.
pub fn render_image(width: u32, height: u32, rgba: Vec<u8>) -> Option<Arc<RenderImage>> {
    let (width, height, rgba) = bounded(width, height, Cow::Owned(rgba))?;
    let mut rgba = rgba.into_owned();
    // GPUI wants BGRA.
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    render_bgra(width, height, rgba)
}

pub(crate) fn render_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

pub(crate) fn opaque_frame(image: &RenderImage) -> bool {
    image
        .as_bytes(0)
        .is_some_and(|bytes| !bytes.is_empty() && bytes.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255))
}

/// Frees the GPU textures of images that nothing shows any more.
///
/// The rule is simple: a texture lives as long as someone other than the store
/// holds the image's `Arc`. The components of this crate register every image they
/// are given; when they let go of one (a cover is replaced or released, a track
/// changes) and nobody else holds it either, each window that could have shown
/// it frees its texture on its next draw. Nothing else in the application calls
/// `Window::drop_image`.
///
/// For the owner this means:
/// - keep an image's `Arc` (in a cache of your own, say) exactly as long as you want
///   it to stay ready; dropping it is how it is freed;
/// - the same `Arc` may be handed to several components at once;
/// - an image that one of your own views draws with `img` must be registered with
///   [`ImageStore::track`], or its texture is never freed.
///
/// [`crate::init`] installs the store; [`crate::theme::Frame::begin`] sweeps it.
#[derive(Default)]
pub struct ImageStore {
    sweeper: RefCell<Sweeper<ImageId, Arc<RenderImage>, WindowId>>,
}

impl Global for ImageStore {}

/// Pixel buffers held by the store, including the two subsets awaiting cleanup.
#[derive(Default)]
pub struct ImageUsage {
    /// Number of registered images.
    pub count: usize,
    /// Total bytes of decoded pixels.
    pub bytes: usize,
    /// Bytes held only by the store since the last sweep.
    pub awaiting_sweep_bytes: usize,
    /// Bytes kept for other windows after a sweep.
    pub pending_bytes: usize,
}

impl ImageStore {
    pub(crate) fn window_closed(cx: &mut App, window: WindowId) {
        // GPUI still holds the closing view during the callback. Wait for its
        // entities to drop, even if there will never be another draw.
        cx.defer(move |cx| {
            if let Some(store) = cx.try_global::<ImageStore>() {
                store.sweeper.borrow_mut().close(window, |image| Arc::strong_count(image) == 1);
            }
        });
    }

    /// Release unused pixel buffers that no window could have drawn. This
    /// does not touch any textures, even when called between two draws.
    pub(crate) fn prune_unseen(cx: &App) {
        if let Some(store) = cx.try_global::<ImageStore>() {
            store.sweeper.borrow_mut().prune_unseen(|image| Arc::strong_count(image) == 1);
        }
    }

    /// Registers an image so that its texture is freed once it is no longer used.
    /// Registering an image twice is harmless.
    pub fn track(cx: &App, image: &Arc<RenderImage>) {
        if let Some(store) = cx.try_global::<ImageStore>() {
            store.sweeper.borrow_mut().track(image.id, image.clone());
        }
    }

    /// Registers the image if there is one.
    pub fn track_option(cx: &App, image: Option<&Arc<RenderImage>>) {
        if let Some(image) = image {
            Self::track(cx, image);
        }
    }

    /// Frees, in this window, the textures of the images only the store still
    /// holds. [`crate::theme::Frame::begin`] calls it, so a window that shows any
    /// component of this crate is swept whenever it is drawn.
    pub fn sweep(window: &mut Window, cx: &mut App) {
        let Some(store) = cx.try_global::<ImageStore>() else { return };
        let current = window.window_handle().window_id();
        if !store.sweeper.borrow_mut().begin(current) {
            return;
        }
        let live: Vec<WindowId> = cx.windows().iter().map(|handle| handle.window_id()).collect();
        let unused = store.sweeper.borrow_mut().sweep(current, &live, |image| Arc::strong_count(image) == 1);
        for image in unused {
            let _ = window.drop_image(image);
        }
        // All views in this draw share a sweep. Include images first registered
        // during layout, without requesting an extra frame in an idle window.
        cx.defer(move |cx| {
            if let Some(store) = cx.try_global::<ImageStore>() {
                store.sweeper.borrow_mut().finish(current);
            }
        });
    }

    /// Number of images registered, freed or not yet.
    pub fn len(cx: &App) -> usize {
        cx.try_global::<ImageStore>().map_or(0, |store| store.sweeper.borrow().len())
    }

    /// Whether no image is registered.
    pub fn is_empty(cx: &App) -> bool {
        Self::len(cx) == 0
    }

    /// The images registered and how many bytes of pixels they hold, for the debug
    /// overlay. Walks every image: call it a few times a second at most.
    pub fn usage(cx: &App) -> (usize, usize) {
        let usage = Self::usage_details(cx);
        (usage.count, usage.bytes)
    }

    /// Samples the pixel buffers and the reasons for retaining unused images.
    pub fn usage_details(cx: &App) -> ImageUsage {
        let Some(store) = cx.try_global::<ImageStore>() else { return ImageUsage::default() };
        store.sweeper.borrow().usage()
    }
}

impl<K, W> Sweeper<K, Arc<RenderImage>, W> {
    fn usage(&self) -> ImageUsage {
        let mut usage = ImageUsage { count: self.images.len(), ..ImageUsage::default() };
        for entry in self.images.values() {
            let bytes = entry.image.as_bytes(0).map_or(0, <[u8]>::len);
            usage.bytes += bytes;
            if entry.pending.is_some() {
                usage.pending_bytes += bytes;
            } else if Arc::strong_count(&entry.image) == 1 {
                usage.awaiting_sweep_bytes += bytes;
            }
        }
        usage
    }
}

struct Tracked<I, W> {
    image: I,
    registered: u64,
    /// Once unused, wait only for windows that could have drawn the image.
    pending: Option<Vec<W>>,
}

/// The bookkeeping of [`ImageStore`], independent of GPUI so that it can be tested.
struct Sweeper<K, I, W> {
    images: HashMap<K, Tracked<I, W>>,
    /// Last completed draw per window, or None while drawing.
    windows: HashMap<W, Option<u64>>,
    completed: u64,
}

impl<K, I, W> Default for Sweeper<K, I, W> {
    fn default() -> Self {
        Self { images: HashMap::new(), windows: HashMap::new(), completed: 0 }
    }
}

impl<K: Hash + Eq, I: Clone, W: Hash + Eq + Copy> Sweeper<K, I, W> {
    fn track(&mut self, key: K, image: I) {
        // Registering a pending image makes it live again. Keep the original
        // registration time so older scenes still get their cleanup.
        self.images.entry(key).and_modify(|entry| entry.pending = None).or_insert(Tracked {
            image,
            registered: self.completed,
            pending: None,
        });
    }

    fn len(&self) -> usize {
        self.images.len()
    }

    fn begin(&mut self, window: W) -> bool {
        self.windows.insert(window, None) != Some(None)
    }

    fn finish(&mut self, window: W) {
        if let Some(last) = self.windows.get_mut(&window) {
            self.completed += 1;
            *last = Some(self.completed);
        }
    }

    fn close(&mut self, window: W, unused: impl Fn(&I) -> bool) {
        self.windows.remove(&window);
        self.prune_unseen(unused);
    }

    fn prune_unseen(&mut self, unused: impl Fn(&I) -> bool) {
        self.images.retain(|_, entry| {
            if let Some(pending) = &mut entry.pending {
                pending.retain(|other| self.windows.contains_key(other));
                return !pending.is_empty();
            }
            !unused(&entry.image) || self.windows.values().any(|last| last.is_none_or(|draw| draw > entry.registered))
        });
    }

    /// The images `window` has to free now. `unused` tells whether an image is held
    /// by nobody but the store.
    fn sweep(&mut self, window: W, live: &[W], unused: impl Fn(&I) -> bool) -> Vec<I> {
        self.windows.retain(|known, _| *known == window || live.contains(known));
        let mut free = Vec::new();
        self.images.retain(|_, entry| {
            if let Some(pending) = &mut entry.pending {
                if pending.contains(&window) {
                    free.push(entry.image.clone());
                }
                pending.retain(|other| *other != window && self.windows.contains_key(other));
                return !pending.is_empty();
            }
            if !unused(&entry.image) {
                return true;
            }
            free.push(entry.image.clone());
            // An idle window may still present its old scene, so leave its atlas
            // intact. It cannot reference images registered after its last draw.
            let mut pending = Vec::new();
            for (&other, &last) in &self.windows {
                if other != window && last.is_none_or(|draw| draw > entry.registered) {
                    pending.push(other);
                }
            }
            if pending.is_empty() {
                return false;
            }
            entry.pending = Some(pending);
            true
        });
        free
    }
}

/// The window backdrop for a cover: the cover blurred until only its colours remain,
/// under a dark veil that is lighter at the top. `ground` is the window's base colour
/// the veil fades to.
///
/// The result is as bright as the cover allows but never brighter than
/// [`BACKDROP_MAX_LUMINANCE`], so text laid on it stays readable under a white cover.
/// Draw it stretched over the whole window.
pub fn backdrop(width: u32, height: u32, rgba: &[u8], ground: Rgb) -> Option<Arc<RenderImage>> {
    let pixels = backdrop_pixels(width, height, rgba, ground)?;
    let bytes =
        pixels.iter().flat_map(|pixel| [to_byte(pixel[0]), to_byte(pixel[1]), to_byte(pixel[2]), 255]).collect();
    render_image(BACKDROP_SIZE as u32, BACKDROP_SIZE as u32, bytes)
}

fn backdrop_pixels(width: u32, height: u32, rgba: &[u8], ground: Rgb) -> Option<Vec<[f32; 3]>> {
    let mut pixels = downsample(width, height, rgba, BACKDROP_SIZE)?;
    for pixel in &mut pixels {
        saturate(pixel, 1.2);
    }
    let radius = ((BACKDROP_SIZE as f32 * BACKDROP_BLUR) as usize).max(1);
    // Three box blurs are a close stand-in for a Gaussian.
    for _ in 0..3 {
        box_blur(&mut pixels, BACKDROP_SIZE, radius);
    }

    let ground = [f32::from(ground.r) / 255.0, f32::from(ground.g) / 255.0, f32::from(ground.b) / 255.0];
    let last = (BACKDROP_SIZE - 1) as f32;
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let x = (index % BACKDROP_SIZE) as f32 / last;
        let y = (index / BACKDROP_SIZE) as f32 / last;
        // An ellipse of light around the top centre, then a fade towards the bottom.
        let distance = (((x - 0.5) / 1.2).powi(2) + (y / 0.9).powi(2)).sqrt();
        let radial = 0.56 + (0.8 - 0.56) * (distance / 0.72).min(1.0);
        let vertical = 0.12 + (0.5 - 0.12) * y;
        let pass = (1.0 - radial) * (1.0 - vertical);
        for channel in 0..3 {
            pixel[channel] = ground[channel] + (pixel[channel] - ground[channel]) * pass;
        }
    }

    // Bring the brightest spot under the cap by pulling everything towards the ground.
    let brightest = |pixels: &[[f32; 3]], keep: f32| {
        pixels
            .iter()
            .map(|pixel| {
                let mixed = [0, 1, 2].map(|channel| ground[channel] + (pixel[channel] - ground[channel]) * keep);
                luminance(gpui::Rgba { r: mixed[0], g: mixed[1], b: mixed[2], a: 1.0 })
            })
            .fold(0.0_f32, f32::max)
    };
    if brightest(&pixels, 1.0) > BACKDROP_MAX_LUMINANCE {
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        for _ in 0..12 {
            let middle = (low + high) / 2.0;
            if brightest(&pixels, middle) > BACKDROP_MAX_LUMINANCE {
                high = middle;
            } else {
                low = middle;
            }
        }
        for pixel in &mut pixels {
            for channel in 0..3 {
                pixel[channel] = ground[channel] + (pixel[channel] - ground[channel]) * low;
            }
        }
    }
    Some(pixels)
}

/// The cover as it sits at the top of the left panel: square, opaque in its upper
/// half and dissolving towards its bottom edge, so that it ends without an edge.
///
/// A cover that is not square is cut to a square here rather than by the panel, so
/// that the dissolving part is always the bottom of what is shown: a wide cover keeps
/// its middle, a tall one its top, where titles usually are.
pub fn hero(width: u32, height: u32, rgba: &[u8]) -> Option<Arc<RenderImage>> {
    let (width, height, pixels) = bounded(width, height, Cow::Borrowed(rgba))?;
    let side = width.min(height) as usize;
    let left = (width as usize - side) / 2;
    let last_row = (side - 1).max(1) as f32;
    let mut bgra = Vec::with_capacity(side * side);
    // Crop, fade and swizzle directly into the texture. Library covers are opaque,
    // so the entire row normally needs just one alpha calculation.
    for (row, line) in pixels.as_chunks::<4>().0.chunks_exact(width as usize).take(side).enumerate() {
        let line = &line[left..left + side];
        let fade = hero_alpha(row as f32 / last_row);
        if fade == 1.0 {
            bgra.extend(line.iter().map(|&[r, g, b, a]| [b, g, r, a]));
        } else {
            let opaque = (255.0 * fade).round() as u8;
            bgra.extend(line.iter().map(|&[r, g, b, a]| {
                let alpha = if a == 255 { opaque } else { (f32::from(a) * fade).round() as u8 };
                [b, g, r, alpha]
            }));
        }
    }
    render_bgra(side as u32, side as u32, bgra.into_flattened())
}

/// Opacity of the hero cover at a height from 0 (top) to 1 (bottom): full down to
/// 52%, half at 76%, gone at the bottom.
fn hero_alpha(y: f32) -> f32 {
    if y <= 0.52 {
        1.0
    } else if y <= 0.76 {
        1.0 - 0.5 * (y - 0.52) / 0.24
    } else {
        (0.5 * (1.0 - y) / 0.24).max(0.0)
    }
}

/// The two main colours of a cover, as the eye takes them in: by the area they cover.
///
/// The pixels fall into a few clusters of similar colour in a perceptual space
/// (OKLab). The first colour is the cluster that covers the most, a colourful one
/// counting up to four times its area, so that a picture on a black frame gives its
/// colour, while a small saturated logo on a pale cover does not. The second is the
/// next such cluster that looks clearly different and covers a fair share; without
/// one, a darker neighbour of the first. Colours are never made more saturated than
/// the cover is, and no hue is made up: a neutral cover gives neutral colours.
pub fn cover_colors(width: u32, height: u32, rgba: &[u8]) -> Option<CoverColors> {
    sample_colors(downsample(width, height, rgba, COLOR_SAMPLES)?)
}

/// GPUI stores blue first. Swap the averaged channels instead of copying
/// and converting the original texture.
pub fn cover_colors_bgra(width: u32, height: u32, bgra: &[u8]) -> Option<CoverColors> {
    let mut samples = downsample(width, height, bgra, COLOR_SAMPLES)?;
    for pixel in &mut samples {
        pixel.swap(0, 2);
    }
    sample_colors(samples)
}

fn sample_colors(samples: Vec<[f32; 3]>) -> Option<CoverColors> {
    /// Clusters looked for, and rounds of refining them.
    const CLUSTERS: usize = 5;
    const ROUNDS: usize = 8;
    /// The chroma at which a cluster counts its full extra weight.
    const VIVID: f32 = 0.12;
    /// The second colour must cover this share of the cover and be this far from the
    /// first in OKLab.
    const MIN_AREA: f32 = 0.08;
    const MIN_DISTANCE: f32 = 0.1;

    let pixels: Vec<[f32; 3]> = samples.into_iter().map(oklab).collect();
    if pixels.is_empty() {
        return None;
    }
    // A dark frame can occupy most of the sleeve. Group different shades
    // of the same ink before the lightness clusters split them up.
    if let Some(pair) = ink_pair(&pixels) {
        return Some(pair);
    }
    let count = pixels.len() as f32;
    // How colourful the cover is as a whole: its mean chroma.
    let colourfulness = pixels.iter().map(|lab| lab[1].hypot(lab[2])).sum::<f32>() / count;

    // The first centre is the mean; each next one the pixel farthest from those so far.
    let distance =
        |a: &[f32; 3], b: &[f32; 3]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    let mut centres: Vec<[f32; 3]> =
        vec![[0, 1, 2].map(|channel| pixels.iter().map(|p| p[channel]).sum::<f32>() / count)];
    let mut nearest = vec![f32::MAX; pixels.len()];
    while centres.len() < CLUSTERS {
        // Only the newest centre can reduce each pixel's distance to the set.
        let centre = &centres[centres.len() - 1];
        let mut farthest = 0;
        for (i, pixel) in pixels.iter().enumerate() {
            nearest[i] = nearest[i].min(distance(pixel, centre));
            if nearest[i] >= nearest[farthest] {
                farthest = i;
            }
        }
        if nearest[farthest] <= 0.02 {
            break;
        }
        centres.push(pixels[farthest]);
    }
    let mut members = [0usize; CLUSTERS];
    for _ in 0..ROUNDS {
        let mut sums = [[0.0_f32; 3]; CLUSTERS];
        members.fill(0);
        for pixel in &pixels {
            let mut nearest = 0;
            let mut best = f32::MAX;
            for (index, centre) in centres.iter().enumerate() {
                let d = distance(pixel, centre);
                if d < best {
                    best = d;
                    nearest = index;
                }
            }
            for channel in 0..3 {
                sums[nearest][channel] += pixel[channel];
            }
            members[nearest] += 1;
        }
        let mut changed = false;
        for ((centre, sum), n) in centres.iter_mut().zip(sums).zip(members) {
            if n > 0 {
                let next = sum.map(|value| value / n as f32);
                changed |= next != *centre;
                *centre = next;
            }
        }
        if !changed {
            break;
        }
    }

    let area = |cluster: usize| members[cluster] as f32 / count;
    let chroma = |lab: &[f32; 3]| lab[1].hypot(lab[2]);
    let score = |cluster: usize| area(cluster) * (1.0 + 3.0 * (chroma(&centres[cluster]) / VIVID).min(1.0));
    let mut order: Vec<usize> = (0..centres.len()).filter(|cluster| members[*cluster] > 0).collect();
    order.sort_by(|a, b| score(*b).total_cmp(&score(*a)));
    let first = *order.first()?;
    let second =
        order.iter().skip(1).copied().find(|cluster| {
            area(*cluster) >= MIN_AREA && distance(&centres[*cluster], &centres[first]) >= MIN_DISTANCE
        });

    // No colour is more saturated than the cover as a whole allows, give or take.
    let tame = |lab: [f32; 3]| {
        let limit = colourfulness * 2.5;
        let current = chroma(&lab);
        let [lightness, a, b] = lab;
        let scale = if current > 0.0 { (limit / current).min(1.0) } else { 1.0 };
        srgb([lightness, a * scale, b * scale])
    };
    let primary = tame(centres[first]);
    Some(match second {
        Some(second) => CoverColors { primary, secondary: tame(centres[second]) },
        None => CoverColors::single(primary),
    })
}

// Count each pixel in two overlapping 60 degree sectors. A second ink
// needs its own support, so a single hue and tiny logos still take the
// ordinary area-based path. Ignore paper, charcoal and near-neutral scans.
fn ink_pair(pixels: &[[f32; 3]]) -> Option<CoverColors> {
    let mut sectors = [([0_f32; 3], 0_usize); 12];
    for &[l, a, b] in pixels {
        if a.hypot(b) < 0.04 {
            continue;
        }
        let bin = (b.atan2(a).to_degrees().rem_euclid(360.) / 30.) as usize % 12;
        for i in [bin, (bin + 1) % 12] {
            let (sum, samples) = &mut sectors[i];
            sum[0] += l;
            sum[1] += a;
            sum[2] += b;
            *samples += 1;
        }
    }
    let candidates = sectors.iter().enumerate().filter(|(_, (_, n))| *n * 25 >= pixels.len());
    let best = |exclude: Option<usize>| {
        candidates
            .clone()
            .filter(|(i, _)| exclude.is_none_or(|j| (3..=9).contains(&i.abs_diff(j))))
            .max_by(|(_, (a, _)), (_, (b, _))| a[1].hypot(a[2]).total_cmp(&b[1].hypot(b[2])))
            .map(|(i, (sum, n))| (i, srgb(sum.map(|x| x / *n as f32))))
    };
    let (first, primary) = best(None)?;
    let (_, secondary) = best(Some(first))?;
    Some(CoverColors { primary, secondary })
}

/// A colour in `0..=1` sRGB as OKLab: lightness, then the green–red and blue–yellow
/// axes.
fn oklab(rgb: [f32; 3]) -> [f32; 3] {
    let linear =
        rgb.map(|channel| if channel <= 0.04045 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) });
    let [r, g, b] = linear;
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// An OKLab colour as an sRGB colour, clipped into range.
fn srgb(lab: [f32; 3]) -> Rgb {
    let [lightness, a, b] = lab;
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let linear = [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ];
    let [r, g, b] = linear.map(|channel| {
        let channel = channel.clamp(0.0, 1.0);
        let encoded = if channel <= 0.003_130_8 { channel * 12.92 } else { 1.055 * channel.powf(1.0 / 2.4) - 0.055 };
        to_byte(encoded)
    });
    Rgb::new(r, g, b)
}

/// Averages an image down to `side` x `side` pixels of RGB in `0..=1`.
fn downsample(width: u32, height: u32, rgba: &[u8], side: usize) -> Option<Vec<[f32; 3]>> {
    if rgba_len(width, height)? != rgba.len() {
        return None;
    }
    let (width, height) = (width as usize, height as usize);
    let mut out = Vec::with_capacity(side * side);
    // Sum whole rows in parallel across channels, including alpha. A column must
    // fit in u16 and the full cell must sum exactly in f32, even for pure white.
    let rows = height.div_ceil(side);
    let exact = rows <= u16::MAX as usize / 255 && rows * width.div_ceil(side) <= (1 << 24) / 255;
    let mut columns = exact.then(|| vec![0u16; width * 4]);
    for row in 0..side {
        let top = row * height / side;
        let bottom = ((row + 1) * height / side).max(top + 1).min(height);
        let lines = rgba[top * width * 4..bottom * width * 4].chunks_exact(width * 4);
        if let Some(columns) = &mut columns {
            columns.fill(0);
            for line in lines.clone() {
                for (sum, byte) in columns.iter_mut().zip(line) {
                    *sum += u16::from(*byte);
                }
            }
        }
        for column in 0..side {
            let left = column * width / side;
            let right = ((column + 1) * width / side).max(left + 1).min(width);
            let area = (bottom - top) * (right - left);
            let sum = if let Some(columns) = &columns {
                let mut sum = [0u32; 3];
                for pixel in columns[left * 4..right * 4].as_chunks::<4>().0 {
                    for i in 0..3 {
                        sum[i] += u32::from(pixel[i]);
                    }
                }
                sum.map(|value| value as f32)
            } else {
                let mut sum = [0.0_f32; 3];
                for line in lines.clone() {
                    for pixel in line[left * 4..right * 4].as_chunks::<4>().0 {
                        for channel in 0..3 {
                            sum[channel] += f32::from(pixel[channel]);
                        }
                    }
                }
                sum
            };
            let count = area as f32 * 255.0;
            out.push(sum.map(|value| value / count));
        }
    }
    Some(out)
}

fn saturate(pixel: &mut [f32; 3], amount: f32) {
    let grey = 0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2];
    for channel in pixel {
        *channel = (grey + (*channel - grey) * amount).clamp(0.0, 1.0);
    }
}

/// A box blur over a square image, horizontally then vertically. Edges repeat.
fn box_blur(pixels: &mut [[f32; 3]], side: usize, radius: usize) {
    let window = (2 * radius + 1) as f32;
    let mut line = vec![[0.0_f32; 3]; side];
    let mut pass = |pixels: &mut [[f32; 3]], start: usize, step: usize| {
        for (index, value) in line.iter_mut().enumerate() {
            *value = pixels[start + index * step];
        }
        let at = |index: isize| line[index.clamp(0, side as isize - 1) as usize];
        let mut sum = [0.0_f32; 3];
        for offset in -(radius as isize)..=radius as isize {
            let value = at(offset);
            for channel in 0..3 {
                sum[channel] += value[channel];
            }
        }
        for index in 0..side {
            pixels[start + index * step] = sum.map(|value| value / window);
            let (leaving, entering) = (at(index as isize - radius as isize), at(index as isize + radius as isize + 1));
            for channel in 0..3 {
                sum[channel] += entering[channel] - leaving[channel];
            }
        }
    };
    for row in 0..side {
        pass(pixels, row * side, 1);
    }
    for column in 0..side {
        pass(pixels, column, side);
    }
}

fn to_byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        color.iter().copied().cycle().take((width * height * 4) as usize).collect()
    }

    #[test]
    fn rejects_buffers_of_the_wrong_size() {
        assert!(render_image(2, 2, vec![0; 15]).is_none());
        assert!(render_image(0, 2, Vec::new()).is_none());
        assert!(backdrop(4, 4, &[0; 10], Rgb::hex(0x0e0c14)).is_none());
        assert!(hero(4, 4, &[0; 10]).is_none());
        assert!(cover_colors(4, 4, &[0; 10]).is_none());
    }

    #[test]
    fn huge_images_are_scaled_down_and_absurd_sizes_rejected() {
        let image = render_image(3000, 10, flat(3000, 10, [10, 20, 30, 255])).expect("valid");
        let size = image.size(0);
        assert_eq!((i32::from(size.width), i32::from(size.height)), (MAX_IMAGE_SIDE as i32, 7));
        assert_eq!(&image.as_bytes(0).expect("one frame")[..4], &[30, 20, 10, 255], "still BGRA after scaling");
        let tall = hero(4000, 5000, &flat(4000, 5000, [0, 0, 0, 255])).expect("valid");
        let side = tall.size(0);
        assert_eq!(i32::from(side.height), i32::from(side.width), "a hero is square");
        assert!(i32::from(side.height) <= MAX_IMAGE_SIDE as i32);
        // Sizes whose byte count overflows are refused instead of wrapping.
        assert!(render_image(u32::MAX, u32::MAX, vec![0; 16]).is_none());
        assert!(cover_colors(u32::MAX, u32::MAX, &[0; 16]).is_none());
        assert!(hero(u32::MAX, 2, &[0; 16]).is_none());
    }

    #[test]
    fn last_close_releases_unswept_and_pending_pixels_without_another_draw() {
        let mut sweeper: Sweeper<u8, Arc<RenderImage>, u8> = Sweeper::default();
        let unused = |image: &Arc<RenderImage>| Arc::strong_count(image) == 1;
        sweeper.begin(10);
        sweeper.track(1, render_image(1, 1, vec![0; 4]).expect("one pixel"));
        sweeper.finish(10);
        sweeper.begin(20);
        assert_eq!(sweeper.sweep(20, &[10, 20], unused).len(), 1);
        sweeper.finish(20);
        sweeper.close(20, unused);

        sweeper.begin(10);
        sweeper.track(2, render_image(2, 1, vec![0; 8]).expect("two pixels"));
        let shared = render_image(3, 1, vec![0; 12]).expect("three pixels");
        sweeper.track(3, shared.clone());
        let usage = sweeper.usage();
        assert_eq!((usage.count, usage.bytes), (3, 24));
        assert_eq!((usage.awaiting_sweep_bytes, usage.pending_bytes), (8, 4));
        sweeper.close(10, unused);
        sweeper.finish(10);
        assert!(sweeper.windows.is_empty());
        assert_eq!(sweeper.usage().bytes, 12);
        assert_eq!(Arc::strong_count(&shared), 2);
    }

    #[test]
    fn between_draws_only_unseen_unused_images_can_be_discarded() {
        let mut sweeper: Sweeper<u8, u8, u8> = Sweeper::default();
        sweeper.begin(10);
        sweeper.track(1, 1);
        sweeper.finish(10);
        sweeper.track(2, 2);
        sweeper.track(3, 3);
        sweeper.prune_unseen(|image| *image != 3);
        assert!(!sweeper.images.contains_key(&2));
        assert_eq!(sweeper.len(), 2);
        sweeper.begin(20);
        sweeper.prune_unseen(|_| true);
        assert_eq!(sweeper.len(), 2);
        sweeper.close(20, |_| true);
        assert_eq!(sweeper.sweep(10, &[10], |_| true), vec![1]);
    }

    #[test]
    fn close_keeps_only_images_the_idle_window_could_have_drawn() {
        let mut sweeper: Sweeper<u8, u8, u8> = Sweeper::default();
        sweeper.begin(10);
        sweeper.track(1, 1);
        sweeper.track(2, 2);
        sweeper.finish(10);
        sweeper.begin(20);
        assert_eq!(sweeper.sweep(20, &[10, 20], |image| *image == 1), vec![1]);
        sweeper.track(3, 3);
        sweeper.finish(20);
        sweeper.close(20, |_| true);
        assert_eq!(sweeper.len(), 2);
        sweeper.begin(10);
        let mut freed = sweeper.sweep(10, &[10], |_| true);
        freed.sort_unstable();
        assert_eq!(freed, vec![1, 2]);
        assert_eq!(sweeper.len(), 0);
    }

    #[test]
    fn tracking_again_cancels_pending_cleanup_without_forgetting_idle_windows() {
        let mut sweeper: Sweeper<u8, u8, u8> = Sweeper::default();
        sweeper.begin(10);
        sweeper.track(1, 1);
        sweeper.finish(10);
        sweeper.begin(20);
        assert_eq!(sweeper.sweep(20, &[10, 20], |_| true), vec![1]);
        sweeper.track(1, 1);
        sweeper.finish(20);
        sweeper.close(20, |_| true);
        sweeper.begin(10);
        assert!(sweeper.sweep(10, &[10], |_| false).is_empty());
        assert_eq!(sweeper.sweep(10, &[10], |_| true), vec![1]);
    }

    #[test]
    fn idle_windows_do_not_pin_new_images() {
        let mut sweeper: Sweeper<u32, Arc<u32>, u8> = Sweeper::default();
        let unused = |image: &Arc<u32>| Arc::strong_count(image) == 1;
        assert!(sweeper.begin(20));
        assert!(sweeper.sweep(20, &[10, 20], unused).is_empty());
        // The idle window first got this image during layout.
        sweeper.track(1, Arc::new(1));
        assert!(!sweeper.begin(20), "a second view shares the sweep");
        sweeper.finish(20);

        for id in 2..100 {
            let cover = Arc::new(id);
            let weak = Arc::downgrade(&cover);
            sweeper.track(id, cover);
            assert!(sweeper.begin(10));
            let freed = sweeper.sweep(10, &[10, 20], unused);
            assert_eq!(freed.len(), if id == 2 { 2 } else { 1 });
            drop(freed);
            assert!(weak.upgrade().is_none());
            assert_eq!(sweeper.len(), 1, "only the old scene can still need its image");
            sweeper.finish(10);
        }
        assert!(sweeper.begin(20));
        assert_eq!(sweeper.sweep(20, &[10, 20], unused), vec![Arc::new(1)]);
        assert_eq!(sweeper.len(), 0);
    }

    #[test]
    fn unused_images_are_freed_in_every_window_once() {
        // Images are numbers here; "unused" is decided by the test.
        let mut sweeper: Sweeper<u32, u32, u8> = Sweeper::default();
        sweeper.track(1, 1);
        sweeper.track(2, 2);
        sweeper.track(2, 2);
        assert_eq!(sweeper.len(), 2);
        let unused = |image: &u32| *image == 1;
        // Window 10 alone: image 1 is freed there and forgotten.
        assert_eq!(sweeper.sweep(10, &[10], unused), vec![1]);
        assert_eq!(sweeper.len(), 1);
        assert!(sweeper.sweep(10, &[10], unused).is_empty(), "nothing is freed twice");

        // Two windows: each frees the image once; it is forgotten after the second.
        sweeper.track(3, 3);
        assert!(sweeper.begin(20));
        sweeper.sweep(20, &[10, 20], |_| false);
        sweeper.finish(20);
        let unused = |image: &u32| *image == 3;
        assert_eq!(sweeper.sweep(10, &[10, 20], unused), vec![3]);
        assert_eq!(sweeper.len(), 2, "window 20 has not freed it yet");
        assert_eq!(sweeper.sweep(20, &[10, 20], |_| false), vec![3], "freed once in a window, it is done for");
        assert_eq!(sweeper.len(), 1);

        // A closed window is not waited for.
        sweeper.track(4, 4);
        assert!(sweeper.begin(20));
        sweeper.finish(20);
        assert_eq!(sweeper.sweep(10, &[10, 20], |image| *image == 4), vec![4]);
        assert_eq!(sweeper.len(), 2);
        assert!(sweeper.sweep(10, &[10], |_| false).is_empty());
        assert_eq!(sweeper.len(), 1, "only image 2, still in use, is left");
    }

    #[test]
    fn frames_are_bgra() {
        let image = render_image(1, 1, vec![10, 20, 30, 255]).expect("one pixel");
        assert_eq!(image.as_bytes(0), Some(&[30, 20, 10, 255][..]));
    }

    #[test]
    fn one_translucent_pixel_keeps_the_layers_behind_the_cover() {
        let mut pixels = flat(3, 5, [24, 126, 67, 255]);
        assert!(opaque_frame(&render_image(3, 5, pixels.clone()).unwrap()));
        *pixels.last_mut().unwrap() = 254;
        assert!(!opaque_frame(&render_image(3, 5, pixels).unwrap()));
    }

    #[test]
    fn backdrop_of_a_white_cover_stays_under_the_cap() {
        let ground = Rgb::hex(0x0e0c14);
        let pixels = backdrop_pixels(8, 8, &flat(8, 8, [255, 255, 255, 255]), ground).expect("valid");
        assert_eq!(pixels.len(), BACKDROP_SIZE * BACKDROP_SIZE);
        let brightest = pixels
            .iter()
            .map(|pixel| luminance(gpui::Rgba { r: pixel[0], g: pixel[1], b: pixel[2], a: 1.0 }))
            .fold(0.0_f32, f32::max);
        assert!(brightest <= BACKDROP_MAX_LUMINANCE + 1e-3, "{brightest}");
        assert!(brightest > BACKDROP_MAX_LUMINANCE * 0.9, "a white cover uses the whole range: {brightest}");
        // Light at the top centre, darker towards the bottom corners.
        let top = pixels[BACKDROP_SIZE / 2][0];
        let bottom = pixels[BACKDROP_SIZE * (BACKDROP_SIZE - 1)][0];
        assert!(top > bottom);
    }

    #[test]
    fn backdrop_of_a_black_cover_is_the_ground() {
        let ground = Rgb::hex(0x0e0c14);
        let pixels = backdrop_pixels(8, 8, &flat(8, 8, [0, 0, 0, 255]), ground).expect("valid");
        for pixel in pixels {
            assert!(pixel[0] <= 14.0 / 255.0 + 1e-4 && pixel[2] <= 20.0 / 255.0 + 1e-4);
        }
    }

    #[test]
    fn hero_fades_out_towards_the_bottom() {
        assert_eq!(hero_alpha(0.0), 1.0);
        assert_eq!(hero_alpha(0.52), 1.0);
        assert!((hero_alpha(0.76) - 0.5).abs() < 1e-5);
        assert!(hero_alpha(1.0).abs() < 1e-5);
        let image = hero(2, 101, &flat(2, 101, [200, 100, 50, 255])).expect("valid");
        let bytes = image.as_bytes(0).expect("one frame");
        assert_eq!(bytes[3], 255);
        assert_eq!(bytes[bytes.len() - 1], 0);
        assert_eq!(&bytes[..3], &[50, 100, 200], "colour is kept where the image is opaque");
    }

    #[test]
    fn hero_is_square() {
        // A tall cover keeps its top: the first row is red, the rest blue.
        let mut tall = flat(4, 8, [0, 0, 255, 255]);
        tall[..16].copy_from_slice(&flat(4, 1, [255, 0, 0, 255]));
        let image = hero(4, 8, &tall).expect("valid");
        assert_eq!((i32::from(image.size(0).width), i32::from(image.size(0).height)), (4, 4));
        assert_eq!(&image.as_bytes(0).expect("one frame")[..3], &[0, 0, 255], "BGRA red on top");
        // A wide cover keeps its middle.
        let wide = hero(9, 3, &flat(9, 3, [10, 20, 30, 255])).expect("valid");
        assert_eq!(i32::from(wide.size(0).width), 3);
    }

    #[test]
    fn hero_crops_and_fades_each_source_alpha_in_bgra_order() {
        for (width, height) in [(1, 1), (12, 9), (67, 117), (320, 320), (2051, 7)] {
            let mut input: Vec<_> = (0..width * height * 4).map(|i| (i * 13 + i / 57) as u8).collect();
            for pixel in input.as_chunks_mut::<4>().0.iter_mut().step_by(2) {
                pixel[3] = 255;
            }
            let image = hero(width, height, &input).unwrap();
            let (w, h, rgba) = bounded(width, height, Cow::Borrowed(&input)).unwrap();
            let side = w.min(h);
            let source = RgbaImage::from_raw(w, h, rgba.into_owned()).unwrap();
            let mut square = imageops::crop_imm(&source, (w - side) / 2, 0, side, side).to_image();
            for (_, y, pixel) in square.enumerate_pixels_mut() {
                let fade = hero_alpha(y as f32 / (side - 1).max(1) as f32);
                pixel[3] = (f32::from(pixel[3]) * fade).round() as u8;
                pixel.0.swap(0, 2);
            }
            assert_eq!(image.as_bytes(0).unwrap(), square.as_raw().as_slice());
        }
    }

    #[test]
    fn palette_matches_for_both_texture_formats() {
        for (width, height) in [(1, 1), (47, 59), (320, 320), (1024, 769)] {
            let mut pixels: Vec<_> = (0..width * height * 4).map(|i| (i * 37 + i / 123) as u8).collect();
            let expected = cover_colors(width, height, &pixels).unwrap();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            assert_eq!(cover_colors_bgra(width, height, &pixels), Some(expected));
        }
        assert!(cover_colors_bgra(2, 2, &[0; 15]).is_none());
    }

    #[test]
    fn downsample_averages_uneven_cells_and_ignores_alpha() {
        let pixels: Vec<_> = (0..15).flat_map(|i| [i * 2, 255 - i * 2, 51, i]).collect();
        let actual = downsample(5, 3, &pixels, 2).unwrap();
        let expected = [1., 6., 16., 21.].map(|r| [r / 255., (255. - r) / 255., 0.2]);
        assert_eq!(actual, expected);
    }

    #[test]
    fn downsample_preserves_white_at_and_above_the_column_limit() {
        for height in [257, 258] {
            let pixels = flat(2, height, [255; 4]);
            assert_eq!(downsample(2, height, &pixels, 1).unwrap(), [[1.0; 3]]);
        }
    }

    #[test]
    fn two_inks_survive_on_a_dark_sleeve() {
        let mut pixels = flat(48, 48, [27, 28, 29, 255]);
        for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().take(240).enumerate() {
            pixel.copy_from_slice(if i < 125 { &[80, 120, 180, 255] } else { &[122, 80, 55, 255] });
        }
        let colors = cover_colors(48, 48, &pixels).unwrap();
        assert!(colors.primary.b > colors.primary.r + 60, "{colors:?}");
        assert!(colors.secondary.r > colors.secondary.b + 40, "{colors:?}");
    }

    #[test]
    fn finds_the_colours_of_a_two_colour_cover() {
        // Two thirds red-orange, one third indigo.
        let mut pixels = Vec::new();
        for row in 0..30 {
            for _ in 0..30 {
                pixels.extend_from_slice(if row < 20 { &[236, 66, 36, 255] } else { &[86, 80, 190, 255] });
            }
        }
        let colors = cover_colors(30, 30, &pixels).expect("valid");
        assert!(colors.primary.r > 200 && colors.primary.b < 80, "{colors:?}");
        assert!(colors.secondary.b > 150 && colors.secondary.r < 120, "{colors:?}");
    }

    #[test]
    fn a_picture_on_a_black_frame_gives_its_colour() {
        // A loud red picture over 40% of the cover, on a black frame.
        let mut pixels = Vec::new();
        for row in 0..40 {
            for _ in 0..40 {
                pixels.extend_from_slice(if row < 16 { &[217, 65, 43, 255] } else { &[8, 8, 8, 255] });
            }
        }
        let colors = cover_colors(40, 40, &pixels).expect("valid");
        assert!(colors.primary.r > 150 && colors.primary.g < 100, "{colors:?}");
        assert!(colors.secondary.r < 40, "the frame is the other end: {colors:?}");
    }

    #[test]
    fn a_small_logo_does_not_colour_a_neutral_cover() {
        // A pale beige and black cover with a small red title: the panel stays a warm
        // neutral, not red.
        let mut pixels = Vec::new();
        for row in 0..40 {
            for column in 0..40 {
                let pixel: &[u8; 4] = if row < 3 && column < 16 {
                    &[200, 30, 30, 255]
                } else if row < 24 {
                    &[222, 212, 190, 255]
                } else {
                    &[20, 20, 20, 255]
                };
                pixels.extend_from_slice(pixel);
            }
        }
        let colors = cover_colors(40, 40, &pixels).expect("valid");
        for color in [colors.primary, colors.secondary] {
            assert!(color.chroma() < 0.2, "{colors:?}");
            assert!(!(color.r > 150 && color.g < 80), "no red: {colors:?}");
        }
    }

    #[test]
    fn a_small_second_colour_is_not_taken() {
        let mut pixels = flat(30, 30, [217, 65, 43, 255]);
        pixels[..4 * 20].copy_from_slice(&flat(20, 1, [40, 60, 200, 255]));
        let colors = cover_colors(30, 30, &pixels).expect("valid");
        assert_eq!(colors, CoverColors::single(colors.primary));
    }

    #[test]
    fn a_grey_cover_stays_grey() {
        let colors = cover_colors(10, 10, &flat(10, 10, [128, 128, 128, 255])).expect("valid");
        for color in [colors.primary, colors.secondary] {
            assert!(color.r.abs_diff(color.b) <= 2 && color.r.abs_diff(color.g) <= 2, "no hue made up: {colors:?}");
        }
        assert!((i32::from(colors.primary.g) - 128).abs() < 12, "{colors:?}");
    }

    #[test]
    fn a_white_cover_with_a_navy_block_gives_navy_and_a_neutral_white() {
        // Paper white above, a deep navy block below.
        let mut pixels = Vec::new();
        for row in 0..40 {
            for _ in 0..40 {
                pixels.extend_from_slice(if row < 24 { &[242, 239, 232, 255] } else { &[31, 47, 110, 255] });
            }
        }
        let colors = cover_colors(40, 40, &pixels).expect("valid");
        assert!(colors.primary.b > colors.primary.r + 40, "the navy leads: {colors:?}");
        // The white is taken as it is, no warmer...
        let white = colors.secondary;
        assert!(white.r.abs_diff(242) <= 3 && white.b.abs_diff(232) <= 3, "the white as it is: {colors:?}");
        // ...and the panel's end of it is a neutral grey, not beige or brown.
        let start = crate::tint::PanelColors::of(colors).start;
        assert!(start.r - start.b < 0.02, "{start:?}");
    }

    #[test]
    fn colours_survive_the_way_to_oklab_and_back() {
        for rgb in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.85, 0.25, 0.17], [0.2, 0.4, 0.8]] {
            let back = srgb(oklab(rgb));
            let byte = rgb.map(to_byte);
            assert!((i32::from(back.r) - i32::from(byte[0])).abs() <= 1, "{rgb:?} {back:?}");
            assert!((i32::from(back.g) - i32::from(byte[1])).abs() <= 1, "{rgb:?} {back:?}");
            assert!((i32::from(back.b) - i32::from(byte[2])).abs() <= 1, "{rgb:?} {back:?}");
        }
    }

    #[test]
    fn box_blur_keeps_a_flat_image_flat() {
        let mut pixels = vec![[0.25, 0.5, 0.75]; 16 * 16];
        box_blur(&mut pixels, 16, 3);
        for pixel in pixels {
            assert!((pixel[0] - 0.25).abs() < 1e-5 && (pixel[2] - 0.75).abs() < 1e-5);
        }
    }
}
