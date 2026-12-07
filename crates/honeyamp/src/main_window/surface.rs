//! What the player shows in the main window: the methods it calls to push its state
//! into the views. Each takes plain data; none does work beyond handing it on, so
//! [`MainWindow::set_position`] may be called many times a second.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, RenderImage, SharedString};
use honeyamp_core::command::LyricsVisual as CoreVisual;
use honeyamp_core::player::UiSettings;
use honeyamp_ui::album_grid::{AlbumKey, GridAlbum, GridMetrics, MetaPart};
use honeyamp_ui::images::ImageStore;
use honeyamp_ui::lyrics::LyricLine;
use honeyamp_ui::lyrics_screen::{ScreenTrack, UpNextTrack};
use honeyamp_ui::lyrics_visual::LyricsVisual;
use honeyamp_ui::motion::Clock;
use honeyamp_ui::player_bar::{PlayerTrack, SPECTRUM_BARS};
use honeyamp_ui::playing_bars;
use honeyamp_ui::queue::QueueAlbum;
use honeyamp_ui::theme::Theme;
use honeyamp_ui::tint::CoverColors;

use super::MainWindow;
use super::views::Shown;
use crate::covers::Cover;

/// The cover size the grid aims for at 100 % zoom, and the smallest and largest it
/// takes at any zoom.
const COVER_AT_100: f32 = 150.0;
const COVER_RANGE: (f32, f32) = (96.0, 300.0);

/// The cover size the grid aims for at a zoom level in percent.
fn zoomed_cover(zoom: u16) -> f32 {
    (COVER_AT_100 * f32::from(zoom) / 100.0).clamp(COVER_RANGE.0, COVER_RANGE.1)
}

/// What a track without lyrics shows where they would be, and how long after its
/// lyrics turned out empty.
const NO_LYRICS: &str = "No lyrics";
const NO_LYRICS_DELAY: Duration = Duration::from_millis(700);

/// How often the window takes a feed while the spectrum is on screen: 30 times a
/// second, smooth for bars that jump with the beat.
pub const SPECTRUM_FEED: Duration = Duration::from_millis(33);
/// How often the window takes a feed while it shows only the position: enough for
/// the lit edge of the waveform and the lyrics to move smoothly.
pub const POSITION_FEED: Duration = Duration::from_millis(66);

/// What the player has for one feed of the window while it plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameFeed {
    /// The playback position in seconds, if it is known for the shown track.
    pub position: Option<f32>,
    /// The levels of the spectrum, low frequencies first, when they were asked for.
    pub spectrum: Option<[f32; SPECTRUM_BARS]>,
}

/// Gives the window a [`FrameFeed`] each time it asks. It is told whether the spectrum
/// is on screen: only then are levels wanted, and worth computing.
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
    /// Whether the track has no loudness tags and plays as it is.
    pub no_gain: bool,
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
        self.filtered = filtered.count.is_some();
        self.view_groups = filtered.groups;
        let jump = new_text && self.filtered;
        self.grid.update(cx, |grid, cx| {
            grid.set_albums(filtered.tiles, cx);
            if jump {
                grid.jump_to_first(cx);
            }
        });
        let letters = filtered.letters;
        // The message of an empty library comes and goes with the albums.
        self.center.update(cx, |center, cx| {
            center.set_letters(letters, cx);
            cx.notify();
        });
        let (count, correction) = (filtered.count, filtered.correction);
        self.title.update(cx, |title, cx| title.set_filter_info(count, correction, cx));
        self.refresh_open(cx);
        self.arrive(cx);
    }

    /// Gives the open album (or the album open in a group) its details anew: the tracks
    /// the filter matches have changed.
    fn refresh_open(&mut self, cx: &mut Context<Self>) {
        let (open, inner) = {
            let grid = self.grid.read(cx);
            (grid.open_album(), grid.group_album())
        };
        for album in [open, inner].into_iter().flatten() {
            if let Some(details) = crate::player::with(cx, |player, cx| player.album_details(album, cx)) {
                self.grid.update(cx, |grid, cx| grid.refresh(album, details, cx));
            }
        }
    }

    /// Follows the settings of the window the player keeps: the format info, the
    /// waveform, the spectrum and the size of the covers.
    pub fn set_ui_settings(&mut self, ui: UiSettings, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| {
            bar.set_format_shown(ui.format_info, cx);
            bar.set_waveform_enabled(ui.waveform, cx);
            bar.set_spectrum_enabled(ui.spectrum, cx);
        });
        self.now_playing.update(cx, |view, cx| view.set_format_shown(ui.format_info, cx));
        let visual = match ui.lyrics_visual {
            CoreVisual::Off => LyricsVisual::None,
            CoreVisual::Glow => LyricsVisual::Glow,
        };
        self.screen.update(cx, |screen, cx| {
            screen.set_waveform_enabled(ui.waveform, cx);
            screen.set_format_shown(ui.format_info, cx);
            screen.set_visual(visual, cx);
        });
        let cover = zoomed_cover(ui.zoom);
        let metrics = self.grid.read(cx).metrics();
        if metrics.cover != cover {
            self.grid.update(cx, |grid, cx| grid.set_metrics(GridMetrics { cover, ..metrics }, cx));
        }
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
        let next = up_next(&albums, playing);
        self.screen.update(cx, |screen, cx| screen.set_up_next(next, cx));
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
        self.playing_group = now.as_ref().and_then(|now| now.group);
        // The same track again brings what arrived since (its cover, its links): the
        // views take it without the cross-fade of a new track.
        let shown = now.as_ref().map(|now| (now.album, now.track, now.title.clone()));
        let same = shown.is_some() && shown == self.shown_track;
        self.shown_track = shown;
        if same && let Some(now) = &now {
            self.update_now_playing(now, cx);
            return;
        }
        let screen_track = now.as_ref().map(|now| ScreenTrack {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album_line.clone(),
            format: format!("{} {}", now.codec, now.detail).trim().to_string().into(),
            colors: now.colors,
            cover: now.cover.clone(),
            duration: now.duration,
        });
        self.screen.update(cx, |screen, cx| screen.set_track(screen_track, cx));
        let track = now.as_ref().map(|now| PlayerTrack {
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album_title.clone(),
            cover: now.cover.clone(),
            colors: now.colors,
            codec: now.codec.clone(),
            detail: now.detail.clone(),
            duration: now.duration,
            no_gain: now.no_gain,
            line: bar_line(now),
        });
        self.player_bar.update(cx, |bar, cx| bar.set_track(track, cx));
        let shown = now.as_ref().map(shown_of);
        self.now_playing.update(cx, |view, cx| view.set_shown(shown, cx));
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
        Theme::set_tint(cx, now.as_ref().map(|now| now.colors));
    }

    /// Brings the shown track up to date without showing it anew: its cover, its
    /// colours and its links.
    fn update_now_playing(&mut self, now: &NowPlaying, cx: &mut Context<Self>) {
        if let Some(cover) = now.cover.clone() {
            self.player_bar.update(cx, |bar, cx| bar.set_cover(cover, cx));
        }
        let (cover, colors) = (now.cover.clone(), now.colors);
        self.screen.update(cx, |screen, cx| screen.set_cover(cover, colors, cx));
        let shown = shown_of(now);
        self.now_playing.update(cx, |view, cx| view.update_shown(shown, cx));
        let backdrop = now.backdrop.clone();
        ImageStore::track_option(cx, backdrop.as_ref());
        self.shell.update(cx, |shell, cx| shell.set_backdrop(backdrop, cx));
        Theme::set_tint(cx, Some(now.colors));
    }

    /// Marks the browse view with this name as the current one in the tabs. A name no
    /// view of the config has changes nothing.
    pub fn show_view(&mut self, name: &str, cx: &mut Context<Self>) {
        if !name.eq_ignore_ascii_case(&self.view_name) {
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
        let wanted = name.to_lowercase();
        let index = crate::app::state(cx).config.views.iter().position(|view| view.name.to_lowercase() == wanted);
        if let Some(index) = index {
            self.title.update(cx, |title, cx| title.set_current(index, cx));
        }
    }

    /// Shows the play symbol (`false`) or the pause symbol.
    pub fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_playing(playing, cx));
        self.screen.update(cx, |screen, cx| screen.set_playing(playing, cx));
        // Paused, the markers of the playing track ease back to the still icon.
        if !playing {
            self.settle_playing_markers(cx);
        }
    }

    /// The markers of the playing track in the queue and the open album go still.
    fn settle_playing_markers(&mut self, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.settle_playing_marker(cx));
        self.grid.update(cx, |grid, cx| grid.settle_playing_marker(cx));
    }

    /// Whether a marker of the playing track that follows the music is on screen: in
    /// the queue, or in the album open in the grid, with nothing laid over them and
    /// motion not reduced.
    fn playing_marker_visible(&self, cx: &gpui::App) -> bool {
        if self.lyrics_fullscreen || Clock::global(cx).reduce_motion() {
            return false;
        }
        let shell = self.shell.read(cx);
        let queue = shell.right_visible() && self.queue.read(cx).shows_playing_marker();
        let grid = shell.takeover().is_none() && self.grid.read(cx).shows_playing_marker();
        queue || grid
    }

    /// Follows the playback position, in seconds. Cheap enough for every feed: the
    /// views repaint only when the shown second, the lit edge of the waveform or the
    /// lyric line changes. The full-screen lyrics follow it only while they are shown.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        self.position = position;
        self.player_bar.update(cx, |bar, cx| bar.set_position(position, cx));
        self.lyrics.update(cx, |lyrics, cx| lyrics.set_position(position, cx));
        if self.lyrics_fullscreen {
            self.screen.update(cx, |screen, cx| screen.set_position(position, cx));
            self.screen_lyrics.update(cx, |lyrics, cx| lyrics.set_position(position, cx));
        }
    }

    /// Feeds the window from `feeder` (the position, and the spectrum while it is on
    /// screen) at a steady pace, or stops with `None`. Give it one while music plays
    /// and take it away when it stops: a window without a feeder draws no frames for
    /// it.
    ///
    /// The pace is that of the spectrum, [`SPECTRUM_FEED`], while it is on screen, and
    /// the slower [`POSITION_FEED`] otherwise: every feed that changes something costs
    /// a frame of the whole window, and the eye asks no more.
    pub fn set_feeder(&mut self, feeder: Option<Feeder>, cx: &mut Context<Self>) {
        let stopped = feeder.is_none() && self.feeder.is_some();
        self.feeder = feeder;
        if stopped {
            // The spectrum settles instead of freezing mid-beat, and the markers of the
            // playing track go back to the icon.
            self.player_bar.update(cx, |bar, cx| bar.set_spectrum(&[0.0; SPECTRUM_BARS], cx));
            if self.lyrics_fullscreen {
                self.screen.update(cx, |screen, cx| screen.set_spectrum(&[0.0; SPECTRUM_BARS], cx));
            }
            self.settle_playing_markers(cx);
        }
        self.feed_task = self.feeder.is_some().then(|| {
            cx.spawn(async move |this, cx| {
                while let Ok(Some(wait)) = this.update(cx, |this, cx| this.feed(cx)) {
                    cx.background_executor().timer(wait).await;
                }
            })
        });
    }

    /// Takes one feed and says how long until the next, or `None` without a feeder.
    fn feed(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let feeder = self.feeder.clone()?;
        let spectrum = self.spectrum_visible(cx);
        let feed = feeder(spectrum);
        let what = if spectrum { "playback feed: spectrum" } else { "playback feed: position" };
        honeyamp_ui::debug::frame_for(self.window_handle.window_id(), cx, what);
        if let Some(position) = feed.position {
            self.set_position(position, cx);
        }
        if let Some(levels) = feed.spectrum {
            self.set_spectrum(&levels, cx);
        }
        Some(if spectrum { SPECTRUM_FEED } else { POSITION_FEED })
    }

    /// Shows the volume, from 0 to 1.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_volume(volume, cx));
    }

    /// Shows the waveform of the playing track: peaks from 0 to 1, any number of them.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        self.screen.update(cx, |screen, cx| screen.set_peaks(peaks.clone(), cx));
        self.player_bar.update(cx, |bar, cx| bar.set_peaks(peaks, cx));
    }

    /// Whether the spectrum is on screen; while it is not, there is no need to
    /// analyse audio for [`MainWindow::set_spectrum`].
    pub fn spectrum_visible(&self, cx: &gpui::App) -> bool {
        let screen = self.lyrics_fullscreen && self.screen.read(cx).visual(cx).wants_spectrum();
        screen || self.player_bar.read(cx).spectrum_visible() || self.playing_marker_visible(cx)
    }

    /// Feeds the spectrum: one level per bar from 0 to 1, low frequencies first
    /// ([`honeyamp_ui::player_bar::SPECTRUM_BARS`] of them), to the player bar, to
    /// the visual of the full-screen lyrics while they are shown, and to the markers
    /// of the playing track while one is on screen.
    pub fn set_spectrum(&mut self, levels: &[f32], cx: &mut Context<Self>) {
        self.player_bar.update(cx, |bar, cx| bar.set_spectrum(levels, cx));
        if self.lyrics_fullscreen {
            self.screen.update(cx, |screen, cx| screen.set_spectrum(levels, cx));
        }
        if self.playing_marker_visible(cx) {
            // Each view redraws only if its marker is on screen and moved.
            let bands: [f32; playing_bars::BARS] = crate::backend::spectrum::bands(levels);
            self.queue.update(cx, |queue, cx| queue.set_playing_levels(bands, cx));
            self.grid.update(cx, |grid, cx| grid.set_playing_levels(bands, cx));
        }
    }

    /// Shows the synced lyrics of the playing track, ordered by time, at `position`
    /// seconds; the current line follows [`MainWindow::set_position`]. No lines hide
    /// the lyrics.
    pub fn set_lyrics(&mut self, lines: Vec<LyricLine>, position: f32, cx: &mut Context<Self>) {
        let none = lines.is_empty();
        self.screen_lyrics.update(cx, |lyrics, cx| lyrics.set_lines(lines.clone(), position, cx));
        self.lyrics.update(cx, |lyrics, cx| lyrics.set_lines(lines, position, cx));
        // The left panel shows the lyrics only when there are some.
        self.now_playing.update(cx, |_, cx| cx.notify());
        // A track without lyrics says so quietly, in the panel and on the full-screen
        // lyrics, which stay. The line waits a moment: lyrics that are on their way
        // replace the empty ones within it, and the line never flashes up.
        self.lyrics_note_timer = None;
        if none {
            self.lyrics_note_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NO_LYRICS_DELAY).await;
                this.update(cx, |this, cx| this.show_lyrics_note(true, cx)).ok();
            }));
        } else {
            self.show_lyrics_note(false, cx);
        }
    }

    /// Shows or hides the line that says the track has no lyrics.
    fn show_lyrics_note(&mut self, shown: bool, cx: &mut Context<Self>) {
        let note = shown.then(|| SharedString::from(NO_LYRICS));
        self.screen.update(cx, |screen, cx| screen.set_lyrics_note(note, cx));
        self.now_playing.update(cx, |view, cx| view.set_no_lyrics(shown, cx));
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
    let mut line = now.artists.clone();
    if let Some(album) = now.album_parts.first() {
        line.push(MetaPart::text(" · "));
        line.push(album.clone());
    }
    line
}

/// The tracks that play after the playing one, in order: the rest of its album, then
/// the albums after it.
fn up_next(albums: &[QueueAlbum], playing: Option<(u64, usize)>) -> Vec<UpNextTrack> {
    let start =
        playing.and_then(|(entry, track)| Some((albums.iter().position(|album| album.id == entry)?, track + 1)));
    let Some((first_album, first_track)) = start else { return Vec::new() };
    albums[first_album..]
        .iter()
        .enumerate()
        .flat_map(|(index, album)| {
            let skip = if index == 0 { first_track } else { 0 };
            album.tracks.iter().skip(skip).map(move |track| UpNextTrack {
                title: track.title.clone(),
                detail: album.artist.clone(),
                duration: track.duration.clone(),
            })
        })
        .take(UP_NEXT)
        .collect()
}

/// How many of the next tracks the full-screen lyrics are given.
const UP_NEXT: usize = 12;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_next_goes_on_from_the_playing_track_into_the_next_albums() {
        let album = |id: u64, count: usize| QueueAlbum {
            id,
            title: "Album".into(),
            artist: format!("Artist {id}").into(),
            detail: "".into(),
            colors: honeyamp_ui::album_grid::fallback_colors(0),
            cover: None,
            tracks: (0..count)
                .map(|n| honeyamp_ui::queue::QueueTrack {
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
        assert!(up_next(&albums, Some((2, 1))).is_empty(), "the last track has nothing after it");
    }

    #[test]
    fn zoom_scales_the_covers_within_reason() {
        assert_eq!(zoomed_cover(100), COVER_AT_100);
        assert!(zoomed_cover(120) > zoomed_cover(110));
        assert_eq!(zoomed_cover(10), COVER_RANGE.0);
        assert_eq!(zoomed_cover(1000), COVER_RANGE.1);
    }
}
