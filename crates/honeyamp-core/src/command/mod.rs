//! Named commands: the one vocabulary that the keymap, the `:` command line, the command
//! line interface, global hotkeys and plugins all speak.
//!
//! A command is written as its name followed by arguments: `next`, `seek +10`,
//! `seek 1:30`, `volume -5`, `view Recently added`, `toggle-panel left`,
//! `lyrics-offset +0.5`. [`parse`] turns such text into a typed [`Command`];
//! [`Command`]'s `Display` writes it back in the same form. [`commands`] lists every
//! command with its aliases, arguments and a one-line description, which is what help
//! screens, [`complete`] and the ranked suggestions of the `:` command line ([`suggest`])
//! work from.
//!
//! Numbers with a sign are relative and numbers without one are absolute: `seek +10`
//! skips ten seconds ahead, `seek 10` goes to 0:10. A leading `=` also makes a number
//! absolute, which is how a negative absolute value is written (`lyrics-offset =-0.5`).
//!
//! Commands that act on "the selection" (`play-next`, `queue-add`, `open`, `activate`)
//! leave it to the UI to say what is selected in the focused area.
//!
//! # Counts
//!
//! A count typed before a key binding, as in vim's `5j`, belongs to the UI layer: in
//! contexts that are not text input it collects the digits `1`-`9` (then also `0`) while
//! no key sequence is pending and the context binds no sequence starting with that digit,
//! then runs the bound command that many times. Commands that move or adjust by a step
//! (`move`, `page`, `half-page`, relative `seek`, `volume` and `lyrics-offset`, `next`,
//! `previous`) are the ones a count makes sense for; for the others the UI ignores it.

mod args;
mod registry;
mod suggest;

use std::fmt;

use crate::queue::Shuffle;

pub use registry::{ArgSpec, Category, CommandSpec, ParseError, commands, complete, find, help_text, parse};
pub use suggest::{Suggestion, SuggestionKind, suggest};

/// A value to set or a step to change it by.
///
/// The unit depends on the command: milliseconds for [`Command::Seek`] and
/// [`Command::LyricsOffset`], percent for [`Command::Volume`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Set the value.
    To(i64),
    /// Add to the value (negative to subtract).
    By(i64),
}

impl Change {
    /// The new value given the current one, saturating instead of overflowing.
    pub fn apply(self, current: i64) -> i64 {
        match self {
            Change::To(value) => value,
            Change::By(step) => current.saturating_add(step),
        }
    }
}

/// A direction in the grid or a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Left (`h`).
    Left,
    /// Down (`j`).
    Down,
    /// Up (`k`).
    Up,
    /// Right (`l`).
    Right,
}

/// Up or down, for paging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vertical {
    /// Towards the top.
    Up,
    /// Towards the bottom.
    Down,
}

/// A side panel of the main window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    /// The left panel: cover, album information, lyrics.
    Left,
    /// The right panel: the queue.
    Right,
}

/// An area of the main window that can hold the keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// The album grid.
    Grid,
    /// The queue.
    Queue,
    /// The lyrics.
    Lyrics,
}

/// A change of the interface's zoom level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zoom {
    /// One step larger.
    In,
    /// One step smaller.
    Out,
    /// Back to 100 %.
    Reset,
}

/// A command with its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    // Playback.
    /// Pause when playing, play otherwise.
    PlayPause,
    /// Start or resume playback.
    Play,
    /// Pause playback.
    Pause,
    /// Stop playback.
    Stop,
    /// Go to the next track.
    Next,
    /// Restart the track, or go to the previous one near its start.
    Previous,
    /// Seek, in milliseconds.
    Seek(Change),
    /// Set or change the volume, in percent.
    Volume(Change),
    /// Mute or unmute.
    ToggleMute,
    /// Set the shuffle mode, or cycle through the modes when `None`.
    Shuffle(Option<Shuffle>),

    // Queue.
    /// Play the selected album at once, replacing the queue.
    PlayAlbum,
    /// Queue the selected album or track to play after the current track.
    PlayNext,
    /// Add the selected album or track to the end of the queue.
    QueueAdd,
    /// Add a random album to the end of the queue.
    QueueRandomAlbum,
    /// Remove the selected queue entry.
    QueueRemove,
    /// Empty the queue.
    QueueClear,

    // Navigation.
    /// Move the selection one step.
    Move(Direction),
    /// Select the first item.
    Top,
    /// Select the last item.
    Bottom,
    /// Move the selection by a page.
    Page(Vertical),
    /// Move the selection by half a page.
    HalfPage(Vertical),
    /// Open the selected album.
    Open,
    /// Close the open album, popup or command line.
    Close,
    /// Play or open the selection.
    Activate,
    /// Select the next search match.
    SearchNext,
    /// Select the previous search match.
    SearchPrevious,
    /// Move the keyboard focus to an area.
    Focus(Area),
    /// Move the keyboard focus to the next area.
    FocusNext,
    /// Move the keyboard focus to the previous area.
    FocusPrevious,
    /// Select the playing album in the view (or the group that holds it).
    GotoPlaying,

    // Panels and views.
    /// Show or hide a side panel.
    TogglePanel(Panel),
    /// Show or hide the format of the playing track in the player bar.
    ToggleFormatInfo,
    /// Show the lyrics over the whole window, or go back.
    ToggleLyricsFullscreen,
    /// Show or hide the waveform in the seek bar.
    ToggleWaveform,
    /// Show or hide the spectrum visualiser.
    ToggleSpectrum,
    /// Make the interface larger or smaller.
    Zoom(Zoom),
    /// Switch to the browse view with this name, or with this number (`1` is the first)
    /// when no view has the name.
    View(String),
    /// Switch to the next browse view.
    NextView,
    /// Switch to the previous browse view.
    PreviousView,

    // Search and lyrics.
    /// Open the search popup, optionally with a query.
    Search(Option<String>),
    /// Open the search popup, or close it when it is open: what the global hotkey does.
    ToggleSearchPopup,
    /// Filter the current view as the user types, optionally starting with a text.
    Filter(Option<String>),
    /// Remove the filter of the current view.
    FilterClear,
    /// Set or change the current track's lyric offset, in milliseconds.
    LyricsOffset(Change),

    // App.
    /// Open the `:` command line.
    CommandLine,
    /// Show help, for one command or all of them.
    Help(Option<String>),
    /// Bring the main window to the front.
    ShowWindow,
    /// Close the main window; the player goes on.
    CloseWindow,
    /// Minimize the main window.
    Minimize,
    /// Hide the application.
    Hide,
    /// Switch the main window to full screen and back.
    ToggleFullscreen,
    /// Open the config file in the system's editor.
    OpenConfig,
    /// Read the config file again.
    ReloadConfig,
    /// Add a folder to the library folders in the config file and scan it.
    LibraryAdd(String),
    /// Remove a folder from the library folders in the config file and rescan.
    LibraryRemove(String),
    /// Quit the player.
    Quit,
}

impl Command {
    /// The name of the command, as [`commands`] lists it.
    pub fn name(&self) -> &'static str {
        match self {
            Command::PlayPause => "play-pause",
            Command::Play => "play",
            Command::Pause => "pause",
            Command::Stop => "stop",
            Command::Next => "next",
            Command::Previous => "previous",
            Command::Seek(_) => "seek",
            Command::Volume(_) => "volume",
            Command::ToggleMute => "mute",
            Command::Shuffle(_) => "shuffle",
            Command::PlayAlbum => "play-album",
            Command::PlayNext => "play-next",
            Command::QueueAdd => "queue-add",
            Command::QueueRandomAlbum => "queue-random-album",
            Command::QueueRemove => "queue-remove",
            Command::QueueClear => "queue-clear",
            Command::Move(_) => "move",
            Command::Top => "top",
            Command::Bottom => "bottom",
            Command::Page(_) => "page",
            Command::HalfPage(_) => "half-page",
            Command::Open => "open",
            Command::Close => "close",
            Command::Activate => "activate",
            Command::SearchNext => "search-next",
            Command::SearchPrevious => "search-previous",
            Command::Focus(_) => "focus",
            Command::FocusNext => "focus-next",
            Command::FocusPrevious => "focus-previous",
            Command::GotoPlaying => "goto-playing",
            Command::TogglePanel(_) => "toggle-panel",
            Command::ToggleFormatInfo => "toggle-format-info",
            Command::ToggleLyricsFullscreen => "toggle-lyrics-fullscreen",
            Command::ToggleWaveform => "toggle-waveform",
            Command::ToggleSpectrum => "toggle-spectrum",
            Command::Zoom(_) => "zoom",
            Command::View(_) => "view",
            Command::NextView => "next-view",
            Command::PreviousView => "previous-view",
            Command::Search(_) => "search",
            Command::ToggleSearchPopup => "toggle-search-popup",
            Command::Filter(_) => "filter",
            Command::FilterClear => "filter-clear",
            Command::LyricsOffset(_) => "lyrics-offset",
            Command::CommandLine => "command-line",
            Command::Help(_) => "help",
            Command::ShowWindow => "show-window",
            Command::CloseWindow => "close-window",
            Command::Minimize => "minimize",
            Command::Hide => "hide",
            Command::ToggleFullscreen => "toggle-fullscreen",
            Command::OpenConfig => "open-config",
            Command::ReloadConfig => "reload-config",
            Command::LibraryAdd(_) => "library-add",
            Command::LibraryRemove(_) => "library-remove",
            Command::Quit => "quit",
        }
    }
}

impl fmt::Display for Command {
    /// Writes the command as text that [`parse`] reads back to the same command.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())?;
        match self {
            Command::Seek(change) => write!(f, " {}", args::SeekText(*change)),
            Command::Volume(change) => write!(f, " {}", args::VolumeText(*change)),
            Command::LyricsOffset(change) => write!(f, " {}", args::SecondsText(*change)),
            Command::Shuffle(Some(mode)) => write!(f, " {}", mode.name()),
            Command::Move(direction) => write!(f, " {}", args::direction_name(*direction)),
            Command::Page(vertical) | Command::HalfPage(vertical) => write!(f, " {}", args::vertical_name(*vertical)),
            Command::Focus(area) => write!(f, " {}", args::area_name(*area)),
            Command::TogglePanel(panel) => write!(f, " {}", args::panel_name(*panel)),
            Command::Zoom(zoom) => write!(f, " {}", args::zoom_name(*zoom)),
            Command::View(name) | Command::LibraryAdd(name) | Command::LibraryRemove(name) => write!(f, " {name}"),
            Command::Search(Some(text)) | Command::Filter(Some(text)) | Command::Help(Some(text)) => {
                write!(f, " {text}")
            }
            _ => Ok(()),
        }
    }
}
