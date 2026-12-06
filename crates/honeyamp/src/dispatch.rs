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
use honeyamp_core::command::{self, Change, Command, Facet};
use honeyamp_core::queue::Placement;

use crate::main_window::{MainWindow, Topic, queued};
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
    /// A `honeyamp` command over the socket.
    Remote,
    /// The tray or menu bar menu.
    Tray,
    /// The global hotkey.
    Hotkey,
    /// The system: the application menu or the Dock icon on macOS.
    System,
}

impl Origin {
    /// Whether the action came from inside the main window, where its messages are
    /// shown.
    fn in_main_window(self) -> bool {
        matches!(self, Origin::Keymap | Origin::CommandLine | Origin::Window)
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
        | Command::Quit
        | Command::Help(_)
        | Command::Search(_)
        | Command::ToggleSearchPopup
        // The windows of the platform: the window with the keyboard, the app.
        | Command::CloseWindow
        | Command::Minimize
        | Command::Hide
        | Command::ToggleFullscreen
        | Command::OpenConfig => Route::App,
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
        | Command::GotoPlayingIn(_)
        | Command::GotoQueueCurrent
        | Command::GotoLyricsCurrent
        | Command::Back
        | Command::TogglePanel(_)
        | Command::ToggleLyricsFullscreen
        | Command::TagNotes
        // These act on what is selected in the window, which the window resolves.
        | Command::PlayAlbum
        | Command::PlayNext
        | Command::QueueAdd
        | Command::QueueRemove => Route::Window,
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
        | Command::NextAlbum
        | Command::PreviousAlbum
        | Command::QueueRandomAlbum
        | Command::QueueClear
        // The player keeps the order of the filter's units with its settings.
        | Command::FilterOrder(_)
        // The player owns the library and scans it.
        | Command::Rescan
        | Command::LyricsOffset(_)
        // The player arranges the albums of a view; the window shows the view it names.
        | Command::View(_)
        | Command::NextView
        | Command::PreviousView
        // The player owns the library folders and rescans them.
        | Command::LibraryAdd(_)
        | Command::LibraryRemove(_)
        // The player keeps these settings of the window, which follows what it publishes.
        | Command::ToggleFormatInfo
        | Command::ToggleWaveform
        | Command::ToggleSpectrum
        | Command::LyricsVisual(_)
        | Command::Zoom(_) => Route::Player,
    }
}

/// Whether a count typed before a key binding (`5j`) repeats `command`: commands that
/// move or adjust by a step do, the others run once.
pub fn takes_count(command: &Command) -> bool {
    match command {
        Command::Move(_) | Command::Page(_) | Command::HalfPage(_) | Command::Next | Command::Previous => true,
        Command::Zoom(zoom) => *zoom != command::Zoom::Reset,
        Command::Seek(change) | Command::Volume(change) | Command::LyricsOffset(change) => {
            matches!(change, Change::By(_))
        }
        _ => false,
    }
}

/// Where `search` goes: the search field of the main window, or the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchTarget {
    /// The search field in the title bar of the main window.
    Field,
    /// The global search popup.
    Popup,
}

/// Where `search` from `origin` goes: typed in the open main window it searches
/// there, as `/` does in vim; from anywhere else it opens the popup.
pub fn search_target(origin: Origin, main_window_open: bool) -> SearchTarget {
    if origin.in_main_window() && main_window_open { SearchTarget::Field } else { SearchTarget::Popup }
}

/// Why an action was not carried out.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DispatchError {
    /// The command needs the main window, which is closed.
    #[error("the main window is closed; open it with `honeyamp show`")]
    NoWindow,
    /// The command acts on the selection, and nothing is selected.
    #[error("nothing is selected")]
    NothingSelected,
    /// The command means nothing where the keyboard focus is.
    #[error("{0}")]
    NotHere(&'static str),
    /// The command needs lyrics, and the playing track has none.
    #[error("there are no lyrics to show")]
    NoLyrics,
    /// `n` or `N` without matches of the search field.
    #[error("nothing matches the search")]
    NoMatches,
    /// The popup window could not be opened.
    #[error("cannot open the search popup: {0}")]
    Popup(String),
    /// The main window could not be opened.
    #[error("cannot open the main window: {0}")]
    Window(String),
    /// The config file has a problem; the config in use stays.
    #[error("the config was not reloaded: {0}")]
    Config(String),
    /// `help` for a command that does not exist.
    #[error("{0}")]
    Help(command::ParseError),
    /// The player refused.
    #[error(transparent)]
    Player(#[from] PlayerError),
}

/// What became of an action: done, with a note for the user, or not done.
pub type Outcome = Result<Option<String>, DispatchError>;

/// Carries out an action. Call it outside of any window update; inside one, [`post`]
/// the action instead.
pub fn dispatch(action: Action, origin: Origin, cx: &mut App) -> Outcome {
    match action {
        Action::Play(pick) => player::with(cx, |player, cx| player.play(pick, cx)).map(|()| None).map_err(Into::into),
        Action::PlayFromLine(pick) => {
            player::with(cx, |player, cx| player.play_from_line(pick, cx)).map(|()| None).map_err(Into::into)
        }
        Action::ShowInWindow(pick, facet) => {
            app::show_main_window(cx)?;
            let target = player::with(cx, |player, cx| match facet {
                None => player.locate(pick, cx),
                Some(facet) => player.locate_related(pick, facet, cx),
            });
            show_target(target, cx);
            Ok(None)
        }
        Action::FollowLink(link) => {
            app::show_main_window(cx)?;
            let target = player::with(cx, |player, cx| player.follow_link(link, cx));
            if target.is_none() {
                return Err(DispatchError::NotHere("that link leads nowhere now"));
            }
            show_target(target, cx);
            Ok(None)
        }
        Action::Enqueue(pick, placement) => {
            player::with(cx, |player, cx| player.enqueue(pick, placement, cx))?;
            // The queue may be hidden, or what was added far down in it.
            if origin.in_main_window() {
                let name = player::with(cx, |player, cx| player.describe(pick, cx));
                with_main_window(cx, |main, cx| main.show_feedback(queued(placement, name), cx));
            }
            Ok(None)
        }
        Action::Remove(pick) => {
            player::with(cx, |player, cx| player.remove(pick, cx)).map(|()| None).map_err(Into::into)
        }
        Action::Command(command) => {
            // A click shows its own effect where it was made (the volume slider moves);
            // a key, the command line or a menu gets a toast for what the window does not
            // plainly show.
            if let Some(topic) = Topic::of(&command).filter(|_| origin != Origin::Window) {
                with_main_window(cx, |main, cx| main.expect_feedback(topic, cx));
            }
            match PlayerCommand::new(command) {
                Ok(command) => {
                    player::with(cx, |player, cx| player.run(command, cx)).map(|()| None).map_err(Into::into)
                }
                Err(command) => match route(&command) {
                    Route::Window => app::run_in_main_window(command, cx),
                    Route::App | Route::Player => run_app_command(command, origin, cx),
                },
            }
        }
    }
}

/// Shows a place found for the main window there, if it is open, with Esc back.
fn show_target(target: Option<LinkTarget>, cx: &mut App) {
    if let (Some(target), Some(window)) = (target, app::main_window(cx)) {
        window.update(cx, |main, window, cx| main.show_target(target, window, cx)).ok();
    }
}

/// Runs `f` on the main window, if it is open.
fn with_main_window(cx: &mut App, f: impl FnOnce(&mut MainWindow, &mut gpui::Context<MainWindow>)) {
    if let Some(main) = app::main_window(cx) {
        main.update(cx, |main, _, cx| f(main, cx)).ok();
    }
}

/// Carries out a command whose route is [`Route::App`].
fn run_app_command(command: Command, origin: Origin, cx: &mut App) -> Outcome {
    match command {
        Command::ShowWindow => app::show_main_window(cx).map(|()| None),
        // Without a popup to name a result, the window comes forward as it is.
        Command::ShowInWindow(_) => app::show_main_window(cx).map(|()| None),
        // The popup picks its rows itself; anywhere else there are none.
        Command::PickResult { .. } => Err(DispatchError::NotHere("picking a result works in the search popup")),
        Command::ReloadConfig => app::reload_config(cx),
        Command::Quit => {
            app::quit(cx);
            Ok(Some("quitting".into()))
        }
        // In the window, help is the sheet of keys over it.
        Command::Help(None) if origin.in_main_window() => app::toggle_key_help(cx),
        Command::Help(None) => Ok(Some(command::help_text().trim_end().to_string())),
        Command::Help(Some(name)) => {
            let spec = command::find(&name).ok_or_else(|| {
                // The same message as for a command typed wrong.
                let error = command::parse(&name).err().unwrap_or(command::ParseError::Empty);
                DispatchError::Help(error)
            })?;
            Ok(Some(format!("{}: {}", spec.usage(), spec.description)))
        }
        // The popup speaks for itself in the window; the message is for the terminal.
        Command::ToggleSearchPopup if origin.in_main_window() => app::toggle_popup(None, cx).map(|_| None),
        Command::ToggleSearchPopup => app::toggle_popup(None, cx),
        Command::CloseWindow => window_actions::close_window(cx),
        Command::Minimize => window_actions::minimize_window(cx),
        Command::Hide => window_actions::hide_app(cx),
        Command::ToggleFullscreen => window_actions::toggle_full_screen(cx),
        Command::OpenConfig => window_actions::open_config(cx),
        Command::Search(query) => match search_target(origin, app::main_window_open(cx)) {
            SearchTarget::Field => app::run_in_main_window(Command::Search(query), cx),
            SearchTarget::Popup => app::show_popup(query, cx),
        },
        // `dispatch` sends everything else elsewhere.
        other => {
            log::warn(format_args!("`{other}` reached the app by mistake"));
            Ok(None)
        }
    }
}

/// Dispatches an action once the current update is over, and shows or logs what
/// became of it.
pub fn post(action: Action, origin: Origin, cx: &mut App) {
    cx.defer(move |cx| {
        let outcome = dispatch(action, origin, cx);
        report(outcome, origin, cx);
    });
}

/// [`post`]s a command `count` times, or once if it [takes no count](takes_count).
/// Stops at the first failure.
pub fn post_counted(command: Command, count: u32, origin: Origin, cx: &mut App) {
    let times = if takes_count(&command) { count.max(1) } else { 1 };
    cx.defer(move |cx| {
        for _ in 0..times {
            let outcome = dispatch(Action::Command(command.clone()), origin, cx);
            let failed = outcome.is_err();
            report(outcome, origin, cx);
            if failed {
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
                with_main_window(cx, |main, cx| main.notify_error(error.to_string(), cx));
            }
        }
        Ok(Some(message)) if origin.in_main_window() => app::notify_main_window(message, cx),
        Ok(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::command::{Area, Direction, Panel, Vertical};

    #[test]
    fn every_command_has_its_route() {
        let app = [
            Command::ShowWindow,
            Command::ReloadConfig,
            Command::Quit,
            Command::Help(None),
            Command::Search(None),
            Command::ToggleSearchPopup,
            Command::CloseWindow,
            Command::Minimize,
            Command::Hide,
            Command::ToggleFullscreen,
            Command::OpenConfig,
        ];
        for command in app {
            assert_eq!(route(&command), Route::App, "{command}");
        }
        let window = [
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
            Command::QueueRemove,
            Command::Filter(Some("kino".into())),
            Command::FilterClear,
            Command::FocusPrevious,
            Command::GotoPlaying,
            Command::GotoPlayingIn(honeyamp_core::command::Facet::Genre),
            Command::ToggleLyricsFullscreen,
            Command::FocusPanel(Panel::Left),
            Command::RevealCursor,
            Command::PlayFromLine,
        ];
        for command in window {
            assert_eq!(route(&command), Route::Window, "{command}");
        }
        let player = [
            Command::PlayPause,
            Command::Next,
            Command::Previous,
            Command::Seek(Change::By(-10_000)),
            Command::Volume(Change::To(50)),
            Command::Shuffle(None),
            Command::QueueRandomAlbum,
            Command::QueueClear,
            Command::LyricsOffset(Change::To(0)),
            Command::View("Albums".into()),
            Command::NextView,
            Command::ToggleFormatInfo,
            Command::ToggleWaveform,
            Command::ToggleSpectrum,
            Command::LyricsVisual(None),
            Command::Zoom(command::Zoom::In),
        ];
        for command in player {
            // The core player takes exactly these.
            assert!(honeyamp_core::player::is_player_command(&command), "{command}");
            assert_eq!(route(&command), Route::Player, "{command}");
        }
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
        assert!(!takes_count(&Command::Zoom(command::Zoom::Reset)));
    }

    #[test]
    fn search_goes_to_the_field_only_from_the_open_main_window() {
        assert_eq!(search_target(Origin::Keymap, true), SearchTarget::Field);
        assert_eq!(search_target(Origin::CommandLine, true), SearchTarget::Field);
        assert_eq!(search_target(Origin::Keymap, false), SearchTarget::Popup);
        assert_eq!(search_target(Origin::Remote, true), SearchTarget::Popup);
        assert_eq!(search_target(Origin::Hotkey, true), SearchTarget::Popup);
        assert_eq!(search_target(Origin::Tray, false), SearchTarget::Popup);
    }
}
