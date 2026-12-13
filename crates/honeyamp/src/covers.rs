//! Covers for the album grid, loaded as the grid scrolls.
//!
//! When the albums near the viewport change, the main window asks the app's
//! [`CoverProvider`] for the covers it does not have yet, nearest first. The provider
//! loads them in the background and hands each one back through the [`CoverSink`].
//! Covers far from the viewport are let go of again by the grid.
//!
//! The rules of [`honeyamp_ui::images::ImageStore`] apply: a cover's GPU texture lives
//! as long as someone other than the store holds its `Arc`. A provider that caches
//! should cache pixels or a bounded number of images, never every image it made.

use std::sync::Arc;

use gpui::{App, BorrowAppContext, Global, RenderImage, WeakEntity};
use honeyamp_ui::album_grid::AlbumKey;
use honeyamp_ui::tint::CoverColors;

use crate::main_window::MainWindow;

/// A cover ready for the grid.
#[derive(Clone)]
pub struct Cover {
    /// The image, at most [`honeyamp_ui::images::MAX_IMAGE_SIDE`] on a side; about
    /// 320 pixels is plenty for the grid.
    pub image: Arc<RenderImage>,
    /// The cover's colours, when they were measured while loading it
    /// ([`honeyamp_ui::images::cover_colors`]).
    pub colors: Option<CoverColors>,
}

/// Where loaded covers go: the main window that asked for them.
#[derive(Clone)]
pub struct CoverSink {
    window: WeakEntity<MainWindow>,
}

impl CoverSink {
    pub(crate) fn new(window: WeakEntity<MainWindow>) -> Self {
        Self { window }
    }

    /// Hands a cover to the grid. Call it from a task, not while the main window is
    /// being updated (not from inside [`CoverProvider::request`]). A window that has
    /// closed meanwhile is skipped.
    pub fn deliver(&self, album: AlbumKey, cover: Cover, cx: &mut App) {
        self.window.update(cx, |main, cx| main.set_cover(album, cover, cx)).ok();
    }

    pub(crate) fn deliver_artist_picture(&self, tile: AlbumKey, image: Arc<RenderImage>, cached: bool, cx: &mut App) {
        self.window.update(cx, |main, cx| main.set_artist_picture(tile, image, cached, cx)).ok();
    }
}

/// A cached queue thumbnail, with both its position and stable block identity.
pub struct QueueCover {
    /// Position in the displayed queue.
    pub index: usize,
    /// Queue block ID at that position.
    pub entry: u64,
    /// Decoded thumbnail shared with the grid and search.
    pub image: Arc<RenderImage>,
}

/// Loads covers for the grid and queue.
pub trait CoverProvider: 'static {
    /// Pin the selection strip and visible order rows until the next call.
    /// Return already decoded covers, including those shared with other views.
    fn visual_covers(&mut self, _albums: &[AlbumKey]) -> std::collections::HashMap<AlbumKey, Arc<RenderImage>> {
        Default::default()
    }

    /// Replace the range of queue blocks needing covers. Providers that
    /// supply all artwork inline leave it alone by returning `None`.
    fn queue_covers(
        &mut self,
        _range: std::ops::Range<usize>,
        _rows: Vec<(usize, usize, u64)>,
    ) -> Option<Vec<QueueCover>> {
        None
    }

    /// Loads already cached artist pictures for the visible tiles of a newly shown grid.
    fn initial_artist_pictures(&self, _tiles: &[AlbumKey]) -> Vec<(AlbumKey, Arc<RenderImage>)> {
        Vec::new()
    }

    /// The albums near the viewport whose covers the grid lacks, nearest first: load
    /// them and deliver each through `sink` when it is ready. Every call names all of
    /// them, so it replaces the wishes of the call before: covers asked for earlier
    /// and not named again need not be loaded first (or at all). Called while the main
    /// window is being updated: do the work in the background.
    fn request(&mut self, albums: Vec<AlbumKey>, sink: CoverSink, cx: &mut App);
}

/// The provider of an app without a library: loads nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCovers;

impl CoverProvider for NoCovers {
    fn request(&mut self, _: Vec<AlbumKey>, _: CoverSink, _: &mut App) {}
}

/// The app's cover provider.
struct CoverSlot(Box<dyn CoverProvider>);

impl Global for CoverSlot {}

/// Makes `provider` the app's cover provider.
pub(crate) fn install(provider: Box<dyn CoverProvider>, cx: &mut App) {
    cx.set_global(CoverSlot(provider));
}

/// Runs `f` with the app's cover provider, which must have been [installed](install).
pub(crate) fn with<R>(cx: &mut App, f: impl FnOnce(&mut dyn CoverProvider, &mut App) -> R) -> R {
    cx.update_global::<CoverSlot, _>(|slot, cx| f(slot.0.as_mut(), cx))
}
