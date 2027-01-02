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
//! title, its tracks) and out again below. Focus shortcuts switch between areas. A
//! side panel the window is too narrow for takes the place of the grid instead; Esc
//! or its toggle brings the grid back. Enter acts on whatever the cursor is on,
//! Shift+Enter plays the album it stands for. `?` lays a sheet of the keys over the
//! window, made from the keymap.
//!
//! Following a link of an album (its artist, year or genre) switches to the view of
//! that kind with the group opened; Esc steps back to where the link was followed.
//!
//! A toast at the bottom says what a key changed when nothing else shows it
//! (`Shuffle tracks`, `Volume 45%`), and carries the window's notes and errors; it
//! gives way to the which-key panel and the command line.
//!
//! # Integration
//!
//! The player shows its state with [`MainWindow::set_filtered`] (the tiles of the
//! view, filtered or not), [`MainWindow::set_cover`], [`MainWindow::set_queue`],
//! [`MainWindow::set_now_playing`], [`MainWindow::set_playing`],
//! [`MainWindow::set_position`], [`MainWindow::set_volume`], [`MainWindow::set_peaks`],
//! [`MainWindow::set_lyrics`] and [`MainWindow::set_ui_settings`]. The spectra
//! follow the shared engine of [`honeyamp_ui::spectrum`] on their own. Every key
//! and click comes back to it through the [dispatcher](crate::dispatch).

mod about;
mod details;
mod external_playback;
mod external_queue;
pub(crate) mod feedback;
mod gesture;
pub(crate) mod grid_keys;
mod history_sync;
pub(crate) mod key_sheet;
pub(crate) mod mouse;
mod playlists;
mod popup_motion;
mod preferences;
mod settings;
pub(crate) mod setup;
pub(crate) mod source;
mod surface;
mod swipe;
pub(crate) mod tasks;
mod views;
mod welcome;

use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, DispatchPhase, Entity, Focusable, KeyDownEvent, PinchEvent,
    ScrollEvent, SharedString, Task, Window, WindowBounds, WindowHandle, WindowOptions, canvas, div, prelude::*, px,
    size,
};
use honeyamp_core::command::{Area, Change, Command, Direction, Facet, LineStep, Panel, Vertical, Zoom};
use honeyamp_core::keymap::Context as KeyContext;
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_core::queue::Placement;
use honeyamp_ui::album_grid::{self, AlbumGrid, AlbumKey, GridCursor, GridEvent, GridFocus, GridStep};
use honeyamp_ui::command_palette::{
    self, CommandPalette, PaletteCard, PaletteContent, PaletteHint, PaletteMode, PalettePick,
};
use honeyamp_ui::context_menu::ContextMenu;
use honeyamp_ui::keyboard_cursor;
use honeyamp_ui::lyrics::{LyricsEvent, LyricsStyle, LyricsView};
use honeyamp_ui::lyrics_screen::{LyricsScreen, LyricsScreenBack};
use honeyamp_ui::motion::{Clock, Motion, Spring, Tween};
use honeyamp_ui::now_playing::TrackLink;
use honeyamp_ui::player_bar::{LikePlaying, PlayerBar, PlayerBarEvent};
use honeyamp_ui::queue::{QueueEvent, QueueLink, QueueView};
use honeyamp_ui::search_popup::FooterMeter;
use honeyamp_ui::shell::{self, Shell, ShellEvent, ShellSide, ShellSlots};
use honeyamp_ui::text_input::{TextInput, TextInputEvent};
use honeyamp_ui::theme::size as sizes;
use honeyamp_ui::toast::{Toast, ToastText};
use honeyamp_ui::which_key::WhichKey;

use crate::app::{self, APP_ID};
use crate::covers::{self, CoverSink};
use crate::dispatch::{self, Action, DispatchError, Origin, Outcome};
use crate::keyseq::{self, KeySequencer, SEQUENCE_TIMEOUT, Step};
use crate::log;
use crate::palette::{self, Palette, Taken};
use crate::player::{self, BrowsePlace, LinkTarget, Pick};
use feedback::{Feedback, NOTE_TIME, STATE_TIME, ToastSlot};
pub(crate) use feedback::{Topic, Watched, queued, scanned};
pub(crate) use popup_motion::PopupMotion;
pub use surface::{Filtered, LinkTags, NowPlaying};
use views::{CenterEvent, CenterView, NowPlayingView, TitleMenu, TitleView};

/// The size the window opens with, in logical pixels.
const OPEN_SIZE: (f32, f32) = (1360.0, 860.0);
/// Lines a half page moves the cursor in the lyrics.
const LYRICS_HALF_PAGE: isize = 5;
/// How long after the first key of a sequence the which-key panel appears: someone
/// who types the whole sequence at once never sees it.
const WHICH_KEY_DELAY: Duration = Duration::from_millis(300);

/// A source covers the current local tab without discarding its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowseScreen {
    Library,
    Playlists,
    Source,
}

impl BrowseScreen {
    fn current(source: bool, playlists: bool) -> Self {
        match (source, playlists) {
            (true, _) => Self::Source,
            (false, true) => Self::Playlists,
            (false, false) => Self::Library,
        }
    }
}

enum BackTarget {
    Local(Place),
    Service,
}

/// Where the grid was, to come back to: the view, the filter, the selected tile, the
/// open one, the album open in it and the keyboard cursor.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    view: String,
    filter: String,
    selected: Option<AlbumKey>,
    open: Option<AlbumKey>,
    inner: Option<AlbumKey>,
    cursor: GridCursor,
    /// How far the grid was scrolled, to show it so again; `None` lets the grid bring
    /// the selection into view.
    scroll: Option<f32>,
    /// The area that had the keyboard, to give it back; `None` leaves it.
    focus: Option<Area>,
}

impl Place {
    fn artist_filter(mut self, text: String, config: &honeyamp_core::config::Config) -> Self {
        // Guest artists may only have a filter link. Search the library even
        // when the link was followed from a playlist.
        if config.playlist_tab() == Some(self.view.as_str()) {
            let views = &config.views;
            if let Some(view) =
                views.iter().find(|v| v.group == honeyamp_core::config::GroupBy::None).or_else(|| views.first())
            {
                self.view.clone_from(&view.name);
                self.selected = None;
            }
        }
        Self { filter: text, open: None, inner: None, cursor: GridCursor::Tiles, scroll: None, ..self }
    }

    /// A filtered-out tile can only be selected after the full view arrives.
    /// Stay in this view and leave the album or group closed.
    fn reveal(view: &str, tile: AlbumKey) -> Self {
        Self {
            view: view.into(),
            filter: String::new(),
            selected: Some(tile),
            open: None,
            inner: None,
            cursor: GridCursor::Tiles,
            scroll: None,
            focus: None,
        }
    }

    /// Whether the grid can be brought back here: it names a view. A window that has
    /// just opened has shown none yet, and asking the player for the view named ""
    /// only earns an error.
    fn can_return(&self) -> bool {
        !self.view.is_empty()
    }
}

/// The which-key panel: the keys it is shown for, and its fade.
struct WhichKeyPanel {
    service: Option<key_sheet::ServiceKeys>,
    context: KeyContext,
    typed: Vec<KeyStroke>,
    shown: Tween,
    /// Whether it is fading out, the sequence over.
    closing: bool,
}

/// A menu takes over the keyboard. Discard both the pending shortcut and its
/// hint together, including any delayed command or hint still waiting to run.
#[derive(Default)]
struct PendingKeys {
    sequence: KeySequencer,
    timeout: Option<Task<()>>,
    panel: Option<WhichKeyPanel>,
    delay: Option<Task<()>>,
}

impl PendingKeys {
    fn cancel(&mut self, clock: &Clock) {
        self.sequence.reset();
        self.timeout = None;
        self.fade_hint(clock);
    }

    fn fade_hint(&mut self, clock: &Clock) {
        self.delay = None;
        if let Some(panel) = self.panel.as_mut().filter(|panel| !panel.closing) {
            let now = clock.now();
            panel.closing = true;
            panel.shown = clock.tween_at(now, panel.shown.value(now), 0.0, Motion::FADE);
        }
    }
}

// Keep the results and text field independent of the footer spectrum. Each
// new palette owns a fresh scroll position, also used by keyboard navigation.
struct PaletteBody {
    owner: gpui::WeakEntity<MainWindow>,
    meter: Entity<FooterMeter>,
}

impl Render for PaletteBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let meter = self.meter.read(cx).clone();
        meter.clear();
        let Some(owner) = self.owner.upgrade() else { return div().into_any_element() };
        let window = owner.read(cx);
        CommandPalette::new(window.command.clone(), window.palette_content.clone())
            .meter(meter)
            .on_pick(move |pick, window, cx| {
                owner.update(cx, |this, cx| this.pick_suggestion(pick, window, cx));
            })
            .into_any_element()
    }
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
    /// The full-screen lyrics, with lyrics views of their own: beside the cover, and
    /// under the header of a narrow window.
    screen: Entity<LyricsScreen>,
    screen_lyrics: [Entity<LyricsView>; 2],
    /// Whether the full-screen lyrics were asked for (`f`). In a window too narrow for
    /// the left panel beside the grid, the left panel shown is the same screen.
    lyrics_fullscreen: bool,
    /// Whether the full-screen lyrics lie over the window (or are fading in): asked for,
    /// or standing for the left panel in a narrow window.
    screen_shown: bool,
    /// Return to the previous pane after a resize or the grid after explicit dismissal.
    screen_return: Option<Area>,
    /// The width of the window, in logical pixels.
    width: f32,
    /// The latest playback position, in seconds, even while the window is hidden.
    position: f32,
    /// Whether the platform presents frames for this window.
    visible: bool,
    /// The lyric line `seek-line` asked for last (its place and start) and when: the
    /// next one counts from it while the seek is on its way.
    line_seek: Option<(usize, f32, Instant)>,
    pub(crate) tempo: f32,
    /// The filter field of the title strip.
    filter: Entity<TextInput>,
    command: Entity<TextInput>,
    context_menu: Option<ContextMenu>,
    details: details::Details,
    keys: PendingKeys,
    awaiting_key_up: Option<String>,
    /// A wheel can move the selection out of view without hiding the keyboard outline.
    scrolled: bool,
    /// The album that plays, whose cover the grid keeps.
    playing_album: Option<AlbumKey>,
    /// The tile of the playing album's group, in a view of groups.
    playing_group: Option<AlbumKey>,
    /// The filter text of the tiles shown; a new one shows the grid from the top.
    filter_shown: String,
    tiles_view: String,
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
    restore_browse: bool,
    /// Where links were followed from, the latest last.
    back: Vec<BackTarget>,
    /// The command palette: its suggestions, whether it is open, how far it shows (it
    /// fades in rising, as the search popup does) and its height, which follows its
    /// suggestions smoothly; `None` before its first frame, which takes it at once.
    palette: Palette,
    command_open: bool,
    search: Option<Entity<crate::popup::PopupWindow>>,
    palette_shown: Tween,
    palette_height: Option<Spring>,
    /// What the palette shows, made when something changes.
    palette_content: PaletteContent,
    palette_body: Option<Entity<PaletteBody>>,
    /// Whether the About card lies over the window, and its fade; which card shows and
    /// what its keys chose.
    about: bool,
    welcome: Option<welcome::Welcome>,
    pending_package: Option<std::path::PathBuf>,
    source: source::Browser,
    device_popup: crate::api::device::Popup,
    playlists: playlists::Board,
    settings: Option<settings::Settings>,
    settings_exit: Option<settings::Exit>,
    about_shown: Tween,
    about_state: about::AboutState,
    /// The toast at the bottom, while there is one.
    toast: Option<ToastSlot>,
    /// The card that asks before the cache build.
    cache_card: tasks::CacheCard,
    scan: Option<(String, Option<Tween>)>,
    scan_finished: Option<honeyamp_ui::motion::Time>,
    player_task: Option<honeyamp_ui::task_chip::TaskChip>,
    history_card: Option<history_sync::HistoryCard>,
    /// How far the toast is let show: it gives way to the which-key panel and the
    /// command line, which take its place.
    toast_room: Tween,
    share_room: Tween,
    /// The keys waiting for their toasts, and the task that looks again when one has
    /// waited long enough for the player's answer.
    feedback: Feedback,
    feedback_timer: Option<Task<()>>,
    /// What had the keyboard before the palette opened, to give it back when it closes.
    palette_return: Option<gpui::FocusHandle>,
    /// The track shown as playing: its album, its place and its title.
    shown_track: Option<(AlbumKey, usize, SharedString)>,
    external_playback: Option<external_playback::Display>,
    external_time: Option<crate::backend::QueueTime>,
    /// The track shown when the lyrics last came, as `shown_track` names it.
    lyrics_track: Option<(AlbumKey, usize, SharedString)>,
    /// Shows that the track has no lyrics after a moment; replaced by new lyrics.
    lyrics_note_timer: Option<Task<()>>,
    lyrics_instrumental: bool,
    instrumental: honeyamp_core::command::Instrumental,
    /// Whether local or online lyrics are still being looked up.
    lyrics_fetching: bool,
    /// Tells the player where the listener is a moment after the last change.
    save_timer: Option<Task<()>>,
    /// Tells the player at once when the app quits within that moment.
    _quit_flush: Option<gpui::Subscription>,
    /// The area that had the keyboard last.
    focused_area: Area,
    /// A pinch or a modified scroll zooming the grid.
    zoom_gesture: gesture::ZoomGesture,
    panel_swipe: Option<crate::platform::panel_swipe::PanelSwipe>,
    panel_swipe_preview: Option<(ShellSide, bool)>,
    navigation_swipe_preview: Option<crate::platform::panel_swipe::SwipeSurface>,
    #[cfg(target_os = "macos")]
    panel_swipe_epoch: std::rc::Rc<std::cell::Cell<u64>>,
    /// The fade of the debug overlay (`debug`).
    debug_shown: Tween,
    /// The window, for what needs it after an update.
    window_handle: AnyWindowHandle,
}

/// How long after the last change of place the player is told it.
const SAVE_DELAY: Duration = Duration::from_millis(800);

impl MainWindow {
    /// Opens the main window.
    pub(crate) fn open(restore_browse: bool, cx: &mut App) -> Task<gpui::Result<WindowHandle<MainWindow>>> {
        let bounds = Bounds::centered(None, size(px(OPEN_SIZE.0), px(OPEN_SIZE.1)), cx);
        // Where it was last time, if anywhere.
        let (bounds, display_id) = crate::platform::window_state::placement(WindowBounds::Windowed(bounds), cx);
        #[cfg(target_os = "macos")]
        let (bounds, restore_fullscreen) = match bounds {
            WindowBounds::Fullscreen(bounds) => (WindowBounds::Windowed(bounds), true),
            bounds => (bounds, false),
        };
        let mut options = WindowOptions {
            window_bounds: Some(bounds),
            display_id,
            app_id: Some(APP_ID.to_string()),
            ..shell::window_options("honeyamp")
        };
        crate::platform::power::limit_frames(&mut options, cx);
        #[cfg(target_os = "macos")]
        let traffic_lights = options.titlebar.as_ref().and_then(|titlebar| titlebar.traffic_light_position);
        cx.open_window(options, move |window, cx| {
            #[cfg(target_os = "macos")]
            {
                crate::platform::window_actions::install_native_full_screen(window, cx, traffic_lights);
                if restore_fullscreen {
                    window.defer(cx, |window, cx| crate::platform::window_actions::enter_full_screen(window, cx));
                }
            }
            cx.new(|cx| MainWindow::new(window, restore_browse, cx))
        })
    }

    fn new(window: &mut Window, restore_browse: bool, cx: &mut Context<Self>) -> Self {
        honeyamp_ui::debug::name_window(window, cx, "main");
        cx.observe_window_visibility(window, |this, visibility, _, cx| {
            this.visible = visibility.is_visible();
            let latest = player::with(cx, |player, _| player.main_visibility(this.visible));
            if this.visible {
                if let Some((position, remaining)) = latest
                    && crate::api::external::snapshot(cx).is_none()
                {
                    this.position = position;
                    this.set_queue_remaining(remaining, cx);
                }
                this.set_position(this.position, cx);
                honeyamp_ui::spectrum::wake(cx);
            } else {
                this.queue.update(cx, |queue, _| queue.finish_replacement());
            }
        })
        .detach();
        cx.observe_global::<crate::file_share::FileShare>(|_, cx| cx.notify()).detach();
        Self::observe_sound(cx);
        cx.observe_global::<crate::updates::State>(|_, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            crate::api::plugin_focus(window.is_window_active(), cx);
            crate::panels::focus(window.is_window_active(), cx);
            if window.is_window_active() {
                // Switching apps can pause frame delivery without hiding the window.
                honeyamp_ui::spectrum::wake(cx);
            } else {
                keyboard_cursor::release(window, cx);
                this.awaiting_key_up = None;
                *cx.default_global::<keyseq::ShortcutPress>() = Default::default();
                this.keys.cancel(Clock::global(cx));
                this.title.update(cx, TitleView::close_more);
                this.set_details(false, cx);
                this.dismiss_menu(cx);
                this.center.update(cx, CenterView::cancel_order_drag);
                this.cancel_playlist_drag(cx);
                this.queue.update(cx, |queue, cx| queue.cancel_drag(cx));
                this.player_bar.update(cx, PlayerBar::cancel_pointer);
                this.screen.update(cx, |screen, cx| screen.cancel_pointer(cx));
                crate::file_share::release_file_key(None, window, cx);
            }
            this.update_panel_swipe_zones(window, cx);
        })
        .detach();
        let config = &app::state(cx).config;
        let views = config.tab_names().into_iter().map(SharedString::from).collect();

        let grid = cx.new(|cx| AlbumGrid::new(Vec::new(), cx));
        let grid_focus = grid.read(cx).focus_handle(cx);
        let filter = cx.new(|cx| TextInput::new(honeyamp_i18n::tr("app-filter"), window, cx));
        let command = cx.new(|cx| TextInput::new("", window, cx));
        let queue = cx.new(QueueView::new);
        queue.update(cx, |queue, cx| {
            set_queue_shortcut(queue, cx);
            queue.set_cover_provider(|range, rows, cx| {
                covers::with(cx, |provider, cx| provider.queue_covers(range, rows, cx))
            });
        });
        let player_bar = cx.new(PlayerBar::new);
        let lyrics = cx.new(|cx| LyricsView::new(LyricsStyle::panel(), cx));
        let screen_lyrics = [
            cx.new(|cx| LyricsView::new(LyricsStyle::full_screen(), cx)),
            cx.new(|cx| LyricsView::new(LyricsStyle::stacked(), cx)),
        ];
        let screen = cx.new(|cx| {
            let mut screen = LyricsScreen::new(screen_lyrics[0].clone(), screen_lyrics[1].clone(), cx);
            set_lyrics_back_shortcut(&mut screen, cx);
            screen
        });
        let now_playing = cx.new(|cx| NowPlayingView::new(lyrics.clone(), cx));
        let title = cx.new(|cx| TitleView::new(filter.clone(), views, cx));
        let center = cx.new(|cx| CenterView::new(grid.clone(), cx));
        let shell = cx.new(|cx| {
            let slots = ShellSlots {
                title: title.clone().into(),
                left: now_playing.clone().into(),
                center: center.clone().into(),
                right: queue.clone().into(),
                bottom: player_bar.clone().into(),
            };
            let mut shell = Shell::new(slots, cx);
            shell.set_title_underlay(title.read(cx).highlight.underlay());
            shell.set_center_overlay(center.update(cx, |center, cx| center.overlay(cx)));
            let overlay = now_playing.read(cx).overlay.clone();
            shell.set_left_overlay(overlay.draw(lyrics.clone().into()));
            shell.set_right_overlay(queue.update(cx, |queue, _| queue.marker_overlay()));
            shell.set_bottom_underlay(player_bar.read(cx).play_glow());
            shell.set_bottom_overlay(player_bar.update(cx, |bar, _| bar.spectrum_overlay()));
            // A left panel the window is too narrow for is the full-screen lyrics.
            shell.set_left_in_place(false, cx);
            shell
        });
        let width_hint = shell.read(cx).width_hint();
        let obscured = shell.read(cx).obscured();
        grid.update(cx, |grid, _| grid.set_width_hint(width_hint));
        player_bar.update(cx, |bar, _| bar.set_obscured(obscured));

        cx.subscribe_in(&grid, window, Self::on_grid_event).detach();
        cx.observe(&center, |this, _, cx| {
            // The title can paint before the center, with no second frame under reduced motion.
            this.filter.update(cx, |field, cx| field.set_placeholder(this.source.filter_hint(), cx));
            let available = if this.source.active {
                this.source.can_go_back()
            } else {
                matches!(this.back.last(), Some(BackTarget::Service))
            };
            let offline = this.source.offline_action();
            let title = this.title.read(cx);
            if title.can_go_back != available || title.offline_action != offline {
                this.title.update(cx, |title, cx| {
                    title.can_go_back = available;
                    title.offline_action = offline;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.subscribe_in(&title, window, |this, _, event: &TitleMenu, window, cx| {
            this.keys.cancel(Clock::global(cx));
            if let TitleMenu::Back = event {
                this.prepare_navigation(window, cx);
                if this.source.active {
                    this.source_back(window, cx);
                } else if matches!(this.back.last(), Some(BackTarget::Service)) {
                    this.step_back(window, cx);
                }
            }
            if let TitleMenu::SourceTab(i) = event {
                this.source_tab(*i, window, cx);
            }
            if let TitleMenu::Offline(action) = event {
                this.run_offline_action(*action, cx);
            }
            if let TitleMenu::Application(position) = event {
                this.open_application_menu(*position, window, cx);
            }
            cx.notify();
        })
        .detach();
        shell.update(cx, |shell, cx| shell.connect_cover(&player_bar, &screen, cx));
        cx.subscribe(&queue, |_, _, movement: &honeyamp_ui::queue::QueueMove, cx| {
            if crate::api::external::snapshot(cx).is_some() {
                return;
            }
            player::with(cx, |player, _| player.move_queue(movement));
        })
        .detach();
        cx.subscribe(&player_bar, |this, _, _: &LikePlaying, cx| {
            this.toggle_stream_like(None, cx);
        })
        .detach();
        cx.subscribe(&screen, |this, _, _: &LikePlaying, cx| {
            this.toggle_stream_like(None, cx);
        })
        .detach();
        cx.subscribe(&queue, |this, _, event: &QueueEvent, cx| {
            if this.external_queue_event(event, cx) {
                return;
            }
            let action = match *event {
                QueueEvent::Like(entry, row) => {
                    this.toggle_stream_like(Some((entry, row)), cx);
                    return;
                }
                QueueEvent::BrowseLibrary => Action::Command(Command::Focus(Area::Grid)),
                QueueEvent::Link { entry, link } => {
                    let album = Pick::QueueAlbum { entry };
                    let (pick, facet) = match link {
                        QueueLink::Album => (album, Facet::Album),
                        QueueLink::Artist => (album, Facet::Artist),
                        QueueLink::Year => (album, Facet::Year),
                        QueueLink::Track(track) => (Pick::QueueTrack { entry, track }, Facet::Album),
                    };
                    Action::ShowInWindow(pick, Some(facet))
                }
                QueueEvent::TrackActivated { entry, track } => Action::Play(Pick::QueueTrack { entry, track }),
                QueueEvent::RemoveRequested { entry, track: Some(track) } => {
                    Action::Remove(Pick::QueueTrack { entry, track })
                }
                QueueEvent::RemoveRequested { entry, track: None } => Action::Remove(Pick::QueueAlbum { entry }),
                QueueEvent::ContextMenu { target, position } => {
                    this.open_queue_menu(target, position, cx);
                    return;
                }
            };
            dispatch::post(action, Origin::Window, cx);
        })
        .detach();
        for view in [&lyrics, &screen_lyrics[0], &screen_lyrics[1]] {
            cx.subscribe(view, |this, view, event: &LyricsEvent, cx| match *event {
                LyricsEvent::Reading(place) => {
                    for other in [&this.lyrics, &this.screen_lyrics[0], &this.screen_lyrics[1]] {
                        if other != &view {
                            other.update(cx, |lyrics, cx| lyrics.follow_reader(place, cx));
                        }
                    }
                }
                LyricsEvent::LineActivated { index, time } => {
                    this.line_seek = Some((index, time, Instant::now()));
                    let position = Command::Seek(Change::To((f64::from(time) * 1000.0).round() as i64));
                    dispatch::post(Action::Command(position), Origin::Window, cx);
                }
                LyricsEvent::ContextMenu { line, position } => {
                    this.open_lyrics_menu(view, line, position, cx);
                }
            })
            .detach();
        }
        cx.subscribe(&player_bar, |this, _, event: &PlayerBarEvent, cx| this.on_player_event(*event, cx)).detach();
        cx.subscribe(&screen, |this, _, event: &PlayerBarEvent, cx| this.on_player_event(*event, cx)).detach();
        cx.subscribe_in(&screen, window, |this, _, _: &LyricsScreenBack, window, cx| this.close_screen(window, cx))
            .detach();
        cx.subscribe_in(&screen, window, Self::on_track_link).detach();
        cx.subscribe_in(&player_bar, window, Self::on_track_link).detach();
        cx.subscribe_in(&now_playing, window, Self::on_track_link).detach();
        cx.subscribe_in(&command, window, Self::on_command_event).detach();
        // The current values in the palette follow the player while it is open.
        cx.observe_global::<palette::LiveState>(|this, cx| {
            if this.command_open {
                let text = this.command.read(cx).text().to_string();
                this.palette.refresh_device(&text, cx);
                this.show_palette(cx);
            }
        })
        .detach();
        cx.subscribe_in(&filter, window, Self::on_filter_event).detach();
        cx.subscribe_in(&center, window, |this, _, event: &CenterEvent, window, cx| match *event {
            CenterEvent::LetterPicked(index) => {
                this.focus_grid(window, cx);
                // The letter's first row goes to the top, not the middle: the index marks
                // the letter of the row at the top. The ring still shows the landing.
                this.grid.update(cx, |grid, cx| {
                    grid.select_at_top(index, cx);
                    grid.land(true, cx);
                });
            }
        })
        .detach();

        window.focus(&grid.read(cx).focus_handle(cx), cx);
        // Cursor motion dirties the grid on every key. Its handlers read the
        // live selection, so the next press or release can use the same route.
        window.set_stable_key_target(|window, cx| {
            let root = window.root::<Self>()??;
            let this = root.read(cx);
            let grid = this.grid.read(cx);
            (this.browse_screen() == BrowseScreen::Library
                && grid.focus_handle(cx).is_focused(window)
                && !grid.is_empty()
                && this.can_focus_browser(cx)
                && !this.screen_shown
                && this.shell.read(cx).can_share_meter_frame()
                && !this.context_menu.as_ref().is_some_and(ContextMenu::is_open)
                && !this.title.read(cx).more_open()
                && !this.history_card_open()
                && !this.cache_card.is_open())
            .then(|| this.grid.entity_id())
        });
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
            screen_shown: false,
            screen_return: None,
            width: f32::from(shell::content_size(window).width),
            position: 0.0,
            visible: window.is_visible(),
            line_seek: None,
            tempo: 1.0,
            filter,
            command,
            context_menu: None,
            details: Default::default(),
            keys: PendingKeys::default(),
            awaiting_key_up: None,
            scrolled: false,
            playing_album: None,
            playing_group: None,
            filter_shown: String::new(),
            tiles_view: String::new(),
            filtered: false,
            view_groups: false,
            view_name: String::new(),
            navigating: None,
            pending_place: None,
            restore_browse,
            back: Vec::new(),
            palette: Palette::new(KeyContext::Grid, cx),
            command_open: false,
            search: None,
            palette_shown: Tween::fixed(0.0),
            palette_height: None,
            palette_content: PaletteContent::default(),
            palette_body: None,
            about: false,
            welcome: Self::initial_setup(cx),
            pending_package: None,
            playlists: playlists::Board::new(window, grid_focus, cx),
            source: Default::default(),
            device_popup: Default::default(),
            settings: None,
            settings_exit: None,
            about_shown: Tween::fixed(0.0),
            about_state: about::AboutState::default(),
            toast: None,
            cache_card: tasks::CacheCard::default(),
            scan: None,
            scan_finished: None,
            player_task: None,
            history_card: None,
            toast_room: Tween::fixed(1.0),
            share_room: Tween::fixed(0.0),
            feedback: Feedback::default(),
            feedback_timer: None,
            palette_return: None,
            shown_track: None,
            external_playback: None,
            external_time: None,
            lyrics_track: None,
            lyrics_note_timer: None,
            lyrics_instrumental: false,
            instrumental: Default::default(),
            lyrics_fetching: false,
            save_timer: None,
            _quit_flush: None,
            focused_area: Area::Grid,
            zoom_gesture: gesture::ZoomGesture::default(),
            panel_swipe: None,
            panel_swipe_preview: None,
            navigation_swipe_preview: None,
            #[cfg(target_os = "macos")]
            panel_swipe_epoch: Default::default(),
            debug_shown: Tween::fixed(if crate::profile::overlay_shown(cx) { 1.0 } else { 0.0 }),
            window_handle: window.window_handle(),
        };
        this.config_changed(window, cx);
        // A place changed just before quitting is kept too.
        let flushed = cx.entity().downgrade();
        this._quit_flush = Some(app::before_quit(cx, move |cx| {
            if let Some(view) = flushed.upgrade() {
                view.update(cx, |this, cx| {
                    if this.save_timer.is_some() {
                        this.save_now(cx);
                    }
                });
            }
        }));
        // A window that closes keeps its place at once, not after the usual pause.
        cx.on_release(|this, cx| {
            if this.grid.read(cx).visual_count().is_some() {
                covers::with(cx, |provider, _| provider.visual_covers(&[]));
            }
            if this.save_timer.is_some() {
                this.save_now(cx);
            }
        })
        .detach();
        // The panel with the keyboard lights up.
        let handles = [
            this.grid.read(cx).focus_handle(cx),
            this.queue.read(cx).focus_handle(cx),
            this.lyrics.read(cx).focus_handle(cx),
            this.now_playing.read(cx).focus_handle(cx),
        ];
        for handle in handles {
            cx.on_focus_in(&handle, window, Self::sync_focus).detach();
            cx.on_focus_out(&handle, window, |this, _, window, cx| this.sync_focus(window, cx)).detach();
        }
        // A click in the filter bypasses the filter command. Reveal its results
        // without moving focus out of the field and into the grid.
        cx.on_focus_in(&this.filter.read(cx).focus_handle(cx), window, |this, window, cx| {
            this.keys.cancel(Clock::global(cx));
            if this.panel_in_place(cx) == Some(Panel::Right) {
                this.shell.update(cx, |shell, cx| shell.end_takeover(cx));
            }
            this.sync_focus(window, cx);
            cx.notify();
        })
        .detach();
        // The keys reach the window only through what has the focus: when that is no
        // longer drawn (a panel that went with a narrower window, the grid under a panel
        // shown in its place), the focus goes where the keys belong now.
        cx.on_focus_lost(window, Self::restore_focus).detach();
        // A window narrowed past the room for the left panel turns the panel into the
        // full-screen lyrics, and back when it widens.
        cx.observe_window_bounds(window, Self::on_resize).detach();
        // A panel shown or hidden with the mouse takes or gives back the keyboard as
        // its key does.
        let shell = this.shell.clone();
        cx.subscribe_in(&shell, window, |this, _, event: &ShellEvent, window, cx| {
            this.on_shell_event(*event, window, cx)
        })
        .detach();
        this.sync_source(window, cx);
        this
    }

    fn dialog_open(&self) -> bool {
        self.settings.is_some() || self.welcome.is_some() || self.playlists.dialog.is_some()
    }

    fn palette_over_setup(&self, cx: &App) -> bool {
        self.welcome.is_some() && (self.command_open || self.active_search(cx).is_some())
    }

    fn modal_open(&self) -> bool {
        self.dialog_open() || self.command_open || self.about || self.confirming()
    }

    pub(crate) fn panel_available(&self) -> bool {
        !self.modal_open() && self.search.is_none()
    }

    pub(crate) fn can_focus_browser(&self, cx: &App) -> bool {
        // A filter command from the popup runs while the popup is fading out.
        !self.modal_open() && !crate::panels::active(cx) && self.active_search(cx).is_none()
    }

    pub(crate) fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = self.active_search(cx) {
            let focus = search.read(cx).search_focus(cx);
            window.focus(&focus, cx);
            return;
        }
        if self.command_open {
            window.focus(&self.command.read(cx).focus_handle(cx), cx);
            return;
        }
        if self.screen_shown {
            window.focus(&self.screen.read(cx).focus_handle(cx), cx);
            return;
        }
        self.restore_panel_focus(self.focused_area, window, cx);
        self.sync_focus(window, cx);
    }

    fn restore_panel_focus(&mut self, last: Area, window: &mut Window, cx: &mut Context<Self>) {
        let shell = self.shell.read(cx);
        let shown = PanelsShown {
            takeover: self.panel_in_place(cx),
            left: shell.left_visible(),
            right: shell.right_visible(),
            left_content: !self.lyrics.read(cx).is_empty() || self.now_playing.read(cx).has_links(cx),
        };
        match focus_home(last, shown) {
            Area::Queue => self.focus_queue(window, cx),
            Area::Lyrics => self.focus_left(window, cx),
            Area::Grid => self.focus_grid(window, cx),
        }
    }

    fn focus_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.queue.read(cx).focus_handle(cx), cx);
        if self.queue.read(cx).cursor().is_none() {
            self.show_cursor(Area::Queue, cx);
        }
    }

    /// A side panel was shown or hidden, by its key or with the mouse: one shown in
    /// place of the grid takes the keyboard, one that went gives it back to the grid.
    fn on_shell_event(&mut self, event: ShellEvent, window: &mut Window, cx: &mut Context<Self>) {
        let command = match event {
            ShellEvent::CloseRequested => Some(Command::CloseWindow),
            ShellEvent::MinimizeRequested => Some(Command::Minimize),
            ShellEvent::FullscreenRequested => Some(Command::ToggleFullscreen),
            ShellEvent::LeftToggled(_) | ShellEvent::RightToggled(_) => None,
        };
        if let Some(command) = command {
            dispatch::post(Action::Command(command), Origin::Window, cx);
            return;
        }
        self.panel_toggled(window, cx);
        self.update_panel_swipe_zones(window, cx);
    }

    // Keyboard toggles need the new target before the next key, even if the
    // shell has yet to emit its event. A panel behind the lyrics must wait.
    fn panel_toggled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_screen(window, cx);
        if self.screen_shown || !self.panel_available() {
            return;
        }
        let area = self.area(window, cx);
        let shell = self.shell.read(cx);
        if shell.takeover() == Some(ShellSide::Right) {
            if area != Area::Queue {
                self.focus_queue(window, cx);
            }
        } else if (area == Area::Lyrics && !shell.left_visible()) || (area == Area::Queue && !shell.right_visible()) {
            self.focus_grid(window, cx);
        }
        self.sync_focus(window, cx);
    }

    /// The side panel shown in place of the grid, if one is.
    pub(crate) fn panel_in_place(&self, cx: &App) -> Option<Panel> {
        self.shell.read(cx).takeover().map(|side| match side {
            ShellSide::Left => Panel::Left,
            ShellSide::Right => Panel::Right,
        })
    }

    /// Gives the grid its place back before a command that shows something of the
    /// browser; see [`dispatch::over_panel_in_place`].
    pub(crate) fn leave_panel_in_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_takeover(window, cx);
    }

    /// Whether the left panel is shown in place of the grid: as the full-screen lyrics.
    fn left_in_place(&self, cx: &App) -> bool {
        self.shell.read(cx).takeover() == Some(ShellSide::Left)
    }

    /// Whether the full-screen lyrics stand for the left panel of a narrow window
    /// rather than for `f`.
    fn screen_is_left_panel(&self, cx: &App) -> bool {
        self.screen_shown && !self.lyrics_fullscreen && self.left_in_place(cx)
    }

    /// Whether the full-screen lyrics show in a window too narrow for the left panel
    /// beside the grid, where they are the left panel, whatever showed them.
    fn screen_in_narrow_window(&self, cx: &App) -> bool {
        self.screen_shown && !self.shell.read(cx).left_fits()
    }

    /// The window was resized. Narrowed past the room for the left panel while the
    /// panel was beside the grid, the panel turns into the full-screen lyrics (unless
    /// they are shown already); widened again, they turn back into the panel.
    fn on_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.interrupt_panel_swipe(cx);
        self.width = f32::from(shell::content_size(window).width);
        let width = self.width;
        let beside_before = self.shell.read(cx).left_visible();
        let queue_before = self.shell.read(cx).right_visible();
        let area = self.area(window, cx);
        self.shell.update(cx, |shell, cx| shell.fit_width(width, cx));
        let shell = self.shell.read(cx);
        let gave_way = beside_before && !shell.left_visible() && shell.left_open() && shell.takeover().is_none();
        // A resize must not replace the field being edited, clear Visual,
        // or move keyboard actions away from the focused queue.
        if queue_before && !shell.right_visible() && area == Area::Queue && !self.screen_shown {
            self.shell.update(cx, |shell, cx| shell.set_right_open(true, cx));
        } else if gave_way
            && !self.screen_shown
            && self.shown_track.is_some()
            && !self.command_open
            && !self.key_context(window, cx).is_text_input()
            && self.grid.read(cx).visual_count().is_none()
        {
            self.screen_return = Some(area);
            self.shell.update(cx, |shell, cx| shell.set_left_open(true, cx));
        }
        self.sync_screen(window, cx);
        self.update_panel_swipe_zones(window, cx);
    }

    /// Lays the full-screen lyrics over the window or takes them away, as what asks for
    /// them now says: `f`, or the left panel in place of the grid. Coming, they take
    /// the keyboard. On dismissal the visible panel or grid needs it immediately,
    /// even while the screen fades out.
    fn sync_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.lyrics_fullscreen || self.left_in_place(cx);
        if wanted == self.screen_shown {
            return;
        }
        self.screen_shown = wanted;
        let keep_selection = self.screen_return == Some(Area::Lyrics);
        self.lyrics.update(cx, |lyrics, cx| {
            lyrics.suspend_cursor(wanted && keep_selection);
            if !keep_selection {
                lyrics.clear_cursor(cx);
            }
        });
        self.set_details(false, cx);
        self.title.update(cx, TitleView::close_more);
        self.player_bar.update(cx, PlayerBar::cancel_pointer);
        // Opening the screen explicitly takes the keyboard. Widening a narrow
        // window can return the lyrics to the sidebar underneath an open palette.
        if wanted && self.command_open {
            self.close_command_line(window, cx);
        }
        let view = wanted.then(|| gpui::AnyView::from(self.screen.clone()));
        self.shell.update(cx, |shell, cx| shell.set_overlay(view, cx));
        let screen_focus = self.screen.read(cx).focus_handle(cx);
        if wanted {
            let prepared_by_swipe = self.panel_swipe_preview == Some((ShellSide::Left, true)) && self.left_in_place(cx);
            self.prepare_lyrics_screen(!prepared_by_swipe, cx);
            if self.settings.is_none() && self.welcome.is_none() {
                window.focus(&screen_focus, cx);
            }
        } else {
            self.screen.update(cx, |screen, cx| screen.freeze_layout(cx));
            let back = self.screen_return.take();
            if self.command_open && self.palette_return.as_ref() == Some(&screen_focus) {
                self.palette_return = None;
            }
            if screen_focus.contains_focused(window, cx) || window.focused(cx).is_none() {
                self.restore_panel_focus(back.unwrap_or(Area::Lyrics), window, cx);
            }
        }
        self.sync_focus(window, cx);
    }

    fn prepare_lyrics_screen(&self, reset_layout: bool, cx: &mut Context<Self>) {
        // The screen follows playback only while visible, so bring it up to date.
        let position = self.position;
        for lyrics in &self.screen_lyrics {
            lyrics.update(cx, |lyrics, cx| lyrics.set_position(position, cx));
        }
        self.screen.update(cx, |screen, cx| {
            if reset_layout {
                screen.reset_layout(cx);
            }
            screen.set_position(position, cx);
        });
    }

    /// Explicit dismissal returns to the grid unless the queue covers it.
    fn close_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lyrics_fullscreen = false;
        self.screen_return = Some(Area::Grid);
        if self.left_in_place(cx) {
            self.shell.update(cx, |shell, cx| shell.end_takeover(cx));
        }
        self.sync_screen(window, cx);
    }

    /// `move` on the full-screen lyrics, which have no cursor: in a narrow window it
    /// takes the cursor up into the links of the header (up, and left or right).
    fn screen_move(&mut self, direction: Direction, cx: &mut Context<Self>) -> Outcome {
        let entered = match direction {
            Direction::Up => self.screen.update(cx, |screen, cx| screen.enter_links(true, cx)),
            Direction::Left | Direction::Right => self.screen.update(cx, |screen, cx| screen.enter_links(false, cx)),
            Direction::Down => true,
        };
        if entered { Ok(None) } else { Err(DispatchError::NotHere(honeyamp_i18n::tr("app-no-links"))) }
    }

    /// What the full-screen lyrics take themselves instead of going first or doing
    /// nothing ([`dispatch::over_fullscreen_lyrics`]): moving into the links of the
    /// header; in a narrow window, where they are the left panel, its focus key (which
    /// brings the grid back, as Esc does) and the keys to the next and previous area.
    pub(crate) fn screen_takes(&self, command: &Command, cx: &App) -> bool {
        match command {
            Command::Move(_) => self.screen.read(cx).has_links(),
            Command::HalfPage(_) | Command::Page(_) => !self.lyrics.read(cx).is_empty(),
            Command::FocusPanel(Panel::Left) => self.screen_in_narrow_window(cx),
            Command::FocusNext | Command::FocusPrevious => self.screen_is_left_panel(cx),
            _ => false,
        }
    }

    /// A key typed while the keyboard cursor is on the links of the header of the
    /// full-screen lyrics. Returns whether it was taken: left and right (and Tab) walk
    /// the links, up and down go between their rows (down from the lowest row back to
    /// the lyrics), Return follows the link or opens the button's page, Escape leaves
    /// the links.
    fn header_key(&mut self, stroke: KeyStroke, cx: &mut Context<Self>) -> bool {
        let plain = |key| stroke == KeyStroke::plain(key);
        let char = |c| stroke == KeyStroke::plain(Key::Char(c));
        let shift_tab = stroke == KeyStroke::new(Modifiers { shift: true, ..Modifiers::NONE }, Key::Tab);
        self.screen.update(cx, |screen, cx| {
            if plain(Key::Left) || char('h') || shift_tab {
                screen.move_link(-1, cx);
            } else if plain(Key::Right) || char('l') || plain(Key::Tab) {
                screen.move_link(1, cx);
            } else if plain(Key::Up) || char('k') || char('K') {
                screen.move_link_row(false, cx);
            } else if plain(Key::Down) || char('j') || char('J') {
                if !screen.move_link_row(true, cx) {
                    screen.leave_links(cx);
                }
            } else if plain(Key::Enter) {
                screen.activate_link(cx);
            } else if plain(Key::Escape) {
                screen.leave_links(cx);
            } else {
                return false;
            }
            true
        })
    }

    /// Lights the side panel that has the keyboard.
    fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_search(cx).is_some() {
            return;
        }
        let area = self.area(window, cx);
        if self.source.active {
            self.center.update(cx, |_, cx| cx.notify());
        }
        if !keep_grid_marks(area, self.screen_shown) {
            self.grid.update(cx, |grid, cx| {
                grid.clear_visual(cx);
            });
        }
        self.queue.update(cx, |queue, cx| queue.set_keyboard_focus(area == Area::Queue, cx));
        if area != self.focused_area {
            self.focused_area = area;
            self.schedule_save(cx);
        }
        let side = match area {
            Area::Queue => Some(ShellSide::Right),
            Area::Lyrics => Some(ShellSide::Left),
            Area::Grid => None,
        };
        // A panel shown in place of the grid is plainly where the keys go.
        let side = side.filter(|_| self.shell.read(cx).takeover().is_none());
        self.shell.update(cx, |shell, cx| shell.set_focused(side, cx));
    }

    /// What the user asked for in the player bar or on the full-screen lyrics.
    fn on_player_event(&mut self, event: PlayerBarEvent, cx: &mut Context<Self>) {
        let command = match event {
            PlayerBarEvent::ShowTrack => Command::GotoPlayingIn(Facet::Album),
            PlayerBarEvent::ShowScreen => Command::ToggleLyricsFullscreen,
            PlayerBarEvent::TrackMenu(position) => return self.open_playing_menu(position, cx),
            PlayerBarEvent::ToggleMute => Command::ToggleMute,
            PlayerBarEvent::Shuffle => Command::Shuffle(None),
            PlayerBarEvent::Repeat => Command::Repeat(None),
            PlayerBarEvent::PlayPause => Command::PlayPause,
            PlayerBarEvent::StopExternal => Command::Stop,
            PlayerBarEvent::Previous => Command::Previous,
            PlayerBarEvent::Next => Command::Next,
            PlayerBarEvent::Seek(seconds) => Command::Seek(Change::To((f64::from(seconds) * 1000.0) as i64)),
            PlayerBarEvent::Volume(volume) => Command::Volume(Change::To((f64::from(volume) * 100.0).round() as i64)),
        };
        dispatch::post(Action::Command(command), Origin::Window, cx);
    }

    fn browse_screen(&self) -> BrowseScreen {
        BrowseScreen::current(self.source.active, self.playlists.active)
    }

    fn visible_grid(&self) -> Option<&Entity<AlbumGrid>> {
        match self.browse_screen() {
            BrowseScreen::Source => None,
            BrowseScreen::Playlists => self.playlists.grid.as_ref(),
            BrowseScreen::Library => Some(&self.grid),
        }
    }

    fn resume_navigation(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !navigates_cursor(command) {
            return false;
        }
        let scrolled = std::mem::take(&mut self.scrolled);
        if !keyboard_cursor::show(window, cx) && !scrolled {
            return false;
        }
        if self.screen_shown || !matches!(command, Command::Move(_) | Command::FocusNext | Command::FocusPrevious) {
            return false;
        }
        match self.area(window, cx) {
            Area::Grid if self.source.active => self.reveal_source_cursor(cx),
            Area::Grid => self.visible_grid().is_some_and(|grid| grid.update(cx, |g, cx| g.reveal_hidden_cursor(cx))),
            Area::Queue => self.queue.update(cx, |queue, cx| queue.reveal_hidden_cursor(cx)),
            Area::Lyrics => {
                !self.on_links(window, cx) && self.lyrics.update(cx, |lyrics, cx| lyrics.reveal_hidden_cursor(cx))
            }
        }
    }

    /// Carries out a command whose route is [`dispatch::Route::Window`].
    pub(crate) fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        // Menu and IPC requests bypass on_key_down. Never let a new modal
        // cover a confirmation that still owns Enter, or replace a draft.
        if self.dialog_open()
            && matches!(
                command,
                Command::Settings
                    | Command::NewPlaylist
                    | Command::AddToPlaylist
                    | Command::CommandLine
                    | Command::About
                    | Command::CheckUpdates
            )
        {
            if command == Command::Settings && self.settings.is_some() {
                return Ok(None);
            }
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-dialog-open")));
        }
        if command == Command::TabList {
            if !self.panel_available() {
                return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-dialog-open")));
            }
            self.dismiss_transients(cx);
            if !self.title.update(cx, TitleView::list_tabs) {
                return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
            }
            return Ok(None);
        }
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
        let screen = self.browse_screen();
        if area == Area::Grid && !self.screen_shown {
            let handled = match screen {
                BrowseScreen::Source => self.source_command(&command, window, cx),
                BrowseScreen::Playlists => self.playlist_command(&command, window, cx),
                BrowseScreen::Library => false,
            };
            if handled {
                return Ok(None);
            }
        }
        if screen == BrowseScreen::Source && matches!(command, Command::AddToPlaylist | Command::NewPlaylist) {
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
        }
        // Whether the keyboard cursor is in a track list of the grid.
        let in_tracks = screen == BrowseScreen::Library && self.grid.read(cx).focus() == GridFocus::Tracks;
        // Acting on an existing selection is intentional, even off screen.
        // Toggling a mark still targets the cursor and needs a visible item.
        let marking = matches!(command, Command::Visual | Command::VisualRange);
        if area == Area::Queue && Self::external_queue_unavailable(&command, cx) {
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
        }
        if area == Area::Grid
            && screen == BrowseScreen::Library
            && matches!(self.key_context(window, cx), KeyContext::Grid | KeyContext::Album)
            && !self.screen_shown
            && grid_cursor_action(&command)
            && (marking
                || matches!(command, Command::ContextMenu | Command::Open | Command::Activate | Command::GotoCursor(_))
                || self.grid.read(cx).visual_count().is_none())
            && self.grid.update(cx, |grid, cx| grid.reveal_hidden_cursor(cx))
        {
            keyboard_cursor::show(window, cx);
            return Ok(None);
        }
        if area == Area::Queue
            && matches!(
                command,
                Command::CopySelection
                    | Command::Like
                    | Command::TrackWave
                    | Command::ContextMenu
                    | Command::CopyFile
                    | Command::Download
                    | Command::CopyOriginal
                    | Command::OpenFolder
                    | Command::Activate
                    | Command::Open
                    | Command::QueueRemove
                    | Command::QueueMoveUp
                    | Command::QueueMoveDown
                    | Command::Visual
                    | Command::VisualRange
            )
            && (marking || command == Command::ContextMenu || !self.queue.read(cx).visual_active())
            && self.queue.update(cx, |queue, cx| queue.reveal_hidden_cursor(cx))
        {
            keyboard_cursor::show(window, cx);
            return Ok(None);
        }
        if area == Area::Lyrics
            && matches!(
                command,
                Command::ContextMenu
                    | Command::CopySelection
                    | Command::Activate
                    | Command::Open
                    | Command::PlayFromLine
            )
            && self.lyrics.read(cx).focus_handle(cx).is_focused(window)
            && self.lyrics.update(cx, |lyrics, cx| lyrics.reveal_hidden_cursor(cx))
        {
            keyboard_cursor::show(window, cx);
            return Ok(None);
        }
        if area == Area::Queue && marking {
            if !self.queue.update(cx, |queue, cx| {
                if command == Command::VisualRange { queue.toggle_visual_range(cx) } else { queue.toggle_visual(cx) }
            }) {
                return Err(DispatchError::NothingSelected);
            }
            return Ok(None);
        }
        if area == Area::Queue && self.queue.read(cx).visual_active() {
            match command {
                Command::Close
                | Command::Activate
                | Command::Open
                | Command::QueueRemove
                | Command::QueueMoveUp
                | Command::QueueMoveDown => return self.apply_queue_range(command, cx),
                Command::OpenFolder
                | Command::CopyFile
                | Command::Download
                | Command::CopyOriginal
                | Command::CopySelection
                | Command::Like
                | Command::TrackWave => {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-single-item")));
                }
                _ => {}
            }
        }
        if area == Area::Grid && screen == BrowseScreen::Library && self.grid.read(cx).visual_count().is_some() {
            if self.navigate_selection(&command, 1, cx) {
                return Ok(None);
            }
            match command {
                Command::Close => {
                    if !self.center.update(cx, |center, cx| center.collapse_selection(cx)) {
                        self.close(area, window, cx);
                    }
                    return Ok(None);
                }
                Command::Open | Command::Activate if in_tracks => {
                    self.grid.update(cx, |grid, cx| grid.close_innermost(cx));
                    return Ok(None);
                }
                Command::PlayAlbum | Command::PlaySelection => {
                    return self.apply_visual(None, cx);
                }
                Command::PlayNext => return self.apply_visual(Some(Placement::Next), cx),
                Command::QueueAdd => return self.apply_visual(Some(Placement::End), cx),
                Command::OpenFolder
                | Command::CopyFile
                | Command::Download
                | Command::CopyOriginal
                | Command::CopySelection
                | Command::PlayFromLine => {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-single-item")));
                }
                Command::Top | Command::Bottom => {
                    let delta = if command == Command::Top { isize::MIN } else { isize::MAX };
                    self.grid.update(cx, |grid, cx| grid.visual_jump(delta, cx));
                    return Ok(None);
                }
                _ => {}
            }
        }
        if matches!(command, Command::GotoPlaying | Command::GotoPlayingTrack)
            && (self.source.active || playlists::playing_origin(cx).is_none())
            && let Some(target @ LinkTarget::Source(..)) = player::with(cx, |p, cx| p.playing_target(Facet::Album, cx))
        {
            let track = (command == Command::GotoPlayingTrack && crate::api::external::snapshot(cx).is_none())
                .then(|| {
                    player::with(cx, |p, _| {
                        let state = p.snapshot()?.state;
                        let remote = state.now_playing.as_ref()?.remote.as_ref()?;
                        Some(LinkTarget::Source((remote.provider.clone(), remote.digest), remote.id.clone(), None))
                    })
                })
                .flatten();
            self.show_target(track.unwrap_or(target), window, cx);
            return Ok(None);
        }
        if self.source.active && matches!(command, Command::GotoPlaying | Command::GotoPlayingTrack) {
            if let Some(target @ LinkTarget::Album { .. }) =
                player::with(cx, |p, cx| p.playing_target(Facet::Album, cx))
            {
                if command == Command::GotoPlaying
                    && let LinkTarget::Album { view, album, .. } = &target
                {
                    self.end_takeover(window, cx);
                    self.go_to(Place::reveal(view, *album), window, cx);
                } else {
                    self.show_target(target, window, cx);
                }
                return Ok(None);
            }
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
        }
        if matches!(command, Command::GotoPlaying | Command::GotoPlayingTrack)
            && app::state(cx).config.library.playlists
            && let Some((id, row)) = playlists::playing_origin(cx)
        {
            let entry = (command == Command::GotoPlayingTrack).then_some(row);
            self.show_target(LinkTarget::PlayingPlaylist { id, entry }, window, cx);
            return Ok(None);
        }
        match command {
            Command::Sync => self.sync_collection(cx),
            Command::KeepOffline | Command::KeepListOffline => {
                return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
            }
            Command::TrackWave => {
                if !self.track_station(self.key_context(window, cx), cx).is_some_and(|station| station.start(cx)) {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
                }
            }
            Command::LikePlaying => {
                if !self.toggle_stream_like(None, cx) {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
                }
            }
            Command::Like => {
                let handled = match area {
                    _ if self.screen_shown => self.toggle_stream_like(None, cx),
                    Area::Lyrics => self.toggle_stream_like(None, cx),
                    Area::Queue => {
                        let Some((entry, Some(track))) = self.queue.read(cx).cursor() else {
                            return Err(DispatchError::NothingSelected);
                        };
                        self.toggle_stream_like(Some((entry, track)), cx)
                    }
                    Area::Grid => screen == BrowseScreen::Source && self.like_source_item(cx),
                };
                if !handled {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
                }
            }
            Command::NewPlaylist => self.playlist_action(playlists::Action::New, window, cx),
            Command::AddToPlaylist => {
                let picks = self
                    .grid
                    .read(cx)
                    .visual_items()
                    .into_iter()
                    .map(|(album, track)| match track {
                        Some(track) => Pick::AlbumTrack { album, track },
                        None => Pick::Album { album },
                    })
                    .collect::<Vec<_>>();
                let picks = if picks.is_empty() {
                    vec![self.navigation_pick(Area::Grid, cx).ok_or(DispatchError::NothingSelected)?]
                } else {
                    picks
                };
                self.add_picks_to_playlist(picks, window, cx);
            }
            Command::SelectionOrder => {
                if area != Area::Grid || !self.center.update(cx, |center, cx| center.toggle_selection_order(cx)) {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-mark")));
                }
            }
            Command::Visual | Command::VisualRange => {
                if area != Area::Grid
                    || !self.grid.update(cx, |grid, cx| grid.toggle_visual(command == Command::VisualRange, cx))
                {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-choose")));
                }
            }
            Command::CommandLine => self.open_command_line(window, cx),
            Command::About => self.set_about(true, cx),
            Command::CheckUpdates => crate::updates::manual(cx),
            Command::Settings => self.open_settings(window, cx),
            Command::Filter(query) => {
                if self.source.active {
                    self.source.edit_filter();
                    if query.is_none() && self.source.catalog_search && self.source.searchable_list() {
                        self.set_source_scope(false, window, cx);
                    }
                    self.source.catalog_search = false;
                    self.center.update(cx, |_, cx| cx.notify());
                }
                if let Some(query) = query {
                    self.filter.update(cx, |input, cx| input.set_text(&query, window, cx));
                    if self.source.active {
                        // A starting filter is typed text. Only Enter submits a catalog search.
                        self.filter_source_list(window, cx);
                    } else {
                        player::with(cx, |player, cx| player.filter(&query, cx));
                    }
                }
                window.focus(&self.filter.read(cx).focus_handle(cx), cx);
            }
            Command::FilterClear => self.clear_filter(window, cx),
            Command::Move(direction) if self.screen_shown => return self.screen_move(direction, cx),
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
                if self.screen_shown {
                    let reader = self.screen.read(cx).reader().clone();
                    reader.update(cx, |lyrics, cx| lyrics.page_reader(pages * sign, cx));
                    return Ok(None);
                }
                match area {
                    Area::Grid if in_tracks => self.grid.update(cx, |grid, cx| grid.page_tracks(pages * sign, cx)),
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
                Area::Grid if self.grid.read(cx).is_empty() => {
                    let action = self.center.read(cx).empty_action();
                    if !action.run(cx) {
                        return Err(DispatchError::NothingSelected);
                    }
                }
                Area::Grid => {
                    self.focus_grid(window, cx);
                    self.grid.update(cx, |grid, cx| grid.activate(cx));
                }
                Area::Queue => self.queue.update(cx, |queue, cx| queue.activate_cursor(cx)),
                Area::Lyrics if self.on_links(window, cx) => {
                    self.now_playing.update(cx, |view, cx| view.activate_link(cx));
                }
                Area::Lyrics => self.lyrics.update(cx, |lyrics, cx| lyrics.activate_cursor(cx)),
            },
            Command::PlayFromLine => match area {
                // A track of an open album: from the lyric line the filter found in it.
                Area::Grid if in_tracks => {
                    let (album, track) = self.grid.read(cx).track_cursor().ok_or(DispatchError::NothingSelected)?;
                    dispatch::post(Action::PlayFromLine(Pick::AlbumTrack { album, track }), Origin::Window, cx);
                }
                Area::Lyrics if !self.on_links(window, cx) => {
                    self.lyrics.update(cx, |lyrics, cx| lyrics.activate_cursor(cx));
                }
                _ => return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-only-line"))),
            },
            Command::RevealCursor => match area {
                Area::Grid => self.grid.update(cx, |grid, cx| grid.reveal_cursor(cx)),
                Area::Queue => self.queue.update(cx, |queue, cx| queue.move_cursor(0, cx)),
                Area::Lyrics => self.lyrics.update(cx, |lyrics, cx| {
                    if lyrics.cursor().is_some() {
                        lyrics.move_cursor(0, cx);
                    }
                }),
            },
            // The left panel of a narrow window is the full-screen lyrics: its key brings
            // the grid back, as Esc does.
            Command::FocusPanel(Panel::Left) | Command::TogglePanel(Panel::Left)
                if self.screen_in_narrow_window(cx) =>
            {
                self.close_screen(window, cx);
            }
            Command::FocusPanel(panel) => {
                let area = match panel {
                    Panel::Left => Area::Lyrics,
                    Panel::Right => Area::Queue,
                };
                self.focus_area(area, window, cx)?;
                self.show_cursor(area, cx);
            }
            Command::Close => self.close(area, window, cx),
            Command::CopySelection => self.copy_at_cursor(area, window, cx),
            Command::OpenFolder => {
                let pick = self.navigation_pick(area, cx).ok_or(DispatchError::NothingSelected)?;
                return dispatch::open_folder(pick, cx);
            }
            Command::CopyFile | Command::CopyOriginal | Command::Download => {
                self.file_at_cursor(area, command, window, cx)
            }
            Command::ContextMenu => self.open_cursor_menu(area, window, cx),
            Command::ShowPlayingDetails => {
                if self.player_bar.read(cx).track().is_none() {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-silent")));
                }
                self.set_details(!self.details.open(), cx);
            }
            Command::PlayAlbum | Command::PlaySelection => {
                if area != Area::Grid {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-grid")));
                }
                let pick = self.cursor_pick(cx).ok_or(DispatchError::NothingSelected)?;
                if command == Command::PlayAlbum && matches!(pick, Pick::Group { .. }) {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-pick")));
                }
                dispatch::post(Action::Play(pick), Origin::Window, cx);
            }
            Command::LyricsFetch(_) => {
                if area != Area::Grid {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-fetch")));
                }
                let pick = match self.cursor_pick(cx).ok_or(DispatchError::NothingSelected)? {
                    Pick::Group { .. } => {
                        return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-pick-one")));
                    }
                    pick => pick,
                };
                if let Err(error) = player::with(cx, |player, cx| player.fetch_album_lyrics(pick, cx)) {
                    return Ok(Some(error.to_string()));
                }
            }
            Command::PlayNext | Command::QueueAdd => {
                let placement = if command == Command::PlayNext { Placement::Next } else { Placement::End };
                match area {
                    Area::Grid if in_tracks => self.grid.update(cx, |grid, cx| {
                        if placement == Placement::Next { grid.play_track_next(cx) } else { grid.enqueue_track(cx) }
                    }),
                    Area::Grid => match self.cursor_pick(cx).ok_or(DispatchError::NothingSelected)? {
                        Pick::Group { .. } => {
                            return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-pick-add")));
                        }
                        pick => dispatch::post(Action::Enqueue(pick, placement), Origin::Window, cx),
                    },
                    Area::Queue | Area::Lyrics => {
                        return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-pick-grid")));
                    }
                }
            }
            Command::QueueMoveUp | Command::QueueMoveDown => {
                if area != Area::Queue {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-choose-queue")));
                }
                let queue = self.queue.read(cx);
                if !queue.can_reorder() {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-shuffle-off")));
                }
                let (entry, track) = queue.cursor().ok_or(DispatchError::NothingSelected)?;
                let movement = queue
                    .step_move(entry, track, command == Command::QueueMoveDown)
                    .ok_or(DispatchError::NotHere(honeyamp_i18n::tr("app-edge")))?;
                self.queue.update(cx, |queue, cx| queue.request_reorder(movement, cx));
            }
            Command::QueueRemove => match area {
                Area::Queue => self.queue.update(cx, |queue, cx| queue.remove_at_cursor(cx)),
                _ => return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-goto-queue"))),
            },
            Command::SearchNext | Command::SearchPrevious => {
                if self.source.active {
                    self.step_source_match(command == Command::SearchNext, cx);
                } else if !self.filtered || !self.step_match(command == Command::SearchNext, cx) {
                    return Err(DispatchError::NoMatches);
                }
                self.focus_grid(window, cx);
            }
            Command::Focus(area) => {
                self.focus_area(area, window, cx)?;
                self.show_cursor(area, cx);
            }
            Command::FocusNext | Command::FocusPrevious => {
                let left_shown = !self.lyrics.read(cx).is_empty() || self.now_playing.read(cx).has_links(cx);
                let order = [Area::Grid, Area::Queue, Area::Lyrics];
                let shown = |area: &Area| *area != Area::Lyrics || left_shown;
                let areas: Vec<Area> = order.into_iter().filter(shown).collect();
                let at = areas.iter().position(|candidate| *candidate == area).unwrap_or(0);
                let step = if command == Command::FocusNext { 1 } else { areas.len() - 1 };
                let next = areas[(at + step) % areas.len()];
                self.focus_area(next, window, cx)?;
                self.show_cursor(next, cx);
            }
            Command::GotoPlayingTrack => {
                let target = player::with(cx, |p, cx| p.playing_target(Facet::Album, cx))
                    .ok_or(DispatchError::NothingSelected)?;
                self.show_target(target, window, cx);
            }
            Command::GotoPlaying if self.playlists.active => {
                let Some(LinkTarget::Album { view, album, .. }) =
                    player::with(cx, |player, cx| player.playing_target(Facet::Album, cx))
                else {
                    return Err(DispatchError::NothingSelected);
                };
                self.end_takeover(window, cx);
                self.back.push(BackTarget::Local(self.place(cx)));
                self.go_to(Place::reveal(&view, album), window, cx);
            }
            Command::GotoPlaying => {
                let tile = if self.view_groups { self.playing_group } else { self.playing_album };
                let tile = tile.ok_or(DispatchError::NothingSelected)?;
                self.end_takeover(window, cx);
                if let Some(index) = self.grid.read(cx).index_of(tile) {
                    self.focus_grid(window, cx);
                    self.grid.update(cx, |grid, cx| {
                        grid.focus_tile(index, cx);
                        grid.land(false, cx);
                    });
                } else if self.filtered
                    && self.tiles_view.eq_ignore_ascii_case(&self.view_name)
                    && (self.view_groups
                        || matches!(
                            player::with(cx, |player, cx| player.playing_target(Facet::Album, cx)),
                            Some(LinkTarget::Album { album, .. }) if album == tile
                        ))
                {
                    self.go_to(Place::reveal(&self.view_name, tile), window, cx);
                } else {
                    return Err(DispatchError::NothingSelected);
                }
            }
            Command::GotoPlayingIn(facet) => {
                let target = player::with(cx, |player, cx| player.playing_target(facet, cx))
                    .ok_or(DispatchError::NotHere(honeyamp_i18n::tr("app-missing")))?;
                self.show_target(target, window, cx);
            }
            Command::GotoCursor(facet) => {
                let pick = self.navigation_pick(area, cx).ok_or(DispatchError::NothingSelected)?;
                let target = player::with(cx, |player, cx| player.locate_related(pick, facet, cx))
                    .ok_or(DispatchError::NotHere(honeyamp_i18n::tr("app-no-view")))?;
                self.show_target(target, window, cx);
            }
            Command::TogglePanel(panel) => {
                let side = match panel {
                    Panel::Left => ShellSide::Left,
                    Panel::Right => ShellSide::Right,
                };
                self.shell.update(cx, |shell, cx| shell.toggle(side, cx));
                self.panel_toggled(window, cx);
            }
            // The same screen whatever showed it: `f` takes it away.
            Command::ToggleLyricsFullscreen => self.set_lyrics_fullscreen(!self.screen_shown, window, cx)?,
            Command::TagNotes => {
                // On a tile, or in the open album's panel (its track list included).
                if area != Area::Grid {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-tag-grid")));
                }
                if !self.grid.update(cx, |grid, cx| grid.toggle_notes(cx)) {
                    return Ok(Some(honeyamp_i18n::tr("app-no-notes").into()));
                }
            }
            Command::GotoQueueCurrent => {
                self.focus_area(Area::Queue, window, cx)?;
                self.queue.update(cx, |queue, cx| queue.cursor_to_playing(cx));
            }
            Command::GotoLyricsCurrent => {
                if self.lyrics.read(cx).is_empty() {
                    return Err(DispatchError::NoLyrics);
                }
                self.shell.update(cx, |shell, cx| shell.set_left_open(true, cx));
                if self.left_in_place(cx) {
                    // The full-screen lyrics, which follow the line sung now by themselves.
                    self.sync_screen(window, cx);
                    return Ok(None);
                }
                window.focus(&self.lyrics.read(cx).focus_handle(cx), cx);
                self.lyrics.update(cx, |lyrics, cx| lyrics.cursor_to_current(cx));
                self.sync_focus(window, cx);
            }
            Command::Back => {
                if !self.step_back(window, cx) {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-no-back")));
                }
            }
            Command::SeekLine(step) => return Ok(self.seek_line(step, 1, cx)),
            other => {
                // The dispatcher routes nothing else here.
                log::warn(format_args!("`{other}` reached the main window by mistake"));
            }
        }
        Ok(None)
    }

    /// `seek-line`: seeks to the start of the next lyric line, or of the line sung now
    /// (the one before it near that start). Instrumental gaps count as lines, and so
    /// does the start of the track before the first line. The lyrics move on as they do
    /// when the song reaches the line. Lines asked for in a row (a count, keys pressed
    /// quickly or held) go on from the line asked for last, not from where the seek has
    /// not arrived yet. At either end nothing moves. Says why without synced lyrics.
    fn seek_line(&mut self, step: LineStep, count: u32, cx: &mut Context<Self>) -> Option<String> {
        if self.screen_shown {
            let reader = self.screen.read(cx).reader().clone();
            if reader.update(cx, |lyrics, cx| lyrics.step_reader(matches!(step, LineStep::Next), count, cx)) {
                return None;
            }
        }
        let lines = self.lyrics.read(cx).line_starts();
        if !lines.iter().any(|(_, sung)| *sung) {
            return Some(honeyamp_i18n::tr("app-unsynced").into());
        }
        let stops = line_stops(&lines);
        // The line asked for last, if that was a moment ago and on these lines.
        let pending = self
            .line_seek
            .filter(|(line, time, at)| at.elapsed() < LINE_SEEK_HOLD && stops.get(*line) == Some(time))
            .map(|(line, _, _)| line);
        let Some(target) = counted_line_target(&stops, self.position, pending, step, count) else {
            // At an end: a key held there keeps counting from it, so that it stays put
            // rather than starting over from where the seek has not arrived yet.
            if let Some((_, _, at)) = self.line_seek.as_mut().filter(|_| pending.is_some()) {
                *at = Instant::now();
            }
            return None;
        };
        let time = stops[target];
        self.line_seek = Some((target, time, Instant::now()));
        let position = Command::Seek(Change::To((f64::from(time) * 1000.0).round() as i64));
        dispatch::post(Action::Command(position), Origin::Window, cx);
        None
    }

    fn apply_queue_range(&mut self, command: Command, cx: &mut Context<Self>) -> Outcome {
        let queue = self.queue.read(cx);
        match command {
            Command::Close => {}
            Command::Activate | Command::Open => {
                let (entry, track) = queue.visual_first().ok_or(DispatchError::NothingSelected)?;
                dispatch::post(Action::Play(Pick::QueueTrack { entry, track }), Origin::Window, cx);
            }
            Command::QueueRemove => {
                let entries = queue.visual_entries().ok_or(DispatchError::NothingSelected)?;
                player::with(cx, |player, cx| player.remove_entries(entries, cx))?;
            }
            Command::QueueMoveUp | Command::QueueMoveDown => {
                if !queue.can_reorder() {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-shuffle-off")));
                }
                if !queue.visual_contiguous() {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-adjacent")));
                }
                let movement = queue
                    .visual_move(command == Command::QueueMoveDown)
                    .ok_or(DispatchError::NotHere(honeyamp_i18n::tr("app-edge")))?;
                self.queue.update(cx, |queue, cx| queue.move_visual(movement, cx));
                return Ok(None);
            }
            _ => return Err(DispatchError::NothingSelected),
        }
        self.queue.update(cx, |queue, cx| queue.clear_visual(cx));
        Ok(None)
    }

    fn apply_visual(&mut self, placement: Option<Placement>, cx: &mut Context<Self>) -> Outcome {
        if placement.is_some() && crate::api::external::snapshot(cx).is_some() {
            return Err(DispatchError::DeviceControl(honeyamp_i18n::tr("external-stop-first")));
        }
        let grid = self.grid.read(cx);
        let count = grid.visual_count().ok_or(DispatchError::NothingSelected)?;
        let picks = grid
            .visual_items()
            .into_iter()
            .map(|(album, track)| match track {
                Some(track) => Pick::AlbumTrack { album, track },
                None => Pick::Album { album },
            })
            .collect();
        player::with(cx, |player, cx| player.selection(picks, placement, cx))?;
        self.grid.update(cx, |grid, cx| grid.clear_visual(cx));
        if let Some(placement) = placement {
            self.show_feedback(queued(placement, Some(count.label())), cx);
        }
        Ok(None)
    }

    fn step_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.back.pop() {
            Some(BackTarget::Local(place)) => self.go_to(place, window, cx),
            Some(BackTarget::Service) => self.source_tab(0, window, cx),
            None => return false,
        }
        true
    }

    /// Esc: closes what lies on top, in this order: the full-screen lyrics, a panel in
    /// place of the grid, the keyboard in a side panel (back to the grid), an album
    /// inside a group, the view a link led to, the remaining grid panels and the filter.
    fn close(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) {
        if self.details.open() {
            self.set_details(false, cx);
        } else if self.screen_shown {
            self.close_screen(window, cx);
        } else if self.end_takeover(window, cx) {
        } else if area != Area::Grid {
            self.focus_grid(window, cx);
        } else if (self.grid.read(cx).group_album().is_none() && self.step_back(window, cx))
            || self.grid.update(cx, |grid, cx| grid.close_innermost(cx))
        {
        } else if self.filtered {
            self.clear_filter(window, cx);
        } else {
            self.grid.update(cx, |grid, cx| grid.clear_visual(cx));
        }
    }

    /// Gives the grid its place back from a side panel shown in its place. Returns
    /// whether there was one.
    fn end_takeover(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ended = self.shell.update(cx, |shell, cx| shell.end_takeover(cx));
        if ended {
            self.sync_screen(window, cx);
            self.focus_grid(window, cx);
        }
        ended
    }

    /// What Shift+Enter and the queue keys act on in the grid: the album of the track
    /// list or the group's row the cursor is in, or the selected tile.
    fn cursor_pick(&self, cx: &App) -> Option<Pick> {
        if self.source.active {
            return None;
        }
        let grid = self.grid.read(cx);
        let album = grid.cursor_album()?;
        Some(if grid.focus() == GridFocus::Tiles && self.view_groups {
            Pick::Group { group: album }
        } else {
            Pick::Album { album }
        })
    }

    /// Navigation follows the credited track when the cursor is on a track row.
    fn navigation_pick(&self, area: Area, cx: &App) -> Option<Pick> {
        match area {
            Area::Grid if self.browse_screen() == BrowseScreen::Source => None,
            Area::Grid if self.browse_screen() == BrowseScreen::Playlists => self.playlists.navigation_pick(cx),
            Area::Grid if self.grid.read(cx).in_tracks() => {
                let (album, track) = self.grid.read(cx).track_cursor()?;
                Some(Pick::AlbumTrack { album, track })
            }
            Area::Grid => self.cursor_pick(cx),
            Area::Queue if crate::api::external::snapshot(cx).is_some() => None,
            Area::Queue => {
                let (entry, track) = self.queue.read(cx).cursor()?;
                Some(match track {
                    Some(track) => Pick::QueueTrack { entry, track },
                    None => Pick::QueueAlbum { entry },
                })
            }
            Area::Lyrics => None,
        }
    }

    /// `n` and `N`: the next or previous tile of a filtered grid, round at the ends.
    fn step_match(&self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(grid) = self.visible_grid() else { return false };
        // The last playlist tile creates a new list and never matches a filter.
        let playlists = self.browse_screen() == BrowseScreen::Playlists;
        let count = grid.read(cx).len().saturating_sub(usize::from(playlists));
        if count == 0 {
            return false;
        }
        let selected = grid.read(cx).selected();
        let target = if forward { (selected + 1).min(count) % count } else { (selected + count - 1) % count };
        grid.update(cx, |grid, cx| grid.select(target, cx));
        true
    }

    /// Shows a message in the window for a few seconds.
    pub(crate) fn notify_user(&mut self, text: String, _: &mut Window, cx: &mut Context<Self>) {
        self.show_toast(ToastText::Note(feedback::sentence(&text).into()), NOTE_TIME, cx);
    }

    /// Shows why something did not work for a few seconds, in the colour of errors.
    pub(crate) fn notify_error(&mut self, text: String, cx: &mut Context<Self>) {
        self.show_toast(ToastText::Error(feedback::sentence(&text).into()), NOTE_TIME, cx);
    }

    /// Manifest names and action titles keep their spelling, even at the start of a toast.
    pub(crate) fn notify_plugin(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        let toast = if error { ToastText::Error(text.into()) } else { ToastText::Note(text.into()) };
        self.show_toast(toast, NOTE_TIME, cx);
    }

    /// Shows what a key changed for a moment, while the window has the keyboard: a
    /// key read elsewhere (the search popup, a global hotkey, the tray) is answered
    /// where it was pressed, not in a window behind.
    pub(crate) fn show_feedback(&mut self, text: ToastText, cx: &mut Context<Self>) {
        if cx.active_window() == Some(self.window_handle) {
            self.show_toast(text, STATE_TIME, cx);
        }
    }

    /// A key asked for a change whose toast follows the player's answer: shown once
    /// the state changes, or as it is after a short wait.
    pub(crate) fn expect_feedback(&mut self, topic: Topic, cx: &mut Context<Self>) {
        // Closing the palette must not bring back a hidden message while
        // waiting for this command, even when the value hasn't changed.
        if self.toast_room.target() == 0.0 && self.toast_room.done(Clock::global(cx).now()) {
            self.toast = None;
        }
        if matches!(topic, Topic::Volume | Topic::Mute | Topic::Shuffle | Topic::Repeat)
            && crate::api::external::snapshot(cx).is_some()
        {
            self.feedback.arm_device(topic, Instant::now());
        } else if let Some(text) = self.feedback.arm(topic, Instant::now()) {
            self.show_feedback(text, cx);
        }
        self.schedule_feedback_tick(cx);
    }

    fn set_device_controls(&mut self, state: &crate::api::external::Snapshot, cx: &mut Context<Self>) {
        let commands = state.commands();
        let controls = honeyamp_ui::player_bar::DeviceControls {
            shuffle: commands.shuffle,
            repeat: commands.repeat,
            volume: commands.volume,
        };
        self.screen.update(cx, |screen, cx| screen.set_volume_available(controls.volume, cx));
        self.player_bar.update(cx, |bar, cx| bar.set_external(Some(controls), cx));
        self.set_queue_mode(if state.shuffle == Some(true) { honeyamp_i18n::tr("app-shuffle-tracks") } else { "" }, cx);
        if let Some(volume) = state.volume {
            self.set_volume(f32::from(volume) / 100., volume == 0, cx);
        }
        if let Some(mut watched) = self.feedback.watched().cloned() {
            crate::api::external::watch(&mut watched, cx);
            crate::palette::publish_state(watched.clone(), cx);
            self.set_watched(watched, cx);
        }
    }

    /// Takes the state the toasts speak of, as the player published it: the toast of
    /// a key it answers shows.
    pub(crate) fn set_watched(&mut self, mut watched: Watched, cx: &mut Context<Self>) {
        use honeyamp_core::queue::{Repeat, Shuffle};
        use honeyamp_ui::player_bar::{RepeatMode, ShuffleMode};
        if self.feedback.watched().is_some_and(|previous| previous.device != watched.device) {
            self.dismiss_device_error(cx);
        }
        // A terminal command or a config reload can change access with either dialog open.
        // Only a change in the live switch can supersede an unsubmitted setup draft.
        watched.ui.network &= !setup::pending(cx);
        if self.feedback.watched().is_some_and(|previous| previous.ui.network != watched.ui.network) {
            if let Some(settings) = &mut self.settings {
                settings.set_network(watched.ui.network);
                cx.notify();
            }
            if let Some(welcome) = &mut self.welcome {
                welcome.sync_network(watched.ui.network);
                cx.notify();
            }
        }
        let shuffle = match watched.shuffle {
            Shuffle::Off => ShuffleMode::Off,
            Shuffle::Tracks => ShuffleMode::Tracks,
            Shuffle::Albums => ShuffleMode::Albums,
        };
        let repeat = match watched.repeat {
            Repeat::Off => RepeatMode::Off,
            Repeat::All => RepeatMode::All,
            Repeat::Block => RepeatMode::Block,
            Repeat::One => RepeatMode::One,
        };
        self.player_bar.update(cx, |bar, cx| bar.set_modes(shuffle, repeat, cx));
        self.update_history_card(&watched.history_sync, cx);
        let reorder =
            watched.shuffle == honeyamp_core::queue::Shuffle::Off && crate::api::external::snapshot(cx).is_none();
        self.queue.update(cx, |queue, cx| queue.set_reorder(reorder, cx));
        if let Some(text) = self.feedback.observe(watched, Instant::now()) {
            self.show_feedback(text, cx);
        }
    }

    /// Looks again when a key has waited long enough for the player's answer.
    fn schedule_feedback_tick(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.feedback.next_tick() else {
            self.feedback_timer = None;
            return;
        };
        self.feedback_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(at.saturating_duration_since(Instant::now())).await;
            this.update(cx, |this, cx| {
                let _work = honeyamp_ui::debug::ui_work(cx, "timer: playback feedback");
                if let Some(text) = this.feedback.tick(Instant::now()) {
                    this.show_feedback(text, cx);
                }
                this.schedule_feedback_tick(cx);
            })
            .ok();
        }));
    }

    /// Shows a toast for `time`, in place of the one shown: it fades in (or stays, if
    /// one is up), and out when its time is up.
    fn show_toast(&mut self, text: ToastText, time: Duration, cx: &mut Context<Self>) {
        if matches!(text, ToastText::Error(_)) {
            self.feedback.dismiss_pending();
            self.feedback_timer = None;
            self.set_details(false, cx);
        }
        ToastSlot::show(self, |this| &mut this.toast, text, time, cx);
    }

    pub(crate) fn refresh_input_hints(&mut self, cx: &mut Context<Self>) {
        if self.command_open {
            self.show_palette(cx);
        }
        if let Some(search) = &self.search {
            search.update(cx, |popup, cx| popup.refresh_shortcuts(cx));
        }
        self.screen.update(cx, set_lyrics_back_shortcut);
        self.queue.update(cx, set_queue_shortcut);
        cx.notify();
    }

    /// Takes up a changed config: the views and the library folders.
    pub(crate) fn config_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.refresh_input_hints(cx);
        self.configure_panel_swipe(window, cx);
        self.sync_setup_folders(cx);
        if let Some(setup) = &mut self.welcome {
            setup.update_shortcuts(&app::state(cx).config);
        }
        self.refresh_lyrics_note(cx);
        let config = &app::state(cx).config;
        let views: Vec<SharedString> = config.tab_names().into_iter().map(SharedString::from).collect();
        let folders = config.library.roots.len();
        self.title.update(cx, |title, cx| title.set_views(views, cx));
        self.center.update(cx, |center, cx| center.set_folders(folders, cx));
        self.refresh_web_links(cx);
    }

    pub(crate) fn set_visual_groups(&self, members: honeyamp_ui::album_grid::GroupMembers, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, _| grid.set_visual_groups(members));
    }

    /// The group tile of the current view that holds the playing album (an artist, a
    /// genre…), `None` in a view of albums: it changes with the view.
    pub(crate) fn set_playing_group(&mut self, group: Option<AlbumKey>, cx: &mut Context<Self>) {
        if self.playing_group != group {
            self.playing_group = group;
            let album = self.playing_album;
            self.grid.update(cx, |grid, cx| grid.set_playing(album, group, cx));
        }
    }

    pub(crate) fn sync_setup_folders(&mut self, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.welcome {
            setup.sync_folders(app::state(cx).config.library.resolved_roots());
            cx.notify();
        }
    }

    /// The library has `folders` music folders now, as the player says.
    pub(crate) fn set_library_folders(&mut self, folders: usize, cx: &mut Context<Self>) {
        self.center.update(cx, |center, cx| center.set_folders(folders, cx));
    }

    fn grid_action(&self, action: &dyn gpui::Action, window: &mut Window, cx: &mut App) {
        self.grid.read(cx).focus_handle(cx).dispatch_action(action, window, cx);
    }

    fn focus_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.grid.read(cx).focus_handle(cx), cx);
    }

    /// The area that has the keyboard: the queue or the left panel (its lyrics or its
    /// links) when they have it, else the grid, which also takes the keys while a text
    /// field has them.
    fn area(&self, window: &Window, cx: &App) -> Area {
        // The palette borrows the keyboard. Keep its originating queue
        // selection alive until the chosen command has a chance to act on it.
        if self.command_open && self.command.read(cx).focus_handle(cx).is_focused(window) {
            return self.focused_area;
        }
        if self.queue.read(cx).focus_handle(cx).is_focused(window) {
            Area::Queue
        } else if self.lyrics.read(cx).focus_handle(cx).is_focused(window)
            || self.now_playing.read(cx).focus_handle(cx).is_focused(window)
        {
            Area::Lyrics
        } else if self.screen_is_left_panel(cx) && self.screen.read(cx).focus_handle(cx).contains_focused(window, cx) {
            // The full-screen lyrics standing for the left panel of a narrow window.
            Area::Lyrics
        } else {
            Area::Grid
        }
    }

    pub(crate) fn plugin_pick(&self, window: &Window, cx: &App) -> Option<Pick> {
        self.navigation_pick(self.area(window, cx), cx)
    }

    /// Whether the keyboard is on the links of the playing track in the left panel.
    fn on_links(&self, window: &Window, cx: &App) -> bool {
        self.now_playing.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Gives the left panel the keyboard: its lyrics, or the links of the playing
    /// track when there are no lyrics.
    fn focus_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // In place of the grid, the left panel is the full-screen lyrics.
        if self.left_in_place(cx) {
            self.sync_screen(window, cx);
            window.focus(&self.screen.read(cx).focus_handle(cx), cx);
            return;
        }
        if self.lyrics.read(cx).is_empty() {
            self.now_playing.update(cx, |view, cx| view.reset_link_cursor(cx));
            window.focus(&self.now_playing.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.lyrics.read(cx).focus_handle(cx), cx);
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
                if self.lyrics.read(cx).is_empty() && !self.now_playing.read(cx).has_links(cx) {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-empty-panel")));
                }
                self.shell.update(cx, |shell, cx| shell.set_left_open(true, cx));
                self.focus_left(window, cx);
            }
        }
        self.sync_focus(window, cx);
        Ok(())
    }

    fn navigate_selection(&self, command: &Command, count: u32, cx: &mut Context<Self>) -> bool {
        let delta = match command {
            Command::Move(Direction::Up | Direction::Left) => -1,
            Command::Move(Direction::Down | Direction::Right) => 1,
            Command::Page(Vertical::Up) => -5,
            Command::Page(Vertical::Down) => 5,
            Command::HalfPage(Vertical::Up) => -2,
            Command::HalfPage(Vertical::Down) => 2,
            Command::Top => isize::MIN,
            Command::Bottom => isize::MAX,
            _ => return false,
        };
        self.center.update(cx, |center, cx| center.move_selection_order(delta.saturating_mul(count as isize), cx))
    }

    /// Batch navigation within one view. Moving between lyric links and
    /// the reader still requires individual focus changes.
    pub(crate) fn counted_navigation(
        &mut self,
        command: &Command,
        count: u32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Outcome> {
        let context = self.key_context(window, cx);
        if context.is_text_input() {
            return None;
        }
        if let Command::SeekLine(step) = command {
            return Some(Ok(self.seek_line(*step, count, cx)));
        }
        match context {
            KeyContext::Grid | KeyContext::Album => {
                if self.browse_screen() != BrowseScreen::Library {
                    return None;
                }
                if self.navigate_selection(command, count, cx) {
                    return Some(Ok(None));
                }
                match command {
                    Command::Move(direction) => {
                        self.grid.update(cx, |grid, cx| grid.counted_steps(grid_step(*direction), count, cx));
                    }
                    Command::Page(direction) | Command::HalfPage(direction) if context == KeyContext::Album => {
                        let pages = if matches!(command, Command::Page(_)) { 2 } else { 1 };
                        let sign = if *direction == Vertical::Down { 1 } else { -1 };
                        self.grid.update(cx, |grid, cx| grid.page_tracks(pages * sign * count as isize, cx));
                    }
                    _ => return None,
                }
                Some(Ok(None))
            }
            KeyContext::Queue => {
                let half = self.queue.read(cx).half_page();
                let delta = match command {
                    Command::Move(Direction::Down) => 1,
                    Command::Move(Direction::Up) => -1,
                    Command::HalfPage(Vertical::Down) => half,
                    Command::HalfPage(Vertical::Up) => -half,
                    Command::Page(Vertical::Down) => 2 * half,
                    Command::Page(Vertical::Up) => -2 * half,
                    _ => return None,
                };
                self.queue.update(cx, |queue, cx| queue.move_cursor(delta * count as isize, cx));
                Some(Ok(None))
            }
            _ => None,
        }
    }

    /// Moves the keyboard cursor one step within `area`; it never leaves the area by
    /// itself (the focus keys move between areas). In the left panel the cursor goes
    /// from the first lyric line up to the links of the track, and back down.
    fn step(&mut self, area: Area, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let vertical = match direction {
            Direction::Down => 1,
            Direction::Up => -1,
            Direction::Left | Direction::Right => 0,
        };
        match area {
            Area::Grid => {
                let step = grid_step(direction);
                self.grid.update(cx, |grid, cx| grid.step(step, cx));
            }
            Area::Queue => {
                if vertical != 0 {
                    self.queue.update(cx, |queue, cx| queue.move_cursor(vertical, cx));
                } else if direction == Direction::Left {
                    self.queue.update(cx, |queue, cx| queue.fold_cursor(cx));
                }
            }
            Area::Lyrics if self.on_links(window, cx) => match direction {
                Direction::Left => self.now_playing.update(cx, |view, cx| view.move_link(-1, cx)),
                Direction::Right => self.now_playing.update(cx, |view, cx| view.move_link(1, cx)),
                // From the links of the track down to the buttons under them, row by
                // row where they wrap, then on to the first lyric line.
                Direction::Down => {
                    if !self.now_playing.update(cx, |view, cx| view.link_row_down(cx))
                        && !self.lyrics.read(cx).is_empty()
                    {
                        window.focus(&self.lyrics.read(cx).focus_handle(cx), cx);
                        self.lyrics.update(cx, |lyrics, cx| lyrics.move_cursor(isize::MIN, cx));
                    }
                }
                Direction::Up => {
                    self.now_playing.update(cx, |view, cx| view.link_row_up(cx));
                }
            },
            // The first key shows the cursor on the line sung now; the next ones move it.
            Area::Lyrics if self.lyrics.read(cx).cursor().is_none() => {
                self.lyrics.update(cx, |lyrics, cx| lyrics.cursor_to_current(cx));
            }
            Area::Lyrics => {
                let at_top = self.lyrics.read(cx).cursor() == Some(0);
                if direction == Direction::Up && at_top && self.now_playing.read(cx).has_links(cx) {
                    self.now_playing.update(cx, |view, cx| view.link_cursor_from_below(cx));
                    window.focus(&self.now_playing.read(cx).focus_handle(cx), cx);
                } else if vertical != 0 {
                    self.lyrics.update(cx, |lyrics, cx| lyrics.move_cursor(vertical, cx));
                }
            }
        }
    }

    /// Shows the cursor of the queue at once, on the playing track, instead of with the
    /// first move. The lyrics show none: focused, they go on following the song, and
    /// their cursor appears with the first move, on the line sung now.
    fn show_cursor(&mut self, area: Area, cx: &mut Context<Self>) {
        if area == Area::Queue {
            self.queue.update(cx, |queue, cx| queue.move_cursor(0, cx));
        }
    }

    /// Lays the full-screen lyrics over the window, or takes them away (also when they
    /// stand for the left panel of a narrow window).
    fn set_lyrics_fullscreen(
        &mut self,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), DispatchError> {
        if !shown {
            if self.screen_shown {
                self.close_screen(window, cx);
            }
            return Ok(());
        }
        if self.screen_shown {
            return Ok(());
        }
        // A track without lyrics still has its cover, its visual and what comes next.
        if self.playing_album.is_none() {
            return Err(DispatchError::NoLyrics);
        }
        self.lyrics_fullscreen = true;
        self.sync_screen(window, cx);
        Ok(())
    }

    /// Whether the full-screen lyrics lie over the window (their fade in is not waited
    /// for) with no command line open over them: the keys of the line (Enter, Tab)
    /// are its own, not commands for the lyrics.
    pub(crate) fn lyrics_screen_has_keys(&self) -> bool {
        self.screen_shown && !self.command_open
    }

    /// Takes the full-screen lyrics away before a command that shows something of the
    /// browser under them; they fade out while it acts. See
    /// [`dispatch::over_fullscreen_lyrics`] for which commands do.
    pub(crate) fn leave_lyrics_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen_shown {
            self.close_screen(window, cx);
        }
    }

    /// A key typed while the palette looks up the keys, before the keymap of the
    /// command line sees it. Returns whether it was taken here:
    ///
    /// - Escape takes back the key pressed or the text typed, then closes the palette;
    ///   `?` closes it too while nothing is searched for.
    /// - Backspace takes back a key pressed.
    /// - A key that types nothing and that the command line does not bind (a chord
    ///   with Control, Alt or Command, Shift with an arrow, a function key, Page Down)
    ///   is looked up: it stands in the field as its cap, and the commands bound to it
    ///   are listed.
    ///
    /// Everything else goes on: text into the field, the arrows (and Control with `j`
    /// and `k`, Tab) through the rows, Return to run the one selected.
    fn keys_palette_key(
        &mut self,
        key: (KeyStroke, Option<KeyStroke>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (stroke, _) = key;
        let text_empty = self.command.read(cx).text().is_empty();
        let searched = !text_empty || self.palette.has_chord();
        if stroke == KeyStroke::plain(Key::Escape) {
            if !searched {
                self.close_command_line(window, cx);
            } else if !self.palette.clear_chord(cx) {
                self.command.update(cx, |input, cx| input.set_text("", window, cx));
                self.palette.refresh("", cx);
            }
            self.show_palette(cx);
            return true;
        }
        if closes_key_help(stroke, searched || self.keys.sequence.is_pending()) {
            self.close_command_line(window, cx);
            return true;
        }
        if stroke == KeyStroke::plain(Key::Backspace) && self.palette.has_chord() {
            self.palette.clear_chord(cx);
            self.show_palette(cx);
            return true;
        }
        let keymap = &app::state(cx).config.keymap;
        if !lookup_chord(keymap, &self.keys.sequence, key) {
            return false;
        }
        self.command.update(cx, |input, cx| input.set_text("", window, cx));
        self.palette.press(key, cx);
        self.show_palette(cx);
        true
    }

    /// Opens the palette looking up the keys, or closes it; the `:` palette open turns
    /// into it.
    pub(crate) fn toggle_key_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_open && self.palette.mode() == PaletteMode::Keys {
            self.close_command_line(window, cx);
        } else {
            self.open_palette(PaletteMode::Keys, window, cx);
        }
    }

    /// The keymap context of what has the keyboard focus.
    fn key_context(&self, window: &Window, cx: &App) -> KeyContext {
        if self.command.read(cx).focus_handle(cx).is_focused(window) {
            return KeyContext::CommandLine;
        }
        if self.filter.read(cx).focus_handle(cx).is_focused(window) {
            return KeyContext::Filter;
        }
        if self.screen_shown {
            return KeyContext::LyricsFullscreen;
        }
        match self.area(window, cx) {
            Area::Grid => match self.browse_screen() {
                BrowseScreen::Source if self.source.in_tracks(cx) => KeyContext::Album,
                BrowseScreen::Playlists if self.playlists.in_tracks(cx) => KeyContext::Album,
                BrowseScreen::Library if self.grid.read(cx).in_tracks() => KeyContext::Album,
                _ => KeyContext::Grid,
            },
            Area::Queue => KeyContext::Queue,
            Area::Lyrics => KeyContext::Lyrics,
        }
    }

    /// Overlays get first refusal before a focused text field can handle
    /// Enter, Escape, clipboard actions or text editing shortcuts.
    pub(crate) fn intercept(event: &gpui::KeystrokeEvent, window: &mut Window, cx: &mut App) {
        let Some(Some(root)) = window.root::<Self>() else { return };
        if keyseq::native_close_key(&event.keystroke) {
            return;
        }
        if crate::panels::active(cx) {
            cx.default_global::<keyseq::ShortcutPress>().release("enter");
            return;
        }
        if cx.default_global::<keyseq::ShortcutPress>().consume_repeat(&event.keystroke.key)
            || crate::api::device::key(&event.keystroke, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        let this = root.read(cx);
        if this.dialog_open() && !this.palette_over_setup(cx) {
            if let Some((stroke, alternate)) = keyseq::read(&event.keystroke, keyseq::layout(cx), false)
                && keyseq::modal_quit(&app::state(cx).config.keymap, stroke, alternate)
            {
                cx.stop_propagation();
                dispatch::post(Action::Command(Command::Quit), Origin::Keymap, cx);
            }
            return;
        }
        if let Some(search) = this.active_search(cx).cloned() {
            if search.update(cx, |popup, cx| popup.on_keystroke(&event.keystroke, window, cx)) {
                cx.stop_propagation();
            }
            return;
        }
        let overlay = this.about
            || this.context_menu.as_ref().is_some_and(ContextMenu::is_open)
            || this.title.read(cx).more_open()
            || this.command_open
            || this.history_card_open()
            || this.cache_card.is_open();
        if overlay && root.update(cx, |this, cx| this.overlay_key(&event.keystroke, window, cx)) {
            cx.stop_propagation();
            return;
        }
        // Like the search popup, let explicit bindings win over editing actions.
        // Unhandled keys still reach the field (including its usual undo/redo).
        let context = root.read(cx).key_context(window, cx);
        if context.is_text_input() {
            root.update(cx, |this, cx| this.handle_key(&event.keystroke, false, context, window, cx));
        }
    }

    fn overlay_key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let stroke = keyseq::read(key, keyseq::layout(cx), false);
        if self.context_menu.as_ref().is_some_and(ContextMenu::is_open) {
            let context = self.key_context(window, cx);
            if let Some(menu) = self.context_menu.as_mut() {
                let consumed = mouse::menu_key(menu, key, context, window, cx);
                cx.notify();
                return consumed;
            }
            return true;
        }
        let Some((stroke, alternate)) = stroke else { return self.about || self.confirming() };
        if !self.command_open && !self.about && navigation_key(stroke.key) {
            keyboard_cursor::show(window, cx);
        }
        if (self.about || self.confirming()) && keyseq::modal_quit(&app::state(cx).config.keymap, stroke, alternate) {
            dispatch::post(Action::Command(Command::Quit), Origin::Keymap, cx);
            return true;
        }
        if self.title.read(cx).more_open() && self.title.update(cx, |title, cx| title.more_key(stroke, cx)) {
            return true;
        }
        let handled = if self.about {
            self.about_key(stroke, &key.key, window, cx)
        } else if self.confirming() && !self.command_open {
            self.cache_card_key(stroke, &key.key, cx) || self.history_card_key(stroke, cx)
        } else {
            return false;
        };
        if !handled {
            let keymap = &app::state(cx).config.keymap;
            let command = std::iter::once(stroke).chain(alternate).find_map(|key| {
                use honeyamp_core::keymap::KeyMatch;
                match keymap.lookup(KeyContext::Grid, &[key]) {
                    KeyMatch::Command(command) | KeyMatch::CommandOrPending(command) => Some(command.clone()),
                    _ => None,
                }
            });
            if let Some(
                command @ (Command::PlayPause
                | Command::Play
                | Command::Pause
                | Command::Next
                | Command::Previous
                | Command::Volume(_)
                | Command::ToggleMute),
            ) = command
            {
                if !keyseq::single_press_action(&command) || crate::file_share::claim_file_key(&key.key, window, cx) {
                    dispatch::post(Action::Command(command), Origin::Keymap, cx);
                }
            } else if keyseq::native_close_key(key) {
                return false;
            }
        }
        true
    }

    pub(crate) fn dismiss_stale_confirmations(&mut self, folders_changed: bool, cx: &mut Context<Self>) {
        self.close_cache_card(cx);
        if folders_changed {
            self.finish_history_card(false, cx);
        }
    }

    fn confirming(&self) -> bool {
        self.cache_card.is_open() || self.history_card_open()
    }

    pub(crate) fn accepts_plugin_input(&self) -> bool {
        self.welcome.is_none() && !self.settings.as_ref().is_some_and(settings::Settings::reviewing_grants)
    }

    pub(crate) fn plugin_input(&self, cx: &App) -> Option<Entity<TextInput>> {
        if self.context_menu.is_some()
            || self.title.read(cx).more_open()
            || self.about
            || self.details.open()
            || self.confirming()
        {
            return None;
        }
        if let Some(dialog) = &self.playlists.dialog {
            return dialog.plugin_input();
        }
        if let Some(settings) = &self.settings {
            return settings.plugin_input();
        }
        if let Some(search) = &self.search {
            return search.read(cx).plugin_input(cx);
        }
        Some(if self.command_open { self.command.clone() } else { self.filter.clone() })
    }

    fn cancel_playlist_drag(&self, cx: &mut App) -> bool {
        self.playlists.grid.as_ref().is_some_and(|grid| grid.update(cx, AlbumGrid::cancel_playlist_drag))
    }

    fn dismiss_transients(&mut self, cx: &mut Context<Self>) {
        self.cancel_playlist_picker();
        self.dismiss_menu(cx);
        self.title.update(cx, TitleView::close_more);
        self.keys.cancel(Clock::global(cx));
        self.set_details(false, cx);
        self.interrupt_panel_swipe(cx);
        self.center.update(cx, CenterView::cancel_order_drag);
        self.cancel_playlist_drag(cx);
        self.queue.update(cx, |queue, cx| queue.cancel_drag(cx));
        self.player_bar.update(cx, PlayerBar::cancel_pointer);
        self.screen.update(cx, |screen, cx| screen.cancel_pointer(cx));
    }

    /// A result opened from a different window must own the next key. In particular,
    /// Enter must never accept a confirmation left behind the search popup.
    pub(crate) fn prepare_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_open {
            self.close_command_line(window, cx);
        }
        self.dismiss_transients(cx);
        self.close_cache_card(cx);
        self.finish_history_card(false, cx);
        self.set_about(false, cx);
        self.grid.update(cx, |grid, cx| grid.commit_visual_range(cx));
        self.focus_grid(window, cx);
    }

    fn prepare_modal(&mut self, cx: &mut Context<Self>) {
        self.dismiss_transients(cx);
        if self.command_open {
            let (handle, this) = (self.window_handle, cx.entity());
            cx.defer(move |cx| {
                handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            if this.command_open {
                                this.close_command_line(window, cx);
                            }
                        });
                    })
                    .ok();
            });
        }
    }

    fn editing_dialog_text(&self) -> bool {
        self.playlists.editing_text()
            || self.settings.as_ref().is_some_and(|s| s.closing.is_none() && s.editing_text())
            || self.welcome.as_ref().is_some_and(|w| w.closing.is_none() && w.editing_text())
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.sequence.begin_key(crate::controller::sender(cx)) {
            self.keys.timeout = None;
            self.keys.fade_hint(Clock::global(cx));
            cx.notify();
        }
        if keyseq::pass_native_close(event, cx) {
            if !event.is_held && !crate::panels::active(cx) {
                self.native_close_binding(&event.keystroke, window, cx);
            }
            return;
        }
        // Dialog shortcuts like rename and language search bypass the key
        // sequence handler. Leave ordinary repeats inside a field alone.
        let was_editing = self.editing_dialog_text();
        self.route_key_down(event, window, cx);
        if !was_editing && self.editing_dialog_text() {
            cx.default_global::<keyseq::ShortcutPress>().entering_field(&event.keystroke);
        }
    }

    // Let only a shortcut available in the focused view override the system key.
    // Modal handlers normally consume even the keys they do nothing with.
    fn native_close_binding(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stroke) = keyseq::key_stroke(key) else { return };
        let quit = keyseq::modal_quit(&app::state(cx).config.keymap, stroke, None);
        if crate::api::device::key(key, window, cx) {
            // The device prompt posts Quit itself and ignores other Alt chords.
            if quit {
                cx.stop_propagation();
            }
            return;
        }
        if self.dialog_open() && !self.palette_over_setup(cx) {
            if quit {
                cx.stop_propagation();
                dispatch::post(Action::Command(Command::Quit), Origin::Keymap, cx);
            } else if self.welcome_shortcut(stroke, None, window, cx) {
                if self.command_open {
                    self.awaiting_key_up = Some(key.key.clone());
                }
                cx.stop_propagation();
            }
            return;
        }
        if let Some(search) = self.active_search(cx) {
            search.update(cx, |popup, cx| popup.native_close_binding(key, window, cx));
            return;
        }
        if self.about || self.confirming() || self.context_menu.as_ref().is_some_and(ContextMenu::is_open) {
            if self.overlay_key(key, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let context = self.key_context(window, cx);
        if !context.is_text_input() && self.source_field_key(key, window, cx) {
            return;
        }
        let map = &app::state(cx).config.keymap;
        if self.keys.sequence.binds(map, context, stroke)
            || self.source.active
                && !self.keys.sequence.is_pending()
                && keyseq::source_tab_key(map, context, stroke).is_some()
        {
            self.handle_key(key, false, context, window, cx);
        }
    }

    fn route_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A dismissed modal must not consume just the prefix of a new command.
        // Losing the g in ga would append the selection instead of opening Albums.
        if !event.is_held {
            self.finish_playlist_close(window, cx);
            self.finish_settings_close(window, cx);
            self.finish_welcome_close(cx);
        } else if self.welcome.as_ref().is_some_and(|state| state.closing.is_some()) {
            cx.stop_propagation();
            return;
        }
        if self.playlists.dialog.is_some() {
            self.playlist_dialog_key(&event.keystroke, event.is_held, window, cx);
            return;
        }
        if let Some(settings) = &self.settings {
            let editing = settings.editing_text();
            if let Some((stroke, _)) = keyseq::read(&event.keystroke, keyseq::layout(cx), editing) {
                if self.settings_key(stroke, event, window, cx) {
                    cx.stop_propagation();
                } else if !editing && stroke == honeyamp_core::keys::KeyStroke::plain(honeyamp_core::keys::Key::Space) {
                    self.handle_key(&event.keystroke, event.is_held, KeyContext::Grid, window, cx);
                    cx.stop_propagation();
                }
            }
            return;
        }
        if self.palette_over_setup(cx) {
            return;
        }
        if let Some(welcome) = &self.welcome {
            let editing = welcome.editing_text();
            if let Some((stroke, alternate)) = keyseq::read(&event.keystroke, keyseq::layout(cx), editing) {
                if self.welcome_key(stroke, alternate, event, window, cx) {
                    if self.command_open {
                        self.awaiting_key_up = Some(event.keystroke.key.clone());
                    }
                    cx.stop_propagation();
                } else if !editing && stroke == KeyStroke::plain(Key::Space) {
                    self.handle_key(&event.keystroke, event.is_held, KeyContext::Grid, window, cx);
                    cx.stop_propagation();
                }
            }
            return;
        }
        if self.active_search(cx).is_some() {
            return;
        }
        let context = self.key_context(window, cx);
        let retry_toast = self.can_retry() && self.toast_room.target() > 0.;
        let update_offline = self.source.offline_action() == Some(source::OfflineAction::Update)
            && matches!(context, KeyContext::Grid | KeyContext::Album);
        if (retry_toast || self.source.offline_retry() || update_offline)
            && keyseq::read(&event.keystroke, keyseq::layout(cx), false)
                .is_some_and(|(key, _)| key == KeyStroke::plain(Key::F(5)))
        {
            if !event.is_held {
                if retry_toast {
                    self.retry_toast(cx);
                } else if update_offline {
                    self.run_offline_action(source::OfflineAction::Update, cx);
                } else {
                    self.retry_offline(cx);
                }
            }
            cx.stop_propagation();
            return;
        }
        if self.source_field_key(&event.keystroke, window, cx) {
            return;
        }
        if !context.is_text_input() {
            self.handle_key(&event.keystroke, event.is_held, context, window, cx);
        }
    }

    fn handle_key(
        &mut self,
        key: &gpui::Keystroke,
        held: bool,
        context: KeyContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _work = honeyamp_ui::debug::ui_work(cx, "input: main window key");
        if self.awaiting_key_up.as_deref() == Some(key.key.as_str()) {
            cx.stop_propagation();
            return;
        }
        let layout = keyseq::layout(cx);
        let Some((stroke, alternate)) = keyseq::read(key, layout, context.is_text_input()) else {
            return;
        };
        // A slow picker must not steal the second key of a chord or open
        // over another panel. Escape cancels just the request, like a visible picker.
        if !held && self.cancel_playlist_picker() && stroke == KeyStroke::plain(Key::Escape) {
            self.awaiting_key_up = Some(key.key.clone());
            cx.stop_propagation();
            return;
        }
        if stroke == KeyStroke::plain(Key::Escape)
            && (self.center.update(cx, CenterView::cancel_order_drag)
                || self.cancel_playlist_drag(cx)
                || self.queue.update(cx, |queue, cx| queue.cancel_drag(cx))
                || self.player_bar.update(cx, PlayerBar::cancel_drag)
                || self.screen.update(cx, LyricsScreen::cancel_drag)
                || (context == KeyContext::LyricsFullscreen
                    && !self.about
                    && self.screen.update(cx, LyricsScreen::collapse_volume)))
        {
            self.awaiting_key_up = Some(key.key.clone());
            cx.stop_propagation();
            return;
        }
        if stroke == KeyStroke::plain(Key::Escape)
            && (self.panel_swipe_preview.is_some() || self.navigation_swipe_preview.is_some())
            && self.trackpad_swipe_allowed(window, cx)
        {
            self.interrupt_panel_swipe(cx);
            cx.stop_propagation();
            return;
        }
        #[cfg(not(target_os = "macos"))]
        self.cancel_pointer_swipe(cx);
        if stroke == KeyStroke::plain(Key::Escape)
            && !context.is_text_input()
            && !self.about
            && !self.cache_card.is_open()
            && !self.history_card_open()
            && !self.details.open()
            && self.keys.panel.is_none()
            && !self.screen_shown
            && !self.queue.read(cx).visual_active()
            && self.grid.read(cx).visual_count().is_none()
            && (crate::file_share::dismiss_pending(window, cx) || crate::sound::dismiss_suggestion(cx))
        {
            cx.stop_propagation();
            return;
        }
        if self.details.open() && stroke == KeyStroke::plain(Key::Escape) {
            self.set_details(false, cx);
            cx.stop_propagation();
            return;
        }
        if matches!(context, KeyContext::Grid | KeyContext::Album)
            && self.keys.sequence.allows_local_key(context)
            && !self.screen_shown
            && let Some(keys) = self.grid_keys(cx)
            && let Some(shortcut) = keys.action(stroke, &app::state(cx).config.keymap)
        {
            if keys.enabled(shortcut) {
                self.run_grid_key(shortcut, Some(&key.key), held, window, cx);
            }
            self.keys.cancel(Clock::global(cx));
            cx.stop_propagation();
            return;
        }
        // A link may take h or l on its own, but not after the leader key.
        if context == KeyContext::LyricsFullscreen
            && self.keys.sequence.allows_local_key(context)
            && !self.about
            && self.screen.read(cx).links_active()
            && self.header_key(stroke, cx)
        {
            keyboard_cursor::show(window, cx);
            cx.stop_propagation();
            self.keys.cancel(Clock::global(cx));
            return;
        }
        if context == KeyContext::CommandLine
            && !self.keys.sequence.is_pending()
            && let Some(pick) = self.palette.dig_key(stroke, cx)
        {
            cx.stop_propagation();
            if !held
                && crate::file_share::claim_file_key(&key.key, window, cx)
                && (!matches!(pick, PalettePick::Hide(_)) || !self.palette_content.reveal_selection(cx))
            {
                self.palette.change_dig(pick, cx);
                self.show_palette(cx);
            }
            return;
        }
        // Shift-Return in the palette runs the command and keeps the palette open.
        if context == KeyContext::CommandLine
            && stroke == KeyStroke::new(Modifiers { shift: true, ..Modifiers::NONE }, Key::Enter)
        {
            cx.stop_propagation();
            if !self.palette_content.reveal_selection(cx) {
                self.run_command_line(true, window, cx);
            }
            return;
        }
        // The palette looking up the keys takes the keys it looks up.
        if context == KeyContext::CommandLine
            && self.palette.mode() == PaletteMode::Keys
            && self.keys_palette_key((stroke, alternate), window, cx)
        {
            cx.stop_propagation();
            self.keys.cancel(Clock::global(cx));
            return;
        }
        if self.source.active
            && context == KeyContext::Filter
            && !self.keys.sequence.is_pending()
            && let Some(cmd) = keyseq::source_tab_key(&app::state(cx).config.keymap, context, stroke)
        {
            if cmd == Command::Filter(None) && self.source.searchable_list() {
                self.set_source_scope(false, window, cx);
            } else if self.source_shortcut_allowed(KeyContext::Grid, &cmd, cx) {
                self.resume_navigation(&cmd, window, cx);
                dispatch::post(Action::Command(cmd), Origin::Keymap, cx);
            }
            cx.stop_propagation();
            return;
        }
        // A key may move the cursor without the grid saying so (within a track list).
        self.schedule_save(cx);
        let base = &app::state(cx).config.keymap;
        let service =
            (self.source.active && self.keys.sequence.is_pending()).then(|| self.source.tab_keys(base, context));
        let map = service.as_ref().unwrap_or(base);
        let (step, wait_for_release) = self.keys.sequence.feed_press(map, context, stroke, alternate);
        if wait_for_release {
            cx.default_global::<keyseq::ShortcutPress>().capture(&key.key);
        }
        match step {
            Step::Unhandled
                if context == KeyContext::Filter
                    && self.source.searchable_list()
                    && self.source.can_search()
                    && stroke == KeyStroke::plain(Key::Tab)
                    && app::state(cx).config.keymap.allows_fallback(context, stroke) =>
            {
                if !held {
                    self.set_source_scope(!self.source.catalog_search, window, cx);
                }
                cx.stop_propagation();
            }
            Step::Unhandled
                if self.source.active
                    && matches!(context, KeyContext::Grid | KeyContext::Album)
                    && stroke == KeyStroke::plain(Key::Char('A'))
                    && app::state(cx).config.keymap.allows_fallback(context, stroke) =>
            {
                if !held {
                    self.show_active_section(window, cx);
                }
                cx.stop_propagation();
            }
            Step::Unhandled => {}
            Step::Pending => cx.stop_propagation(),
            Step::Run(resolved) => {
                cx.stop_propagation();
                // One key can resolve a shorter binding and a fresh command.
                // Claim the physical press once for both.
                let mut fresh = None;
                for mut resolved in resolved {
                    self.source.track_key(context, &mut resolved.command, cx);
                    if !self.source_shortcut_allowed(context, &resolved.command, cx) {
                        continue;
                    }
                    if !context.is_text_input() && self.resume_navigation(&resolved.command, window, cx) {
                        self.awaiting_key_up = Some(key.key.clone());
                        break;
                    }
                    // Preserve key repeat for ordinary moves. When this press only
                    // revealed the cursor, require a fresh press to start moving.
                    if context == KeyContext::Queue
                        && matches!(resolved.command, Command::QueueMoveUp | Command::QueueMoveDown)
                        && !self.queue.read(cx).visual_active()
                        && self.queue.update(cx, |queue, cx| queue.reveal_hidden_cursor(cx))
                    {
                        self.awaiting_key_up = Some(key.key.clone());
                        continue;
                    }
                    // A shortcut's key-up can go to the system menu on macOS.
                    // Use the platform repeat flag. X11 needs the key latch because
                    // GPUI does not mark its repeated key-down events as held.
                    let once = keyseq::single_press_action(&resolved.command)
                        || context.is_text_input() && matches!(resolved.command, Command::Activate)
                        || context == KeyContext::Filter
                            && matches!(resolved.command, Command::PlaySelection | Command::PlayFromLine)
                        || context == KeyContext::Queue
                            && matches!(resolved.command, Command::Activate | Command::Open)
                        || context == KeyContext::Lyrics
                            && matches!(resolved.command, Command::Activate | Command::Open | Command::PlayFromLine)
                        || matches!(context, KeyContext::Grid | KeyContext::Album)
                            && grid_cursor_action(&resolved.command);
                    if once
                        && (held
                            || (context.is_text_input() || cfg!(target_os = "linux"))
                                && !*fresh
                                    .get_or_insert_with(|| crate::file_share::claim_file_key(&key.key, window, cx)))
                    {
                        continue;
                    }
                    dispatch::post_counted(
                        resolved.command,
                        resolved.count,
                        resolved.count_specified,
                        Origin::Keymap,
                        cx,
                    );
                }
            }
        }
        // A keyboard prefix without its own binding keeps the hint open until
        // the next key. A controller can disappear halfway through a shortcut.
        self.keys.timeout = self.keys.sequence.wants_timeout().then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SEQUENCE_TIMEOUT).await;
                this.update_in(cx, |this, window, cx| {
                    let _work = honeyamp_ui::debug::ui_work(cx, "timer: main key sequence");
                    for mut resolved in this.keys.sequence.timeout() {
                        this.source.track_key(context, &mut resolved.command, cx);
                        if !this.source_shortcut_allowed(context, &resolved.command, cx)
                            || !context.is_text_input() && this.resume_navigation(&resolved.command, window, cx)
                        {
                            continue;
                        }
                        dispatch::post_counted(
                            resolved.command,
                            resolved.count,
                            resolved.count_specified,
                            Origin::Keymap,
                            cx,
                        );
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
        let pending = self.keys.sequence.pending().map(|(context, typed)| (context, typed.to_vec()));
        let clock = Clock::global(cx);
        let now = clock.now();
        match (pending, self.keys.panel.as_mut()) {
            (Some((context, typed)), Some(panel)) => {
                if !panel.closing && (panel.context != context || panel.typed != typed) {
                    panel.shown.reveal_view(clock, now);
                }
                panel.context = context;
                panel.typed = typed;
                if panel.closing {
                    // Fading out, it comes back from where it is.
                    panel.closing = false;
                    panel.shown = clock.tween_at(now, panel.shown.value(now), 1.0, Motion::FADE);
                }
                cx.notify();
            }
            (Some(_), None) => {
                self.keys.delay = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(WHICH_KEY_DELAY).await;
                    this.update(cx, |this, cx| {
                        let _work = honeyamp_ui::debug::ui_work(cx, "timer: which-key delay");
                        if let Some((context, typed)) = this.keys.sequence.pending() {
                            let shown = Clock::global(cx).tween(0.0, 1.0, Motion::FADE);
                            let typed = typed.to_vec();
                            let service = this.source.active.then(|| this.source_shortcuts(context, cx));
                            this.keys.panel = Some(WhichKeyPanel { service, context, typed, shown, closing: false });
                            cx.notify();
                        }
                    })
                    .ok();
                }));
            }
            (None, _) => {
                self.keys.fade_hint(clock);
                if self.keys.panel.is_some() {
                    cx.notify();
                }
            }
        }
    }

    fn on_grid_event(
        &mut self,
        grid: &Entity<AlbumGrid>,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let &GridEvent::ContextMenu { target, position } = event {
            self.open_grid_menu(target, position, cx);
            return;
        }
        let grid = grid.clone();
        // Whatever the grid reports changes where the listener is.
        self.schedule_save(cx);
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
            &GridEvent::LinkActivated { link, .. } => self.follow_link(link, window, cx),
            GridEvent::RangeChanged { top, nearby, .. } => {
                let top = top.clone();
                self.center.update(cx, |center, cx| center.set_top_row(top, cx));
                self.load_covers(nearby, cx);
            }
            GridEvent::ContextMenu { .. } | GridEvent::Closed(_) | GridEvent::Selected(_) => {}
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

    fn on_track_link<T: 'static>(
        &mut self,
        _: &Entity<T>,
        link: &TrackLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match link {
            TrackLink::Follow(id) => self.follow_link(*id, window, cx),
            TrackLink::Artists(menu) => {
                menu.as_ref().clone().present(&mut self.context_menu, cx);
                cx.notify();
            }
        }
    }

    /// Follows a link (of an open album, or of the playing track in the left panel and
    /// the player bar): to the group it names in its view, to the playing album with
    /// its track under the cursor, or to the filter for a guest artist. Esc comes back.
    fn follow_link(&mut self, link: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = player::with(cx, |player, cx| player.follow_link(link, cx)) else {
            dispatch::report(Err(DispatchError::NotHere(honeyamp_i18n::tr("app-broken"))), Origin::Window, cx);
            return;
        };
        self.show_target(target, window, cx);
    }

    /// Shows where a link or a search result leads, with the way back on Esc.
    pub(crate) fn show_target(&mut self, target: LinkTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_browse = false;
        self.prepare_navigation(window, cx);
        self.end_takeover(window, cx);
        // Showing a place of the browser is navigation: the full-screen lyrics go, as
        // for every action `dispatch::over_fullscreen_lyrics` sends away (a link
        // clicked in the window comes here without the dispatcher).
        self.leave_lyrics_fullscreen(window, cx);
        let here = self.place(cx);
        // A window that has just opened (for this very result) shows no view yet:
        // there is nothing to come back to.
        // Source pages own their navigation history. The hidden library grid
        // is not a return destination for a source link or a failed lookup.
        if !self.source.active && !matches!(target, LinkTarget::Source(..)) && here.can_return() {
            self.back.push(BackTarget::Local(here));
        }
        let there = match target {
            LinkTarget::Source(provider, id, artist) => {
                self.open_source_release(&provider, id, artist, window, cx);
                return;
            }
            LinkTarget::Playlist(id) => return self.show_playlist(id, playlists::Landing::Open, window, cx),
            LinkTarget::PlayingPlaylist { id, entry } => {
                let landing = entry.map_or(playlists::Landing::Cover, playlists::Landing::Track);
                return self.show_playlist(id, landing, window, cx);
            }
            LinkTarget::Unit { view, unit } => {
                let (selected, open) = (Some(unit), Some(unit));
                Place {
                    view,
                    filter: String::new(),
                    selected,
                    open,
                    inner: None,
                    cursor: GridCursor::Tiles,
                    scroll: None,
                    focus: None,
                }
            }
            LinkTarget::Album { view, album, track } => {
                // Playlists keep the last library grid hidden behind their own.
                let shown_here =
                    !self.playlists.active && !self.view_groups && self.grid.read(cx).index_of(album).is_some();
                let view = if shown_here { self.view_name.clone() } else { view };
                let filter = if shown_here { self.filter_shown.clone() } else { String::new() };
                let (selected, open, cursor) = (Some(album), Some(album), GridCursor::Track(track));
                Place { view, filter, selected, open, inner: None, cursor, scroll: None, focus: None }
            }
            LinkTarget::Filter(text) => self.place(cx).artist_filter(text, &app::state(cx).config),
        };
        self.go_to(there, window, cx);
    }

    /// Where the grid is now.
    fn place(&self, cx: &App) -> Place {
        let grid = self.grid.read(cx);
        Place {
            view: self.view_name.clone(),
            filter: self.filter_shown.clone(),
            selected: grid.selected_key(),
            open: grid.open_album(),
            inner: grid.group_album(),
            cursor: grid.saved_cursor(),
            scroll: Some(grid.scroll_offset()),
            focus: None,
        }
    }

    /// Puts the window back where the listener was (when it opens again, in this run
    /// or after a restart), once the tiles of that view are there. A tile that is no
    /// longer in the view leaves the grid at its top.
    pub fn restore_place(&mut self, place: BrowsePlace, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.restore_browse) {
            return;
        }
        let view = place.view.clone();
        self.pending_place = Some(Place {
            view: place.view,
            filter: self.filter_shown.clone(),
            selected: place.selected,
            open: place.open,
            inner: place.inner,
            cursor: place.track.map_or(GridCursor::Tiles, GridCursor::Track),
            scroll: Some(place.scroll),
            focus: Some(place.focus),
        });
        if view.eq_ignore_ascii_case(&self.view_name) {
            self.arrive(cx);
        } else {
            self.navigating = Some(view.clone());
            // The player supplies the local grid as the window opens. Dispatching
            // its saved tab to an active service would override that service's
            // own position, even while its tab list is still loading.
            if !self.source.active {
                dispatch::post(Action::Command(Command::View(view)), Origin::Window, cx);
            }
        }
    }

    /// Tells the player where the listener is, a moment after the last change, so
    /// that a window that opens again comes back there.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        // A remote source can be ready before the local catalog has arrived.
        if self.pending_place.is_some() && !self.source.active {
            return;
        }
        self.save_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update(cx, |this, cx| {
                let _work = honeyamp_ui::debug::ui_work(cx, "timer: save browse position");
                this.save_now(cx);
            })
            .ok();
        }));
    }

    /// Tells the player where the listener is now.
    fn save_now(&mut self, cx: &mut App) {
        self.save_timer = None;
        self.source.save_position(cx);
        if self.pending_place.is_some() {
            return;
        }
        let place = self.place(cx);
        let browse = BrowsePlace {
            view: place.view,
            selected: place.selected,
            open: place.open,
            inner: place.inner,
            track: match place.cursor {
                GridCursor::Track(track) => Some(track),
                _ => None,
            },
            scroll: place.scroll.unwrap_or(0.0),
            focus: self.focused_area,
        };
        player::with(cx, |player, cx| player.save_place(browse, cx));
    }

    /// Goes to a place: its view and its filter, then its tiles.
    fn go_to(&mut self, mut place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.active {
            self.back.push(BackTarget::Service);
            self.leave_source(window, cx);
        }
        self.focus_grid(window, cx);
        if !place.can_return() {
            // A place without a view is one in the view shown.
            place.view = self.view_name.clone();
        }
        let view = place.view.clone();
        let filter = place.filter.clone();
        self.pending_place = Some(place);
        // Another filter: the place is reached when its tiles arrive.
        let refilter = filter != self.filter_shown;
        if refilter {
            self.filter.update(cx, |input, cx| input.set_text(&filter, window, cx));
            player::with(cx, |player, cx| player.filter(&filter, cx));
        }
        if view.eq_ignore_ascii_case(&self.view_name) {
            if !refilter {
                self.arrive(cx);
            }
        } else {
            self.navigating = Some(view.clone());
            dispatch::post(Action::Command(Command::View(view)), Origin::Window, cx);
        }
    }

    /// Puts the grid where a followed link or a step back wants it, once its tiles are
    /// there.
    fn arrive(&mut self, cx: &mut Context<Self>) {
        let grid = self.grid.clone();
        let Some(place) = self.pending_place.as_ref() else { return };
        // The title can change before or after the tiles. Follow destinations only
        // against the view and filter that actually produced the grid on screen.
        if !place.view.eq_ignore_ascii_case(&self.tiles_view)
            || (place.focus.is_none() && place.filter != self.filter_shown)
        {
            return;
        }
        // The playlist grid keeps its own open list, cursor and scroll across
        // tab changes. Never apply the hidden album grid's state to it.
        if app::state(cx).config.playlist_tab() == Some(place.view.as_str()) {
            self.pending_place = None;
            return;
        }
        let known = place.selected.is_some_and(|key| grid.read(cx).index_of(key).is_some());
        // In its view with its tiles there, a place whose tile is gone is given up:
        // the grid stays at its top.
        if !known {
            if !grid.read(cx).is_empty() {
                self.pending_place = None;
            }
            return;
        }
        let Some(place) = self.pending_place.take() else { return };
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
        grid.update(cx, |grid, cx| grid.restore_cursor(place.cursor, cx));
        if let Some(scroll) = place.scroll {
            grid.update(cx, |grid, cx| grid.restore_scroll(scroll, cx));
        }
        // A place reached by a jump: the view goes where jumps put it, or stays at the
        // scroll it was left with, and the ring shows where the cursor is.
        grid.update(cx, |grid, cx| grid.land(place.scroll.is_some(), cx));
        // The keyboard goes back where it was, once this update is over: giving it
        // needs the window.
        if let Some(area) = place.focus.filter(|area| *area != Area::Grid) {
            let (handle, this) = (self.window_handle, cx.entity());
            cx.defer(move |cx| {
                handle
                    .update(cx, |_, window, cx| this.update(cx, |this, cx| this.focus_area(area, window, cx).ok()))
                    .ok();
            });
        }
    }

    /// Tells the cover provider which covers near the viewport are missing (all of
    /// them, every time the range changes), and lets go of covers far away once the
    /// grid holds many.
    fn load_covers(&mut self, nearby: &[AlbumKey], cx: &mut Context<Self>) {
        let grid = self.grid.read(cx);
        let wanted: Vec<AlbumKey> = nearby.iter().copied().filter(|album| !grid.has_cover(*album)).collect();
        self.grid.update(cx, |grid, cx| grid.trim_covers(nearby, self.playing_album, cx));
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
            Command::PlaySelection | Command::PlayFromLine => {
                return Some(self.play_filter_match(command, window, cx));
            }
            Command::SearchNext | Command::SearchPrevious => {
                keyboard_cursor::show(window, cx);
                if self.source.active {
                    self.step_source_match(*command == Command::SearchNext, cx);
                } else {
                    self.step_match(*command == Command::SearchNext, cx);
                }
            }
            _ => return None,
        }
        Some(Ok(None))
    }

    fn play_filter_match(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        keyboard_cursor::show(window, cx);
        let from_line = *command == Command::PlayFromLine;
        let no_line = || DispatchError::NotHere(honeyamp_i18n::tr("app-no-filter-line"));
        if from_line && (self.source.active || self.playlists.active) {
            return Err(no_line());
        }
        let query = self.filter.read(cx).text();
        if self.source.active {
            if self.source.filter_match(query).is_some()
                && self.source_shortcut_allowed(KeyContext::Grid, &Command::PlaySelection, cx)
            {
                // Enter can retry a failed page. Playing a loaded match should not.
                self.focus_grid(window, cx);
                self.source_command(&Command::PlaySelection, window, cx);
            }
            return Ok(None);
        }
        // The previous grid can still be visible while the search thread catches up.
        if !self.filtered || !current_filter(query, &self.filter_shown, &self.view_name, &self.tiles_view) {
            return Ok(None);
        }
        if self.playlists.active {
            self.play_filtered_playlist(window, cx);
            return Ok(None);
        }
        // The match is a tile. An open panel or earlier marks can point elsewhere.
        let Some(key) = self.grid.read(cx).selected_key() else { return Ok(None) };
        let action = if from_line {
            let pick = player::with(cx, |player, _| player.filter_line(&self.filter_shown, key));
            Action::PlayFromLine(pick.ok_or_else(no_line)?)
        } else {
            Action::Play(self.tile_pick(key, cx))
        };
        self.grid.update(cx, |grid, cx| grid.focus_tile(grid.selected(), cx));
        self.submit_filter(window, cx);
        dispatch::post(action, Origin::Window, cx);
        Ok(None)
    }

    /// Enter in the filter field gives the grid the keyboard at the highlighted match.
    fn submit_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.awaiting_filter_scope() {
            return;
        }
        keyboard_cursor::show(window, cx);
        self.focus_grid(window, cx);
        if self.source.active {
            self.source_filter(window, cx);
            return;
        }
        // The keyboard lands on the grid: where its cursor is shows as after a jump.
        if let Some(grid) = self.visible_grid() {
            grid.update(cx, |grid, cx| grid.land(false, cx));
        }
    }

    /// Empties the filter field, shows the whole view and gives the grid the keyboard.
    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |input, cx| input.set_text("", window, cx));
        if self.source.active {
            self.source_filter(window, cx);
        } else {
            player::with(cx, |player, cx| player.filter("", cx));
        }
        // Clearing from the title bar can bypass field focus entirely. Return
        // the grid to the screen before giving it the keyboard.
        if !self.end_takeover(window, cx) {
            self.focus_grid(window, cx);
        }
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
                if self.source.active {
                    self.source.edit_filter();
                    self.filter_source_list(window, cx);
                } else {
                    let text = input.read(cx).text().to_string();
                    player::with(cx, |player, cx| player.filter(&text, cx));
                }
            }
            TextInputEvent::Submitted => self.submit_filter(window, cx),
            TextInputEvent::Cancelled => {
                if !self.dismiss_menu(cx) {
                    self.clear_filter(window, cx);
                }
            }
            TextInputEvent::CompletionAccepted => {}
        }
    }

    // ---- the command line ----------------------------------------------------------

    fn open_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(PaletteMode::Commands, window, cx);
    }

    pub(crate) fn active_search(&self, cx: &App) -> Option<&Entity<crate::popup::PopupWindow>> {
        self.search.as_ref().filter(|search| !search.read(cx).is_hiding())
    }

    pub(crate) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(search) = self.active_search(cx).cloned() else { return false };
        search.update(cx, |popup, cx| popup.hide(window, cx));
        true
    }

    pub(crate) fn open_search(&mut self, query: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_transients(cx);
        self.close_cache_card(cx);
        self.finish_history_card(false, cx);
        self.set_about(false, cx);
        if self.command_open {
            self.close_command_line(window, cx);
        }
        if let Some(search) = &self.search {
            search.update(cx, |popup, cx| {
                popup.reappear(cx);
                popup.show_search(Some(query.as_deref().unwrap_or_default()), window, cx);
                popup.focus(window, cx);
            });
        } else {
            let search = cx.new(|cx| crate::popup::PopupWindow::embedded(query, window, cx));
            cx.subscribe(&search, |this, search, _: &crate::popup::SearchClosed, cx| {
                if this.search.as_ref() == Some(&search) && search.read(cx).is_hiding() {
                    this.search = None;
                    cx.notify();
                }
            })
            .detach();
            self.search = Some(search);
        }
        cx.notify();
    }

    /// Opens the palette for commands (`:`) or the keys (`?`), empty. Opened again while
    /// open (in either mode), it keeps the context it was first opened from: its keys are
    /// those of the place the keyboard was in.
    fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(window, cx);
        self.dismiss_transients(cx);
        self.close_cache_card(cx);
        self.finish_history_card(false, cx);
        self.set_about(false, cx);
        let context = if self.command_open {
            self.palette.context()
        } else {
            let context = if self.welcome.is_some() { KeyContext::Grid } else { self.key_context(window, cx) };
            self.palette_return = window.focused(cx);
            let clock = Clock::global(cx);
            let now = clock.now();
            self.palette_shown = clock.tween_at(now, self.palette_shown.value(now), 1.0, Motion::CARD_SHOW);
            context
        };
        let mut palette = match mode {
            PaletteMode::Commands => Palette::new(context, cx),
            PaletteMode::Keys => {
                let grid =
                    if matches!(context, KeyContext::Grid | KeyContext::Album) { self.grid_keys(cx) } else { None };
                Palette::keys(context, grid, cx)
            }
        };
        palette.track_station =
            if self.command_open { self.palette.track_station.clone() } else { self.track_station(context, cx) };
        if self.source.active {
            if mode == PaletteMode::Commands {
                palette.hide_unavailable(|cmd| self.source_shortcut_allowed(context, cmd, cx));
            }
            palette.service_keys(self.source_shortcuts(context, cx), cx);
        } else if self.playlists.active && matches!(context, KeyContext::Grid | KeyContext::Album) {
            palette.playlist_files(self.playlists.file_commands(cx), cx);
        } else if !self.source_shortcut_allowed(context, &Command::Download, cx) {
            palette.hide_download();
        }
        if palette.track_station.is_some() && !self.source.active {
            palette.refresh("", cx);
        }
        self.palette = palette;
        self.command_open = true;
        self.command.update(cx, |input, cx| input.set_text("", window, cx));
        window.focus(&self.command.read(cx).focus_handle(cx), cx);
        // The toast gives way.
        self.show_palette(cx);
        let owner = cx.entity();
        self.palette_body = Some(cx.new(|cx| {
            cx.observe(&owner, |_, _, cx| cx.notify()).detach();
            cx.observe_global::<honeyamp_ui::theme::Theme>(|_, cx| cx.notify()).detach();
            if let Some(scroll) = &self.palette_content.scroll {
                cx.observe(scroll, |_, _, cx| cx.notify()).detach();
            }
            PaletteBody { owner: owner.downgrade(), meter: cx.new(|_| FooterMeter::default()) }
        }));
    }

    fn close_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.cancel_dig();
        if self.command_open {
            let clock = Clock::global(cx);
            let now = clock.now();
            self.palette_shown = clock.tween_at(now, self.palette_shown.value(now), 0.0, Motion::CARD_HIDE);
        }
        self.command_open = false;
        cx.notify();
        // The keys go back to what had them before the palette, if it is still there,
        // or to what lies under the palette.
        let back = self.palette_return.take().filter(|_| !self.screen_shown);
        match back {
            Some(handle) if handle != self.command.read(cx).focus_handle(cx) => window.focus(&handle, cx),
            _ if self.screen_shown => window.focus(&self.screen.read(cx).focus_handle(cx), cx),
            _ => self.focus_grid(window, cx),
        }
    }

    /// A reload from another window or the terminal can supersede an error still visible here.
    pub(crate) fn show_reload_result(
        &mut self,
        outcome: dispatch::Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = match outcome {
            Ok(Some(text)) if self.command_open => PaletteHint::Done(feedback::sentence(&text).into()),
            Err(error) if self.command_open => PaletteHint::Error(feedback::sentence(&error.to_string()).into()),
            Ok(Some(text)) => return self.notify_user(text, window, cx),
            Err(error) => return self.notify_error(error.to_string(), cx),
            Ok(None) => return,
        };
        self.palette.set_message(message);
        self.show_palette(cx);
    }

    /// Refresh the field and the next frame's suggestions once per change.
    fn show_palette(&mut self, cx: &mut Context<Self>) {
        self.palette.start_dig(cx, |this, answer, cx| {
            if this.command_open && this.palette.finish_dig(answer) {
                this.show_palette(cx);
            }
        });
        let text = self.command.read(cx).text().to_string();
        let completion = self.palette.completion(&text);
        self.palette_content = self.palette.content(&text, cx);
        // The field says what to do while it is empty; a key pressed stands there instead.
        let placeholder = match self.palette.mode() {
            PaletteMode::Keys if !self.palette.has_chord() => keys_placeholder(),
            _ => "",
        };
        self.command.update(cx, |input, cx| {
            input.set_completion(completion, cx);
            input.set_placeholder(placeholder, cx);
        });
        cx.notify();
    }

    /// Carries out a command of the command line's context: moving through the
    /// suggestions, running, closing.
    fn run_in_command_line(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        match command {
            Command::CommandLine if self.palette.mode() == PaletteMode::Keys => self.open_command_line(window, cx),
            Command::Close => self.close_command_line(window, cx),
            Command::Activate => {
                if !self.palette_content.reveal_selection(cx) {
                    self.run_command_line(false, window, cx);
                }
            }
            Command::Move(direction @ (Direction::Down | Direction::Up)) => {
                self.palette.step(direction == Direction::Down);
                self.show_palette(cx);
            }
            // Keys of the other contexts mean nothing while a command is typed.
            _ => {}
        }
        Ok(None)
    }

    /// Return in the palette: takes the selected suggestion, or runs the text. A
    /// command taken that needs arguments stays in the field to be completed. With
    /// `stay` (Shift-Return) the palette stays open for another command, says that the
    /// command ran or why it failed, and its values follow.
    fn run_command_line(&mut self, stay: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.command_open {
            return;
        }
        if self.palette.defer_dig(window, cx, |this, window, cx| this.run_command_line(false, window, cx)) {
            return;
        }
        let typed = self.command.read(cx).text().to_string();
        match self.palette.take(&typed) {
            Taken::Grid(keys, shortcut) => {
                self.close_command_line(window, cx);
                if self.grid_keys(cx) == Some(keys) {
                    self.run_grid_key(shortcut, None, false, window, cx);
                } else {
                    let message = if keys.playlist.is_some() { "playlist-stale" } else { "app-unavailable" };
                    self.notify_error(honeyamp_i18n::tr(message).to_owned(), cx);
                }
            }
            Taken::Source(id) => {
                self.close_command_line(window, cx);
                crate::api::select_source(id, cx);
            }
            Taken::Play(album) => {
                self.close_command_line(window, cx);
                dispatch::post(Action::Play(Pick::Album { album }), Origin::CommandLine, cx);
            }
            Taken::Fill(line) => {
                self.command.update(cx, |input, cx| input.set_text(&line, window, cx));
                self.palette.refresh(&line, cx);
                self.show_palette(cx);
            }
            Taken::Nothing if !stay => self.close_command_line(window, cx),
            Taken::Nothing => {}
            // It says why, in the line under the field; the text stays to be corrected.
            Taken::Invalid => self.show_palette(cx),
            Taken::Run(command) => {
                if self.welcome_command(&command, window, cx) {
                    return;
                }
                if command == Command::TrackWave {
                    if self.palette.track_station.clone().is_some_and(|station| station.start(cx)) {
                        palette::remember(&command, cx);
                        self.close_command_line(window, cx);
                    } else {
                        self.palette.set_message(PaletteHint::Error(honeyamp_i18n::tr("app-unavailable").into()));
                        self.show_palette(cx);
                    }
                    return;
                }
                let edit = matches!(&command, Command::Sound(cmd) if crate::sound::edits_in_place(cmd));
                if !edit && (!stay || !dispatch::keeps_palette(&command)) {
                    palette::remember(&command, cx);
                    self.close_command_line(window, cx);
                    dispatch::post(Action::Command(command), Origin::CommandLine, cx);
                    return;
                }
                palette::run_with_reply(
                    command,
                    Origin::CommandLine,
                    window,
                    cx,
                    move |this, outcome, ran, window, cx| {
                        if !this.command_open || this.command.read(cx).text() != typed {
                            return;
                        }
                        if outcome.is_ok() {
                            if !stay {
                                this.close_command_line(window, cx);
                                if let Ok(Some(message)) = outcome {
                                    this.notify_user(message, window, cx);
                                }
                                return;
                            }
                            this.command.update(cx, |input, cx| input.set_text("", window, cx));
                            this.palette.refresh("", cx);
                        }
                        this.palette.set_message(palette::reply_hint(outcome, ran));
                        this.show_palette(cx);
                    },
                );
            }
        }
    }

    fn pick_suggestion(&mut self, pick: PalettePick, window: &mut Window, cx: &mut Context<Self>) {
        if !self.command_open {
            return;
        }
        if let PalettePick::Select(index) = pick {
            if index >= self.palette_content.items.len() {
                return;
            }
            self.palette.select(index);
            self.run_command_line(false, window, cx);
        } else {
            self.palette.change_dig(pick, cx);
            self.show_palette(cx);
        }
        if self.command_open {
            window.focus(&self.command.read(cx).focus_handle(cx), cx);
        }
    }

    fn on_command_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_open {
            return;
        }
        let text = input.read(cx).text().to_string();
        match event {
            TextInputEvent::Changed | TextInputEvent::CompletionAccepted => {
                self.palette.refresh(&text, cx);
                self.show_palette(cx);
            }
            TextInputEvent::Cancelled => {
                if !self.dismiss_menu(cx)
                    && (self.palette.mode() != PaletteMode::Keys
                        || !self.keys_palette_key((KeyStroke::plain(Key::Escape), None), window, cx))
                {
                    self.close_command_line(window, cx);
                }
            }
            TextInputEvent::Submitted => self.run_command_line(false, window, cx),
        }
    }

    /// The palette floating in the upper third of the window, while it shows: centred,
    /// as wide as the search popup where the window has room, as tall as its
    /// suggestions need, following them smoothly.
    fn palette_element(
        &mut self,
        now: honeyamp_ui::motion::Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let shown = self.palette_shown.value(now);
        if !self.palette_shown.done(now) {
            honeyamp_ui::debug::animate(window, cx, "palette fade");
        }
        if shown <= 0.0 && !self.command_open {
            self.palette_body = None;
            return None;
        }
        let body = self.palette_body.as_ref()?;
        let (top, card_width, maximum) = command_palette::overlay_layout(window);
        let wanted = self.palette_content.fitted_height(maximum);
        let clock = Clock::global(cx);
        let mut height = self.palette_height.unwrap_or_else(|| Spring::rest(wanted));
        if shown < 0.1 && self.command_open {
            // Once visible, even the first keystroke should retarget the spring.
            height.snap(wanted);
        } else if height.target() != wanted {
            clock.spring_to_at(now, &mut height, wanted, Spring::RING);
        }
        let growing = height.settle(now);
        if growing {
            honeyamp_ui::debug::animate(window, cx, "palette size");
        }
        self.palette_height = Some(height);
        let meter = body.read(cx).meter.clone();
        let contents = if !growing && shown == 1. && window.scale_factor().fract() == 0. {
            body.clone().cached(gpui::StyleRefinement::default().size_full()).into_any_element()
        } else {
            body.clone().into_any_element()
        };
        let palette = div().size_full().child(contents).child(meter);
        // Consume the dismissing click. Once the palette closes, the bar
        // can already show a new device and must accept its first click.
        let backdrop = div()
            .absolute()
            .inset_0()
            .when(self.welcome.is_some(), |layer| {
                layer.bg(honeyamp_ui::controls::palette(window, cx).black(0.42 * shown))
            })
            .when(self.command_open, |layer| {
                layer.occlude().on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.close_command_line(window, cx);
                }))
            });
        let card = div()
            .w(px(card_width))
            .relative()
            .occlude()
            .child(
                PaletteCard::new(palette, height.value(now).min(maximum), shown).reduce_motion(clock.reduce_motion()),
            )
            .when(!self.command_open, |card| card.child(div().absolute().inset_0().occlude()));
        Some(
            div()
                .absolute()
                .inset_0()
                .child(backdrop)
                .child(div().absolute().left_0().right_0().top(px(top)).flex().justify_center().child(card)),
        )
    }

    // ---- the About card --------------------------------------------------------------

    /// Lays the About card over the window, or takes it away; it fades.
    pub(crate) fn set_about(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.about == shown {
            return;
        }
        self.about = shown;
        // Each time it opens, it opens on the About card.
        if shown {
            self.prepare_modal(cx);
            self.cache_card = Default::default();
            self.history_card = None;
            self.about_state.reset();
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        let (target, motion) = if shown { (1.0, Motion::CARD_SHOW) } else { (0.0, Motion::CARD_HIDE) };
        self.about_shown = clock.tween_at(now, self.about_shown.value(now), target, motion);
        cx.notify();
    }
}

/// What the empty field of the palette's keys mode says.
pub(crate) fn keys_placeholder() -> &'static str {
    honeyamp_i18n::tr("app-key-query")
}

impl MainWindow {
    /// A Div's capture listener misses presses on children that occlude it.
    /// Observe the window before child controls handle the press.
    fn window_input(&self, gestures: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_area, _, window, _| {
                let click = entity.clone();
                window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    keyboard_cursor::press(event.button == gpui::MouseButton::Left, window, cx);
                    if gestures {
                        let _ = click.update(cx, |this, _cx| {
                            this.cancel_playlist_picker();
                            #[cfg(not(target_os = "macos"))]
                            if this.panel_swipe.is_some() {
                                this.cancel_pointer_swipe(_cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(|event: &gpui::MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.button == gpui::MouseButton::Left {
                        keyboard_cursor::release(window, cx);
                    }
                });
                if !gestures {
                    return;
                }
                let pinch = entity.clone();
                window.on_mouse_event(move |event: &PinchEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let _work = honeyamp_ui::debug::ui_work(cx, "input: pinch zoom");
                    let steps = pinch.update(cx, |this, _cx| {
                        #[cfg(not(target_os = "macos"))]
                        this.cancel_pointer_swipe(_cx);
                        this.zoom_gesture.pinch(event.delta, event.phase)
                    });
                    zoom_by(steps.unwrap_or(0), cx);
                    cx.stop_propagation();
                });
                let scroll = entity.clone();
                window.on_mouse_event(move |_event: &ScrollEvent, phase, _window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if !_event.modifiers.secondary(cx) {
                        let _ = scroll.update(cx, |this, _| this.scrolled = true);
                    }
                    #[cfg(target_os = "macos")]
                    if scroll.upgrade().is_some_and(|entity| {
                        let this = entity.read(cx);
                        this.panel_swipe.as_ref().is_some_and(|monitor| monitor.blocks_content_scroll())
                            && this.trackpad_swipe_allowed(_window, cx)
                    }) {
                        cx.stop_propagation();
                    }
                    #[cfg(not(target_os = "macos"))]
                    if scroll.upgrade().is_some_and(|e| e.read(cx).panel_swipe.is_some())
                        && scroll.update(cx, |this, cx| this.pointer_swipe(_event, _area, _window, cx)).unwrap_or(false)
                    {
                        cx.stop_propagation();
                    } else if _event.modifiers.secondary(cx) {
                        let _work = honeyamp_ui::debug::ui_work(cx, "input: scroll zoom");
                        let steps =
                            scroll.update(cx, |this, _| this.zoom_gesture.scroll(_event.delta, _event.touch_phase));
                        zoom_by(steps.unwrap_or(0), cx);
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

impl MainWindow {
    /// Shows or hides the debug overlay, with a fade.
    pub(crate) fn set_debug_overlay(&mut self, on: bool, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let target = if on { 1.0 } else { 0.0 };
        self.debug_shown = clock.tween_at(now, self.debug_shown.value(now), target, Motion::FADE);
        cx.notify();
    }

    /// Share a pending display frame when the overlay samples playback.
    pub(crate) fn debug_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = window.window_handle().window_id();
        honeyamp_ui::debug::frame_for(id, cx, "debug overlay");
        honeyamp_ui::power::playback_update(id, false, cx, honeyamp_ui::power::notify_playback);
    }

    /// The debug overlay while it shows or fades.
    fn debug_overlay(
        &mut self,
        now: honeyamp_ui::motion::Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let shown = self.debug_shown.value(now);
        if !self.debug_shown.done(now) {
            honeyamp_ui::debug::animate(window, cx, "debug overlay fade");
        }
        (shown > 0.0).then(|| {
            let palette = honeyamp_ui::controls::palette(window, cx);
            crate::profile::overlay(&crate::profile::readout(cx), shown, palette, window)
        })
    }
}

/// Takes `steps` zoom steps, positive in, as the keys would: same limits, same toast.
fn zoom_by(steps: i32, cx: &mut App) {
    let zoom = if steps > 0 { Zoom::In } else { Zoom::Out };
    if steps != 0 {
        dispatch::post_counted(Command::Zoom(zoom), steps.unsigned_abs(), true, Origin::Gesture, cx);
    }
}

impl MainWindow {
    pub(crate) fn grid_cover_usage(&self, cx: &App) -> honeyamp_ui::album_grid::GridCoverUsage {
        self.grid.read(cx).cover_usage()
    }

    fn observe_sound(cx: &mut Context<Self>) {
        // The editor previews every adjustment. Only settings and the AutoEq
        // offer display Sound state here, including the offer's exit animation.
        let mut had_offer = crate::sound::has_suggestion(cx);
        cx.observe_global::<crate::sound::Sound>(move |this, cx| {
            let offer = crate::sound::has_suggestion(cx);
            if had_offer || offer || this.settings.is_some() {
                cx.notify();
            }
            had_offer = offer;
        })
        .detach();
    }

    /// Keep transient feedback clear of the buttons while the selection bar slides.
    fn notice_bottom(&self, now: honeyamp_ui::motion::Time, cx: &App) -> f32 {
        let bar = if self.screen_shown || self.shell.read(cx).takeover().is_some() {
            0.0
        } else {
            self.center.read(cx).selection_height(now)
        };
        sizes::PLAYER_BAR + sizes::GAP * 2.0 + 6.0 + self.share_room.value(now) + bar
    }

    fn toast_element(
        &mut self,
        card_visible: bool,
        now: honeyamp_ui::motion::Time,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let busy = self.keys.panel.is_some() || self.command_open || card_visible;
        let room = if busy { 0.0 } else { 1.0 };
        if self.toast_room.target() != room {
            let clock = Clock::global(cx);
            self.toast_room = clock.tween_at(now, self.toast_room.value(now), room, Motion::FADE);
        }
        // A toast that has faded out goes.
        if self.toast.as_ref().is_some_and(|toast| toast.gone(now)) {
            self.toast = None;
        }
        let toast = self.toast.as_ref()?;
        if !toast.shown.done(now) || !self.toast_room.done(now) {
            honeyamp_ui::debug::animate(window, cx, "toast");
        }
        let shown = toast.shown.value(now) * self.toast_room.value(now);
        let mut message = Toast::new(toast.text.clone()).shown(shown);
        if !busy && self.can_retry() {
            let owner = cx.entity();
            message = message.action(
                honeyamp_ui::controls::Button::new("source-retry", self.retry_toast_label(cx))
                    .shortcut(Some("F5".into()))
                    .on_click(move |_, _, cx| owner.update(cx, |main, cx| main.retry_toast(cx))),
            );
        }
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(self.notice_bottom(now, cx)))
                .px(px(16.0))
                .flex()
                .justify_center()
                .child(message),
        )
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_external_playback(cx);
        self.offer_upgrade_choices(window, cx);
        #[cfg(target_os = "macos")]
        {
            let notch = crate::platform::macos::chrome::notch(window);
            let buttons = crate::platform::macos::fullscreen::layout_buttons(window, cx, notch);
            self.shell.update(cx, |shell, cx| shell.set_window_chrome(notch, buttons, cx));
            self.screen.update(cx, |screen, cx| screen.set_safe_top(notch.map_or(0.0, |notch| notch.top), cx));
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        // A ready file can stay here indefinitely. Leave the selected row and
        // Visual actions reachable while browsing or choosing another file.
        let ready = crate::file_share::ready_in(window, cx) && !self.screen_shown;
        let target = if ready { 66.0 } else { 0.0 };
        if self.share_room.target() != target {
            let motion = if ready { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
            self.share_room = clock.tween_at(now, self.share_room.value(now), target, Motion { moves: true, ..motion });
        }
        if !self.share_room.done(now) {
            honeyamp_ui::debug::animate(window, cx, "file actions");
        }
        let room = self.share_room.value(now).round();
        self.shell.update(cx, |shell, cx| shell.set_action_height(room, cx));
        self.update_panel_swipe_zones(window, cx);
        // A which-key panel that has faded out goes.
        if self.keys.panel.as_ref().is_some_and(|panel| panel.closing && panel.shown.done(now)) {
            self.keys.panel = None;
        }
        let which_key = self.keys.panel.as_ref().map(|panel| {
            if !panel.shown.done(now) {
                honeyamp_ui::debug::animate(window, cx, "which-key");
            }
            let keymap = &app::state(cx).config.keymap;
            let keys = key_sheet::continuations(keymap, panel.service.as_ref(), panel.context, &panel.typed);
            let typed = key_sheet::sequence_text(&panel.typed);
            let shown = panel.shown.value(now);
            let lift = if Clock::global(cx).reduce_motion() { 0.0 } else { (1.0 - shown) * 10.0 };
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(WhichKey::BOTTOM - lift))
                .flex()
                .justify_center()
                .child(WhichKey::new(typed, keys).shown(shown).closing(panel.closing))
        });
        let confirming = self.confirming();
        let share =
            if self.search.is_some() || self.command_open || self.about || confirming || self.keys.panel.is_some() {
                None
            } else {
                crate::file_share::feedback(!self.screen_shown, window, cx)
            };
        let cache_card = self.cache_card_element(now, window, cx);
        let history_card = self.history_card_element(now, window, cx);
        let playing_details = self.playing_details_element(now, window, cx);
        // Keep the slot occupied through the last frame of the outgoing card.
        // A ready file can still be fading out an earlier error in this slot.
        let card_visible = cache_card.is_some() || history_card.is_some() || playing_details.is_some();
        let toast = match &share {
            None => self.toast_element(card_visible, now, window, cx),
            Some(crate::file_share::FeedbackElement::Controls(_)) if ready && self.share_room.done(now) => {
                self.toast_element(card_visible, now, window, cx)
            }
            Some(_) => {
                self.toast_room = Tween::fixed(0.0);
                None
            }
        };
        let sound = (share.is_none()
            && toast.is_none()
            && !card_visible
            && self.search.is_none()
            && !self.command_open
            && !self.about
            && !confirming
            && self.keys.panel.is_none()
            && !self.screen_shown
            && self.welcome.is_none()
            && self.context_menu.is_none())
        .then(|| crate::sound::suggestion(self.notice_bottom(now, cx), self.key_context(window, cx), window, cx))
        .flatten();
        let share = share.map(|share| {
            // Only persistent controls have reserved space. A short preparation
            // should not resize the library twice on an automatic copy.
            let bottom = if ready
                || (self.share_room.value(now) > 0.0
                    && matches!(share, crate::file_share::FeedbackElement::Controls(_)))
            {
                sizes::PLAYER_BAR + sizes::GAP * 2.0 + 6.0
            } else {
                self.notice_bottom(now, cx)
            };
            div().absolute().left_0().right_0().bottom(px(bottom)).flex().justify_center().child(share.into_element())
        });
        let dim = self.cache_card.shown.value(now).max(self.history_card.as_ref().map_or(0.0, |c| c.shown.value(now)));
        let backdrop = (confirming || dim > 0.0).then(|| {
            div().absolute().inset_0().bg(honeyamp_ui::controls::palette(window, cx).black(0.24 * dim)).when(
                confirming,
                |layer| {
                    layer.occlude().on_any_mouse_down(cx.listener(|this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.close_cache_card(cx);
                        this.finish_history_card(false, cx);
                    }))
                },
            )
        });
        let mut palette = self.palette_element(now, window, cx);
        let mut search = self.search.clone().map(|search| div().absolute().inset_0().child(search));
        let about = self.about_element(now, window, cx);
        let debug = self.debug_overlay(now, window, cx);
        let context_menu = ContextMenu::frame(&mut self.context_menu, now).map(|menu| {
            menu.on_dismiss(cx.listener(|this, (), _, cx| {
                this.dismiss_menu(cx);
            }))
        });
        let gestures = !self.about
            && !self.command_open
            && !confirming
            && self.search.is_none()
            && self.settings.is_none()
            && self.welcome.is_none();
        // Everything that takes keys or tells something lies above the full-screen
        // lyrics, which are the shell's top layer: the toast, the which-key panel, the
        // palette (commands and keys) and the About card.
        let content = div()
            .size_full()
            .relative()
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                if let [path] = paths.0.as_slice()
                    && path.is_absolute()
                    && crate::app::is_package(path)
                {
                    this.review_local_file(path.clone(), window, cx);
                }
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, cx| {
                // Releasing Shift first can change the name of a punctuation key.
                if this.command_open || this.awaiting_key_up.as_deref() == Some(event.keystroke.key.as_str()) {
                    this.awaiting_key_up = None;
                }
                cx.default_global::<keyseq::ShortcutPress>().release(&event.keystroke.key);
                crate::file_share::release_file_key(Some(&event.keystroke.key), window, cx);
            }))
            .child(crate::profile::phase_marks())
            .child(crate::volume_buttons::listen(window, cx))
            .child(self.window_input(gestures, cx))
            .child(self.shell.clone())
            .children(playing_details)
            .children(share)
            .children(sound)
            .children(toast)
            .children(backdrop)
            .children(cache_card)
            .children(history_card)
            .children(which_key)
            .when(self.welcome.is_none(), |content| content.children(palette.take()).children(search.take()))
            .children(about)
            .children(debug)
            .children(context_menu)
            .children(crate::panels::overlay(window, cx))
            .children(self.render_playlist_dialog(window, cx))
            .when(self.settings.is_some(), |content| content.child(self.settings_element(window, cx)))
            .when(self.welcome.is_some(), |content| {
                content.child(self.welcome_element(window, cx)).children(palette).children(search)
            })
            .children(self.device_popup.overlay(window, cx))
            .child(crate::profile::painted());
        if !self.dialog_open()
            && !setup::loading(cx)
            && let Some(path) = self.pending_package.take()
        {
            let view = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.review_local_file(path, window, cx));
            });
        }
        shell::decorate(window, content)
    }
}

fn set_queue_shortcut(queue: &mut QueueView, cx: &mut Context<QueueView>) {
    queue.set_browse_shortcut(mouse::shortcut_hint(cx, KeyContext::Queue, &Command::Activate), cx);
}

fn set_lyrics_back_shortcut(screen: &mut LyricsScreen, cx: &mut Context<LyricsScreen>) {
    let back = mouse::shortcut_hint(cx, KeyContext::LyricsFullscreen, &Command::Close);
    screen.set_back_shortcut(back, cx);
}

fn grid_step(direction: Direction) -> GridStep {
    match direction {
        Direction::Left => GridStep::Left,
        Direction::Right => GridStep::Right,
        Direction::Up => GridStep::Up,
        Direction::Down => GridStep::Down,
    }
}

/// How far into a lyric line `seek-line previous` restarts it rather than going to the
/// line before, as `previous` does with tracks.
const LINE_RESTART: f32 = 1.5;
/// How long the line asked for by `seek-line` is where the next one counts from.
const LINE_SEEK_HOLD: Duration = Duration::from_millis(1000);

/// How far into the start of the track `seek-line previous` still goes back to it;
/// nearer, it is there already.
const LINE_AT_START: f32 = 0.5;

/// Where `seek-line` stops among `lines` (each line's start and whether it is sung), in
/// seconds: at every line, the instrumental gaps among them, and at the start of the
/// track when the first line comes later.
fn line_stops(lines: &[(f32, bool)]) -> Vec<f32> {
    let starts = lines.iter().map(|(start, _)| *start);
    let track_start = lines.first().is_none_or(|(first, _)| *first > 0.0).then_some(0.0);
    let mut stops: Vec<_> = track_start.into_iter().chain(starts).collect();
    // Multiple voices and translations can share a timestamp. They are
    // displayed separately but seeking to them again would not advance.
    stops.dedup();
    stops
}

/// Only the first step depends on the elapsed time in the current line.
fn counted_line_target(
    stops: &[f32],
    position: f32,
    pending: Option<usize>,
    step: LineStep,
    count: u32,
) -> Option<usize> {
    let first = line_target(stops, position, pending, step)?;
    let extra = count.saturating_sub(1) as usize;
    Some(match step {
        LineStep::Next => first.saturating_add(extra).min(stops.len() - 1),
        LineStep::Previous => first.saturating_sub(extra),
    })
}

/// The stop `seek-line` goes to among `stops` (their starts, see [`line_stops`]), at
/// `position` seconds, or from the stop asked for a moment ago (`pending`). `None` at
/// either end: past the last stop, or at the start of the track.
fn line_target(stops: &[f32], position: f32, pending: Option<usize>, step: LineStep) -> Option<usize> {
    // The line sung now (or the gap): the last stop that has started.
    let current = pending.or_else(|| stops.partition_point(|start| *start <= position + 0.0005).checked_sub(1));
    match step {
        LineStep::Next => {
            let next = current.map_or(0, |line| line + 1);
            (next < stops.len()).then_some(next)
        }
        LineStep::Previous => {
            let line = current?;
            if pending.is_some() {
                return line.checked_sub(1);
            }
            // Well into a line it starts again; near its start, the line before. At the
            // first stop there is none before: it starts again unless it has just begun.
            let into = position - stops[line];
            let restart = into > if line == 0 { LINE_AT_START } else { LINE_RESTART };
            if restart { Some(line) } else { line.checked_sub(1) }
        }
    }
}

pub(crate) fn closes_key_help(stroke: KeyStroke, searched: bool) -> bool {
    !searched && stroke == KeyStroke::plain(Key::Char('?'))
}

/// Let the command line finish a sequence before looking up another shortcut.
pub(crate) fn lookup_chord(
    map: &honeyamp_core::keymap::Keymap,
    sequence: &KeySequencer,
    (stroke, alternate): (KeyStroke, Option<KeyStroke>),
) -> bool {
    is_chord(stroke)
        && !sequence.is_pending()
        && std::iter::once(stroke)
            .chain(alternate)
            .all(|key| map.lookup(KeyContext::CommandLine, &[key]) == honeyamp_core::keymap::KeyMatch::None)
}

/// Whether a key pressed in the palette looking up the keys is looked up rather than
/// typed or used to edit the text: a chord with Control, Alt or Command, Shift with a
/// key that moves, or a key that neither types nor edits (Page Down, a function key).
fn is_chord(stroke: KeyStroke) -> bool {
    let held = stroke.modifiers;
    if held.ctrl || held.alt || held.cmd {
        return true;
    }
    match stroke.key {
        Key::Char(_) | Key::Space | Key::Enter | Key::Escape | Key::Tab | Key::Backspace => false,
        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End => held.shift,
        Key::PageUp | Key::PageDown | Key::F(_) | Key::Insert | Key::Delete => true,
    }
}

fn current_filter(query: &str, shown: &str, view: &str, tiles_view: &str) -> bool {
    !query.trim().is_empty() && query == shown && view.eq_ignore_ascii_case(tiles_view)
}

fn navigation_key(key: Key) -> bool {
    moves_focus(key) || matches!(key, Key::Home | Key::End)
}

fn moves_focus(key: Key) -> bool {
    matches!(key, Key::Up | Key::Down | Key::Left | Key::Right | Key::Tab | Key::Char('h' | 'j' | 'k' | 'l'))
}

fn navigates_cursor(command: &Command) -> bool {
    matches!(
        command,
        Command::Move(_)
            | Command::FocusNext
            | Command::FocusPrevious
            | Command::FocusPanel(_)
            | Command::Focus(_)
            | Command::Top
            | Command::Bottom
            | Command::HalfPage(_)
            | Command::Page(_)
            | Command::RevealCursor
            | Command::GotoPlaying
            | Command::GotoPlayingTrack
            | Command::GotoPlayingIn(_)
            | Command::View(_)
            | Command::NextView
            | Command::PreviousView
            | Command::Back
            | Command::Open
            | Command::Close
            | Command::QueueMoveUp
            | Command::QueueMoveDown
            | Command::GotoQueueCurrent
            | Command::GotoLyricsCurrent
            | Command::SearchPrevious
            | Command::SearchNext
            | Command::GotoCursor(_)
            | Command::Visual
            | Command::VisualRange
            | Command::Settings
            | Command::About
            | Command::CheckUpdates
            | Command::NewPlaylist
            | Command::AddToPlaylist
    )
}

fn grid_cursor_action(command: &Command) -> bool {
    matches!(
        command,
        Command::Activate
            | Command::ContextMenu
            | Command::GotoCursor(_)
            | Command::Open
            | Command::OpenFolder
            | Command::CopyFile
            | Command::Download
            | Command::KeepOffline
            | Command::CopyOriginal
            | Command::CopySelection
            | Command::PlayAlbum
            | Command::PlaySelection
            | Command::PlayFromLine
            | Command::PlayNext
            | Command::QueueAdd
            | Command::AddToPlaylist
            | Command::LyricsFetch(honeyamp_core::command::LyricsFetchScope::Album)
            | Command::Visual
            | Command::VisualRange
    )
}

// Explicit full-screen lyrics use the grid as their fallback area. Esc must
// close the screen without first acting on a hidden selection.
fn keep_grid_marks(area: Area, screen_shown: bool) -> bool {
    area == Area::Grid && !screen_shown
}

/// What of the side panels is on screen, for [`focus_home`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PanelsShown {
    /// The side panel shown in place of the grid.
    takeover: Option<Panel>,
    /// Whether each panel is beside the grid (or on its way there).
    left: bool,
    right: bool,
    /// Whether the left panel has something to go to: lyrics or links.
    left_content: bool,
}

/// A panel covering the grid takes precedence over the last focused area.
fn focus_home(last: Area, shown: PanelsShown) -> Area {
    match shown.takeover {
        Some(Panel::Left) => Area::Lyrics,
        Some(Panel::Right) => Area::Queue,
        None if last == Area::Lyrics && shown.left && shown.left_content => Area::Lyrics,
        None if last == Area::Queue && shown.right => Area::Queue,
        None => Area::Grid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_follows_navigation_commands_even_on_custom_keys() {
        assert!(navigates_cursor(&Command::Move(Direction::Down)));
        assert!(navigates_cursor(&Command::FocusNext));
        assert!(navigates_cursor(&Command::FocusPrevious));
        assert!(navigates_cursor(&Command::GotoPlayingIn(Facet::Album)));
        assert!(navigates_cursor(&Command::View("Albums".into())));
        assert!(navigates_cursor(&Command::NextView));
        assert!(navigates_cursor(&Command::PreviousView));
        assert!(navigates_cursor(&Command::Back));
        assert!(navigates_cursor(&Command::Open));
        assert!(navigates_cursor(&Command::Close));
        assert!(navigates_cursor(&Command::QueueMoveUp));
        assert!(navigates_cursor(&Command::GotoQueueCurrent));
        assert!(navigates_cursor(&Command::GotoLyricsCurrent));
        assert!(navigates_cursor(&Command::SearchNext));
        assert!(navigates_cursor(&Command::SearchPrevious));
        assert!(!navigates_cursor(&Command::Volume(Change::By(-5))));
        assert!(!navigates_cursor(&Command::PlayPause));
        assert!(!navigates_cursor(&Command::ToggleMute));
    }

    #[test]
    fn question_mark_only_closes_empty_key_help() {
        let question = KeyStroke::plain(Key::Char('?'));
        assert!(closes_key_help(question, false));
        assert!(!closes_key_help(question, true));
        assert!(!closes_key_help(KeyStroke::plain(Key::Char('a')), false));
    }

    #[test]
    fn key_help_respects_command_line_sequences_and_alternate_keys() {
        let config = honeyamp_core::config::Config::from_toml("[keymap.command-line]\n\"<C-g> <C-h>\" = \"move down\"")
            .expect("custom keymap")
            .config;
        let map = &config.keymap;
        let mut sequence = KeySequencer::new();
        let first = "<C-g>".parse::<KeyStroke>().unwrap();
        let last = "<C-h>".parse::<KeyStroke>().unwrap();
        assert!(lookup_chord(map, &sequence, (last, None)));
        assert!(!lookup_chord(map, &sequence, (last, Some(first))));
        assert!(!lookup_chord(map, &sequence, (first, None)));
        assert_eq!(sequence.feed(map, KeyContext::CommandLine, first, None), Step::Pending);
        assert!(!lookup_chord(map, &sequence, (last, None)));
        assert!(matches!(sequence.feed(map, KeyContext::CommandLine, last, None), Step::Run(_)));
    }

    #[test]
    fn a_menu_interrupts_queue_removal_and_clears_the_shortcut_hint() {
        let mut keys = PendingKeys::default();
        let map = honeyamp_core::keymap::Keymap::default();
        let d = KeyStroke::plain(Key::Char('d'));
        assert_eq!(keys.sequence.feed(&map, KeyContext::Queue, d, None), Step::Pending);
        keys.panel = Some(WhichKeyPanel {
            service: None,
            context: KeyContext::Queue,
            typed: vec![d],
            shown: Tween::fixed(1.0),
            closing: false,
        });
        keys.cancel(&Clock::new());
        assert!(keys.panel.as_ref().is_some_and(|p| p.closing && p.shown.target() == 0.0));
        assert_eq!(keys.sequence.feed(&map, KeyContext::Queue, d, None), Step::Pending);
    }

    #[test]
    fn filter_playback_requires_the_answer_for_this_query_and_tab() {
        assert!(current_filter("sea", "sea", "Artists", "artists"));
        assert!(!current_filter("", "", "Artists", "Artists"));
        assert!(!current_filter("  ", "  ", "Albums", "Albums"));
        assert!(!current_filter("sea", "se", "Artists", "Artists"));
        assert!(!current_filter("sea", "sea", "Artists", "Albums"));
    }

    #[test]
    fn source_commands_take_precedence_over_either_local_tab() {
        assert_eq!(BrowseScreen::current(true, true), BrowseScreen::Source);
        assert_eq!(BrowseScreen::current(true, false), BrowseScreen::Source);
        assert_eq!(BrowseScreen::current(false, true), BrowseScreen::Playlists);
        assert_eq!(BrowseScreen::current(false, false), BrowseScreen::Library);
    }

    #[test]
    fn a_guest_artist_from_a_playlist_filters_the_album_view() {
        let mut config = honeyamp_core::config::Config::default();
        config.views.swap(0, 1);
        config.views[1].name = "Records".into();
        let here = Place { selected: Some(AlbumKey(9)), cursor: GridCursor::Track(3), ..place("Playlists") };
        let filter = "artist:Guest".to_owned();
        assert_eq!(here.artist_filter(filter.clone(), &config), Place { filter, ..place("Records") });
    }

    #[test]
    fn revealing_a_hidden_playing_group_keeps_the_view_and_only_selects_the_tile() {
        let tile = AlbumKey(42);
        let destination = Place::reveal("Artists", tile);
        assert_eq!(destination, Place { selected: Some(tile), ..place("Artists") });
    }

    #[test]
    fn adding_to_a_playlist_reveals_a_hidden_cursor_and_ignores_key_repeat() {
        assert!(grid_cursor_action(&Command::AddToPlaylist));
        assert!(!grid_cursor_action(&Command::NewPlaylist));
    }

    #[test]
    fn visual_marks_leave_with_the_grid_even_when_lyrics_use_its_area() {
        assert!(keep_grid_marks(Area::Grid, false));
        assert!(!keep_grid_marks(Area::Grid, true));
        assert!(!keep_grid_marks(Area::Queue, false));
        assert!(!keep_grid_marks(Area::Lyrics, false));
    }

    #[test]
    fn seek_line_goes_by_the_lines_and_the_gaps() {
        // The intro (a gap at 0), lines at 10, 14 and 20, a gap at 24, a line at 30 and a
        // gap after it at 34.
        let lines =
            [(0.0, false), (10.0, true), (14.0, true), (20.0, true), (24.0, false), (30.0, true), (34.0, false)];
        let stops = line_stops(&lines);
        assert_eq!(stops, [0.0, 10.0, 14.0, 20.0, 24.0, 30.0, 34.0], "the intro is the start of the track");
        let next = |position, pending| line_target(&stops, position, pending, LineStep::Next);
        let previous = |position, pending| line_target(&stops, position, pending, LineStep::Previous);
        // Next: the line or the gap after the one sung now.
        assert_eq!(next(3.0, None), Some(1), "from the intro, the first line");
        assert_eq!(next(11.0, None), Some(2));
        assert_eq!(next(21.0, None), Some(4), "the gap after a line");
        assert_eq!(next(26.0, None), Some(5), "from the gap, the line after it");
        assert_eq!(next(31.0, None), Some(6), "the gap at the end");
        assert_eq!(next(35.0, None), None, "past the last stop: nothing");
        // Previous: well into a line or a gap restarts it; near its start, the stop before.
        assert_eq!(previous(17.0, None), Some(2));
        assert_eq!(previous(14.5, None), Some(1));
        assert_eq!(previous(10.5, None), Some(0), "from the first line, the start of the track");
        assert_eq!(previous(27.0, None), Some(4), "well into a gap, the gap again");
        assert_eq!(previous(30.5, None), Some(4), "from the line after a gap, the gap");
        assert_eq!(previous(3.0, None), Some(0), "the intro starts again");
        assert_eq!(previous(0.3, None), None, "at the start already: nothing");
        // In a row, from the stop asked for last: a count, keys pressed quickly or held.
        assert_eq!(next(11.0, Some(2)), Some(3));
        assert_eq!(next(11.0, Some(6)), None);
        assert_eq!(previous(17.0, Some(2)), Some(1), "no restart once on the way");
        assert_eq!(previous(17.0, Some(1)), Some(0));
        assert_eq!(previous(17.0, Some(0)), None, "a held key stops at the start");
    }

    #[test]
    fn one_counted_seek_matches_individual_line_steps_and_stops_at_both_ends() {
        let stops = [0.0, 3.0, 6.0, 7.0, 11.0];
        for position in [0.0, 2.0, 3.0, 5.9, 8.0, 11.0, 15.0] {
            for step in [LineStep::Next, LineStep::Previous] {
                for pending in [None, Some(1), Some(3)] {
                    let mut expected = None;
                    for count in 1..=8 {
                        expected = line_target(&stops, position, expected.or(pending), step).or(expected);
                        assert_eq!(counted_line_target(&stops, position, pending, step, count), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn seeking_by_line_visits_each_millisecond_once_even_between_audio_frames() {
        let stops = line_stops(&[(0.0, true), (0.0, true), (2.001, true), (2.001, true), (6.0, true)]);
        assert_eq!(stops, [0.0, 2.001, 6.0]);
        let landed = 88_244.0 / 44_100.0;
        assert_eq!(line_target(&stops, landed, None, LineStep::Next), Some(2));
        assert_eq!(line_target(&stops, 2.0, None, LineStep::Next), Some(1));
        assert_eq!(line_target(&stops, 6.0, None, LineStep::Previous), Some(1));
    }

    #[test]
    fn seek_line_stops_at_the_start_of_a_track_that_sings_late() {
        // A short intro has no gap of its own: the start of the track stands in for it.
        let stops = line_stops(&[(1.5, true), (6.0, true)]);
        assert_eq!(stops, [0.0, 1.5, 6.0]);
        assert_eq!(line_target(&stops, 2.0, None, LineStep::Previous), Some(0));
        assert_eq!(line_target(&stops, 0.2, None, LineStep::Next), Some(1));
        // Singing from the very start: the first line is the start.
        assert_eq!(line_stops(&[(0.0, true), (6.0, true)]), [0.0, 6.0]);
        assert_eq!(line_target(&[0.0, 6.0], 0.8, None, LineStep::Previous), Some(0));
        assert_eq!(line_target(&[0.0, 6.0], 0.2, None, LineStep::Previous), None);
    }

    #[test]
    fn lost_keys_go_to_what_is_on_screen() {
        // The grid under a panel shown in its place (opened with the mouse): the keys go
        // to that panel, whichever it is.
        let left_in_place = PanelsShown { takeover: Some(Panel::Left), left_content: true, ..PanelsShown::default() };
        assert_eq!(focus_home(Area::Grid, left_in_place), Area::Lyrics);
        let queue_in_place = PanelsShown { takeover: Some(Panel::Right), ..PanelsShown::default() };
        assert_eq!(focus_home(Area::Grid, queue_in_place), Area::Queue);
        // A panel with the keys that went with a narrower window: back to the grid.
        assert_eq!(focus_home(Area::Lyrics, PanelsShown::default()), Area::Grid);
        assert_eq!(focus_home(Area::Queue, PanelsShown::default()), Area::Grid);
        // A panel still on screen keeps them (its lyrics went with the track: its links).
        let both = PanelsShown { left: true, right: true, left_content: true, ..PanelsShown::default() };
        assert_eq!(focus_home(Area::Lyrics, both), Area::Lyrics);
        assert_eq!(focus_home(Area::Queue, both), Area::Queue);
        // A left panel with nothing to go to does not.
        assert_eq!(focus_home(Area::Lyrics, PanelsShown { left_content: false, ..both }), Area::Grid);
        // The queue in place of the grid takes the keys of a left panel that went.
        assert_eq!(focus_home(Area::Lyrics, queue_in_place), Area::Queue);
        // A toggle behind full screen lyrics can leave a sidebar mid-transition.
        assert_eq!(focus_home(Area::Lyrics, PanelsShown { takeover: Some(Panel::Right), ..both }), Area::Queue);
        assert_eq!(focus_home(Area::Queue, PanelsShown { takeover: Some(Panel::Left), ..both }), Area::Lyrics);
        assert_eq!(focus_home(Area::Grid, both), Area::Grid);
    }

    fn place(view: &str) -> Place {
        Place {
            view: view.into(),
            filter: String::new(),
            selected: None,
            open: None,
            inner: None,
            cursor: GridCursor::Tiles,
            scroll: None,
            focus: None,
        }
    }

    #[test]
    fn a_window_without_a_view_yet_leaves_no_way_back() {
        // The search popup's Command-2 opened a closed window on the result's artist:
        // the window had shown no view, so Esc must not ask for the view named "".
        assert!(!place("").can_return());
        assert!(place("Albums").can_return());
    }
}
