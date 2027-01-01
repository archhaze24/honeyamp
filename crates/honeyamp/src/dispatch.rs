//! The one dispatcher every input ends in.
//!
//! Keys in the main window, the `:` command line, the buttons of the window, the
//! command line interface over the socket, the tray menu and the global hotkey all
//! turn what the user did into an [`Action`] and hand it to [`dispatch`], with the
//! [`Origin`] it came from. Core commands go where their [`route`] says: the app
//! itself (windows, popup, config, quitting), the main window (navigation, panels,
//! the command line, views), or the [`Player`](crate::player::Player).
//!
//! Inputs inside a window [`post`] their action instead of dispatching it on the
//! spot: the dispatcher may need to update the very window that is handling the
//! input, which GPUI allows only once that handling is over.

use gpui::App;
use honeyamp_core::command::{self, CacheBuildAction, Change, Command, Facet, LyricsFetchScope};
use honeyamp_core::queue::{EntryId, Placement};

use crate::main_window::{MainWindow, Topic, queued, setup};
use crate::platform::window_actions;
use crate::player::{self, LinkTarget, Pick, PlayerCommand, PlayerError};
use crate::{app, log};

/// What the user asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A core command, typed, bound to a key or sent.
    Command(Command),
    /// Play an album, a track, a queue entry or a search result, replacing the queue.
    Play(Pick),
    /// Play as [`Action::Play`] does, but a lyric line (a search result, a track the
    /// filter found in its lyrics) from that line.
    PlayFromLine(Pick),
    /// Bring the main window forward and show a search result there: its album open,
    /// its track under the cursor; or with a facet what it belongs to, its album, its
    /// artist, its year or its genre.
    ShowInWindow(Pick, Option<Facet>),
    /// Bring the main window forward and show where a link of the playing track leads
    /// (from the menu bar panel): its album with the track under the cursor, an artist,
    /// its year. The same way as [`Action::ShowInWindow`], with Esc back.
    FollowLink(u64),
    /// Add an album, a track or a search result to the queue.
    Enqueue(Pick, Placement),
    /// Take a track out of the queue.
    Remove(Pick),
    /// Open an album or track's folder in the file manager.
    OpenFolder(Pick),
}

/// Where an action came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A key binding in the main window.
    Keymap,
    /// The `:` command line.
    CommandLine,
    /// A click in a window: a button, a tab, a cover.
    Window,
    /// A pinch, modified scroll or side mouse button. Show feedback as for a key.
    Gesture,
    /// A `honeyamp` command over the socket.
    Remote,
    /// The tray or menu bar menu.
    Tray,
    /// The global hotkey.
    Hotkey,
    /// The system: the application menu or the Dock icon on macOS.
    System,
    /// The command palette of the search popup, which shows what became of the
    /// command itself.
    Popup,
}

impl Origin {
    /// Whether the action came from inside the main window, where its messages are
    /// shown.
    fn in_main_window(self) -> bool {
        matches!(self, Origin::Keymap | Origin::CommandLine | Origin::Window | Origin::Gesture)
    }
}

/// Who carries out a core command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The app: windows, the popup, the config, help, quitting.
    App,
    /// The main window: navigation, focus, panels, views, the command line, and the
    /// commands that act on what is selected there.
    Window,
    /// The player: playback and the queue.
    Player,
}

/// Who carries out `command`.
///
/// ```
/// use honeyamp::dispatch::{Route, route};
/// use honeyamp_core::command::parse;
///
/// assert_eq!(route(&parse("next")?), Route::Player);
/// assert_eq!(route(&parse("toggle-panel left")?), Route::Window);
/// assert_eq!(route(&parse("reload-config")?), Route::App);
/// # Ok::<(), honeyamp_core::command::ParseError>(())
/// ```
pub fn route(command: &Command) -> Route {
    match command {
        Command::ShowWindow
        // From the popup, which shows its selection there: the popup resolves it.
        | Command::ShowInWindow(_)
        | Command::PickResult { .. }
        | Command::ReloadConfig
        | Command::Plugin { .. }
        | Command::ResumeLibrary
        | Command::Quit
        | Command::Help(_)
        | Command::Search(_)
        | Command::ToggleSearchPopup
        | Command::Sound(_)
        // The windows of the platform: the window with the keyboard, the app.
        | Command::CloseWindow
        | Command::Minimize
        | Command::Hide
        | Command::ToggleFullscreen
        | Command::OpenConfig
        | Command::CrashLogs
        | Command::DataSaver(_)
        // The system keeps it, not the player or the config.
        | Command::LaunchAtLogin(_)
        // It watches every window and the player.
        | Command::Debug(_)
        // Asking first: a card in the window, or the estimate for the terminal.
        | Command::HistorySync | Command::HistorySyncOff
        | Command::CacheBuild(CacheBuildAction::Ask) => Route::App,
        Command::CommandLine
        | Command::Move(_)
        | Command::Top
        | Command::Bottom
        | Command::Page(_)
        | Command::HalfPage(_)
        | Command::Open
        | Command::Close
        | Command::Activate
        | Command::SearchNext
        | Command::SearchPrevious
        | Command::Filter(_)
        | Command::FilterClear
        | Command::Focus(_)
        | Command::FocusPanel(_)
        | Command::RevealCursor
        | Command::PlayFromLine
        | Command::FocusNext
        | Command::FocusPrevious
        | Command::GotoPlaying
        | Command::GotoPlayingTrack
        | Command::ShowPlayingDetails
        | Command::CopySelection
        | Command::Visual
        | Command::VisualRange
        | Command::AddToPlaylist
        | Command::NewPlaylist
        | Command::SelectionOrder
        | Command::OpenFolder
        | Command::CopyFile
        | Command::Download
        | Command::KeepOffline
        | Command::KeepListOffline
        | Command::CopyOriginal
        | Command::ContextMenu
        | Command::TabList
        | Command::GotoPlayingIn(_)
        | Command::GotoCursor(_)
        | Command::GotoQueueCurrent
        | Command::GotoLyricsCurrent
        | Command::Back
        | Command::TogglePanel(_)
        | Command::ToggleLyricsFullscreen
        | Command::TagNotes
        // A card over the window.
        | Command::About
        | Command::CheckUpdates
        | Command::Settings
        | Command::Sync
        | Command::LikePlaying
        // The window knows the lyric lines and the position it shows them at.
        | Command::SeekLine(_)
        // These act on what is selected in the window, which the window resolves.
        | Command::PlayAlbum
        | Command::PlaySelection
        | Command::PlayNext
        | Command::QueueAdd
        | Command::Like
        | Command::TrackWave
        | Command::QueueMoveUp | Command::QueueMoveDown | Command::QueueRemove => Route::Window,
        Command::PlayPause
        | Command::Play
        | Command::Pause
        | Command::Stop
        | Command::Next
        | Command::Previous
        | Command::Seek(_)
        | Command::Volume(_)
        | Command::ToggleMute
        | Command::Shuffle(_)
        | Command::Repeat(_)
        | Command::NextAlbum
        | Command::PreviousAlbum
        | Command::QueueRandomAlbum
        | Command::QueueClear
        | Command::Undo
        // The player keeps the order of the filter's units with its settings.
        | Command::FilterOrder(_)
        // The player owns the library and scans it.
        | Command::Rescan
        | Command::LyricsOffset(_)
        // The player keeps the correction per output device and applies it.
        | Command::OutputDelay(_)
        // The player arranges the albums of a view; the window shows the view it names.
        | Command::View(_)
        | Command::NextView
        | Command::PreviousView
        // The player owns the library folders and rescans them.
        | Command::LibraryAdd(_)
        | Command::LibraryRemove(_)
        | Command::MergeData(_)
        // The player keeps these settings of the window, which follows what it publishes.
        | Command::ToggleFormatInfo
        | Command::ToggleWaveform
        | Command::ToggleSpectrum
        | Command::Language(_)
        | Command::UiScale(_)
        | Command::LyricsBars(_)
        | Command::LyricsBarCount(_)
        | Command::LyricsVisual(_)
        | Command::LyricsSync(_)
        | Command::Instrumental(_)
        | Command::Power(_)
        | Command::Fps(_)
        | Command::MusicbrainzWarnings(_)
        // The player owns everything that fetches, and the lyrics of the playing track.
        | Command::Network(_)
        | Command::ArtistPictures(_)
        | Command::ForceInstrumental
        | Command::LyricsSource(_)
        | Command::LyricsFetch(LyricsFetchScope::Current)
        | Command::CacheBuild(
            CacheBuildAction::Start | CacheBuildAction::Pictures | CacheBuildAction::Lyrics | CacheBuildAction::Stop,
        )
        | Command::Zoom(_) => Route::Player,
        // The selected album, which the window resolves.
        Command::LyricsFetch(LyricsFetchScope::Album) => Route::Window,
    }
}

// The player arranges the tiles, but choosing a view is window navigation.
// An explicit switch must not compete with restoration of the previous view.
pub(crate) fn changes_view(command: &Command) -> bool {
    matches!(command, Command::View(_) | Command::NextView | Command::PreviousView)
}

pub(crate) fn local_library_command(name: &str) -> bool {
    matches!(
        name,
        "queue-random-album"
            | "filter-order"
            | "rescan-library"
            | "library-add"
            | "library-remove"
            | "merge-data"
            | "build-caches"
            | "tag-warnings"
            | "history-sync"
            | "new-playlist"
    )
}

/// A cache build belongs to the local library, but the task and its stop
/// button stay visible after switching sources.
pub(crate) fn needs_local_library(command: &Command, building: bool) -> bool {
    match command {
        Command::CacheBuild(CacheBuildAction::Stop) => false,
        Command::CacheBuild(CacheBuildAction::Ask) => !building,
        _ => local_library_command(command.name()),
    }
}

fn source_requirement(command: &Command, streaming: bool, building: bool) -> Result<(), DispatchError> {
    if streaming && needs_local_library(command, building) {
        return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-choose-library")));
    }
    if !streaming && *command == Command::Sync {
        return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-choose-service")));
    }
    Ok(())
}

pub(crate) fn validate_source(command: &Command, cx: &mut App) -> Result<(), DispatchError> {
    let streaming = crate::api::active_library(cx).is_some();
    let building = streaming
        && matches!(command, Command::CacheBuild(CacheBuildAction::Ask))
        && player::with(cx, |player, cx| player.task(honeyamp_core::task::TaskKind::CacheBuild, cx)).is_some();
    source_requirement(command, streaming, building)
}

pub(crate) fn validate_view(command: &Command, cx: &App) -> Result<(), DispatchError> {
    if let Command::View(name) = command
        && crate::api::active_library(cx).is_none()
        && app::state(cx).config.resolve_tab(name).is_none()
    {
        let tabs = app::state(cx)
            .config
            .tab_names()
            .into_iter()
            .enumerate()
            .map(|(index, name)| format!("{} · {name}", index + 1))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(DispatchError::UnknownView(name.clone(), tabs));
    }
    Ok(())
}

/// Whether a command in the search popup needs the main window. The popup
/// opens it for navigation, view switches and the list of keyboard shortcuts.
/// In the terminal, `-w` opens the window if closed. For example,
/// `honeyamp cmd -w view 1` selects the first tab.
///
/// ```
/// use honeyamp::dispatch::needs_window;
/// use honeyamp_core::command::parse;
///
/// assert!(needs_window(&parse("goto-playing")?));
/// assert!(needs_window(&parse("help")?));
/// assert!(!needs_window(&parse("help seek")?), "a usage line needs no window");
/// assert!(!needs_window(&parse("volume +5")?));
/// # Ok::<(), honeyamp_core::command::ParseError>(())
/// ```
pub fn needs_window(command: &Command) -> bool {
    changes_view(command) || route(command) == Route::Window || *command == Command::Help(None)
}

// A plugin panel owns the keyboard until its job ends. A terminal or a
// second window must not move focus to a control beneath it. These window
// commands only use the current track or service, or print help in the CLI.
fn conflicts_with_plugin_panel(command: &Command) -> bool {
    needs_window(command)
        && !matches!(command, Command::Help(_) | Command::SeekLine(_) | Command::LikePlaying | Command::Sync)
}

pub(crate) fn browser_busy(cx: &App) -> bool {
    app::main_window(cx).is_some_and(|main| main.read(cx).is_ok_and(|view| !view.can_focus_browser(cx)))
}

/// Shift-Enter keeps the input active only when it will not steal focus
/// from the command itself or intercept the action as an editing shortcut.
pub(crate) fn keeps_palette(command: &Command) -> bool {
    match route(command) {
        Route::Window => false,
        Route::Player => !changes_view(command),
        Route::App if let Command::Sound(edit) = command => crate::sound::edits_in_place(edit),
        Route::App => matches!(
            command,
            Command::HistorySyncOff
                | Command::Debug(_)
                | Command::LaunchAtLogin(_)
                | Command::DataSaver(_)
                | Command::Help(Some(_))
                | Command::ReloadConfig
        ),
    }
}

/// What a command does to the full-screen lyrics lying over the main window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverLyrics {
    /// They stay: the command changes playback or a setting, or shows something that
    /// is drawn above them (the palette of commands or keys, a toast).
    Keep,
    /// They go first, with their usual fade, and the command acts on the browser
    /// under them: it navigates or shows something of the grid, the panels or the
    /// filter, which they would hide.
    Leave,
    /// Nothing happens: the command acts at the keyboard cursor of an area, and the
    /// full-screen lyrics have none. (It would move a cursor hidden under them.)
    Inert,
}

/// What `command` does to the full-screen lyrics, while they are shown. The one place
/// that decides it, per kind of command; [`dispatch`] applies it.
pub fn over_fullscreen_lyrics(command: &Command) -> OverLyrics {
    match command {
        // Navigation of the browser, and what shows or acts on its selection.
        Command::Filter(_)
        | Command::FilterClear
        | Command::SearchNext
        | Command::SearchPrevious
        | Command::Focus(_)
        | Command::FocusPanel(_)
        | Command::FocusNext
        | Command::FocusPrevious
        | Command::GotoPlaying
        | Command::GotoPlayingTrack
        | Command::GotoPlayingIn(_)
        | Command::GotoQueueCurrent
        | Command::GotoLyricsCurrent
        | Command::Back
        | Command::View(_)
        | Command::TabList
        | Command::NextView
        | Command::PreviousView
        | Command::ShowInWindow(_)
        | Command::TagNotes
        | Command::PlayAlbum
        | Command::PlaySelection
        | Command::PlayNext
        | Command::QueueAdd
        | Command::QueueMoveUp
        | Command::QueueMoveDown
        | Command::QueueRemove => OverLyrics::Leave,
        // The keyboard cursor of the area with the focus.
        Command::Move(_)
        | Command::Top
        | Command::Bottom
        | Command::Page(_)
        | Command::HalfPage(_)
        | Command::RevealCursor
        | Command::GotoCursor(_)
        | Command::Open
        | Command::Activate
        | Command::PlayFromLine
        | Command::CopySelection
        | Command::Visual
        | Command::VisualRange
        | Command::AddToPlaylist
        | Command::NewPlaylist
        | Command::SelectionOrder
        | Command::OpenFolder
        | Command::CopyFile
        | Command::Download
        | Command::KeepOffline
        | Command::KeepListOffline
        | Command::CopyOriginal => OverLyrics::Inert,
        // Drawn above them, or handled by the screen itself (Esc closes it).
        Command::CommandLine
        | Command::Help(_)
        | Command::About
        | Command::CheckUpdates
        | Command::Settings
        | Command::Close
        | Command::ToggleLyricsFullscreen
        | Command::ShowPlayingDetails
        | Command::ContextMenu => OverLyrics::Keep,
        // The layout under them, shown when they go.
        Command::TogglePanel(_) => OverLyrics::Keep,
        // Playback, the queue, settings, the library, the app and its windows.
        Command::ShowWindow
        | Command::PickResult { .. }
        | Command::ReloadConfig
        | Command::Plugin { .. }
        | Command::ResumeLibrary
        | Command::Quit
        | Command::Search(_)
        | Command::ToggleSearchPopup
        | Command::Sound(_)
        | Command::CloseWindow
        | Command::Minimize
        | Command::Hide
        | Command::ToggleFullscreen
        | Command::OpenConfig
        | Command::CrashLogs
        | Command::Like
        | Command::TrackWave
        | Command::LikePlaying
        | Command::PlayPause
        | Command::Play
        | Command::Pause
        | Command::Stop
        | Command::Next
        | Command::Previous
        | Command::Seek(_)
        | Command::Volume(_)
        | Command::ToggleMute
        | Command::Shuffle(_)
        | Command::Repeat(_)
        | Command::NextAlbum
        | Command::PreviousAlbum
        | Command::QueueRandomAlbum
        | Command::QueueClear
        | Command::Undo
        | Command::FilterOrder(_)
        | Command::Rescan
        | Command::LyricsOffset(_)
        | Command::OutputDelay(_)
        | Command::DataSaver(_)
        | Command::Sync
        | Command::LaunchAtLogin(_)
        | Command::Debug(_)
        | Command::LibraryAdd(_)
        | Command::LibraryRemove(_)
        | Command::MergeData(_)
        | Command::ToggleFormatInfo
        | Command::ToggleWaveform
        | Command::ToggleSpectrum
        | Command::Language(_)
        | Command::UiScale(_)
        | Command::LyricsBars(_)
        | Command::LyricsBarCount(_)
        | Command::LyricsVisual(_)
        | Command::LyricsSync(_)
        | Command::Instrumental(_)
        | Command::Power(_)
        | Command::Fps(_)
        | Command::Network(_)
        | Command::MusicbrainzWarnings(_)
        | Command::ArtistPictures(_)
        | Command::ForceInstrumental
        | Command::LyricsSource(_)
        | Command::LyricsFetch(LyricsFetchScope::Current)
        | Command::SeekLine(_)
        | Command::HistorySync
        | Command::HistorySyncOff
        | Command::CacheBuild(_)
        | Command::Zoom(_) => OverLyrics::Keep,
        // It acts on the grid's selection, hidden under them.
        Command::LyricsFetch(LyricsFetchScope::Album) => OverLyrics::Inert,
    }
}

/// What an action does to the full-screen lyrics (shown, so the main window is open):
/// showing a result or following a link navigates the main window.
fn action_over_lyrics(action: &Action) -> OverLyrics {
    match action {
        Action::Command(command) => over_fullscreen_lyrics(command),
        Action::ShowInWindow(..) | Action::FollowLink(_) => OverLyrics::Leave,
        Action::Play(_) | Action::PlayFromLine(_) | Action::Enqueue(..) | Action::Remove(_) | Action::OpenFolder(_) => {
            OverLyrics::Keep
        }
    }
}

/// Applies [`over_fullscreen_lyrics`] before `action`: takes the lyrics away for one
/// that navigates. Returns `false` for one that is to do nothing over them.
fn prepare_lyrics_screen(action: &Action, cx: &mut App) -> bool {
    let Some(main) = app::main_window(cx) else { return true };
    let shown = main.read(cx).is_ok_and(MainWindow::lyrics_screen_has_keys);
    if !shown {
        return true;
    }
    // What the screen takes itself: moving into the links of its header, and, where it
    // is the left panel of a narrow window, that panel's keys.
    if let Action::Command(command) = action
        && main.read(cx).is_ok_and(|main| main.screen_takes(command, cx))
    {
        return true;
    }
    match action_over_lyrics(action) {
        OverLyrics::Keep => true,
        OverLyrics::Leave => {
            main.update(cx, |main, window, cx| main.leave_lyrics_fullscreen(window, cx)).ok();
            true
        }
        OverLyrics::Inert => false,
    }
}

/// What a command does to a side panel shown in place of the grid (in a window too
/// narrow for it beside the grid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverPanel {
    /// It stays: the command acts in the panel, on playback or a setting, or moves the
    /// keyboard itself (`focus`, which gives the grid back on its own).
    Keep,
    /// The grid comes back first, and the command acts on it: it navigates the browser
    /// or acts on its selection, which the panel would hide.
    Leave,
}

/// What `command` does to the side panel `panel` shown in place of the grid. The one
/// place that decides it; [`dispatch`] applies it.
pub fn over_panel_in_place(command: &Command, panel: command::Panel) -> OverPanel {
    use command::Panel;
    match command {
        // The browser: views, the filter and its matches, the playing album, links.
        Command::Filter(_)
        | Command::FilterClear
        | Command::SearchNext
        | Command::SearchPrevious
        | Command::GotoPlaying
        | Command::GotoPlayingTrack
        | Command::GotoPlayingIn(_)
        | Command::Back
        | Command::View(_)
        | Command::TabList
        | Command::NextView
        | Command::PreviousView
        | Command::ShowInWindow(_)
        // What acts on the selection of the grid.
        | Command::TagNotes
        | Command::LyricsFetch(LyricsFetchScope::Album)
        | Command::PlayAlbum
        | Command::PlaySelection
        | Command::PlayNext
        | Command::QueueAdd => OverPanel::Leave,
        // The queue's own keys, where the queue is the panel.
        Command::QueueMoveUp | Command::QueueMoveDown | Command::QueueRemove if panel == Panel::Left => OverPanel::Leave,
        _ => OverPanel::Keep,
    }
}

/// What an action does to a side panel shown in place of the grid: showing a result or
/// following a link is navigation; `search` that opens the popup is not.
fn action_over_panel(action: &Action, panel: command::Panel) -> OverPanel {
    match action {
        Action::Command(command) => over_panel_in_place(command, panel),
        Action::ShowInWindow(..) | Action::FollowLink(_) => OverPanel::Leave,
        Action::Play(_) | Action::PlayFromLine(_) | Action::Enqueue(..) | Action::Remove(_) | Action::OpenFolder(_) => {
            OverPanel::Keep
        }
    }
}

/// Applies [`over_panel_in_place`] before `action`: gives the grid its place back for
/// one that navigates.
fn prepare_panel_in_place(action: &Action, cx: &mut App) {
    let Some(main) = app::main_window(cx) else { return };
    let Some(panel) = main.read(cx).ok().and_then(|main| main.panel_in_place(cx)) else { return };
    if action_over_panel(action, panel) == OverPanel::Leave {
        main.update(cx, |main, window, cx| main.leave_panel_in_place(window, cx)).ok();
    }
}

/// Whether a count typed before a key binding (`5j`) repeats `command`: commands that
/// move or adjust by a step do, the others run once.
pub fn takes_count(command: &Command) -> bool {
    match command {
        Command::Move(_)
        | Command::Page(_)
        | Command::HalfPage(_)
        | Command::PreviousView
        | Command::Next
        | Command::Previous
        | Command::SeekLine(_) => true,
        Command::Zoom(zoom) => *zoom != command::Zoom::Reset,
        Command::Seek(change)
        | Command::Volume(change)
        | Command::LyricsOffset(change)
        | Command::OutputDelay(change) => {
            matches!(change, Change::By(_))
        }
        _ => false,
    }
}

/// Why an action was not carried out.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DispatchError {
    /// The command needs the main window, which is closed.
    #[error("{}", honeyamp_i18n::tr("error-closed"))]
    NoWindow,
    /// No configured view has this name or number.
    #[error("{label} · {0:?} ({1})",label=honeyamp_i18n::tr("error-unknown-view"))]
    UnknownView(String, String),
    /// The command acts on the selection, and nothing is selected.
    #[error("{}", honeyamp_i18n::tr("app-none"))]
    NothingSelected,
    /// The command means nothing where the keyboard focus is.
    #[error("{0}")]
    NotHere(&'static str),
    /// Feedback about the connected device only applies while it controls playback.
    #[error("{0}")]
    DeviceControl(&'static str),
    /// The command needs lyrics, and the playing track has none.
    #[error("{}", honeyamp_i18n::tr("app-no-screen"))]
    NoLyrics,
    /// `n` or `N` without matches of the search field.
    #[error("{}", honeyamp_i18n::tr("app-no-result"))]
    NoMatches,
    /// The popup window could not be opened.
    #[error("{label} · {0}",label=honeyamp_i18n::tr("error-popup"))]
    Popup(String),
    /// The main window could not be opened.
    #[error("{label} · {0}",label=honeyamp_i18n::tr("error-window"))]
    Window(String),
    /// The config file has a problem; the config in use stays.
    #[error("{label} · {0}",label=honeyamp_i18n::tr("error-config"))]
    Config(String),
    /// The crash reports folder is unavailable.
    #[error("{0}")]
    CrashLogs(String),
    /// The login item could not be made or removed.
    #[error("{label} · {0}",label=honeyamp_i18n::tr("error-login"))]
    LoginItem(String),
    /// The plugin action could not be started.
    #[error("{0}")]
    Plugin(String),
    /// `help` for a command that does not exist.
    #[error("{0}")]
    Help(command::ParseError),
    /// The player refused.
    #[error(transparent)]
    Player(#[from] PlayerError),
}

/// What became of an action: done, with a note for the user, or not done.
pub type Outcome = Result<Option<String>, DispatchError>;

/// Open only a concrete album or track. Some synthetic groups use their
/// first album for navigation, which would open an unrelated folder here.
pub(crate) fn open_folder(pick: Pick, cx: &mut App) -> Outcome {
    if matches!(pick, Pick::Group { .. }) {
        return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-open-pick")));
    }
    let folder = player::with(cx, |player, _| player.folder_for(pick))
        .ok_or(DispatchError::NotHere(honeyamp_i18n::tr("app-moved")))?;
    cx.open_with_system(&folder);
    Ok(None)
}

/// A query belongs to the source that was active when the user sent it.
/// Opening a window may yield to a library switch or sign-in.
#[derive(Clone, Copy, Default)]
pub(crate) struct SearchScope(Option<u64>);

impl SearchScope {
    pub(crate) fn current(cx: &App) -> Self {
        Self(Some(crate::api::search_revision(cx)))
    }

    fn requires_same_source(command: &Command) -> bool {
        matches!(command, Command::Search(_) | Command::Filter(_) | Command::ToggleSearchPopup)
    }

    pub(crate) fn for_command(command: &Command, cx: &App) -> Self {
        Self(Self::requires_same_source(command).then(|| crate::api::search_revision(cx)))
    }

    pub(crate) fn check(self, cx: &App) -> Result<(), DispatchError> {
        if self.0.is_some_and(|revision| revision != crate::api::search_revision(cx)) {
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("source-search-changed")));
        }
        Ok(())
    }
}

type MainCommand = Box<dyn FnOnce(gpui::WindowHandle<MainWindow>, &mut App) -> Outcome>;

/// Window creation can finish on a later turn of the event loop. Keep the
/// command and its reply together until the window is ready.
pub(crate) enum Completion {
    Done(Option<String>),
    Main { restore: bool, run: MainCommand },
    Popup(app::PopupRequest),
}

pub(crate) type Started = Result<Completion, DispatchError>;

impl Completion {
    pub(crate) fn main(
        restore: bool,
        run: impl FnOnce(gpui::WindowHandle<MainWindow>, &mut App) -> Outcome + 'static,
    ) -> Self {
        Self::Main { restore, run: Box::new(run) }
    }
}

pub(crate) fn finish(result: Started, cx: &mut App, reply: impl FnOnce(Outcome, &mut App) + 'static) {
    match result {
        Err(err) => reply(Err(err), cx),
        Ok(Completion::Done(message)) => reply(Ok(message), cx),
        Ok(Completion::Main { restore, run }) => app::with_main_window(restore, cx, move |opened, cx| {
            let result = opened.and_then(|main| run(main, cx));
            reply(result, cx);
        }),
        Ok(Completion::Popup(request)) => request.open(cx, Box::new(reply)),
    }
}

/// Carries out an action outside a window update. Inside one, [`post`]
/// the action instead. A new window reports its result once it opens.
pub fn dispatch(
    action: Action,
    origin: Origin,
    activation_token: Option<&str>,
    cx: &mut App,
    reply: impl FnOnce(Outcome, &mut App) + 'static,
) {
    let result = dispatch_steps(action, origin, activation_token, 1, cx);
    finish(result, cx, reply);
}

fn dispatch_steps(action: Action, origin: Origin, activation_token: Option<&str>, steps: u32, cx: &mut App) -> Started {
    // Reject local edits before showing a success toast. Source actions can
    // still ask the device to append a track through its own service.
    if crate::api::external::snapshot(cx).is_some()
        && matches!(
            action,
            Action::Enqueue(..)
                | Action::Remove(_)
                | Action::Command(Command::QueueRandomAlbum | Command::QueueClear | Command::Undo)
        )
    {
        return Err(DispatchError::DeviceControl(honeyamp_i18n::tr("external-stop-first")));
    }
    if let Action::Command(command) = &action {
        if crate::panels::active(cx) && conflicts_with_plugin_panel(command) {
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-dialog-open")));
        }
        // Custom field shortcuts and global hotkeys can bypass both palettes.
        if matches!(origin, Origin::Keymap | Origin::Hotkey)
            && setup::conflicts_with_setup(command)
            && setup::visible(cx)
        {
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("welcome-command-blocked")));
        }
        // Reject navigation before source_view can switch tabs or prepare_navigation
        // can take focus out of a dialog, even if the command would find no matches.
        let grid_navigation = changes_view(command)
            || matches!(
                command,
                Command::Filter(_)
                    | Command::FilterClear
                    | Command::SearchNext
                    | Command::SearchPrevious
                    | Command::GotoPlaying
                    | Command::GotoPlayingTrack
                    | Command::Back
            );
        let moves_focus = grid_navigation
            || matches!(
                command,
                Command::Focus(_)
                    | Command::FocusPanel(_)
                    | Command::FocusNext
                    | Command::FocusPrevious
                    | Command::GotoPlayingIn(_)
                    | Command::GotoCursor(_)
                    | Command::GotoQueueCurrent
                    | Command::GotoLyricsCurrent
            );
        if moves_focus && browser_busy(cx) {
            return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-dialog-open")));
        }
        if changes_view(command) {
            let streaming = crate::api::active_library(cx).is_some();
            if (origin == Origin::Remote || streaming) && !app::main_window_open(cx) {
                return Err(DispatchError::NoWindow);
            }
            if let Some(main) = app::main_window(cx)
                && main.update(cx, |main, w, cx| main.source_view(command, steps, w, cx)).unwrap_or(false)
            {
                return Ok(Completion::Done(None));
            }
            if streaming {
                return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-missing-view")));
            }
            validate_view(command, cx)?;
        } else {
            validate_source(command, cx)?;
        }
        if grid_navigation
            && !origin.in_main_window()
            && let Some(main) = app::main_window(cx)
        {
            main.update(cx, MainWindow::prepare_navigation).ok();
        }
    }
    if !prepare_lyrics_screen(&action, cx) {
        return Ok(Completion::Done(None));
    }
    prepare_panel_in_place(&action, cx);
    match action {
        Action::Play(pick) => player::with(cx, |player, cx| player.play(pick, cx)).map(|()| None).map_err(Into::into),
        Action::PlayFromLine(pick) => {
            player::with(cx, |player, cx| player.play_from_line(pick, cx)).map(|()| None).map_err(Into::into)
        }
        Action::ShowInWindow(pick, facet) => {
            let target = player::with(cx, |player, cx| match facet {
                None => player.locate(pick, cx),
                Some(facet) => player.locate_related(pick, facet, cx),
            });
            return open_target(target, cx);
        }
        Action::FollowLink(link) => {
            let target = player::with(cx, |player, cx| player.follow_link(link, cx));
            if target.is_none() {
                return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-broken")));
            }
            return open_target(target, cx);
        }
        Action::Enqueue(pick, placement) => {
            player::with(cx, |player, cx| player.enqueue(pick, placement, cx))?;
            // The queue may be hidden, or what was added far down in it.
            if origin.in_main_window() {
                let name = player::with(cx, |player, cx| player.describe(pick, " — ", cx));
                with_main_window(cx, |main, cx| main.show_feedback(queued(placement, name), cx));
            }
            Ok(None)
        }
        Action::Remove(pick) => {
            player::with(cx, |player, cx| player.remove(pick, cx)).map(|()| None).map_err(Into::into)
        }
        Action::OpenFolder(pick) => open_folder(pick, cx),
        Action::Command(command) => {
            // A device can reject a mode before any feedback timer is armed.
            let external = crate::api::external::control(&command, steps, cx).map_err(DispatchError::DeviceControl)?;
            // The lyrics menu closes after a click. Report timing and visual changes
            // the same way as for the keyboard.
            if let Some(topic) = Topic::of(&command).filter(|topic| {
                origin != Origin::Window
                    || matches!(topic, Topic::LyricsOffset | Topic::LyricsVisual | Topic::LyricsBars | Topic::UiScale)
            }) {
                with_main_window(cx, |main, cx| main.expect_feedback(topic, cx));
            }
            if external || steps == 1 && crate::api::intercept_transport(&command, origin, cx) {
                return Ok(Completion::Done(None));
            }
            match PlayerCommand::new(command) {
                Ok(mut command) => player::with(cx, |player, cx| {
                    if origin != Origin::Remote && matches!(command.command(), Command::Seek(_)) {
                        command.seek_target = crate::platform::media::displayed_track(cx).map(EntryId);
                    }
                    player.run(command.with_count(steps), cx)
                })
                .map(|()| None)
                .map_err(Into::into),
                Err(command) => {
                    return match route(&command) {
                        Route::Window => app::run_in_main_window(command, cx),
                        Route::App | Route::Player => run_app_command(command, origin, activation_token, cx),
                    };
                }
            }
        }
    }
    .map(Completion::Done)
}

/// Brings the window forward and shows the destination, with Esc back.
pub(crate) fn open_target(target: Option<LinkTarget>, cx: &mut App) -> Started {
    if !app::main_window_open(cx) && target.is_some() {
        // The text field belongs to the closed window, but its filter can still
        // hide the destination in the player. A new search destination starts clear.
        player::with(cx, |player, cx| player.filter("", cx));
    }
    Ok(Completion::main(target.is_none(), move |main, cx| {
        if let Some(target) = target {
            if browser_busy(cx) {
                return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-dialog-open")));
            }
            main.update(cx, |main, window, cx| main.show_target(target, window, cx))
                .map_err(|_| DispatchError::NoWindow)?;
        }
        Ok(None)
    }))
}

/// Runs `f` on the main window, if it is open.
fn with_main_window(cx: &mut App, f: impl FnOnce(&mut MainWindow, &mut gpui::Context<MainWindow>)) {
    if let Some(main) = app::main_window(cx) {
        main.update(cx, |main, _, cx| f(main, cx)).ok();
    }
}

/// Carries out a command whose route is [`Route::App`].
fn run_app_command(command: Command, origin: Origin, activation_token: Option<&str>, cx: &mut App) -> Started {
    match command {
        Command::ShowWindow | Command::ShowInWindow(None) => return Ok(Completion::main(true, |_, _| Ok(None))),
        // Only the search popup can resolve a row or a link from that row.
        Command::ShowInWindow(Some(_)) | Command::PickResult { .. } => {
            Err(DispatchError::NotHere(honeyamp_i18n::tr("app-result")))
        }
        Command::ReloadConfig => app::reload_config(origin.in_main_window(), cx),
        Command::Sound(command) => crate::sound::dispatch(command, cx),
        Command::ResumeLibrary => {
            let source = crate::api::active_library(cx).map(|s| s.0);
            crate::api::interrupt_playlists(true, cx);
            crate::player::with(cx, |p, _| p.source_request(honeyamp_core::player::Request::ResumeLibrary(source)));
            Ok(None)
        }
        Command::Plugin { id, action } => {
            crate::api::plugin_action(&id, &action, cx).map(|()| None).map_err(DispatchError::Plugin)
        }
        Command::Quit => {
            app::quit(cx);
            Ok(Some("quitting".into()))
        }
        // In the window, help is the palette of keys (`?`).
        Command::Help(None) if origin.in_main_window() => app::toggle_key_help(cx),
        Command::Help(None) => Ok(Some(command::help_text().trim_end().to_string())),
        Command::Help(Some(name)) => {
            let spec = command::find(&name).ok_or_else(|| {
                // The same message as for a command typed wrong.
                let error = command::parse(&name).err().unwrap_or(command::ParseError::Empty);
                DispatchError::Help(error)
            })?;
            let mut usage = format!("{}: {}", spec.usage(), spec.localized_description());
            if origin == Origin::Remote {
                for action in spec.action_usages() {
                    usage.push_str("\n  ");
                    usage.push_str(&action);
                }
            }
            Ok(Some(usage))
        }
        // The popup speaks for itself in the window; the message is for the terminal.
        Command::ToggleSearchPopup => return app::toggle_popup(origin.in_main_window(), activation_token, cx),
        Command::CloseWindow => window_actions::close_window(origin == Origin::Window, cx),
        Command::Minimize => window_actions::minimize_window(cx),
        Command::Hide => window_actions::hide_app(cx),
        Command::ToggleFullscreen => window_actions::toggle_full_screen(cx),
        Command::OpenConfig => window_actions::open_config(cx),
        Command::CrashLogs => window_actions::open_crash_logs(cx),
        Command::LaunchAtLogin(switch) => app::set_launch_at_login(switch, cx),
        Command::DataSaver(switch) => {
            use honeyamp_core::config::{Preference, SettingValue, edit_settings};
            use honeyamp_i18n::tr;
            let enabled = switch.apply(app::state(cx).config.network.data_saver);
            let path = app::config_path(cx).ok_or_else(|| DispatchError::Config("No config path".into()))?;
            let edit = Preference::DataSaver.edit(SettingValue::Bool(enabled)).map_err(DispatchError::Config)?;
            edit_settings(&path, &[edit]).map_err(|e| DispatchError::Config(e.to_string()))?;
            app::reload_config(true, cx)?;
            let status = tr(if enabled { "card-on" } else { "card-off" });
            Ok(Some(format!("{} · {status}", tr("settings-data-saver"))))
        }
        Command::CacheBuild(_) => return app::ask_cache_build(cx),
        Command::HistorySync | Command::HistorySyncOff => {
            let (roots, status) = player::with(cx, |player, _| player.history_sync())
                .ok_or(DispatchError::NotHere(honeyamp_i18n::tr("app-sync-local")))?;
            if command == Command::HistorySyncOff {
                player::with(cx, |player, _| player.set_history_sync(None));
            } else {
                if app::state(cx).config.startup_fallback {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-sync-fix")));
                }
                if roots.is_empty() && status.root.is_none() {
                    return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-sync-add")));
                }
                return Ok(Completion::main(true, move |main, cx| {
                    main.update(cx, |view, _, cx| view.ask_history_sync(roots, status, cx))
                        .map_err(|_| DispatchError::NoWindow)?;
                    Ok(None)
                }));
            }
            Ok(None)
        }
        Command::Debug(action) => crate::profile::run(action, cx),
        Command::Search(query) => return app::show_popup(query, origin.in_main_window(), activation_token, cx),
        // `dispatch` sends everything else elsewhere.
        other => {
            log::warn(format_args!("`{other}` reached the app by mistake"));
            Ok(None)
        }
    }
    .map(Completion::Done)
}

/// Dispatches an action once the current update is over, and shows or logs what
/// became of it.
pub fn post(action: Action, origin: Origin, cx: &mut App) {
    let scope = match &action {
        Action::Command(command) => SearchScope::for_command(command, cx),
        _ => SearchScope::default(),
    };
    // The window can switch songs between a pointer release and this deferred dispatch.
    let seek = matches!(action, Action::Command(Command::Seek(_))).then(|| crate::platform::media::displayed_track(cx));
    cx.defer(move |cx| {
        if seek.is_some_and(|id| id != crate::platform::media::displayed_track(cx)) {
            return;
        }
        if let Err(error) = scope.check(cx) {
            return report(Err(error), origin, cx);
        }
        let _work = honeyamp_ui::debug::ui_work(cx, "deferred: command dispatch");
        dispatch(action, origin, None, cx, move |outcome, cx| report(outcome, origin, cx));
    });
}

/// A repeated relative adjustment has a single destination. Apply it once
/// so a count cannot enqueue thousands of seeks or preference writes.
fn counted_adjustment(mut command: Command, count: u32) -> (Command, u32) {
    let count = count.max(1);
    let times = match &mut command {
        Command::Seek(Change::By(delta))
        | Command::Volume(Change::By(delta))
        | Command::LyricsOffset(Change::By(delta))
        | Command::OutputDelay(Change::By(delta)) => {
            *delta = delta.saturating_mul(i64::from(count));
            1
        }
        other if takes_count(other) => count,
        _ => 1,
    };
    (command, times)
}

/// Runs a counted key binding. A number before `gt` selects that view by position.
/// Commands that repeat stop at the first failure.
pub fn post_counted(command: Command, count: u32, count_specified: bool, origin: Origin, cx: &mut App) {
    let (command, times) = counted_adjustment(command, count);
    if matches!(command, Command::Seek(_)) || SearchScope::requires_same_source(&command) {
        return post(Action::Command(command), origin, cx);
    }
    cx.defer(move |cx| {
        let _work = honeyamp_ui::debug::ui_work(cx, "deferred: counted command");
        let tab = match command {
            Command::NextView if count_specified => Some(count.saturating_sub(1) as usize),
            Command::PreviousView if times > 1 => {
                app::main_window(cx).and_then(|main| main.read(cx).ok()?.previous_tab_with_return(times, cx))
            }
            _ => None,
        };
        let (command, times) = if let Some(position) = tab {
            if let Some(main) = app::main_window(cx)
                && let Ok(Some(found)) = main.update(cx, |main, w, cx| main.source_number(position, w, cx))
            {
                if !found {
                    report(Err(DispatchError::NotHere(honeyamp_i18n::tr("app-missing-view"))), origin, cx);
                }
                return;
            }
            let Some(view) = app::state(cx).config.tab_names().into_iter().nth(position) else {
                report(Err(DispatchError::NotHere(honeyamp_i18n::tr("app-missing-view"))), origin, cx);
                return;
            };
            (Command::View(view), 1)
        } else {
            (command, times)
        };
        if times > 1
            && matches!(command, Command::Move(_) | Command::Page(_) | Command::HalfPage(_) | Command::SeekLine(_))
            && let Some(main) = app::main_window(cx)
            && let Ok(Some(outcome)) =
                main.update(cx, |main, window, cx| main.counted_navigation(&command, times, window, cx))
        {
            report(outcome, origin, cx);
            return;
        }
        if times > 1 && matches!(command, Command::Next | Command::Previous | Command::Zoom(_) | Command::PreviousView)
        {
            let result = dispatch_steps(Action::Command(command), origin, None, times, cx);
            finish(result, cx, move |outcome, cx| report(outcome, origin, cx));
            return;
        }
        for _ in 0..times {
            let result = dispatch_steps(Action::Command(command.clone()), origin, None, 1, cx);
            // Only completed navigation steps can repeat. Stop on failure or a pending window.
            let repeat = matches!(result, Ok(Completion::Done(_)));
            finish(result, cx, move |outcome, cx| report(outcome, origin, cx));
            if !repeat {
                break;
            }
        }
    });
}

/// Logs a failure, and shows failures and messages in the main window when the
/// action came from there. A client of the socket gets both in its reply instead.
pub fn report(outcome: Outcome, origin: Origin, cx: &mut App) {
    match outcome {
        Err(error) => {
            log::info(&error);
            if origin.in_main_window() {
                with_main_window(cx, |main, cx| match error {
                    DispatchError::DeviceControl(reason) => main.notify_device_error(reason, cx),
                    _ => main.notify_error(error.to_string(), cx),
                });
            }
        }
        Ok(Some(message)) if origin.in_main_window() => app::notify_main_window(message, cx),
        Ok(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_searches_keep_their_source_even_when_triggered_by_a_counted_binding() {
        for command in ["search", "search local title", "filter", "filter local artist", "search-popup"] {
            let (action, times) = counted_adjustment(command::parse(command).unwrap(), 4);
            assert!(SearchScope::requires_same_source(&action), "{command}");
            assert_eq!(times, 1, "{command}");
        }
        assert!(!SearchScope::requires_same_source(&Command::ShowWindow));
        assert!(!SearchScope::requires_same_source(&Command::NextView));
    }

    #[test]
    fn running_cache_jobs_remain_controllable_in_services() {
        for command in [
            "build-caches",
            "cache-build stop",
            "build-caches start",
            "build-caches lyrics",
            "build-caches pictures",
            "merge-data saved.db",
            "rescan",
            "history-sync",
            "sync",
        ] {
            let cmd = command::parse(command).unwrap();
            for running in [false, true] {
                assert_eq!(source_requirement(&cmd, false, running).is_ok(), command != "sync", "{command}");
                let service_allowed =
                    matches!(command, "sync" | "cache-build stop") || (running && command == "build-caches");
                assert_eq!(source_requirement(&cmd, true, running).is_ok(), service_allowed, "{command}");
            }
        }
    }

    #[test]
    fn counted_adjustments_dispatch_one_saturating_change() {
        for make in [Command::Seek, Command::Volume, Command::LyricsOffset, Command::OutputDelay] {
            assert_eq!(counted_adjustment(make(Change::By(-5)), 3), (make(Change::By(-15)), 1));
            assert_eq!(counted_adjustment(make(Change::By(i64::MAX)), 2), (make(Change::By(i64::MAX)), 1));
            assert_eq!(counted_adjustment(make(Change::To(5)), 3), (make(Change::To(5)), 1));
        }
        assert_eq!(counted_adjustment(Command::Next, 4), (Command::Next, 4));
    }

    #[test]
    fn view_changes_take_the_window_even_though_the_player_arranges_the_grid() {
        for command in [Command::View("Artists".into()), Command::PreviousView, Command::NextView] {
            assert!(changes_view(&command));
            assert!(needs_window(&command));
            assert!(!keeps_palette(&command));
        }
    }

    #[test]
    fn plugin_panel_keeps_keyboard_input_but_allows_playback_and_separate_search() {
        for command in [
            Command::Filter(Some("needle".into())),
            Command::NextView,
            Command::View("Artists".into()),
            Command::Focus(Area::Grid),
            Command::Settings,
            Command::NewPlaylist,
            Command::Activate,
        ] {
            assert!(conflicts_with_plugin_panel(&command), "{command}");
        }
        for command in [
            Command::PlayPause,
            Command::Volume(Change::To(40)),
            Command::LikePlaying,
            Command::Sync,
            Command::Help(None),
            Command::ToggleSearchPopup,
        ] {
            assert!(!conflicts_with_plugin_panel(&command), "{command}");
        }
    }

    #[test]
    fn shift_enter_releases_the_palette_for_navigation_and_confirmation() {
        for command in [
            Command::Visual,
            Command::VisualRange,
            Command::SelectionOrder,
            Command::QueueRemove,
            Command::HistorySync,
            Command::CrashLogs,
            Command::CacheBuild(CacheBuildAction::Ask),
            Command::Focus(Area::Queue),
        ] {
            assert!(!keeps_palette(&command), "{command}");
        }
        for command in [Command::Volume(Change::To(40)), Command::Shuffle(None), Command::PlayPause] {
            assert!(keeps_palette(&command), "{command}");
        }
    }
    use honeyamp_core::command::{Area, Direction, Panel, Vertical};

    #[test]
    fn shift_enter_only_keeps_sound_edits_inside_the_palette() {
        for line in ["eq", "eq preset", "eq save", "eq export", "eq import", "dsp info", "compressor", "speed"] {
            assert!(!keeps_palette(&command::parse(line).unwrap()), "{line}");
        }
        for line in ["eq gain -2", "eq preset Flat", "eq save Loud", "dsp mono on", "pitch 3", "compressor on"] {
            assert!(keeps_palette(&command::parse(line).unwrap()), "{line}");
        }
    }

    #[test]
    fn every_command_has_its_route() {
        let app = [
            Command::ShowWindow,
            Command::ReloadConfig,
            Command::Plugin { id: "org.example".into(), action: "save-track".into() },
            Command::Quit,
            Command::Help(None),
            Command::Search(None),
            Command::ToggleSearchPopup,
            Command::CloseWindow,
            Command::Minimize,
            Command::Hide,
            Command::ToggleFullscreen,
            Command::OpenConfig,
            Command::CrashLogs,
            Command::LaunchAtLogin(command::Switch::Toggle),
            Command::DataSaver(command::Switch::Toggle),
            Command::CacheBuild(CacheBuildAction::Ask),
        ];
        for command in app {
            assert_eq!(route(&command), Route::App, "{command}");
        }
        let window = [
            Command::TabList,
            Command::CommandLine,
            Command::Move(Direction::Down),
            Command::Page(Vertical::Up),
            Command::Activate,
            Command::Close,
            Command::Focus(Area::Queue),
            Command::TogglePanel(Panel::Right),
            Command::PlayAlbum,
            Command::PlayNext,
            Command::QueueAdd,
            Command::Like,
            Command::TrackWave,
            Command::LikePlaying,
            Command::Sync,
            Command::QueueRemove,
            Command::OpenFolder,
            Command::Filter(Some("kino".into())),
            Command::FilterClear,
            Command::FocusPrevious,
            Command::GotoPlaying,
            Command::GotoPlayingTrack,
            Command::GotoPlayingIn(honeyamp_core::command::Facet::Genre),
            Command::ToggleLyricsFullscreen,
            Command::FocusPanel(Panel::Left),
            Command::RevealCursor,
            Command::PlayFromLine,
            Command::About,
            Command::CheckUpdates,
            Command::Settings,
            Command::SeekLine(command::LineStep::Previous),
        ];
        for command in window {
            assert_eq!(route(&command), Route::Window, "{command}");
        }
        let player = [
            Command::CacheBuild(CacheBuildAction::Start),
            Command::CacheBuild(CacheBuildAction::Pictures),
            Command::CacheBuild(CacheBuildAction::Lyrics),
            Command::CacheBuild(CacheBuildAction::Stop),
            Command::PlayPause,
            Command::Next,
            Command::Previous,
            Command::Seek(Change::By(-10_000)),
            Command::Volume(Change::To(50)),
            Command::Shuffle(None),
            Command::Repeat(None),
            Command::QueueRandomAlbum,
            Command::QueueClear,
            Command::Undo,
            Command::LyricsOffset(Change::To(0)),
            Command::View("Albums".into()),
            Command::NextView,
            Command::ToggleFormatInfo,
            Command::ToggleWaveform,
            Command::ToggleSpectrum,
            Command::LyricsVisual(None),
            Command::Zoom(command::Zoom::In),
            Command::OutputDelay(Change::By(20)),
        ];
        for command in player {
            // The core player takes exactly these.
            assert!(honeyamp_core::player::is_player_command(&command), "{command}");
            assert_eq!(route(&command), Route::Player, "{command}");
        }
    }

    #[test]
    fn the_full_screen_lyrics_give_way_to_navigation_only() {
        use honeyamp_core::command::Facet;
        let rule = |text: &str| over_fullscreen_lyrics(&command::parse(text).expect("a command"));
        // The browser: these go to the grid, the panels or the filter, under the lyrics.
        for text in [
            "goto-playing",
            "goto-playing artist",
            "goto-queue-current",
            "goto-lyrics-current",
            "filter",
            "view Albums",
            "next-view",
            "tab-list",
            "back",
            "focus queue",
            "tag-notes",
            "show-in-window",
        ] {
            assert_eq!(rule(text), OverLyrics::Leave, "{text}");
        }
        // Playback and settings change nothing on the screen but what it shows.
        for text in [
            "play-pause",
            "like",
            "like-playing",
            "track-wave",
            "next",
            "volume +5",
            "lyrics-offset -0.1",
            "lyrics-visual next",
            "shuffle",
            "repeat",
            "zoom in",
            "toggle-panel left",
            "crash-logs",
            "rescan",
            "output-delay +20",
            "launch-at-login",
            "plugin org.example save-track",
            "seek-line next",
            "seek-line previous",
        ] {
            assert_eq!(rule(text), OverLyrics::Keep, "{text}");
        }
        // What is drawn above them, and the screen's own keys.
        for text in ["command-line", "help", "about", "close", "toggle-lyrics-fullscreen", "search kino"] {
            assert_eq!(rule(text), OverLyrics::Keep, "{text}");
        }
        // The cursor keys have no cursor to move there.
        for text in ["move down", "top", "half-page up", "activate", "open", "play-from-line", "copy-selection"] {
            assert_eq!(rule(text), OverLyrics::Inert, "{text}");
        }
        // The popup and the menu bar panel show results and follow links in the window.
        let pick = Pick::Album { album: honeyamp_ui::album_grid::AlbumKey(1) };
        assert_eq!(action_over_lyrics(&Action::ShowInWindow(pick, Some(Facet::Artist))), OverLyrics::Leave);
        assert_eq!(action_over_lyrics(&Action::FollowLink(7)), OverLyrics::Leave);
        assert_eq!(action_over_lyrics(&Action::Play(pick)), OverLyrics::Keep);
        assert_eq!(action_over_lyrics(&Action::Enqueue(pick, Placement::Next)), OverLyrics::Keep);
    }

    #[test]
    fn a_panel_in_place_of_the_grid_gives_way_to_navigation_only() {
        use honeyamp_core::command::Panel;
        let rule = |text: &str, panel: Panel| over_panel_in_place(&command::parse(text).expect("a command"), panel);
        // What shows something of the browser brings the grid back first, from either panel.
        for text in [
            "goto-playing",
            "goto-playing album",
            "goto-playing artist",
            "goto-playing year",
            "goto-playing genre",
            "back",
            "filter",
            "search-next",
            "view Albums",
            "next-view",
            "tab-list",
            "tag-notes",
            "play-album",
            "queue-add",
            "show-in-window",
        ] {
            assert_eq!(rule(text, Panel::Left), OverPanel::Leave, "{text}");
            assert_eq!(rule(text, Panel::Right), OverPanel::Leave, "{text}");
        }
        // Every other key works in the panel as it is: playback, the panel's own cursor,
        // the focus keys (which move the panels themselves), the overlays.
        for text in [
            "play-pause",
            "next",
            "volume +5",
            "seek-line next",
            "move down",
            "activate",
            "close",
            "focus grid",
            "focus left",
            "focus-next",
            "goto-queue-current",
            "goto-lyrics-current",
            "toggle-panel left",
            "toggle-lyrics-fullscreen",
            "command-line",
            "help",
            "about",
        ] {
            assert_eq!(rule(text, Panel::Left), OverPanel::Keep, "{text}");
            assert_eq!(rule(text, Panel::Right), OverPanel::Keep, "{text}");
        }
        // Removing from the queue is the queue's own key.
        assert_eq!(rule("queue-remove", Panel::Right), OverPanel::Keep);
        assert_eq!(rule("queue-remove", Panel::Left), OverPanel::Leave);
        // Links of the panel, results of the popup: navigation. Playing a pick is not.
        let pick = Pick::Album { album: honeyamp_ui::album_grid::AlbumKey(1) };
        assert_eq!(action_over_panel(&Action::FollowLink(7), Panel::Left), OverPanel::Leave);
        assert_eq!(action_over_panel(&Action::ShowInWindow(pick, None), Panel::Right), OverPanel::Leave);
        assert_eq!(action_over_panel(&Action::Play(pick), Panel::Left), OverPanel::Keep);
        let search = Action::Command(Command::Search(None));
        assert_eq!(action_over_panel(&search, Panel::Left), OverPanel::Keep);
    }

    #[test]
    fn counts_repeat_steps_only() {
        assert!(takes_count(&Command::Move(Direction::Down)));
        assert!(takes_count(&Command::Next));
        assert!(takes_count(&Command::Seek(Change::By(10_000))));
        assert!(!takes_count(&Command::Seek(Change::To(10_000))));
        assert!(takes_count(&Command::Volume(Change::By(-5))));
        assert!(!takes_count(&Command::PlayPause));
        assert!(!takes_count(&Command::Top));
        assert!(!takes_count(&Command::QueueRandomAlbum));
        assert!(takes_count(&Command::Zoom(command::Zoom::In)));
        assert!(takes_count(&Command::SeekLine(command::LineStep::Next)), "3) goes three lines on");
        assert!(!takes_count(&Command::Zoom(command::Zoom::Reset)));
    }
}
