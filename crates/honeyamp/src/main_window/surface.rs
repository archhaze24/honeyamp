//! What the player shows in the main window: the methods it calls to push its state
//! into the views. Each takes plain data; none does work beyond handing it on, so
//! [`MainWindow::set_position`] may be called many times a second.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, RenderImage, SharedString};
use honeyamp_core::command::LyricsVisual as CoreVisual;
use honeyamp_core::player::UiSettings;
use honeyamp_ui::album_grid::{AlbumKey, CoverChange, GridAlbum, GridMetrics, MetaPart};
use honeyamp_ui::images::ImageStore;
use honeyamp_ui::lyrics::{LyricLine, LyricsNote, LyricsView, has_words};
use honeyamp_ui::lyrics_screen::{LyricsScreen, ScreenTrack, UpNextTrack};
use honeyamp_ui::lyrics_visual::LyricsVisual;
use honeyamp_ui::now_playing::WebLink;
use honeyamp_ui::player_bar::{PlayerBar, PlayerTrack, TransportAvailability};
use honeyamp_ui::queue::QueueAlbum;
use honeyamp_ui::shell::ShellSide;
use honeyamp_ui::theme::Theme;
use honeyamp_ui::tint::CoverColors;

use super::MainWindow;
use super::views::{NowPlayingView, Shown};
use crate::covers::{self, Cover};
use crate::platform::panel_swipe::SwipeSurface;

/// The cover size the grid aims for at 100 % zoom, and the smallest and largest it
/// takes at any zoom.
const COVER_AT_100: f32 = 150.0;
const COVER_RANGE: (f32, f32) = (75.0, 300.0);

/// The cover size the grid aims for at a zoom level in percent.
fn zoomed_cover(zoom: u16) -> f32 {
    (COVER_AT_100 * f32::from(zoom) / 100.0).clamp(COVER_RANGE.0, COVER_RANGE.1)
}

/// The cached pictures of the artists among `tiles`, decoded before the first frame of a
/// grid that shows them.
fn initial_artist_pictures(tiles: &[AlbumKey], cx: &mut App) -> Vec<(AlbumKey, Arc<RenderImage>)> {
    if tiles.is_empty() {
        return Vec::new();
    }
    let _work = honeyamp_ui::debug::ui_work(cx, "grid: initial artist pictures");
    covers::with(cx, |provider, _| provider.initial_artist_pictures(tiles))
}

/// How long the lyrics of a track that is already shown may take to come back when
/// they go away: the player rereads them after the library changed, which takes some
/// tens of milliseconds (about 25 for 12 thousand tracks, 200 for 100 thousand).
const LYRICS_BACK_WITHIN: Duration = Duration::from_millis(250);

/// The track that plays, as the window shows it.
#[derive(Clone)]
pub struct NowPlaying {
    /// Whether to wait for a seek to succeed before moving the playhead.
    pub seek_mode: honeyamp_ui::waveform::SeekMode,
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
    /// Keep the previous tint until the stream's cover has been measured.
    pub pending_palette: bool,
    /// The small cover of the player bar.
    pub cover: Option<Arc<RenderImage>>,
    /// The cover of the left panel, made with [`honeyamp_ui::images::hero`].
    pub hero: Option<Arc<RenderImage>>,
    /// The ground of the window, made with [`honeyamp_ui::images::backdrop`].
    pub backdrop: Option<Arc<RenderImage>>,
    /// Whether the track has no loudness tags and plays as it is.
    pub no_gain: bool,
    /// Whether the service marks the track as explicit.
    pub explicit: bool,
    /// The tile of the playing album's group in the current view, when the view shows
    /// groups.
    pub group: Option<AlbumKey>,
    /// The artists as text and links (`Artist feat. Guest`, each name a link), for
    /// the left panel and the player bar.
    pub artists: Vec<MetaPart>,
    /// The album and its year as text and links.
    pub album_parts: Vec<MetaPart>,
    /// The tags the config's `[[links]]` fill their addresses with.
    pub tags: LinkTags,
}

/// The tags of the playing track that the config's `[[links]]` may name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkTags {
    /// The track artist.
    pub artist: String,
    /// The album artist.
    pub album_artist: String,
    /// The album title.
    pub album: String,
    /// The track title.
    pub title: String,
    /// The album's year.
    pub year: Option<u16>,
    /// The first genre.
    pub genre: Option<String>,
}

impl LinkTags {
    /// The links of the config whose tags the track has, with their addresses filled
    /// in; a link that names a tag the track lacks is left out.
    pub fn links(&self, templates: &[honeyamp_core::config::LinkTemplate]) -> Vec<honeyamp_ui::now_playing::WebLink> {
        use honeyamp_core::config::Tag;
        let year = self.year.map(|year| year.to_string());
        templates
            .iter()
            .filter_map(|link| {
                let url = link.url.expand(|tag| match tag {
                    Tag::Artist => Some(self.artist.as_str()),
                    Tag::AlbumArtist => Some(self.album_artist.as_str()),
                    Tag::Album => Some(self.album.as_str()),
                    Tag::Title => Some(self.title.as_str()),
                    Tag::Year => year.as_deref(),
                    Tag::Genre => self.genre.as_deref(),
                })?;
                Some(honeyamp_ui::now_playing::WebLink { label: link.label.clone().into(), url: url.into() })
            })
            .collect()
    }
}

/// The tiles of the current view as the grid shows them: all of them, or those that
/// match the live filter.
#[derive(Clone, Debug, Default)]
pub struct Filtered {
    /// The name of the view the tiles are of; empty when they are of none. The grid
    /// keeps a cursor, a scroll and covers for each view.
    pub view: String,
    /// The arrangement the tiles and their covers come from.
    pub generation: u64,
    /// The filter text these tiles answer; empty for the whole view.
    pub text: String,
    /// The tiles in order: albums, or groups of albums.
    pub tiles: Vec<GridAlbum>,
    /// Whether the tiles are groups (artists, years, genres) rather than albums.
    pub groups: bool,
    /// The entries of the letter index, each with the place of its first tile.
    pub letters: Vec<(SharedString, usize)>,
    /// How many tiles match the filter; `None` when nothing filters.
    pub count: Option<usize>,
    /// The spelling the filter corrected the text to, if it did.
    pub correction: Option<String>,
}

impl MainWindow {
    pub(crate) fn refresh_language(&mut self, cx: &mut Context<Self>) {
        self.refresh_source(cx);
        self.refresh_lyrics_note(cx);
        self.filter.update(cx, |input, cx| input.set_placeholder(self.source.filter_hint(), cx));
        if let Some(search) = &self.search {
            search.update(cx, |popup, cx| popup.refresh_language(cx));
        }
        if self.command_open {
            let text = self.command.read(cx).text().to_string();
            self.palette.refresh(&text, cx);
            self.show_palette(cx);
        }
        self.context_menu = None;
    }

    /// The query changed but the same tiles remain in the same order.
    pub(crate) fn refine_filter(&mut self, text: &str, correction: Option<String>, cx: &mut Context<Self>) {
        if text != self.filter_shown {
            text.clone_into(&mut self.filter_shown);
            self.grid.update(cx, |grid, cx| {
                grid.commit_visual_range(cx);
                grid.jump_to_first(cx);
            });
        }
        let count = Some(self.grid.read(cx).len());
        self.finish_filter(count, correction, cx);
    }

    /// Shows albums in the grid, in order, without a filter or a letter index.
    pub fn set_albums(&mut self, albums: Vec<GridAlbum>, cx: &mut Context<Self>) {
        self.set_filtered(Filtered { tiles: albums, ..Filtered::default() }, cx);
    }

    /// Shows the tiles of the current view, filtered or not. Whatever belongs to tiles
    /// that stay (selection, open panel, covers) stays with them; tiles of a new filter
    /// text are shown from the top.
    pub fn set_filtered(&mut self, filtered: Filtered, cx: &mut Context<Self>) {
        let new_text = filtered.text != self.filter_shown;
        self.filter_shown = filtered.text.clone();
        let switching = !self.tiles_view.is_empty()
            && !filtered.view.is_empty()
            && !filtered.view.eq_ignore_ascii_case(&self.tiles_view);
        self.tiles_view.clone_from(&filtered.view);
        self.filtered = filtered.count.is_some();
        if crate::app::state(cx).config.playlist_tab() == Some(filtered.view.as_str()) {
            self.playlists.filter = filtered.text;
            self.filter_playlists(cx);
            self.arrive(cx);
            return;
        }
        self.view_groups = filtered.groups;
        let jump = new_text && self.filtered;
        self.grid.update(cx, |grid, cx| {
            if switching || new_text {
                grid.commit_visual_range(cx);
            }
            grid.set_group_tiles(filtered.groups);
            grid.set_view_albums(&filtered.view, filtered.tiles, filtered.generation, self.filtered, cx);
            if filtered.groups {
                grid.set_initial_covers(initial_artist_pictures);
            }
            if jump {
                grid.jump_to_first(cx);
            }
        });
        let letters = filtered.letters;
        // The message of an empty library comes and goes with the albums.
        self.center.update(cx, |center, cx| {
            if switching {
                center.view_changed(cx);
            }
            center.filtered = self.filtered;
            center.loaded = !filtered.view.is_empty();
            center.set_letters(letters, cx);
            cx.notify();
        });
        self.finish_filter(filtered.count, filtered.correction, cx);
    }

    fn finish_filter(&mut self, count: Option<usize>, correction: Option<String>, cx: &mut Context<Self>) {
        self.title.update(cx, |title, cx| title.set_filter_info(count, correction, cx));
        self.refresh_open(cx);
        self.arrive(cx);
    }

    /// Gives the open album (or the album open in a group) its details anew: the tracks
    /// the filter matches have changed.
    fn refresh_open(&mut self, cx: &mut Context<Self>) {
        for album in self.grid.read(cx).visual_track_albums() {
            let details = crate::player::with(cx, |player, cx| player.album_details(album, cx));
            self.grid.update(cx, |grid, cx| grid.refresh_visual_tracks(album, details.as_ref(), cx));
        }
        let Some(mut album) = self.grid.read(cx).open_album() else { return };
        if self.view_groups {
            if let Some(details) = crate::player::with(cx, |player, cx| player.group_details(album, cx)) {
                self.grid.update(cx, |grid, cx| grid.refresh_group(album, details, cx));
            }
            let Some(inner) = self.grid.read(cx).group_album() else { return };
            album = inner;
        }
        if let Some(details) = crate::player::with(cx, |player, cx| player.album_details(album, cx)) {
            self.grid.update(cx, |grid, cx| grid.refresh(album, details, cx));
        }
    }

    /// Follows the settings of the window the player keeps: the format info, the
    /// waveform, the spectrum and the size of the covers.
    pub fn set_ui_settings(&mut self, mut ui: UiSettings, cx: &mut Context<Self>) {
        let external = crate::api::external::snapshot(cx).is_some();
        if !external {
            self.player_bar.update(cx, |bar, cx| bar.set_external(None, cx));
            self.screen.update(cx, |screen, cx| screen.set_volume_available(true, cx));
        }
        if external {
            ui.spectrum = false;
            ui.lyrics_visual = CoreVisual::Off;
            ui.lyrics_bars = false;
            ui.instrumental = honeyamp_core::command::Instrumental::None;
            ui.format_info = false;
        }
        let seek_style = honeyamp_ui::waveform::SeekStyle::for_playback(external, ui.waveform);
        if self.instrumental != ui.instrumental {
            self.instrumental = ui.instrumental;
            self.refresh_lyrics_note(cx);
        }
        self.player_bar.update(cx, |bar, cx| {
            bar.set_format_shown(ui.format_info, cx);
            bar.set_seek_style(seek_style, cx);
            bar.set_spectrum_enabled(ui.spectrum, cx);
        });
        self.now_playing.update(cx, |view, cx| view.set_format_shown(ui.format_info, cx));
        let visual = match ui.lyrics_visual {
            CoreVisual::Off => LyricsVisual::None,
            CoreVisual::Glow => LyricsVisual::Glow,
            CoreVisual::Aurora => LyricsVisual::Aurora,
            CoreVisual::Halo => LyricsVisual::Halo,
            CoreVisual::Drift => LyricsVisual::Drift,
        };
        self.screen.update(cx, |screen, cx| {
            screen.set_seek_style(seek_style, cx);
            screen.set_format_shown(ui.format_info, cx);
            screen.set_visual(visual, cx);
            screen.set_bars(ui.lyrics_bars, ui.lyrics_bar_count, cx);
        });
        let cover = zoomed_cover(ui.zoom);
        let metrics = self.grid.read(cx).metrics();
        if metrics.cover != cover {
            if self.source.active {
                self.center.update(cx, |_, cx| cx.notify());
            }
            self.grid.update(cx, |grid, cx| grid.set_metrics(GridMetrics { cover, ..metrics }, cx));
            if let Some(grid) = &self.playlists.grid {
                grid.update(cx, |grid, cx| grid.set_metrics(GridMetrics { cover, ..metrics }, cx));
            }
        }
    }

    pub(crate) fn library_changed(
        &mut self,
        change: impl Fn(AlbumKey) -> CoverChange,
        present: impl Fn(AlbumKey) -> bool,
        cx: &mut Context<Self>,
    ) {
        // Track and selection actions capture row numbers. After a rescan
        // the same positions may play or copy entirely different songs.
        if matches!(
            self.context_menu.as_ref().and_then(|menu| menu.target_kind()),
            Some(kind) if ["app-track","app-selected","app-album","app-group"].iter().any(|id|honeyamp_i18n::tr(id)==kind)
        ) {
            self.dismiss_menu(cx);
        }
        self.grid.update(cx, |grid, cx| {
            grid.retain_covers(&change, cx);
            grid.retain_visual_albums(present, cx);
        });
        self.playlists.retain_album_covers(change, cx);
    }

    pub(crate) fn grid_cover_failed(&mut self, albums: &[AlbumKey], cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            for &album in albums {
                // While waiting for the current version the grid can still show the previous one.
                if !grid.has_cover(album) {
                    grid.release_cover(album, cx);
                }
            }
        });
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

    /// Follows the `artist-pictures` setting in a view of groups: off, the tiles go back to
    /// their covers as they load; on, the cached pictures of the tiles on screen show with the
    /// next frame, and the others are asked for as they would be on scrolling.
    pub(crate) fn set_artist_pictures(&mut self, on: bool, cx: &mut Context<Self>) {
        // Views not shown would bring the pictures back with them.
        if !on {
            self.grid.update(cx, |grid, _| grid.forget_remembered_covers());
        }
        if !self.view_groups {
            return;
        }
        self.grid.update(cx, |grid, cx| {
            if on {
                grid.set_initial_covers(initial_artist_pictures);
            } else {
                grid.hide_artist_pictures(cx);
            }
            grid.report_range_again(cx);
        });
    }

    pub(crate) fn set_artist_picture(
        &mut self,
        tile: AlbumKey,
        image: Arc<RenderImage>,
        cached: bool,
        cx: &mut Context<Self>,
    ) {
        self.grid.update(cx, |grid, cx| {
            if grid.has_cover(tile) {
                return;
            }
            if cached {
                grid.set_cached_cover(tile, image, cx);
            } else {
                grid.set_cover(tile, image, cx);
            }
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

    pub(crate) fn visual_cover_ready(&self, cx: &mut Context<Self>) {
        if self.playlists.dialog.is_some() {
            cx.notify();
        }
        self.center.update(cx, |_, cx| cx.notify());
    }

    /// Gives the queue entry with this id its small cover.
    pub fn set_queue_cover(&mut self, entry: u64, cover: Arc<RenderImage>, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.set_cover(entry, cover, cx));
    }

    pub(crate) fn set_queue_portrait(&mut self, entry: u64, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.set_portrait(entry, image, cx));
    }

    pub(crate) fn set_transport(&mut self, available: TransportAvailability, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_available(available, cx));
        self.screen.update(cx, |screen, cx| screen.set_available(available, cx));
    }

    pub(crate) fn set_queue_mode(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.set_mode(mode, cx));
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
        let next = up_next(&albums, playing);
        self.screen.update(cx, |screen, cx| screen.set_up_next(next, cx));
        let shell = self.shell.read(cx);
        let visible =
            self.visible && !self.screen_shown && (shell.right_visible() || shell.takeover() == Some(ShellSide::Right));
        self.queue.update(cx, |queue, cx| {
            queue.set_queue(albums, playing, visible, cx);
            queue.set_remaining(remaining, cx);
        });
    }

    /// Shows the track that plays, or that nothing does: the player bar, the left
    /// panel, the playing marks of the grid, the tint and the ground of the window.
    /// The waveform is cleared until [`MainWindow::set_peaks`].
    pub fn set_now_playing(&mut self, now: Option<NowPlaying>, cx: &mut Context<Self>) {
        self.show_queue_track(now, false, cx);
    }

    /// Called only as the player fills a new window with an existing session.
    pub(crate) fn finish_track_restore(&mut self, cx: &mut Context<Self>) {
        if self.shown_track.is_some() {
            self.now_playing.update(cx, NowPlayingView::finish_track_change);
            self.player_bar.update(cx, PlayerBar::finish_track_change);
            self.screen.update(cx, LyricsScreen::finish_track_change);
        }
    }

    pub(crate) fn show_queue_track(&mut self, now: Option<NowPlaying>, entry_changed: bool, cx: &mut Context<Self>) {
        self.refresh_station(None, cx);
        if self.playlists.active {
            self.visual_cover_ready(cx);
        }
        self.queue.update(cx, |queue, cx| queue.set_playing_colors(now.as_ref().map(|now| now.colors), cx));
        let previous = self.playing_album;
        self.playing_album = now.as_ref().map(|now| now.album);
        self.playing_group = now.as_ref().and_then(|now| now.group);
        // The same track again brings what arrived since (its cover, its links): the
        // views take it without the change of a new track.
        let shown = now.as_ref().map(|now| (now.album, now.track, now.title.clone()));
        // Two consecutive entries can have identical metadata. A drag belongs
        // to the entry on which it began, even if the same song plays twice.
        let same = !entry_changed && shown.is_some() && shown == self.shown_track;
        if (entry_changed || shown != self.shown_track)
            && matches!(self.navigation_swipe_preview, Some(SwipeSurface::PlayerTrack | SwipeSurface::FullscreenTrack))
        {
            self.interrupt_panel_swipe(cx);
        }
        if !same {
            self.line_seek = None;
            if matches!(self.context_menu.as_ref().and_then(|menu| menu.target_kind()),
                Some(kind) if kind == honeyamp_i18n::tr("app-lyrics") || kind == honeyamp_i18n::tr("app-artists")
            ) {
                self.dismiss_menu(cx);
            }
            self.details.reset_scroll();
            if shown.is_none() {
                self.set_details(false, cx);
            }
        }
        self.shown_track = shown;
        if self.playlists.active {
            self.refresh_playlist_playing(cx);
        }
        let screen_track = now.as_ref().map(|now| ScreenTrack {
            seek_mode: now.seek_mode,
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album_line.clone(),
            artists: now.artists.clone(),
            album_parts: now.album_parts.clone(),
            format: format!("{} {}", now.codec, now.detail).trim().to_string().into(),
            colors: now.colors,
            cover: now.cover.clone(),
            duration: now.duration,
        });
        let web_links = self.web_links_of(now.as_ref(), cx);
        self.screen.update(cx, |screen, cx| {
            match screen_track {
                Some(track) if same => screen.refresh_track(track, cx),
                track => screen.set_track(track, cx),
            }
            screen.set_web_links(web_links, cx);
        });
        let track = now.as_ref().map(|now| PlayerTrack {
            seek_mode: now.seek_mode,
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album_title.clone(),
            cover: now.cover.clone(),
            colors: now.colors,
            codec: now.codec.clone(),
            detail: now.detail.clone(),
            duration: now.duration,
            no_gain: now.no_gain,
            explicit: now.explicit,
            line: bar_line(now),
        });
        self.player_bar.update(cx, |bar, cx| match track {
            Some(track) if same => bar.refresh_track(track, cx),
            track => bar.set_track(track, cx),
        });
        let shown = now.as_ref().map(shown_of);
        self.now_playing.update(cx, |view, cx| match shown {
            Some(shown) if same => view.update_shown(shown, cx),
            shown => view.set_shown(shown, cx),
        });
        self.grid.update(cx, |grid, cx| {
            if let Some(previous) = previous.filter(|previous| Some(*previous) != self.playing_album) {
                grid.set_playing_track(previous, None, cx);
            }
            grid.set_playing(self.playing_album, self.playing_group, cx);
            if let Some(now) = &now {
                grid.set_playing_track(now.album, Some(now.track), cx);
            }
        });
        let backdrop = now.as_ref().and_then(|now| now.backdrop.clone());
        ImageStore::track_option(cx, backdrop.as_ref());
        self.shell.update(cx, |shell, cx| shell.set_backdrop(backdrop, cx));
        if !now.as_ref().is_some_and(|now| now.pending_palette) {
            Theme::set_tint(cx, now.as_ref().map(|now| now.colors));
        }
    }

    /// The buttons of the config's `[[links]]` for the track that plays.
    fn web_links_of(&self, now: Option<&NowPlaying>, cx: &Context<Self>) -> Vec<WebLink> {
        now.map(|now| now.tags.links(&crate::app::state(cx).config.links)).unwrap_or_default()
    }

    /// Gives the full-screen lyrics the buttons of the config as it is now, after a
    /// reload.
    pub(crate) fn refresh_web_links(&mut self, cx: &mut Context<Self>) {
        let links = self.now_playing.read(cx).web_links(cx);
        self.screen.update(cx, |screen, cx| screen.set_web_links(links, cx));
    }

    /// Marks the browse view with this name as the current one in the tabs. A name no
    /// view of the config has changes nothing.
    pub fn show_view(&mut self, name: &str, cx: &mut Context<Self>) {
        if !name.eq_ignore_ascii_case(&self.view_name) {
            self.cancel_playlist_picker();
            if self.navigation_swipe_preview == Some(SwipeSurface::Views) {
                self.interrupt_panel_swipe(cx);
            }
            // A view switched to by other means than a link or a step back leaves the
            // way back behind.
            match self.navigating.take() {
                Some(target) if target.eq_ignore_ascii_case(name) => {}
                _ => {
                    self.back.clear();
                    self.pending_place = None;
                }
            }
            self.view_name = name.to_string();
        }
        let active = crate::app::state(cx).config.playlist_tab() == Some(name);
        if self.playlists.active != active {
            self.playlists.active = active;
            let owner = active.then(|| cx.weak_entity());
            self.center.update(cx, |center, cx| {
                center.playlists = owner;
                center.playlist_grid = active.then(|| self.playlists.grid.clone()).flatten();
                center.collapse_selection(cx);
                cx.notify();
            });
            if active {
                self.grid.update(cx, |grid, cx| grid.clear_visual(cx));
                self.refresh_playlists(cx);
            } else {
                self.cancel_playlist_drag(cx);
                self.playlists.clear_marks(cx);
                crate::covers::with(cx, |provider, _| provider.visual_covers(&[]));
            }
        }
        let index = crate::app::state(cx).config.resolve_tab(name);
        if let Some(index) = index {
            self.title.update(cx, |title, cx| title.set_current(index, cx));
        }
    }

    /// Shows the play or pause symbol and controls the countdown in lyric gaps.
    pub fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.refresh_station(Some(playing), cx);
        self.refresh_source_track(cx);
        self.player_bar.update(cx, |bar, cx| bar.set_playing(playing, cx));
        self.screen.update(cx, |screen, cx| screen.set_playing(playing, cx));
        self.lyrics.update(cx, |lyrics, cx| lyrics.set_playing(playing, cx));
        for lyrics in &self.screen_lyrics {
            lyrics.update(cx, |lyrics, cx| lyrics.set_playing(playing, cx));
        }
    }

    /// Follows the playback position, in seconds. Cheap enough for every feed: the
    /// views repaint only when the shown second, the lit edge of the waveform or the
    /// lyric line changes. The full-screen lyrics follow it while visible, including
    /// when a narrow-window swipe preview is bringing them into view.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        // Once playback reaches the requested line, a subsequent scrub,
        // remote seek or naturally advancing line must win over the old key.
        let line_seek = self.line_seek.is_some_and(|(_, time, at)| {
            position + 0.0005 >= time && position <= time + at.elapsed().as_secs_f32() * self.tempo + 0.05
        });
        if line_seek {
            self.line_seek = None;
        }
        self.position = position;
        // Keep seeks and media controls current. The visibility observer applies
        // the latest tick to the waveform and lyrics when frames resume.
        if !self.visible {
            return;
        }
        self.player_bar.update(cx, |bar, cx| bar.set_position(position, cx));
        self.lyrics.update(cx, |lyrics, cx| lyrics.follow_position(position, line_seek, cx));
        let screen_preview =
            self.panel_swipe_preview == Some((super::ShellSide::Left, true)) && !self.shell.read(cx).left_fits();
        if self.screen_shown || screen_preview {
            self.screen.update(cx, |screen, cx| screen.set_position(position, cx));
            for lyrics in &self.screen_lyrics {
                lyrics.update(cx, |lyrics, cx| lyrics.follow_position(position, line_seek, cx));
            }
        }
    }

    /// Follow the core's position events. Only a position that changes
    /// something visible will cause a draw.
    pub fn follow_position(&mut self, position: f32, remaining: Option<SharedString>, cx: &mut Context<Self>) {
        honeyamp_ui::debug::frame_for_paced(
            self.window_handle.window_id(),
            cx,
            "playback position",
            Duration::from_millis(33),
        );
        honeyamp_ui::power::playback_update(self.window_handle.window_id(), cx, |cx| {
            self.set_position(position, cx);
            if let Some(remaining) = remaining {
                self.set_queue_remaining(remaining, cx);
            }
        });
    }

    /// Shows the volume, from 0 to 1.
    pub fn set_volume(&mut self, volume: f32, muted: bool, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| {
            bar.set_volume(volume, cx);
            bar.set_muted(muted, cx);
        });
        self.screen.update(cx, |screen, cx| {
            screen.set_volume(volume, cx);
            screen.set_muted(muted, cx);
        });
    }

    /// Shows the waveform of the playing track: peaks from 0 to 1, any number of them.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        self.screen.update(cx, |screen, cx| screen.set_peaks(peaks.clone(), cx));
        self.player_bar.update(cx, |bar, cx| bar.set_peaks(peaks, cx));
    }

    /// Shows the playing track’s lyrics. Timed lines follow playback at `position`
    /// seconds; the current line follows [`MainWindow::set_position`]. No lines hide
    /// the lyrics, and so do lines without words (an instrumental's `.lrc` that only
    /// says so).
    pub fn set_lyrics(
        &mut self,
        lines: Vec<LyricLine>,
        position: f32,
        plain: bool,
        instrumental: bool,
        cx: &mut Context<Self>,
    ) {
        self.lyrics_instrumental = instrumental;
        let mut lines = if has_words(&lines) { lines } else { Vec::new() };
        if !plain && let Some(track) = self.player_bar.read(cx).track() {
            honeyamp_ui::lyrics::add_outro(&mut lines, track.duration);
        }
        let none = lines.is_empty();
        let changed = self.lyrics_track != self.shown_track;
        let update = |lyrics: &mut LyricsView, lines, cx: &mut Context<LyricsView>| {
            if changed && lyrics.is_plain() {
                lyrics.set_lines(Vec::new(), 0.0, cx);
            }
            if plain && !none {
                lyrics.set_plain_lines(lines, cx);
            } else {
                lyrics.set_lines(lines, position, cx);
            }
        };
        for lyrics in &self.screen_lyrics {
            lyrics.update(cx, |lyrics, cx| update(lyrics, lines.clone(), cx));
        }
        self.lyrics.update(cx, |lyrics, cx| update(lyrics, lines, cx));
        // The left panel shows the lyrics only when there are some.
        self.now_playing.update(cx, |_, cx| cx.notify());
        // An empty view during a lookup is not a negative result. On a rescan
        // the same track's lines may also disappear briefly between updates.
        let new_track = changed;
        self.lyrics_track = self.shown_track.clone();
        self.lyrics_note_timer = None;
        if !none || self.lyrics_fetching {
            self.show_lyrics_note(false, cx);
        } else if new_track {
            self.show_lyrics_note(true, cx);
        } else {
            self.lyrics_note_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LYRICS_BACK_WITHIN).await;
                this.update(cx, |this, cx| {
                    let _work = honeyamp_ui::debug::ui_work(cx, "timer: lyrics availability");
                    this.show_lyrics_note(true, cx);
                })
                .ok();
            }));
        }
    }

    /// Give the lookup state before the lyrics of a new track.
    pub fn set_lyrics_fetching(&mut self, fetching: bool, cx: &mut Context<Self>) {
        if self.lyrics_fetching == fetching {
            return;
        }
        self.lyrics_fetching = fetching;
        self.lyrics_note_timer = None;
        self.show_lyrics_note(!fetching && self.lyrics.read(cx).is_empty(), cx);
    }

    /// Says where the lyrics shown come from, when not from the track's own file: a
    /// faint line in the corner of the lyrics (`Lyrics from LRCLIB`).
    pub fn set_lyrics_credit(&mut self, credit: Option<SharedString>, cx: &mut Context<Self>) {
        self.now_playing.update(cx, |view, cx| view.set_lyrics_credit(credit, cx));
    }

    /// Update a visible label without revealing it while a lookup is pending.
    pub(super) fn refresh_lyrics_note(&mut self, cx: &mut Context<Self>) {
        if self.now_playing.read(cx).no_lyrics() {
            self.show_lyrics_note(true, cx);
        }
    }

    fn show_lyrics_note(&mut self, shown: bool, cx: &mut Context<Self>) {
        let note = shown.then(|| {
            use honeyamp_core::command::Instrumental;
            use honeyamp_ui::lyrics::InstrumentalStyle;
            let style = match self.instrumental {
                Instrumental::Pulse => Some(InstrumentalStyle::Pulse),
                Instrumental::Strings => Some(InstrumentalStyle::Strings),
                Instrumental::None => None,
            };
            let key = if self.lyrics_instrumental {
                "app-instrumental"
            } else if crate::app::state(cx).config.playback.synced_lyrics_only {
                "app-no-synced-lyrics"
            } else {
                "app-no-lyrics"
            };
            let label = honeyamp_i18n::tr(key).into();
            if self.lyrics_instrumental || style.is_some() {
                LyricsNote::Illustrated(label, style)
            } else {
                LyricsNote::Missing(label)
            }
        });
        self.screen.update(cx, |screen, cx| screen.set_lyrics_note(note.clone(), cx));
        self.now_playing.update(cx, |view, cx| view.set_no_lyrics(note, cx));
    }
}

/// What the left panel shows of the playing track.
fn shown_of(now: &NowPlaying) -> Shown {
    Shown {
        title: now.title.clone(),
        artists: if now.artists.is_empty() { vec![MetaPart::text(now.artist.clone())] } else { now.artists.clone() },
        album: if now.album_parts.is_empty() {
            vec![MetaPart::text(now.album_line.clone())]
        } else {
            now.album_parts.clone()
        },
        format: format!("{} {}", now.codec, now.detail).trim().to_string().into(),
        colors: now.colors,
        hero: now.hero.clone(),
        cover: now.cover.clone(),
        tags: now.tags.clone(),
    }
}

/// The line under the title in the player bar: the artists, then the album (its first
/// part, without the year).
fn bar_line(now: &NowPlaying) -> Vec<MetaPart> {
    if now.artists.is_empty() {
        return Vec::new();
    }
    // Only artist credits can fold into the count. The separator may also
    // occur between artists, so it cannot identify the album by itself.
    let mut line: Vec<_> = now.artists.iter().cloned().map(MetaPart::foldable).collect();
    if let Some(album) = now.album_parts.first() {
        line.push(MetaPart::text(" · "));
        line.push(album.clone());
    }
    line
}

/// The queue stays grouped by album even when playback is shuffled.
fn up_next(albums: &[QueueAlbum], playing: Option<(u64, usize)>) -> Vec<UpNextTrack> {
    if playing.is_none() {
        return Vec::new();
    }
    let mut rows = [const { None }; UP_NEXT];
    for album in albums {
        for track in &album.tracks {
            if let Some(rank) = track.upcoming.filter(|&rank| rank < UP_NEXT) {
                rows[rank] = Some(UpNextTrack {
                    title: track.title.clone(),
                    detail: track.artist.as_ref().unwrap_or(&album.artist).clone(),
                    duration: track.duration.clone(),
                });
            }
        }
    }
    rows.into_iter().flatten().collect()
}

/// How many of the next tracks the full-screen lyrics are given.
const UP_NEXT: usize = 12;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_next_goes_on_from_the_playing_track_into_the_next_albums() {
        let album = |id: u64, count: usize| QueueAlbum {
            collection: None,
            playlist: false,
            missing_cover: false,
            id,
            title: "Album".into(),
            artist: format!("Artist {id}").into(),
            detail: "".into(),
            colors: honeyamp_ui::album_grid::fallback_colors(0),
            cover: None,
            tracks: (0..count)
                .map(|n| honeyamp_ui::queue::QueueTrack {
                    explicit: false,
                    disc: 1,
                    artist: None,
                    id: (id << 32) | n as u64,
                    upcoming: (if id == 1 { n } else { n + 3 }).checked_sub(2),
                    number: n.to_string().into(),
                    title: format!("{id}-{n}").into(),
                    duration: "3:00".into(),
                })
                .collect(),
            whole: true,
        };
        let albums = [album(1, 3), album(2, 2)];
        let next: Vec<String> = up_next(&albums, Some((1, 1))).iter().map(|t| t.title.to_string()).collect();
        assert_eq!(next, ["1-2", "2-0", "2-1"]);
        assert!(up_next(&albums, None).is_empty());
        let mut shuffled = albums;
        shuffled[0].tracks[2].upcoming = Some(1);
        shuffled[1].tracks[0].upcoming = Some(0);
        shuffled[1].playlist = true;
        shuffled[1].tracks[0].artist = Some("Guest".into());
        let next = up_next(&shuffled, Some((1, 1)));
        assert_eq!(next[0].title.as_ref(), "2-0");
        assert_eq!(next[0].detail.as_ref(), "Guest");
        assert_eq!(next[1].title.as_ref(), "1-2");
        assert_eq!(next[1].detail.as_ref(), "Artist 1");
    }

    #[test]
    fn zoom_scales_the_covers_within_reason() {
        assert_eq!(zoomed_cover(100), COVER_AT_100);
        for level in (UiSettings::MIN_ZOOM..UiSettings::MAX_ZOOM).step_by(UiSettings::ZOOM_STEP as usize) {
            assert!(zoomed_cover(level) < zoomed_cover(level + UiSettings::ZOOM_STEP));
        }
        assert!(zoomed_cover(120) > zoomed_cover(110));
        assert_eq!(zoomed_cover(10), COVER_RANGE.0);
        assert_eq!(zoomed_cover(1000), COVER_RANGE.1);
    }
}
