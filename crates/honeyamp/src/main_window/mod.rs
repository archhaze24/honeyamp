//! The main window: the layout of the UI crate filled with the grid, the queue, the
//! lyrics, the player bar and the panels, the keymap, and the `:` command line.
//!
//! Every key typed where no text is edited goes through a [`KeySequencer`] and the
//! core keymap, then the app's own [bindings](crate::bindings) for keys the keymap
//! leaves free; the commands found are [posted](dispatch::post) to the dispatcher,
//! which sends the window's own commands back to [`MainWindow::run`]. The keymap
//! context follows the keyboard cursor: the grid, the track list of the open album,
//! the queue, the lyrics, the search field or the command line.
//!
//! The cursor moves in space: `h j k l` (or the arrows) walk the covers, step down
//! from an open album's row into its tracks and out again below, and cross from the
//! grid's right edge into the queue and from its left edge into the lyrics, when those
//! panels are shown. Enter acts on whatever the cursor is on. `?` lays a sheet of the
//! keys over the window, made from the keymap.
//!
//! # Integration
//!
//! The player shows its state with [`MainWindow::set_albums`],
//! [`MainWindow::set_cover`], [`MainWindow::set_queue`],
//! [`MainWindow::set_now_playing`], [`MainWindow::set_playing`],
//! [`MainWindow::set_position`], [`MainWindow::set_volume`], [`MainWindow::set_peaks`],
//! [`MainWindow::set_spectrum`] and [`MainWindow::set_lyrics`]; while music plays,
//! [`MainWindow::set_feeder`] hands it the position and the spectrum on every frame
//! the window draws. Every key and click
//! comes back to it through the [dispatcher](crate::dispatch).

mod command_line;
mod key_sheet;
mod surface;
mod views;

use std::collections::HashSet;

use gpui::{
    App, AppContext, Bounds, Context, Entity, Focusable, KeyDownEvent, SharedString, Task, Window, WindowBounds,
    WindowHandle, WindowOptions, div, prelude::*, px, size,
};
use honeyamp_core::command::{self, Area, Change, Command, Direction, Panel, Vertical};
use honeyamp_core::keymap::Context as KeyContext;
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_core::queue::Placement;
use honeyamp_ui::album_grid::{self, AlbumGrid, AlbumKey, GridEvent, GridStep};
use honeyamp_ui::key_help::KeyHelp;
use honeyamp_ui::lyrics::{LyricsEvent, LyricsStyle, LyricsView};
use honeyamp_ui::player_bar::{PlayerBar, PlayerBarEvent};
use honeyamp_ui::queue::{QueueEvent, QueueView};
use honeyamp_ui::shell::{self, Shell, ShellSlots};
use honeyamp_ui::text_input::{TextInput, TextInputEvent};

use crate::app::{self, APP_ID};
use crate::bindings::{self, AppCommand, Bound};
use crate::covers::{self, CoverSink};
use crate::dispatch::{self, Action, DispatchError, Origin, Outcome};
use crate::keyseq::{self, KeySequencer, SEQUENCE_TIMEOUT, Step};
use crate::log;
use crate::player::{self, Pick};
pub use surface::{Feeder, FrameFeed, NowPlaying};
use views::{CenterView, Hint, NowPlayingView, TitleView};

/// The size the window opens with, in logical pixels.
const OPEN_SIZE: (f32, f32) = (1360.0, 860.0);
/// Covers the grid keeps before it lets go of those far from the viewport.
const COVERS_KEPT: usize = 240;
/// Lines a half page moves the cursor in the lyrics.
const LYRICS_HALF_PAGE: isize = 5;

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
    search: Entity<TextInput>,
    command: Entity<TextInput>,
    keys: KeySequencer,
    /// Ends a pending key sequence; replaced by every key.
    key_timer: Option<Task<()>>,
    /// The album that plays, whose cover the grid keeps.
    playing_album: Option<AlbumKey>,
    /// The albums that match the search field, and the one `n` went to last.
    matches: Vec<AlbumKey>,
    match_index: usize,
    /// Whether the format of the playing track is shown; hidden at first.
    format_info: bool,
    /// Whether the sheet of keys lies over the window.
    key_help: bool,
    /// What feeds the window on every frame while music plays, and whether the next
    /// frame's feed is asked for.
    feeder: Option<Feeder>,
    feeding: bool,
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
        let search = cx.new(|cx| TextInput::new("Search", window, cx));
        let command = cx.new(|cx| TextInput::new("", window, cx));
        let queue = cx.new(QueueView::new);
        let player_bar = cx.new(PlayerBar::new);
        let lyrics = cx.new(|cx| LyricsView::new(LyricsStyle::panel(), cx));
        let now_playing = cx.new(|cx| NowPlayingView::new(lyrics.clone(), cx));
        let title = cx.new(|cx| TitleView::new(search.clone(), views, cx));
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
                QueueEvent::RemoveRequested { entry, track } => Action::Remove(Pick::QueueTrack { entry, track }),
            };
            dispatch::post(action, Origin::Window, cx);
        })
        .detach();
        cx.subscribe(&lyrics, |_, _, event: &LyricsEvent, cx| {
            let LyricsEvent::LineActivated { time, .. } = *event;
            let position = Command::Seek(Change::To((f64::from(time) * 1000.0).round() as i64));
            dispatch::post(Action::Command(position), Origin::Window, cx);
        })
        .detach();
        cx.subscribe(&player_bar, |_, _, event: &PlayerBarEvent, cx| {
            let command = match *event {
                PlayerBarEvent::PlayPause => Command::PlayPause,
                PlayerBarEvent::Previous => Command::Previous,
                PlayerBarEvent::Next => Command::Next,
                PlayerBarEvent::Seek(seconds) => Command::Seek(Change::To((f64::from(seconds) * 1000.0) as i64)),
                PlayerBarEvent::Volume(volume) => {
                    Command::Volume(Change::To((f64::from(volume) * 100.0).round() as i64))
                }
            };
            dispatch::post(Action::Command(command), Origin::Window, cx);
        })
        .detach();
        cx.subscribe_in(&command, window, Self::on_command_event).detach();
        cx.subscribe_in(&search, window, Self::on_search_event).detach();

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
            search,
            command,
            keys: KeySequencer::new(),
            key_timer: None,
            playing_album: None,
            matches: Vec::new(),
            match_index: 0,
            format_info: false,
            key_help: false,
            feeder: None,
            feeding: false,
        };
        this.config_changed(cx);
        this
    }

    /// Carries out a command whose route is [`dispatch::Route::Window`], or `search`
    /// typed in this window.
    pub(crate) fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let area = self.area(window, cx);
        // Whether the keyboard cursor is in the open album's tracks.
        let album_open = self.grid.read(cx).in_tracks();
        match command {
            Command::CommandLine => self.open_command_line(window, cx),
            Command::Search(query) => {
                if let Some(query) = query {
                    self.search.update(cx, |input, cx| input.set_text(&query, window, cx));
                    self.find(&query, cx);
                }
                window.focus(&self.search.read(cx).focus_handle(cx), cx);
            }
            Command::Move(direction) => self.step(area, direction, window, cx),
            Command::Top | Command::Bottom => {
                let end = if command == Command::Top { isize::MIN } else { isize::MAX };
                match area {
                    Area::Grid if album_open => self.grid.update(cx, |grid, cx| grid.move_track(end, cx)),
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
                    Area::Grid if album_open => self.grid.update(cx, |grid, cx| {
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
            Command::Open => {
                if self.grid.read(cx).open_album().is_none() {
                    self.focus_grid(window, cx);
                    self.grid_action(&album_grid::ToggleAlbum, window, cx);
                }
            }
            Command::Close => {
                if self.grid.read(cx).open_album().is_some() {
                    self.grid_action(&album_grid::CloseAlbum, window, cx);
                }
            }
            Command::Activate => match area {
                Area::Grid if album_open => self.grid.update(cx, |grid, cx| grid.play_track(cx)),
                Area::Grid if self.grid.read(cx).is_empty() => return Err(DispatchError::NothingSelected),
                Area::Grid => self.grid_action(&album_grid::ToggleAlbum, window, cx),
                Area::Queue => self.queue.update(cx, |queue, cx| queue.activate_cursor(cx)),
                Area::Lyrics => self.lyrics.update(cx, |lyrics, cx| lyrics.activate_cursor(cx)),
            },
            Command::PlayNext | Command::QueueAdd => {
                let next = command == Command::PlayNext;
                match area {
                    Area::Grid if album_open => self
                        .grid
                        .update(cx, |grid, cx| if next { grid.play_track_next(cx) } else { grid.enqueue_track(cx) }),
                    Area::Grid => {
                        let album = self.grid.read(cx).selected_key().ok_or(DispatchError::NothingSelected)?;
                        let placement = if next { Placement::Next } else { Placement::End };
                        dispatch::post(Action::Enqueue(Pick::Album { album }, placement), Origin::Window, cx);
                    }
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
                let count = self.matches.len();
                if count == 0 {
                    return Err(DispatchError::NoMatches);
                }
                self.match_index = if command == Command::SearchNext {
                    (self.match_index + 1) % count
                } else {
                    (self.match_index + count - 1) % count
                };
                let album = self.matches[self.match_index];
                self.focus_grid(window, cx);
                self.grid.update(cx, |grid, cx| grid.select_key(album, cx));
            }
            Command::Focus(area) => self.focus_area(area, window, cx)?,
            Command::FocusNext => {
                let lyrics_shown = !self.lyrics.read(cx).is_empty();
                let next = match area {
                    Area::Grid => Area::Queue,
                    Area::Queue if lyrics_shown => Area::Lyrics,
                    Area::Queue | Area::Lyrics => Area::Grid,
                };
                self.focus_area(next, window, cx)?;
                self.show_cursor(next, cx);
            }
            Command::TogglePanel(panel) => {
                let (left, right) = self.shell.update(cx, |shell, cx| {
                    match panel {
                        Panel::Left => shell.set_left_open(!shell.left_open(), cx),
                        Panel::Right => shell.set_right_open(!shell.right_open(), cx),
                    }
                    (shell.left_open(), shell.right_open())
                });
                // The keyboard does not stay in a panel that went away.
                if (area == Area::Lyrics && !left) || (area == Area::Queue && !right) {
                    self.focus_grid(window, cx);
                }
            }
            other => {
                // The dispatcher routes nothing else here.
                log::warn(format_args!("`{other}` reached the main window by mistake"));
            }
        }
        Ok(None)
    }

    /// Shows a message in the window for a few seconds.
    pub(crate) fn notify_user(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.center.update(cx, |center, cx| center.show_notice(text.into(), window, cx));
    }

    /// Takes up a changed config: the views, the library folders, the waveform and the
    /// spectrum.
    pub(crate) fn config_changed(&mut self, cx: &mut Context<Self>) {
        let config = &app::state(cx).config;
        let views: Vec<SharedString> = config.views.iter().map(|view| SharedString::from(view.name.clone())).collect();
        let (waveform, spectrum) = (config.appearance.waveform, config.appearance.spectrum);
        let folders = config.library.roots.len();
        self.title.update(cx, |title, cx| title.set_views(views, cx));
        self.center.update(cx, |center, cx| center.set_folders(folders, cx));
        self.player_bar.update(cx, |bar, cx| {
            bar.set_waveform_enabled(waveform, cx);
            bar.set_spectrum_enabled(spectrum, cx);
        });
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
            Area::Grid => self.focus_grid(window, cx),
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
    /// the lyrics left of it, while their panels are shown.
    fn step(&mut self, area: Area, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let vertical = match direction {
            Direction::Down => 1,
            Direction::Up => -1,
            Direction::Left | Direction::Right => 0,
        };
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
            Area::Queue => match direction {
                Direction::Left => self.focus_grid(window, cx),
                Direction::Right => {}
                Direction::Up | Direction::Down => self.queue.update(cx, |queue, cx| queue.move_cursor(vertical, cx)),
            },
            Area::Lyrics => match direction {
                Direction::Right => self.focus_grid(window, cx),
                Direction::Left => {}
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

    /// Carries out a command of the app's own bindings.
    fn run_app(&mut self, command: AppCommand, cx: &mut Context<Self>) {
        match command {
            AppCommand::ToggleFormatInfo => {
                self.format_info = !self.format_info;
                let shown = self.format_info;
                self.player_bar.update(cx, |bar, cx| bar.set_format_shown(shown, cx));
                self.now_playing.update(cx, |view, cx| view.set_format_shown(shown, cx));
            }
        }
    }

    /// Lays the sheet of keys over the window, or takes it away.
    pub(crate) fn toggle_key_help(&mut self, cx: &mut Context<Self>) {
        self.key_help = !self.key_help;
        cx.notify();
    }

    /// Looks up what the search field holds and selects the first matching album.
    fn find(&mut self, query: &str, cx: &mut Context<Self>) {
        self.matches = if query.trim().is_empty() {
            Vec::new()
        } else {
            player::with(cx, |player, cx| player.find_albums(query, cx))
        };
        self.match_index = 0;
        if let Some(&album) = self.matches.first() {
            self.grid.update(cx, |grid, cx| grid.select_key(album, cx));
        }
    }

    /// The keymap context of what has the keyboard focus.
    fn key_context(&self, window: &Window, cx: &App) -> KeyContext {
        if self.command.read(cx).focus_handle(cx).is_focused(window) {
            return KeyContext::CommandLine;
        }
        if self.search.read(cx).focus_handle(cx).is_focused(window) {
            return KeyContext::Search;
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
            return;
        }
        let alternate = keyseq::alternate_stroke(&event.keystroke);
        let context = self.key_context(window, cx);
        let (step, bound) = {
            let keymap = &app::state(cx).config.keymap;
            let step = self.keys.feed(keymap, context, stroke, alternate);
            let bound = (step == Step::Unhandled).then(|| bindings::lookup(keymap, context, stroke, alternate));
            (step, bound.flatten())
        };
        match step {
            Step::Unhandled => match bound {
                Some(Bound::Core(command)) => {
                    cx.stop_propagation();
                    dispatch::post(Action::Command(command), Origin::Keymap, cx);
                }
                Some(Bound::App(command)) => {
                    cx.stop_propagation();
                    self.run_app(command, cx);
                }
                None => {}
            },
            Step::Pending => cx.stop_propagation(),
            Step::Run(resolved) => {
                cx.stop_propagation();
                for resolved in resolved {
                    dispatch::post_counted(resolved.command, resolved.count, Origin::Keymap, cx);
                }
            }
        }
        self.key_timer = self.keys.wants_timeout().then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SEQUENCE_TIMEOUT).await;
                this.update(cx, |this, cx| {
                    for resolved in this.keys.timeout() {
                        dispatch::post_counted(resolved.command, resolved.count, Origin::Keymap, cx);
                    }
                })
                .ok();
            })
        });
    }

    fn on_grid_event(&mut self, grid: Entity<AlbumGrid>, event: &GridEvent, cx: &mut Context<Self>) {
        let post = |action, cx: &mut Context<Self>| dispatch::post(action, Origin::Window, cx);
        match event {
            GridEvent::Play(album) => post(Action::Play(Pick::Album { album: *album }), cx),
            GridEvent::PlayNext(album) => post(Action::Enqueue(Pick::Album { album: *album }, Placement::Next), cx),
            GridEvent::Enqueue(album) => post(Action::Enqueue(Pick::Album { album: *album }, Placement::End), cx),
            &GridEvent::TrackActivated { album, track } => post(Action::Play(Pick::AlbumTrack { album, track }), cx),
            &GridEvent::TrackPlayNext { album, track } => {
                post(Action::Enqueue(Pick::AlbumTrack { album, track }, Placement::Next), cx);
            }
            &GridEvent::TrackEnqueue { album, track } => {
                post(Action::Enqueue(Pick::AlbumTrack { album, track }, Placement::End), cx);
            }
            &GridEvent::OpenRequested(album) => {
                if let Some(details) = player::with(cx, |player, cx| player.album_details(album, cx)) {
                    grid.update(cx, |grid, cx| grid.open(album, details, cx));
                }
            }
            GridEvent::RangeChanged { nearby, .. } => self.load_covers(nearby, cx),
            GridEvent::Selected(_) | GridEvent::Closed(_) => {}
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

    fn open_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command.update(cx, |input, cx| input.set_text("", window, cx));
        self.center.update(cx, |center, cx| {
            center.set_hint(None, cx);
            center.set_command_open(true, cx);
        });
        window.focus(&self.command.read(cx).focus_handle(cx), cx);
    }

    fn close_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.center.update(cx, |center, cx| center.set_command_open(false, cx));
        self.focus_grid(window, cx);
    }

    fn on_search_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed => {
                let query = input.read(cx).text().to_string();
                self.find(&query, cx);
            }
            TextInputEvent::Submitted | TextInputEvent::Cancelled => self.focus_grid(window, cx),
            TextInputEvent::CompletionAccepted => {}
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
            TextInputEvent::Changed | TextInputEvent::CompletionAccepted => {
                let help = command_line::assist(&text);
                input.update(cx, |input, cx| input.set_completion(help.completion, cx));
                self.center.update(cx, |center, cx| center.set_hint(help.hint.map(|hint| Hint::Info(hint.into())), cx));
            }
            TextInputEvent::Cancelled => self.close_command_line(window, cx),
            TextInputEvent::Submitted if text.trim().is_empty() => self.close_command_line(window, cx),
            TextInputEvent::Submitted if AppCommand::parse(&text).is_some() => {
                self.close_command_line(window, cx);
                if let Some(command) = AppCommand::parse(&text) {
                    self.run_app(command, cx);
                }
            }
            TextInputEvent::Submitted => match command::parse(&text) {
                Ok(command) => {
                    self.close_command_line(window, cx);
                    dispatch::post(Action::Command(command), Origin::CommandLine, cx);
                }
                // The line stays open with the message, to be corrected.
                Err(error) => {
                    self.center
                        .update(cx, |center, cx| center.set_hint(Some(Hint::Error(error.to_string().into())), cx));
                }
            },
        }
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.schedule_feed(window, cx);
        let sheet = self.key_help.then(|| {
            let entity = cx.entity();
            KeyHelp::new(key_sheet::sections(&app::state(cx).config.keymap), key_sheet::FOOTER)
                .on_close(move |_, cx| entity.update(cx, |this, cx| this.toggle_key_help(cx)))
        });
        div()
            .size_full()
            .relative()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.shell.clone())
            .children(sheet)
    }
}
