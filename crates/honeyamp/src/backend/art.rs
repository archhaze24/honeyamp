//! Covers from the library's cover cache, made into images the views can draw.
//!
//! Everything here is slow and runs off the main thread: on the cover pool's workers
//! or on the background executor.

use std::sync::Arc;

use gpui::RenderImage;
use honeyamp_core::library::covers::{CoverCache, CoverImage, CoverSource, LoadedCover, PixelFormat, Variant};
use honeyamp_core::library::{CoverKey, Rgb as LibraryRgb};
use honeyamp_ui::images;
use honeyamp_ui::tint::{CoverColors, Palette, Rgb};

/// A small cover ready for the main thread.
#[derive(Clone)]
pub(crate) struct Thumbnail {
    pub key: CoverKey,
    pub image: Arc<RenderImage>,
    /// The library's dominant colour of the cover, which the library keeps.
    pub colour: Option<LibraryRgb>,
    /// The colours the interface takes from the cover itself
    /// ([`images::cover_colors`]): the tiles, the open album's panel, the tint.
    pub colors: Option<CoverColors>,
}

impl Thumbnail {
    pub(crate) fn new(key: CoverKey, loaded: LoadedCover) -> Option<Self> {
        let colors = colors_of_image(&loaded.image);
        Self::with_colors(key, loaded, colors)
    }

    pub(super) fn with_colors(key: CoverKey, loaded: LoadedCover, colors: Option<CoverColors>) -> Option<Self> {
        Some(Self { key, image: render(loaded.image)?, colour: loaded.colour, colors })
    }
}

/// The colours of a cover as the interface uses them, measured from its pixels.
pub(crate) fn colors_of_image(image: &CoverImage) -> Option<CoverColors> {
    match image.format {
        PixelFormat::Rgba8 => images::cover_colors(image.width, image.height, &image.pixels),
        PixelFormat::Bgra8 => images::cover_colors_bgra(image.width, image.height, &image.pixels),
    }
}

/// A saved playlist image, decoded at the size needed by this surface.
pub(crate) fn playlist_image(bytes: &[u8], side: u32) -> Option<Arc<RenderImage>> {
    let (width, height, rgba) = honeyamp_core::store::decode_playlist_cover(bytes, side)?;
    images::render_image(width, height, rgba)
}

/// The images of the playing album: the player bar's cover, the left panel's hero and
/// the window's ground.
#[derive(Clone)]
pub(crate) struct Art {
    pub cover: Option<Arc<RenderImage>>,
    pub hero: Option<Arc<RenderImage>>,
    pub backdrop: Option<Arc<RenderImage>>,
    /// The colours measured from the cover ([`images::cover_colors`]).
    pub colors: Option<CoverColors>,
}

/// Wraps a decoded cover image for GPUI.
pub(crate) fn render(image: CoverImage) -> Option<Arc<RenderImage>> {
    images::render_image(image.width, image.height, image.pixels)
}

/// The colours of the UI crate for a library colour.
pub(crate) fn colors_of(colour: LibraryRgb) -> CoverColors {
    CoverColors::single(Rgb::new(colour.r, colour.g, colour.b))
}

/// Loads the large cover of an album from the cache (making it if needed) and the
/// images made from it. `colors` tint the ground under the backdrop when the cover's
/// own colour is not known.
pub(crate) fn load(cache: &CoverCache, source: &CoverSource, colors: CoverColors) -> Option<Art> {
    let loaded = cache.load(source, Variant::Large).ok()?;
    let measured = colors_of_image(&loaded.image);
    let CoverImage { width, height, pixels, .. } = loaded.image;
    let colors = measured.or(loaded.colour.map(colors_of)).unwrap_or(colors);

    Some(Art {
        hero: images::hero(width, height, &pixels),
        backdrop: backdrop(width, height, &pixels, colors),
        cover: images::render_image(width, height, pixels),
        colors: Some(colors),
    })
}

pub(super) fn backdrop(width: u32, height: u32, pixels: &[u8], colors: CoverColors) -> Option<Arc<RenderImage>> {
    let ground = Palette::tinted(colors).ground;
    let channel = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    let ground = Rgb::new(channel(ground.r), channel(ground.g), channel(ground.b));
    images::backdrop(width, height, pixels, ground)
}
