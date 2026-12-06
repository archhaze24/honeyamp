//! What the player shows in the main window: the methods it calls to push its state
//! into the views. Each takes plain data; none does work beyond handing it on, so
//! [`MainWindow::set_position`] may be called on every frame.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{Context, RenderImage, SharedString, Window};
use honeyamp_ui::album_grid::{AlbumKey, GridAlbum};
use honeyamp_ui::images::ImageStore;
use honeyamp_ui::lyrics::LyricLine;
use honeyamp_ui::player_bar::{PlayerTrack, SPECTRUM_BARS};
use honeyamp_ui::queue::QueueAlbum;
use honeyamp_ui::theme::Theme;
use honeyamp_ui::tint::CoverColors;

use super::MainWindow;
use super::views::Shown;
use crate::covers::Cover;

/// What the player has for one frame of the window while it plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameFeed {
    /// The playback position in seconds, if it is known for the shown track.
    pub position: Option<f32>,
    /// The levels of the spectrum, low frequencies first, when they were asked for.
    pub spectrum: Option<[f32; SPECTRUM_BARS]>,
}

/// Gives the window a [`FrameFeed`] on every frame. It is told whether the spectrum is
/// on screen: only then are levels wanted, and worth computing.
pub type Feeder = Rc<dyn Fn(bool) -> FrameFeed>;

/// The track that plays, as the window shows it.
#[derive(Clone)]
pub struct NowPlaying {
    /// The album in the grid.
    pub album: AlbumKey,
    /// The track, an index into the tracks of the album's
    /// [`AlbumDetails`](honeyamp_ui::album_grid::AlbumDetails).
    pub track: usize,
    /// The track title.
    pub title: SharedString,
    /// The track artist.
    pub artist: SharedString,
    /// The album title.
    pub album_title: SharedString,
    /// The line under the artist in the left panel, such as `Album · 1990`.
    pub album_line: SharedString,
    /// The codec, such as `Opus`.
    pub codec: SharedString,
    /// Sample rate and bitrate, such as `48 kHz · 156 kbps`.
    pub detail: SharedString,
    /// The duration in seconds; zero when unknown.
    pub duration: f32,
    /// The cover's colours: they tint the window.
    pub colors: CoverColors,
    /// The small cover of the player bar.
    pub cover: Option<Arc<RenderImage>>,
    /// The cover of the left panel, made with [`honeyamp_ui::images::hero`].
    pub hero: Option<Arc<RenderImage>>,
    /// The ground of the window, made with [`honeyamp_ui::images::backdrop`].
    pub backdrop: Option<Arc<RenderImage>>,
}

impl MainWindow {
    /// Shows the albums of the current view in the grid, in order. Whatever belongs
    /// to albums that stay (selection, open album, covers) stays with them.
    pub fn set_albums(&mut self, albums: Vec<GridAlbum>, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| grid.set_albums(albums, cx));
        // The message of an empty library comes and goes with the albums.
        self.center.update(cx, |_, cx| cx.notify());
    }

    /// Gives an album of the grid its cover, and its measured colours if they came
    /// with it. Usually called by a [`CoverSink`](crate::covers::CoverSink).
    pub fn set_cover(&mut self, album: AlbumKey, cover: Cover, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            if let Some(colors) = cover.colors {
                grid.set_colors(album, colors, cx);
            }
            grid.set_cover(album, cover.image, cx);
        });
    }

    /// Gives albums of the grid the colours of their covers, shown until the covers
    /// themselves arrive.
    pub fn set_album_colors(&mut self, colors: Vec<(AlbumKey, CoverColors)>, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            for (album, colors) in colors {
                grid.set_colors(album, colors, cx);
            }
        });
    }

    /// Gives the queue entry with this id its small cover.
    pub fn set_queue_cover(&mut self, entry: u64, cover: Arc<RenderImage>, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.set_cover(entry, cover, cx));
    }

    /// Changes only the text at the right of the queue's heading, such as `59:19 left`:
    /// cheap enough to follow the position.
    pub fn set_queue_remaining(&mut self, remaining: impl Into<SharedString>, cx: &mut Context<Self>) {
        let remaining = remaining.into();
        self.queue.update(cx, |queue, cx| queue.set_remaining(remaining, cx));
    }

    /// Shows the queue: its albums in order, the playing track as `(entry id, track)`,
    /// and the text at the right of its heading, such as `59:19 left`.
    pub fn set_queue(
        &mut self,
        albums: Vec<QueueAlbum>,
        playing: Option<(u64, usize)>,
        remaining: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let remaining = remaining.into();
        self.queue.update(cx, |queue, cx| {
            queue.set_albums(albums, cx);
            queue.set_playing(playing, cx);
            queue.set_remaining(remaining, cx);
        });
    }

    /// Shows the track that plays, or that nothing does: the player bar, the left
    /// panel, the playing marks of the grid, the tint and the ground of the window.
    /// The waveform is cleared until [`MainWindow::set_peaks`].
    pub fn set_now_playing(&mut self, now: Option<NowPlaying>, cx: &mut Context<Self>) {
        let previous = self.playing_album;
        self.playing_album = now.as_ref().map(|now| now.album);
        let track = now.as_ref().map(|now| PlayerTrack {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album_title.clone(),
            cover: now.cover.clone(),
            colors: now.colors,
            codec: now.codec.clone(),
            detail: now.detail.clone(),
            duration: now.duration,
        });
        self.player_bar.update(cx, |bar, cx| bar.set_track(track, cx));
        let shown = now.as_ref().map(|now| Shown {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album_line.clone(),
            format: format!("{} {}", now.codec, now.detail).trim().to_string().into(),
            colors: now.colors,
            hero: now.hero.clone(),
        });
        self.now_playing.update(cx, |view, cx| view.set_shown(shown, cx));
        self.grid.update(cx, |grid, cx| {
            if let Some(previous) = previous.filter(|previous| Some(*previous) != self.playing_album) {
                grid.set_playing_track(previous, None, cx);
            }
            grid.set_playing(self.playing_album, cx);
            if let Some(now) = &now {
                grid.set_playing_track(now.album, Some(now.track), cx);
            }
        });
        let backdrop = now.as_ref().and_then(|now| now.backdrop.clone());
        ImageStore::track_option(cx, backdrop.as_ref());
        self.shell.update(cx, |shell, cx| shell.set_backdrop(backdrop, cx));
        Theme::set_tint(cx, now.as_ref().map(|now| now.colors));
    }

    /// Marks the browse view with this name as the current one in the tabs. A name no
    /// view of the config has changes nothing.
    pub fn show_view(&mut self, name: &str, cx: &mut Context<Self>) {
        let wanted = name.to_lowercase();
        let index = crate::app::state(cx).config.views.iter().position(|view| view.name.to_lowercase() == wanted);
        if let Some(index) = index {
            self.title.update(cx, |title, cx| title.set_current(index, cx));
        }
    }

    /// Shows the play symbol (`false`) or the pause symbol.
    pub fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_playing(playing, cx));
    }

    /// Follows the playback position, in seconds. Cheap enough for every frame: the
    /// views repaint only when the shown second, the lit edge of the waveform or the
    /// lyric line changes.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_position(position, cx));
        self.lyrics.update(cx, |lyrics, cx| lyrics.set_position(position, cx));
    }

    /// Feeds the window from `feeder` on every frame (the position, and the spectrum
    /// while it is on screen), or stops with `None`. Give it one while music plays and
    /// take it away when it stops: a window without a feeder draws no frames for it.
    /// Frames come only while the window is on screen.
    pub fn set_feeder(&mut self, feeder: Option<Feeder>, cx: &mut Context<Self>) {
        let stopped = feeder.is_none() && self.feeder.is_some();
        self.feeder = feeder;
        if stopped {
            // The spectrum settles instead of freezing mid-beat.
            self.set_spectrum(&[0.0; SPECTRUM_BARS], cx);
        }
        // The next render starts the frames.
        cx.notify();
    }

    /// Asks for the next frame's feed, if there is a feeder and no frame is asked for
    /// yet.
    pub(super) fn schedule_feed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.feeding || self.feeder.is_none() {
            return;
        }
        self.feeding = true;
        let this = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            this.update(cx, |this, cx| this.feed_frame(window, cx)).ok();
        });
    }

    fn feed_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.feeding = false;
        let Some(feeder) = self.feeder.clone() else { return };
        let feed = feeder(self.spectrum_visible(cx));
        if let Some(position) = feed.position {
            self.set_position(position, cx);
        }
        if let Some(levels) = feed.spectrum {
            self.set_spectrum(&levels, cx);
        }
        self.schedule_feed(window, cx);
    }

    /// Shows the volume, from 0 to 1.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_volume(volume, cx));
    }

    /// Shows the waveform of the playing track: peaks from 0 to 1, any number of them.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_peaks(peaks, cx));
    }

    /// Whether the spectrum is on screen; while it is not, there is no need to
    /// analyse audio for [`MainWindow::set_spectrum`].
    pub fn spectrum_visible(&self, cx: &gpui::App) -> bool {
        self.player_bar.read(cx).spectrum_visible()
    }

    /// Feeds the spectrum: one level per bar from 0 to 1, low frequencies first
    /// ([`honeyamp_ui::player_bar::SPECTRUM_BARS`] of them).
    pub fn set_spectrum(&mut self, levels: &[f32], cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_spectrum(levels, cx));
    }

    /// Shows the synced lyrics of the playing track, ordered by time, at `position`
    /// seconds; the current line follows [`MainWindow::set_position`]. No lines hide
    /// the lyrics.
    pub fn set_lyrics(&mut self, lines: Vec<LyricLine>, position: f32, cx: &mut Context<Self>) {
        self.lyrics.update(cx, |lyrics, cx| lyrics.set_lines(lines, position, cx));
        // The left panel shows the lyrics only when there are some.
        self.now_playing.update(cx, |_, cx| cx.notify());
    }
}
