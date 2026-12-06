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

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::Hash,
    sync::Arc,
};

use gpui::{App, Global, ImageId, RenderImage, Window, WindowId};
use image::{Frame, RgbaImage, imageops};

use crate::tint::{BACKDROP_MAX_LUMINANCE, CoverColors, Rgb, luminance, warmth_for_chroma};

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
fn bounded(width: u32, height: u32, rgba: Vec<u8>) -> Option<(u32, u32, Vec<u8>)> {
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
    let source = RgbaImage::from_raw(width, height, rgba)?;
    let scaled = imageops::resize(&source, new_width, new_height, imageops::FilterType::Triangle);
    Some((new_width, new_height, scaled.into_raw()))
}

/// Wraps straight RGBA pixels into an image GPUI can draw, scaled down to at most
/// [`MAX_IMAGE_SIDE`]. Returns `None` if the buffer does not hold `width * height`
/// pixels.
pub fn render_image(width: u32, height: u32, rgba: Vec<u8>) -> Option<Arc<RenderImage>> {
    let (width, height, mut rgba) = bounded(width, height, rgba)?;
    // GPUI wants BGRA.
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(width, height, rgba)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

/// Frees the GPU textures of images that nothing shows any more.
///
/// The rule is simple: a texture lives as long as someone other than the store
/// holds the image's `Arc`. The components of this crate register every image they
/// are given; when they let go of one (a cover is replaced or released, a track
/// changes) and nobody else holds it either, its texture is freed the next time a
/// window of the application is drawn. Nothing else in the application calls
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

impl ImageStore {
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
    pub fn sweep(window: &mut Window, cx: &App) {
        let Some(store) = cx.try_global::<ImageStore>() else { return };
        let live: Vec<WindowId> = cx.windows().iter().map(|handle| handle.window_id()).collect();
        let current = window.window_handle().window_id();
        let unused = store.sweeper.borrow_mut().sweep(current, &live, |image| Arc::strong_count(image) == 1);
        for image in unused {
            let _ = window.drop_image(image);
        }
    }

    /// Number of images registered, freed or not yet.
    pub fn len(cx: &App) -> usize {
        cx.try_global::<ImageStore>().map_or(0, |store| store.sweeper.borrow().len())
    }

    /// Whether no image is registered.
    pub fn is_empty(cx: &App) -> bool {
        Self::len(cx) == 0
    }
}

/// The bookkeeping of [`ImageStore`], independent of GPUI so that it can be tested:
/// images under a key, and the windows each unused image has been freed in.
struct Sweeper<K, I, W> {
    images: HashMap<K, (I, HashSet<W>)>,
    /// Windows that have swept at least once: an unused image is forgotten when all
    /// of those that are still open have freed it.
    windows: HashSet<W>,
}

impl<K, I, W> Default for Sweeper<K, I, W> {
    fn default() -> Self {
        Self { images: HashMap::new(), windows: HashSet::new() }
    }
}

impl<K: Hash + Eq, I: Clone, W: Hash + Eq + Copy> Sweeper<K, I, W> {
    fn track(&mut self, key: K, image: I) {
        self.images.entry(key).or_insert_with(|| (image, HashSet::new()));
    }

    fn len(&self) -> usize {
        self.images.len()
    }

    /// The images `window` has to free now. `unused` tells whether an image is held
    /// by nobody but the store; such an image can never be used again.
    fn sweep(&mut self, window: W, live: &[W], unused: impl Fn(&I) -> bool) -> Vec<I> {
        self.windows.insert(window);
        self.windows.retain(|known| *known == window || live.contains(known));
        let mut free = Vec::new();
        for (image, freed_in) in self.images.values_mut() {
            if (!freed_in.is_empty() || unused(image)) && freed_in.insert(window) {
                free.push(image.clone());
            }
        }
        let windows = &self.windows;
        self.images.retain(|_, (_, freed_in)| freed_in.is_empty() || !windows.iter().all(|w| freed_in.contains(w)));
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
    // A grey cover gets the warmth of honey rather than a dead grey glow.
    let chroma =
        pixels.iter().map(|[r, g, b]| r.max(*g).max(*b) - r.min(*g).min(*b)).sum::<f32>() / pixels.len().max(1) as f32;
    let warmth = warmth_for_chroma(chroma);
    if warmth > 0.0 {
        for pixel in &mut pixels {
            pixel[0] = (pixel[0] * (1.0 + 0.24 * warmth)).min(1.0);
            pixel[1] = (pixel[1] * (1.0 + 0.05 * warmth)).min(1.0);
            pixel[2] *= 1.0 - 0.26 * warmth;
        }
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
    if rgba_len(width, height)? != rgba.len() {
        return None;
    }
    let (width, height, pixels) = bounded(width, height, rgba.to_vec())?;
    let (width, height, mut pixels) = if width == height {
        (width, height, pixels)
    } else {
        let side = width.min(height);
        let source = RgbaImage::from_raw(width, height, pixels)?;
        let square = imageops::crop_imm(&source, (width - side) / 2, 0, side, side).to_image();
        (side, side, square.into_raw())
    };
    let last_row = (height - 1).max(1) as f32;
    for (row, line) in pixels.chunks_exact_mut(width as usize * 4).enumerate() {
        let alpha = hero_alpha(row as f32 / last_row);
        for pixel in line.as_chunks_mut::<4>().0 {
            pixel[3] = (f32::from(pixel[3]) * alpha).round() as u8;
        }
    }
    render_image(width, height, pixels)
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

/// The two main colours of a cover.
///
/// The first is the most present hue, weighted by how colourful its pixels are: the
/// loud colour the eye goes to. The second is the hue that covers the most area
/// among those at least a quarter turn away, however muted: the ground the loud
/// colour sits on. A cover without colour yields its average grey.
pub fn cover_colors(width: u32, height: u32, rgba: &[u8]) -> Option<CoverColors> {
    const BINS: usize = 12;
    /// Pixels greyer than this have no hue worth counting.
    const MIN_CHROMA: f32 = 0.05;
    /// The second colour must cover at least this share of the cover.
    const MIN_AREA: f32 = 0.08;

    /// The pixels of one stretch of the colour wheel.
    #[derive(Clone, Copy, Default)]
    struct Bin {
        /// Sum of the pixels, each weighted by its chroma, and the sum of the weights.
        vivid: ([f32; 3], f32),
        /// Plain sum of the pixels and their number.
        area: ([f32; 3], f32),
    }
    let mean = |(sum, weight): ([f32; 3], f32)| {
        Rgb::new(to_byte(sum[0] / weight), to_byte(sum[1] / weight), to_byte(sum[2] / weight))
    };

    let pixels = downsample(width, height, rgba, COLOR_SAMPLES)?;
    let mut bins = [Bin::default(); BINS];
    let mut average = [0.0_f32; 3];
    for pixel in &pixels {
        for channel in 0..3 {
            average[channel] += pixel[channel] / pixels.len() as f32;
        }
        let color = Rgb::new(to_byte(pixel[0]), to_byte(pixel[1]), to_byte(pixel[2]));
        let chroma = color.chroma();
        if chroma < MIN_CHROMA {
            continue;
        }
        let (hue, _, _) = color.hsl();
        let bin = &mut bins[((hue / 360.0 * BINS as f32) as usize).min(BINS - 1)];
        for channel in 0..3 {
            bin.vivid.0[channel] += pixel[channel] * chroma;
            bin.area.0[channel] += pixel[channel];
        }
        bin.vivid.1 += chroma;
        bin.area.1 += 1.0;
    }

    let coloured: f32 = bins.iter().map(|bin| bin.area.1).sum();
    let first =
        (0..BINS).max_by(|a, b| bins[*a].vivid.1.total_cmp(&bins[*b].vivid.1)).filter(|bin| bins[*bin].vivid.1 > 0.0);
    let Some(first) = first.filter(|_| coloured >= 0.02 * pixels.len() as f32) else {
        return Some(CoverColors::single(Rgb::new(to_byte(average[0]), to_byte(average[1]), to_byte(average[2]))));
    };
    let primary = mean(bins[first].vivid);
    // A second colour has to be a different colour: a quarter turn away or more.
    let apart = |bin: &usize| {
        let distance = first.abs_diff(*bin);
        distance.min(BINS - distance) >= 3
    };
    let second = (0..BINS)
        .filter(apart)
        .max_by(|a, b| bins[*a].area.1.total_cmp(&bins[*b].area.1))
        .filter(|bin| bins[*bin].area.1 >= MIN_AREA * pixels.len() as f32);
    Some(match second {
        Some(second) => CoverColors { primary, secondary: mean(bins[second].area) },
        None => CoverColors::single(primary),
    })
}

/// Averages an image down to `side` x `side` pixels of RGB in `0..=1`.
fn downsample(width: u32, height: u32, rgba: &[u8], side: usize) -> Option<Vec<[f32; 3]>> {
    if rgba_len(width, height)? != rgba.len() {
        return None;
    }
    let (width, height) = (width as usize, height as usize);
    let mut out = Vec::with_capacity(side * side);
    for row in 0..side {
        let top = row * height / side;
        let bottom = ((row + 1) * height / side).max(top + 1).min(height);
        for column in 0..side {
            let left = column * width / side;
            let right = ((column + 1) * width / side).max(left + 1).min(width);
            let mut sum = [0.0_f32; 3];
            for y in top..bottom {
                for pixel in rgba[(y * width + left) * 4..(y * width + right) * 4].as_chunks::<4>().0 {
                    for channel in 0..3 {
                        sum[channel] += f32::from(pixel[channel]);
                    }
                }
            }
            let count = ((bottom - top) * (right - left)) as f32 * 255.0;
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
        sweeper.sweep(20, &[10, 20], |_| false);
        let unused = |image: &u32| *image == 3;
        assert_eq!(sweeper.sweep(10, &[10, 20], unused), vec![3]);
        assert_eq!(sweeper.len(), 2, "window 20 has not freed it yet");
        assert_eq!(sweeper.sweep(20, &[10, 20], |_| false), vec![3], "freed once in a window, it is done for");
        assert_eq!(sweeper.len(), 1);

        // A closed window is not waited for.
        sweeper.track(4, 4);
        assert_eq!(sweeper.sweep(10, &[10], |image| *image == 4), vec![4]);
        assert_eq!(sweeper.len(), 1, "only image 2, still in use, is left");
    }

    #[test]
    fn frames_are_bgra() {
        let image = render_image(1, 1, vec![10, 20, 30, 255]).expect("one pixel");
        assert_eq!(image.as_bytes(0), Some(&[30, 20, 10, 255][..]));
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
    fn a_muted_ground_is_the_second_colour() {
        // A loud red shape on a large, dull indigo ground, with a thin pink fringe.
        let mut pixels = Vec::new();
        for row in 0..40 {
            for column in 0..40 {
                let pixel: &[u8; 4] = if row < 14 {
                    &[217, 65, 43, 255]
                } else if row == 14 && column < 20 {
                    &[200, 72, 110, 255]
                } else {
                    &[74, 68, 103, 255]
                };
                pixels.extend_from_slice(pixel);
            }
        }
        let colors = cover_colors(40, 40, &pixels).expect("valid");
        assert!(colors.primary.r > 200, "{colors:?}");
        assert!(colors.secondary.b > colors.secondary.r && colors.secondary.b > colors.secondary.g, "{colors:?}");
    }

    #[test]
    fn a_small_second_colour_is_not_taken() {
        let mut pixels = flat(30, 30, [217, 65, 43, 255]);
        pixels[..4 * 20].copy_from_slice(&flat(20, 1, [40, 60, 200, 255]));
        let colors = cover_colors(30, 30, &pixels).expect("valid");
        assert_eq!(colors, CoverColors::single(colors.primary));
    }

    #[test]
    fn a_grey_cover_has_grey_colours() {
        let colors = cover_colors(10, 10, &flat(10, 10, [128, 128, 128, 255])).expect("valid");
        assert_eq!(colors.primary, Rgb::new(128, 128, 128));
        assert!(colors.primary.chroma() < 0.01);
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
