//! The main window: the layout of the UI crate filled with the grid, the queue, the
//! lyrics, the player bar and the panels, the keymap, the live filter and the `:`
//! command line.
//!
//! Every key typed goes through a [`KeySequencer`] and the core keymap; the commands
//! found are [posted](dispatch::post) to the dispatcher, which sends the window's own
//! commands back to [`MainWindow::run`]. The keymap context follows the keyboard: the
//! grid, the track list of an open album, the queue, the lyrics, the filter field or
//! the command line. After the first key of a sequence of several, a which-key panel
//! lists the keys that may follow, once a short pause shows that they are not typed
//! from memory.
//!
//! The cursor moves in space: `h j k l` (or the arrows) walk the tiles, step down from
//! an open tile into its panel (the albums of a group, the links under an album's
//! title, its tracks) and out again below, and cross from the grid's right edge into
//! the queue and from its left edge into the lyrics, when those panels are shown. A
//! side panel the window is too narrow for takes the place of the grid instead; Esc
//! or its toggle brings the grid back. Enter acts on whatever the cursor is on,
//! Shift+Enter plays the album it stands for. `?` lays a sheet of the keys over the
//! window, made from the keymap.
//!
//! Following a link of an album (its artist, year or genre) switches to the view of
//! that kind with the group opened; Esc steps back to where the link was followed.
//!
//! # Integration
//!
//! The player shows its state with [`MainWindow::set_filtered`] (the tiles of the
//! view, filtered or not), [`MainWindow::set_cover`], [`MainWindow::set_queue`],
//! [`MainWindow::set_now_playing`], [`MainWindow::set_playing`],
//! [`MainWindow::set_position`], [`MainWindow::set_volume`], [`MainWindow::set_peaks`],
//! [`MainWindow::set_spectrum`], [`MainWindow::set_lyrics`] and
//! [`MainWindow::set_ui_settings`]; while music plays, [`MainWindow::set_feeder`]
//! hands it the position and the spectrum at a steady pace. Every key
//! and click comes back to it through the [dispatcher](crate::dispatch).

mod command_line;
mod key_sheet;
mod surface;
mod views;

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    App, AppContext, Bounds, Context, Entity, Focusable, KeyDownEvent, SharedString, Task, Window, WindowBounds,
    WindowHandle, WindowOptions, div, prelude::*, px, size,
};
use honeyamp_core::command::{self, Area, Change, Command, Direction, Panel, Vertical};
use honeyamp_core::keymap::Context as KeyContext;
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_core::queue::Placement;
use honeyamp_ui::album_grid::{self, AlbumGrid, AlbumKey, GridEvent, GridFocus, GridStep};
use honeyamp_ui::key_help::KeyHelp;
use honeyamp_ui::lyrics::{LyricsEvent, LyricsStyle, LyricsView};
use honeyamp_ui::lyrics_screen::LyricsScreen;
use honeyamp_ui::motion::{Clock, Motion, Tween};
use honeyamp_ui::player_bar::{PlayerBar, PlayerBarEvent};
use honeyamp_ui::queue::{QueueEvent, QueueView};
use honeyamp_ui::shell::{self, Shell, ShellSide, ShellSlots};
use honeyamp_ui::text_input::{TextInput, TextInputEvent};
use honeyamp_ui::theme::size as sizes;
use honeyamp_ui::which_key::WhichKey;

use crate::app::{self, APP_ID};
use crate::covers::{self, CoverSink};
use crate::dispatch::{self, Action, DispatchError, Origin, Outcome};
use crate::keyseq::{self, KeySequencer, SEQUENCE_TIMEOUT, Step};
use crate::log;
use crate::player::{self, Pick};
pub use surface::{Feeder, Filtered, FrameFeed, NowPlaying};
use views::{CenterEvent, CenterView, Hint, NowPlayingView, TitleView};

/// The size the window opens with, in logical pixels.
const OPEN_SIZE: (f32, f32) = (1360.0, 860.0);
/// Covers the grid keeps before it lets go of those far from the viewport.
const COVERS_KEPT: usize = 240;
/// Lines a half page moves the cursor in the lyrics.
const LYRICS_HALF_PAGE: isize = 5;
/// How long after the first key of a sequence the which-key panel appears: someone
/// who types the whole sequence at once never sees it.
const WHICH_KEY_DELAY: Duration = Duration::from_millis(300);

/// Where the grid was, to come back to: the view, the selected tile, the open one and
/// the album open in it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    view: String,
    selected: Option<AlbumKey>,
    open: Option<AlbumKey>,
    inner: Option<AlbumKey>,
}

/// The which-key panel: the keys it is shown for, and its fade.
struct WhichKeyPanel {
    context: KeyContext,
    typed: Vec<KeyStroke>,
    shown: Tween,
}

/// The root view of the main window.
pub struct MainWindow {
    shell: Entity<Shell>,
    grid: Entity<AlbumGrid>,
    title: Entity<TitleView>,
    center: Entity<CenterView>,
    now_playing: Entity<NowPlayingView>,
    lyrics: Entity<LyricsView>,
    queue: Entity<QueueView>,
    player_bar: Entity<PlayerBar>,
    /// The full-screen lyrics, with a lyrics view of their own.
    screen: Entity<LyricsScreen>,
    screen_lyrics: Entity<LyricsView>,
    lyrics_fullscreen: bool,
    /// The playback position last shown, in seconds.
    position: f32,
    /// The filter field of the title strip.
    filter: Entity<TextInput>,
    command: Entity<TextInput>,
    keys: KeySequencer,
    /// Ends a pending key sequence that is bound itself; replaced by every key.
    key_timer: Option<Task<()>>,
    which_key: Option<WhichKeyPanel>,
    /// Shows the which-key panel after its delay; replaced by every key.
    which_key_timer: Option<Task<()>>,
    /// The album that plays, whose cover the grid keeps.
    playing_album: Option<AlbumKey>,
    /// The tile of the playing album's group, in a view of groups.
    playing_group: Option<AlbumKey>,
    /// The filter text of the tiles shown; a new one shows the grid from the top.
    filter_shown: String,
    /// Whether the tiles are filtered.
    filtered: bool,
    /// Whether the tiles are groups rather than albums.
    view_groups: bool,
    /// The name of the current view.
    view_name: String,
    /// The view a followed link or a step back is switching to, while it does.
    navigating: Option<String>,
    /// Where the grid is to go once the tiles of the view switched to arrive.
    pending_place: Option<Place>,
    /// Where links were followed from, the latest last.
    back: Vec<Place>,
    /// The suggestions of the command line and the one selected.
    suggestions: Vec<command::Suggestion>,
    suggestion: Option<usize>,
    /// Whether the sheet of keys lies over the window.
    key_help: bool,
    /// What feeds the window while music plays, and the task that takes the feeds.
    feeder: Option<Feeder>,
    feed_task: Option<Task<()>>,
}

impl MainWindow {
    /// Opens the main window.
    pub(crate) fn open(cx: &mut App) -> Result<WindowHandle<MainWindow>, String> {
        let bounds = Bounds::centered(None, size(px(OPEN_SIZE.0), px(OPEN_SIZE.1)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some(APP_ID.to_string()),
            ..shell::window_options("honeyamp")
        };
        cx.open_window(options, |window, cx| cx.new(|cx| MainWindow::new(window, cx)))
            .map_err(|error| format!("{error:#}"))
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = &app::state(cx).config;
        let views = config.views.iter().map(|view| SharedString::from(view.name.clone())).collect();
        let config_path = app::config_path_text(cx);

        let grid = cx.new(|cx| AlbumGrid::new(Vec::new(), cx));
        let filter = cx.new(|cx| TextInput::new("Filter", window, cx));
        let command = cx.new(|cx| TextInput::new("", window, cx));
        let queue = cx.new(QueueView::new);
        let player_bar = cx.new(PlayerBar::new);
        let lyrics = cx.new(|cx| LyricsView::new(LyricsStyle::panel(), cx));
        let screen_lyrics = cx.new(|cx| LyricsView::new(LyricsStyle::full_screen(), cx));
        let screen = cx.new(|cx| LyricsScreen::new(screen_lyrics.clone(), cx));
        let now_playing = cx.new(|cx| NowPlayingView::new(lyrics.clone(), cx));
        let title = cx.new(|cx| TitleView::new(filter.clone(), views, cx));
        let center = cx.new(|cx| CenterView::new(grid.clone(), command.clone(), config_path, cx));
        let shell = cx.new(|cx| {
            let slots = ShellSlots {
                title: title.clone().into(),
                left: now_playing.clone().into(),
                center: center.clone().into(),
                right: queue.clone().into(),
                bottom: player_bar.clone().into(),
            };
            Shell::new(slots, cx)
        });
        let width_hint = shell.read(cx).width_hint();
        let obscured = shell.read(cx).obscured();
        grid.update(cx, |grid, _| grid.set_width_hint(width_hint));
        player_bar.update(cx, |bar, _| bar.set_obscured(obscured));

        cx.subscribe(&grid, Self::on_grid_event).detach();
        cx.subscribe(&queue, |_, _, event: &QueueEvent, cx| {
            let action = match *event {
                QueueEvent::TrackActivated { entry, track } => Action::Play(Pick::QueueTrack { entry, track }),
                QueueEvent::RemoveRequested { entry, track: Some(track) } => {
                    Action::Remove(Pick::QueueTrack { entry, track })
                }
                QueueEvent::RemoveRequested { entry, track: None } => Action::Remove(Pick::QueueAlbum { entry }),
            };
            dispatch::post(action, Origin::Window, cx);
        })
        .detach();
        for view in [&lyrics, &screen_lyrics] {
            cx.subscribe(view, |_, _, event: &LyricsEvent, cx| {
                let LyricsEvent::LineActivated { time, .. } = *event;
                let position = Command::Seek(Change::To((f64::from(time) * 1000.0).round() as i64));
                dispatch::post(Action::Command(position), Origin::Window, cx);
            })
            .detach();
        }
        cx.subscribe(&player_bar, |_, _, event: &PlayerBarEvent, cx| Self::post_player_event(*event, cx)).detach();
        cx.subscribe(&screen, |_, _, event: &PlayerBarEvent, cx| Self::post_player_event(*event, cx)).detach();
        cx.subscribe_in(&command, window, Self::on_command_event).detach();
        cx.subscribe_in(&filter, window, Self::on_filter_event).detach();
        cx.subscribe_in(&center, window, |this, _, event: &CenterEvent, window, cx| match *event {
            CenterEvent::LetterPicked(index) => {
                this.focus_grid(window, cx);
                this.grid.update(cx, |grid, cx| grid.select(index, cx));
            }
            CenterEvent::SuggestionPicked(index) => {
                this.suggestion = Some(index);
                this.run_command_line(window, cx);
            }
        })
        .detach();

        window.focus(&grid.read(cx).focus_handle(cx), cx);
        let mut this = Self {
            shell,
            grid,
            title,
            center,
            now_playing,
            lyrics,
            queue,
            player_bar,
            screen,
            screen_lyrics,
            lyrics_fullscreen: false,
            position: 0.0,
            filter,
            command,
            keys: KeySequencer::new(),
            key_timer: None,
            which_key: None,
            which_key_timer: None,
            playing_album: None,
            playing_group: None,
            filter_shown: String::new(),
            filtered: false,
            view_groups: false,
            view_name: String::new(),
            navigating: None,
            pending_place: None,
            back: Vec::new(),
            suggestions: Vec::new(),
            suggestion: None,
            key_help: false,
            feeder: None,
            feed_task: None,
        };
        this.config_changed(cx);
        this
    }

    fn post_player_event(event: PlayerBarEvent, cx: &mut App) {
        let command = match event {
            PlayerBarEvent::PlayPause => Command::PlayPause,
            PlayerBarEvent::Previous => Command::Previous,
            PlayerBarEvent::Next => Command::Next,
            PlayerBarEvent::Seek(seconds) => Command::Seek(Change::To((f64::from(seconds) * 1000.0) as i64)),
            PlayerBarEvent::Volume(volume) => Command::Volume(Change::To((f64::from(volume) * 100.0).round() as i64)),
        };
        dispatch::post(Action::Command(command), Origin::Window, cx);
    }

    /// Carries out a command whose route is [`dispatch::Route::Window`], or `search`
    /// typed in this window.
    pub(crate) fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        // The text fields take the commands of their own contexts.
        match self.key_context(window, cx) {
            KeyContext::CommandLine => return self.run_in_command_line(command, window, cx),
            KeyContext::Filter => {
                if let Some(outcome) = self.run_in_filter(&command, window, cx) {
                    return outcome;
                }
            }
            _ => {}
        }
        let area = self.area(window, cx);
        let focus = self.grid.read(cx).focus();
        // Whether the keyboard cursor is in a track list of the grid.
        let in_tracks = focus == GridFocus::Tracks;
        match command {
            Command::CommandLine => self.open_command_line(window, cx),
            Command::Search(query) | Command::Filter(query) => {
                if let Some(query) = query {
                    self.filter.update(cx, |input, cx| input.set_text(&query, window, cx));
                    player::with(cx, |player, cx| player.filter(&query, cx));
                }
                window.focus(&self.filter.read(cx).focus_handle(cx), cx);
            }
            Command::FilterClear => self.clear_filter(window, cx),
            Command::Move(direction) => self.step(area, direction, window, cx),
            Command::Top | Command::Bottom => {
                let end = if command == Command::Top { isize::MIN } else { isize::MAX };
                match area {
                    Area::Grid if in_tracks => self.grid.update(cx, |grid, cx| grid.move_track(end, cx)),
                    Area::Grid if command == Command::Top => self.grid_action(&album_grid::JumpToStart, window, cx),
                    Area::Grid => self.grid_action(&album_grid::JumpToEnd, window, cx),
                    Area::Queue => self.queue.update(cx, |queue, cx| queue.move_cursor(end, cx)),
                    Area::Lyrics => self.lyrics.update(cx, |lyrics, cx| lyrics.move_cursor(end, cx)),
                }
            }
            Command::HalfPage(direction) | Command::Page(direction) => {
                let pages = if matches!(command, Command::Page(_)) { 2 } else { 1 };
                let sign = if direction == Vertical::Down { 1 } else { -1 };
                match area {
                    Area::Grid if in_tracks => self.grid.update(cx, |grid, cx| {
                        let lines = grid.half_track_page() * pages * sign;
                        grid.move_track(lines, cx);
                    }),
                    Area::Grid => match (pages, direction) {
                        (2, Vertical::Down) => self.grid_action(&album_grid::PageDown, window, cx),
                        (2, Vertical::Up) => self.grid_action(&album_grid::PageUp, window, cx),
                        (_, Vertical::Down) => self.grid_action(&album_grid::HalfPageDown, window, cx),
                        (_, Vertical::Up) => self.grid_action(&album_grid::HalfPageUp, window, cx),
                    },
                    Area::Queue => self.queue.update(cx, |queue, cx| {
                        let rows = queue.half_page() * pages * sign;
                        queue.move_cursor(rows, cx);
                    }),
                    Area::Lyrics => {
                        self.lyrics.update(cx, |lyrics, cx| lyrics.move_cursor(LYRICS_HALF_PAGE * pages * sign, cx))
                    }
                }
            }
            Command::Open | Command::Activate => match area {
                Area::Grid if self.grid.read(cx).is_empty() => return Err(DispatchError::NothingSelected),
                Area::Grid => {
                    self.focus_grid(window, cx);
                    self.grid.update(cx, |grid, cx| grid.activate(cx));
                }
                Area::Queue => self.queue.update(cx, |queue, cx| queue.activate_cursor(cx)),
                Area::Lyrics => self.lyrics.update(cx, |lyrics, cx| lyrics.activate_cursor(cx)),
            },
            Command::Close => self.close(area, window, cx),
            Command::PlayAlbum => {
                if area != Area::Grid {
                    return Err(DispatchError::NotHere("playing an album works in the grid"));
                }
                let pick = self.cursor_pick(cx).ok_or(DispatchError::NothingSelected)?;
                dispatch::post(Action::Play(pick), Origin::Window, cx);
            }
            Command::PlayNext | Command::QueueAdd => {
                let placement = if command == Command::PlayNext { Placement::Next } else { Placement::End };
                match area {
                    Area::Grid if in_tracks => self.grid.update(cx, |grid, cx| {
                        if placement == Placement::Next { grid.play_track_next(cx) } else { grid.enqueue_track(cx) }
                    }),
                    Area::Grid => match self.cursor_pick(cx).ok_or(DispatchError::NothingSelected)? {
                        Pick::Group { .. } => {
                            return Err(DispatchError::NotHere("open the group to queue one of its albums"));
                        }
                        pick => dispatch::post(Action::Enqueue(pick, placement), Origin::Window, cx),
                    },
                    Area::Queue | Area::Lyrics => {
                        return Err(DispatchError::NotHere("queueing works in the grid and in an open album"));
                    }
                }
            }
            Command::QueueRemove => match area {
                Area::Queue => self.queue.update(cx, |queue, cx| queue.remove_at_cursor(cx)),
                _ => return Err(DispatchError::NotHere("removing works in the queue: move there with l or Tab")),
            },
            Command::SearchNext | Command::SearchPrevious => {
                self.step_match(command == Command::SearchNext, window, cx)?;
            }
            Command::Focus(area) => self.focus_area(area, window, cx)?,
            Command::FocusNext | Command::FocusPrevious => {
                let lyrics_shown = !self.lyrics.read(cx).is_empty();
                let order = [Area::Grid, Area::Queue, Area::Lyrics];
                let shown = |area: &Area| *area != Area::Lyrics || lyrics_shown;
                let areas: Vec<Area> = order.into_iter().filter(shown).collect();
                let at = areas.iter().position(|candidate| *candidate == area).unwrap_or(0);
                let step = if command == Command::FocusNext { 1 } else { areas.len() - 1 };
                let next = areas[(at + step) % areas.len()];
                self.focus_area(next, window, cx)?;
                self.show_cursor(next, cx);
            }
            Command::GotoPlaying => {
                let tile = self.playing_group.or(self.playing_album).ok_or(DispatchError::NothingSelected)?;
                self.end_takeover(window, cx);
                self.focus_grid(window, cx);
                self.grid.update(cx, |grid, cx| grid.select_key(tile, cx));
            }
            Command::TogglePanel(panel) => {
                let side = match panel {
                    Panel::Left => ShellSide::Left,
                    Panel::Right => ShellSide::Right,
                };
                let (takeover, left, right) = self.shell.update(cx, |shell, cx| {
                    shell.toggle(side, cx);
                    (shell.takeover(), shell.left_visible(), shell.right_visible())
                });
                match takeover {
                    // A panel in place of the grid takes the keyboard with it.
                    Some(ShellSide::Right) => window.focus(&self.queue.read(cx).focus_handle(cx), cx),
                    Some(ShellSide::Left) if !self.lyrics.read(cx).is_empty() => {
                        window.focus(&self.lyrics.read(cx).focus_handle(cx), cx)
                    }
                    Some(ShellSide::Left) => self.focus_grid(window, cx),
                    // The keyboard does not stay in a panel that went away.
                    None if (area == Area::Lyrics && !left) || (area == Area::Queue && !right) => {
                        self.focus_grid(window, cx)
                    }
                    None => {}
                }
            }
            Command::ToggleLyricsFullscreen => self.set_lyrics_fullscreen(!self.lyrics_fullscreen, window, cx)?,
            other => {
                // The dispatcher routes nothing else here.
                log::warn(format_args!("`{other}` reached the main window by mistake"));
            }
        }
        Ok(None)
    }

    /// Esc: closes what lies on top, in this order: the full-screen lyrics, a panel in
    /// place of the grid, the view a link led to, the innermost open panel of the grid.
    fn close(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) {
        if self.lyrics_fullscreen {
            self.set_lyrics_fullscreen(false, window, cx).ok();
        } else if self.end_takeover(window, cx) {
        } else if let Some(place) = self.back.pop() {
            self.go_to(place, window, cx);
        } else if area == Area::Grid {
            self.grid.update(cx, |grid, cx| grid.close_innermost(cx));
        } else {
            self.focus_grid(window, cx);
        }
    }

    /// Gives the grid its place back from a side panel shown in its place. Returns
    /// whether there was one.
    fn end_takeover(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ended = self.shell.update(cx, |shell, cx| shell.end_takeover(cx));
        if ended {
            self.focus_grid(window, cx);
        }
        ended
    }

    /// What Shift+Enter and the queue keys act on in the grid: the album of the track
    /// list or the group's row the cursor is in, or the selected tile.
    fn cursor_pick(&self, cx: &App) -> Option<Pick> {
        let grid = self.grid.read(cx);
        let album = grid.cursor_album()?;
        Some(if grid.focus() == GridFocus::Tiles && self.view_groups {
            Pick::Group { group: album }
        } else {
            Pick::Album { album }
        })
    }

    /// `n` and `N`: the next or previous tile of a filtered grid, round at the ends.
    fn step_match(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) -> Result<(), DispatchError> {
        let count = self.grid.read(cx).len();
        if !self.filtered || count == 0 {
            return Err(DispatchError::NoMatches);
        }
        let selected = self.grid.read(cx).selected();
        let target = if forward { (selected + 1) % count } else { (selected + count - 1) % count };
        self.focus_grid(window, cx);
        self.grid.update(cx, |grid, cx| grid.select(target, cx));
        Ok(())
    }

    /// Shows a message in the window for a few seconds.
    pub(crate) fn notify_user(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.center.update(cx, |center, cx| center.show_notice(text.into(), window, cx));
    }

    /// Takes up a changed config: the views and the library folders.
    pub(crate) fn config_changed(&mut self, cx: &mut Context<Self>) {
        let config = &app::state(cx).config;
        let views: Vec<SharedString> = config.views.iter().map(|view| SharedString::from(view.name.clone())).collect();
        let folders = config.library.roots.len();
        self.title.update(cx, |title, cx| title.set_views(views, cx));
        self.center.update(cx, |center, cx| center.set_folders(folders, cx));
    }

    fn grid_action(&self, action: &dyn gpui::Action, window: &mut Window, cx: &mut App) {
        self.grid.read(cx).focus_handle(cx).dispatch_action(action, window, cx);
    }

    fn focus_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.grid.read(cx).focus_handle(cx), cx);
    }

    /// The area that has the keyboard: the queue or the lyrics when they have it,
    /// else the grid, which also takes the keys while a text field has them.
    fn area(&self, window: &Window, cx: &App) -> Area {
        if self.queue.read(cx).focus_handle(cx).is_focused(window) {
            Area::Queue
        } else if self.lyrics.read(cx).focus_handle(cx).is_focused(window) {
            Area::Lyrics
        } else {
            Area::Grid
        }
    }

    /// Gives `area` the keyboard, showing its panel if it is hidden.
    fn focus_area(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) -> Result<(), DispatchError> {
        match area {
            Area::Grid => {
                self.end_takeover(window, cx);
                self.focus_grid(window, cx);
            }
            Area::Queue => {
                self.shell.update(cx, |shell, cx| shell.set_right_open(true, cx));
                window.focus(&self.queue.read(cx).focus_handle(cx), cx);
            }
            Area::Lyrics => {
                if self.lyrics.read(cx).is_empty() {
                    return Err(DispatchError::NoLyrics);
                }
                self.shell.update(cx, |shell, cx| shell.set_left_open(true, cx));
                window.focus(&self.lyrics.read(cx).focus_handle(cx), cx);
            }
        }
        Ok(())
    }

    /// Moves the keyboard cursor one step from `area`: within it, or across to the
    /// area beside it when it stands at the edge. The queue lies right of the grid and
    /// the lyrics left of it, while their panels are shown beside the grid.
    fn step(&mut self, area: Area, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let vertical = match direction {
            Direction::Down => 1,
            Direction::Up => -1,
            Direction::Left | Direction::Right => 0,
        };
        let takeover = self.shell.read(cx).takeover().is_some();
        match area {
            Area::Grid => {
                let step = match direction {
                    Direction::Left => GridStep::Left,
                    Direction::Right => GridStep::Right,
                    Direction::Up => GridStep::Up,
                    Direction::Down => GridStep::Down,
                };
                if self.grid.update(cx, |grid, cx| grid.step(step, cx)) {
                    return;
                }
                let beside = match direction {
                    Direction::Left if self.lyrics_reachable(cx) => Area::Lyrics,
                    Direction::Right if self.queue_reachable(cx) => Area::Queue,
                    _ => return,
                };
                if self.focus_area(beside, window, cx).is_ok() {
                    self.show_cursor(beside, cx);
                }
            }
            // A panel in place of the grid has nothing beside it.
            Area::Queue => match direction {
                Direction::Left if !takeover => self.focus_grid(window, cx),
                Direction::Left | Direction::Right => {}
                Direction::Up | Direction::Down => self.queue.update(cx, |queue, cx| queue.move_cursor(vertical, cx)),
            },
            Area::Lyrics => match direction {
                Direction::Right if !takeover => self.focus_grid(window, cx),
                Direction::Left | Direction::Right => {}
                Direction::Up | Direction::Down => {
                    self.lyrics.update(cx, |lyrics, cx| lyrics.move_cursor(vertical, cx));
                }
            },
        }
    }

    /// Whether the queue is on screen with something in it, for the cursor to go to.
    fn queue_reachable(&self, cx: &App) -> bool {
        self.shell.read(cx).right_visible() && !self.queue.read(cx).is_empty()
    }

    /// Whether lyrics are on screen, for the cursor to go to.
    fn lyrics_reachable(&self, cx: &App) -> bool {
        self.shell.read(cx).left_visible() && !self.lyrics.read(cx).is_empty()
    }

    /// Shows the cursor of the queue or the lyrics at once, on the playing track or
    /// the current line, instead of with the first move.
    fn show_cursor(&mut self, area: Area, cx: &mut Context<Self>) {
        match area {
            Area::Queue => self.queue.update(cx, |queue, cx| queue.move_cursor(0, cx)),
            Area::Lyrics => self.lyrics.update(cx, |lyrics, cx| lyrics.move_cursor(0, cx)),
            Area::Grid => {}
        }
    }

    /// Lays the full-screen lyrics over the window, or takes them away.
    fn set_lyrics_fullscreen(
        &mut self,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), DispatchError> {
        if shown == self.lyrics_fullscreen {
            return Ok(());
        }
        if shown && self.lyrics.read(cx).is_empty() {
            return Err(DispatchError::NoLyrics);
        }
        self.lyrics_fullscreen = shown;
        let view = shown.then(|| gpui::AnyView::from(self.screen.clone()));
        self.shell.update(cx, |shell, cx| shell.set_overlay(view, cx));
        if shown {
            // The screen follows the position only while it is shown: it catches up.
            let position = self.position;
            self.screen_lyrics.update(cx, |lyrics, cx| lyrics.set_position(position, cx));
            self.screen.update(cx, |screen, cx| screen.set_position(position, cx));
            window.focus(&self.screen.read(cx).focus_handle(cx), cx);
        } else {
            self.focus_grid(window, cx);
        }
        Ok(())
    }

    /// Lays the sheet of keys over the window, or takes it away.
    pub(crate) fn toggle_key_help(&mut self, cx: &mut Context<Self>) {
        self.key_help = !self.key_help;
        cx.notify();
    }

    /// The keymap context of what has the keyboard focus.
    fn key_context(&self, window: &Window, cx: &App) -> KeyContext {
        if self.command.read(cx).focus_handle(cx).is_focused(window) {
            return KeyContext::CommandLine;
        }
        if self.filter.read(cx).focus_handle(cx).is_focused(window) {
            return KeyContext::Filter;
        }
        if self.lyrics_fullscreen {
            return KeyContext::Global;
        }
        match self.area(window, cx) {
            Area::Grid if self.grid.read(cx).in_tracks() => KeyContext::Album,
            Area::Grid => KeyContext::Grid,
            Area::Queue => KeyContext::Queue,
            Area::Lyrics => KeyContext::Lyrics,
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stroke) = keyseq::key_stroke(&event.keystroke) else { return };
        // The sheet of keys goes with Escape or the `?` that brought it.
        let question = KeyStroke::new(Modifiers::NONE, Key::Char('?'));
        if self.key_help && (stroke == KeyStroke::plain(Key::Escape) || stroke == question) {
            cx.stop_propagation();
            self.keys.reset();
            self.toggle_key_help(cx);
            self.update_which_key(window, cx);
            return;
        }
        let alternate = keyseq::alternate_stroke(&event.keystroke);
        let context = self.key_context(window, cx);
        let step = self.keys.feed(&app::state(cx).config.keymap, context, stroke, alternate);
        match step {
            Step::Unhandled => {}
            Step::Pending => cx.stop_propagation(),
            Step::Run(resolved) => {
                cx.stop_propagation();
                for resolved in resolved {
                    dispatch::post_counted(resolved.command, resolved.count, Origin::Keymap, cx);
                }
            }
        }
        // A sequence that is bound itself runs if no key follows soon; one that only
        // starts longer bindings waits, with the which-key panel, for the next key.
        self.key_timer = self.keys.wants_timeout().then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SEQUENCE_TIMEOUT).await;
                this.update_in(cx, |this, window, cx| {
                    for resolved in this.keys.timeout() {
                        dispatch::post_counted(resolved.command, resolved.count, Origin::Keymap, cx);
                    }
                    this.update_which_key(window, cx);
                })
                .ok();
            })
        });
        self.update_which_key(window, cx);
    }

    /// Follows the keys typed: shows the which-key panel for a pending sequence once
    /// its delay has passed (at once when it is shown already), or hides it.
    fn update_which_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.keys.pending().map(|(context, typed)| (context, typed.to_vec()));
        match (pending, self.which_key.as_mut()) {
            (Some((context, typed)), Some(panel)) => {
                panel.context = context;
                panel.typed = typed;
                cx.notify();
            }
            (Some(_), None) => {
                self.which_key_timer = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(WHICH_KEY_DELAY).await;
                    this.update(cx, |this, cx| {
                        if let Some((context, typed)) = this.keys.pending() {
                            let shown = Clock::global(cx).tween(0.0, 1.0, Motion::FADE);
                            this.which_key = Some(WhichKeyPanel { context, typed: typed.to_vec(), shown });
                            cx.notify();
                        }
                    })
                    .ok();
                }));
            }
            (None, panel) => {
                self.which_key_timer = None;
                if panel.is_some() {
                    self.which_key = None;
                    cx.notify();
                }
            }
        }
    }

    fn on_grid_event(&mut self, grid: Entity<AlbumGrid>, event: &GridEvent, cx: &mut Context<Self>) {
        let post = |action, cx: &mut Context<Self>| dispatch::post(action, Origin::Window, cx);
        match event {
            GridEvent::Play(album) => post(Action::Play(self.tile_pick(*album, cx)), cx),
            GridEvent::PlayNext(album) => post(Action::Enqueue(Pick::Album { album: *album }, Placement::Next), cx),
            GridEvent::Enqueue(album) => post(Action::Enqueue(Pick::Album { album: *album }, Placement::End), cx),
            &GridEvent::TrackActivated { album, track } => post(Action::Play(Pick::AlbumTrack { album, track }), cx),
            &GridEvent::TrackPlayNext { album, track } => {
                post(Action::Enqueue(Pick::AlbumTrack { album, track }, Placement::Next), cx);
            }
            &GridEvent::TrackEnqueue { album, track } => {
                post(Action::Enqueue(Pick::AlbumTrack { album, track }, Placement::End), cx);
            }
            &GridEvent::OpenRequested(tile) => self.open_tile(&grid, tile, cx),
            &GridEvent::GroupAlbumOpenRequested { group, album } => {
                if let Some(details) = player::with(cx, |player, cx| player.album_details(album, cx)) {
                    grid.update(cx, |grid, cx| grid.open_group_album(group, album, details, cx));
                }
            }
            &GridEvent::LinkActivated { link, .. } => self.follow_link(link, cx),
            GridEvent::RangeChanged { visible, nearby } => {
                let first = visible.start;
                self.center.update(cx, |center, cx| center.set_first_visible(first, cx));
                self.load_covers(nearby, cx);
            }
            GridEvent::Selected(_) | GridEvent::Closed(_) => {}
        }
    }

    /// What a double click plays: an album, or the first album of a group tile.
    fn tile_pick(&self, key: AlbumKey, cx: &App) -> Pick {
        let is_tile = self.grid.read(cx).index_of(key).is_some();
        if self.view_groups && is_tile { Pick::Group { group: key } } else { Pick::Album { album: key } }
    }

    /// Opens a tile with what the player knows of it: an album's tracks, or a group's
    /// albums.
    fn open_tile(&mut self, grid: &Entity<AlbumGrid>, tile: AlbumKey, cx: &mut Context<Self>) {
        if !self.view_groups
            && let Some(details) = player::with(cx, |player, cx| player.album_details(tile, cx))
        {
            grid.update(cx, |grid, cx| grid.open(tile, details, cx));
        } else if let Some(details) = player::with(cx, |player, cx| player.group_details(tile, cx)) {
            grid.update(cx, |grid, cx| grid.open_group(tile, details, cx));
        }
    }

    /// Follows a link of an open album to the group it names, in its view; Esc comes
    /// back.
    fn follow_link(&mut self, link: u64, cx: &mut Context<Self>) {
        let Some(target) = player::with(cx, |player, cx| player.follow_link(link, cx)) else {
            dispatch::report(Err(DispatchError::NotHere("that link leads nowhere now")), Origin::Window, cx);
            return;
        };
        let here = self.place(cx);
        self.back.push(here);
        let there = Place { view: target.view, selected: Some(target.unit), open: Some(target.unit), inner: None };
        self.pending_place = Some(there.clone());
        if there.view.eq_ignore_ascii_case(&self.view_name) {
            self.arrive(cx);
        } else {
            self.navigating = Some(there.view.clone());
            dispatch::post(Action::Command(Command::View(there.view)), Origin::Window, cx);
        }
    }

    /// Where the grid is now.
    fn place(&self, cx: &App) -> Place {
        let grid = self.grid.read(cx);
        Place {
            view: self.view_name.clone(),
            selected: grid.selected_key(),
            open: grid.open_album(),
            inner: grid.group_album(),
        }
    }

    /// Goes back to a place: its view, then its tiles.
    fn go_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_grid(window, cx);
        let view = place.view.clone();
        self.pending_place = Some(place);
        if view.eq_ignore_ascii_case(&self.view_name) {
            self.arrive(cx);
        } else {
            self.navigating = Some(view.clone());
            dispatch::post(Action::Command(Command::View(view)), Origin::Window, cx);
        }
    }

    /// Puts the grid where a followed link or a step back wants it, once its tiles are
    /// there.
    fn arrive(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.pending_place.take() else { return };
        let grid = self.grid.clone();
        let known = place.selected.is_some_and(|key| grid.read(cx).index_of(key).is_some());
        if !known {
            return;
        }
        if let Some(selected) = place.selected {
            grid.update(cx, |grid, cx| grid.select_key(selected, cx));
        }
        match place.open {
            Some(open) if grid.read(cx).open_album() != Some(open) => self.open_tile(&grid, open, cx),
            Some(_) => {}
            None => grid.update(cx, |grid, cx| grid.close(cx)),
        }
        if let (Some(group), Some(album)) = (place.open, place.inner)
            && let Some(details) = player::with(cx, |player, cx| player.album_details(album, cx))
        {
            grid.update(cx, |grid, cx| grid.open_group_album(group, album, details, cx));
        }
    }

    /// Tells the cover provider which covers near the viewport are missing (all of
    /// them, every time the range changes), and lets go of covers far away once the
    /// grid holds many.
    fn load_covers(&mut self, nearby: &[AlbumKey], cx: &mut Context<Self>) {
        let near: HashSet<AlbumKey> = nearby.iter().copied().collect();
        let grid = self.grid.read(cx);
        let wanted: Vec<AlbumKey> = nearby.iter().copied().filter(|album| !grid.has_cover(*album)).collect();
        let far: Vec<AlbumKey> = if grid.covers().count() > COVERS_KEPT {
            grid.covers().filter(|album| !near.contains(album) && Some(*album) != self.playing_album).collect()
        } else {
            Vec::new()
        };
        if !far.is_empty() {
            self.grid.update(cx, |grid, cx| {
                for album in far {
                    grid.release_cover(album, cx);
                }
            });
        }
        // Also when nothing is missing: that replaces the wishes made before.
        let sink = CoverSink::new(cx.entity().downgrade());
        covers::with(cx, |provider, cx| provider.request(wanted, sink, cx));
    }

    // ---- the filter ----------------------------------------------------------------

    /// Carries out a command of the filter field's context, or `None` for a command
    /// that acts as anywhere else.
    fn run_in_filter(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> Option<Outcome> {
        match command {
            Command::FilterClear | Command::Close => self.clear_filter(window, cx),
            Command::Focus(Area::Grid) | Command::Activate => self.submit_filter(window, cx),
            Command::SearchNext | Command::SearchPrevious => {
                let forward = *command == Command::SearchNext;
                let count = self.grid.read(cx).len();
                if count > 0 {
                    let selected = self.grid.read(cx).selected();
                    let target = if forward { (selected + 1) % count } else { (selected + count - 1) % count };
                    self.grid.update(cx, |grid, cx| grid.select(target, cx));
                }
            }
            _ => return None,
        }
        Some(Ok(None))
    }

    /// Enter in the filter field: keeps the filter, goes to the grid and opens the
    /// first match.
    fn submit_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_grid(window, cx);
        if self.filtered && !self.grid.read(cx).is_empty() {
            self.grid.update(cx, |grid, cx| {
                grid.jump_to_first(cx);
                if grid.open_album().is_none() {
                    grid.activate(cx);
                }
            });
        }
    }

    /// Empties the filter field, shows the whole view and gives the grid the keyboard.
    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |input, cx| input.set_text("", window, cx));
        player::with(cx, |player, cx| player.filter("", cx));
        self.focus_grid(window, cx);
    }

    fn on_filter_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => {
                let text = input.read(cx).text().to_string();
                player::with(cx, |player, cx| player.filter(&text, cx));
            }
            TextInputEvent::Submitted => self.submit_filter(window, cx),
            TextInputEvent::Cancelled => self.clear_filter(window, cx),
            TextInputEvent::CompletionAccepted => {}
        }
    }

    // ---- the command line ----------------------------------------------------------

    fn open_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command.update(cx, |input, cx| input.set_text("", window, cx));
        self.center.update(cx, |center, cx| {
            center.set_hint(None, cx);
            center.set_command_open(true, cx);
        });
        window.focus(&self.command.read(cx).focus_handle(cx), cx);
        self.suggest("", cx);
    }

    fn close_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.suggestions.clear();
        self.suggestion = None;
        self.center.update(cx, |center, cx| {
            center.set_command_open(false, cx);
            center.set_suggestions(Vec::new(), None, cx);
        });
        self.focus_grid(window, cx);
    }

    /// Lists what fits the text of the command line, with nothing selected.
    fn suggest(&mut self, text: &str, cx: &mut Context<Self>) {
        let views: Vec<String> = app::state(cx).config.views.iter().map(|view| view.name.clone()).collect();
        let names: Vec<&str> = views.iter().map(String::as_str).collect();
        self.suggestions = command_line::suggestions(text, &names);
        self.suggestion = None;
        self.show_suggestions(text, cx);
    }

    /// Shows the suggestions, the dimmed completion of the selected (or the first) one
    /// and its usage.
    fn show_suggestions(&mut self, text: &str, cx: &mut Context<Self>) {
        let assist = command_line::assist(text, &self.suggestions, self.suggestion);
        self.command.update(cx, |input, cx| input.set_completion(assist.completion, cx));
        let items = self.suggestions.iter().map(command_line::item).collect();
        let selected = self.suggestion;
        self.center.update(cx, |center, cx| {
            center.set_suggestions(items, selected, cx);
            center.set_hint(assist.hint.map(|hint| Hint::Info(hint.into())), cx);
        });
    }

    /// Carries out a command of the command line's context: moving through the
    /// suggestions, running, closing.
    fn run_in_command_line(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        match command {
            Command::Close => self.close_command_line(window, cx),
            Command::Activate => self.run_command_line(window, cx),
            Command::Move(direction @ (Direction::Down | Direction::Up)) => {
                let count = self.suggestions.len();
                if count > 0 {
                    self.suggestion = Some(match (self.suggestion, direction) {
                        (None, Direction::Down) => 0,
                        (None, _) => count - 1,
                        (Some(at), Direction::Down) => (at + 1) % count,
                        (Some(at), _) => (at + count - 1) % count,
                    });
                    let text = self.command.read(cx).text().to_string();
                    self.show_suggestions(&text, cx);
                }
            }
            // Keys of the other contexts mean nothing while a command is typed.
            _ => {}
        }
        Ok(None)
    }

    /// Enter on the command line: takes the selected suggestion, or runs the text. A
    /// command taken that needs arguments stays on the line to be completed.
    fn run_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.command.read(cx).text().to_string();
        let line = match self.suggestion.and_then(|index| self.suggestions.get(index)) {
            Some(suggestion) if suggestion.line.ends_with(' ') => {
                let line = suggestion.line.clone();
                self.command.update(cx, |input, cx| input.set_text(&line, window, cx));
                self.suggest(&line, cx);
                return;
            }
            Some(suggestion) => suggestion.line.clone(),
            None => typed,
        };
        if line.trim().is_empty() {
            self.close_command_line(window, cx);
            return;
        }
        match command::parse(&line) {
            Ok(command) => {
                self.close_command_line(window, cx);
                dispatch::post(Action::Command(command), Origin::CommandLine, cx);
            }
            // The line stays open with the message, to be corrected.
            Err(error) => {
                self.center.update(cx, |center, cx| center.set_hint(Some(Hint::Error(error.to_string().into())), cx));
            }
        }
    }

    fn on_command_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = input.read(cx).text().to_string();
        match event {
            TextInputEvent::Changed | TextInputEvent::CompletionAccepted => self.suggest(&text, cx),
            TextInputEvent::Cancelled => self.close_command_line(window, cx),
            TextInputEvent::Submitted => self.run_command_line(window, cx),
        }
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sheet = self.key_help.then(|| {
            let entity = cx.entity();
            KeyHelp::new(key_sheet::sections(&app::state(cx).config.keymap), key_sheet::FOOTER)
                .on_close(move |_, cx| entity.update(cx, |this, cx| this.toggle_key_help(cx)))
        });
        let which_key = self.which_key.as_ref().map(|panel| {
            let now = Clock::global(cx).now();
            if !panel.shown.done(now) {
                window.request_animation_frame();
            }
            let keymap = &app::state(cx).config.keymap;
            let keys = key_sheet::continuations(keymap, panel.context, &panel.typed);
            let typed = key_sheet::sequence_text(&panel.typed);
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(sizes::PLAYER_BAR + sizes::GAP * 2.0 + 6.0))
                .flex()
                .justify_center()
                .child(WhichKey::new(typed, keys).shown(panel.shown.value(now)))
        });
        div()
            .size_full()
            .relative()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.shell.clone())
            .children(which_key)
            .children(sheet)
    }
}
