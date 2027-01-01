//! Named commands: the one vocabulary that the keymap, the `:` command palette, the command
//! line interface, global hotkeys and plugins all speak.
//!
//! A command is written as its name followed by arguments: `next`, `seek +10`,
//! `seek 1:30`, `volume -5`, `view Recently added`, `toggle-panel left`,
//! `lyrics-offset +0.5`. [`parse`] turns such text into a typed [`Command`];
//! [`Command`]'s `Display` writes it back in the same form. [`commands`] lists every
//! command with its aliases, arguments and a one-line description, which is what help
//! screens, [`complete`] and the ranked suggestions of the `:` command palette ([`suggest`])
//! work from.
//!
//! For a [`Change`], a sign marks a relative step. `seek +10` skips ten seconds ahead,
//! `seek 10` goes to 0:10. A leading `=` sets an absolute value (`lyrics-offset =-0.5`).
//! Numeric [sound commands](sound) set absolute values, including `pitch -3` and `eq gain +2`.
//!
//! Commands that act on "the selection" (`play-next`, `queue-add`, `open`, `activate`,
//! `play-from-line`) leave it to the UI to say what is selected in the focused area.
//!
//! # Counts
//!
//! A count typed before a key binding, as in vim's `5j`, belongs to the UI layer: in
//! contexts that are not text input it collects the digits `1`-`9` (then also `0`) while
//! no key sequence is pending and the context binds no sequence starting with that digit,
//! then runs the bound command that many times. Commands that move or adjust by a step
//! (`move`, `page`, `half-page`, relative `seek`, `volume` and `lyrics-offset`, `next`,
//! `previous`) repeat. For view shortcuts, `3gt` selects the third view and `3gT` goes
//! back three views.

mod args;
mod registry;
pub mod sound;
mod suggest;
pub mod usage;

use std::fmt;

use crate::queue::{Repeat, Shuffle};

pub use registry::{ArgSpec, Category, CommandSpec, ParseError, commands, complete, find, help_text, parse};
pub use suggest::{EXACT_MATCH, Suggestion, SuggestionKind, command_matches, suggest, suggest_scored};
pub use usage::CommandUsage;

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

/// Which way `seek-line` goes through the synced lyrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineStep {
    /// To the start of the next line.
    Next,
    /// To the start of the line sung now, or of the line before it near that start.
    Previous,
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

/// How to highlight lyrics when word timings are available.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LyricsSync {
    /// Follow each word.
    Words,
    /// Highlight whole lines.
    #[default]
    Lines,
}

impl LyricsSync {
    /// The command argument and stored value.
    pub fn name(self) -> &'static str {
        match self {
            Self::Words => "words",
            Self::Lines => "lines",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        [Self::Words, Self::Lines].into_iter().find(|mode| mode.name().eq_ignore_ascii_case(name))
    }

    pub(crate) fn toggled(self) -> Self {
        match self {
            Self::Words => Self::Lines,
            Self::Lines => Self::Words,
        }
    }
}

/// Animation shown in place of lyrics on instrumental tracks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Instrumental {
    /// Pulse with the music.
    Pulse,
    /// Vibrating strings.
    #[default]
    Strings,
    /// Show only the instrumental label.
    None,
}

impl Instrumental {
    /// The command argument and stored value.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pulse => "pulse",
            Self::Strings => "strings",
            Self::None => "none",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        [Self::Pulse, Self::Strings, Self::None].into_iter().find(|mode| mode.name().eq_ignore_ascii_case(name))
    }

    pub(crate) fn toggled(self) -> Self {
        match self {
            Self::Pulse => Self::Strings,
            Self::Strings | Self::None => Self::Pulse,
        }
    }
}

/// The visualization behind the full-screen lyrics, cycled by `lyrics-visual next` and
/// kept in [`UiSettings::lyrics_visual`](crate::player::UiSettings::lyrics_visual).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LyricsVisual {
    /// The lyrics alone.
    Off,
    /// A glow in the colour of the cover that follows the loudness.
    Glow,
    /// Soft clouds of the cover's colours drifting behind everything, swelling with
    /// the bass, the middle and the treble.
    #[default]
    Aurora,
    /// A light behind the cover and a ring of short bars around it.
    Halo,
    /// Specks of light rising slowly, faster and brighter with the music.
    Drift,
}

impl LyricsVisual {
    /// Every visualization, in the order `lyrics-visual next` goes through them.
    pub const ALL: [LyricsVisual; 5] =
        [LyricsVisual::Off, LyricsVisual::Glow, LyricsVisual::Aurora, LyricsVisual::Halo, LyricsVisual::Drift];

    /// The name used by the `lyrics-visual` command and in the user data.
    pub fn name(self) -> &'static str {
        match self {
            LyricsVisual::Off => "off",
            LyricsVisual::Glow => "glow",
            LyricsVisual::Aurora => "aurora",
            LyricsVisual::Halo => "halo",
            LyricsVisual::Drift => "drift",
        }
    }

    /// The visualization with this name, ignoring case.
    pub fn from_name(name: &str) -> Option<LyricsVisual> {
        LyricsVisual::ALL.into_iter().find(|visual| visual.name().eq_ignore_ascii_case(name))
    }

    /// The visualization a name stored in the user data stands for: the names of the
    /// visualizations an earlier version had (`spectrum`, `waveform`) read as a glow.
    pub(crate) fn from_stored(name: &str) -> Option<LyricsVisual> {
        LyricsVisual::from_name(name).or_else(|| {
            ["spectrum", "waveform"].iter().any(|old| old.eq_ignore_ascii_case(name)).then_some(LyricsVisual::Glow)
        })
    }

    /// The one after this, going round after the last.
    pub fn next(self) -> LyricsVisual {
        let at = LyricsVisual::ALL.iter().position(|visual| *visual == self).unwrap_or(0);
        LyricsVisual::ALL[(at + 1) % LyricsVisual::ALL.len()]
    }
}

/// The order of the units the live filter keeps, kept in
/// [`UiSettings::filter_order`](crate::player::UiSettings::filter_order).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FilterOrder {
    /// The most relevant first: by how precisely they match, then by what was picked and
    /// played, then in the order of the view. An interface hides the letter index then.
    #[default]
    Relevance,
    /// In the order of the view.
    View,
}

impl FilterOrder {
    /// The name used by the `filter-order` command, the config file and the user data.
    pub fn name(self) -> &'static str {
        match self {
            FilterOrder::Relevance => "relevance",
            FilterOrder::View => "view",
        }
    }

    /// The order with this name, ignoring case.
    pub fn from_name(name: &str) -> Option<FilterOrder> {
        [FilterOrder::Relevance, FilterOrder::View].into_iter().find(|order| order.name().eq_ignore_ascii_case(name))
    }

    /// The other order.
    pub fn toggled(self) -> FilterOrder {
        match self {
            FilterOrder::Relevance => FilterOrder::View,
            FilterOrder::View => FilterOrder::Relevance,
        }
    }
}

/// How often what moves with the music draws: `appearance.power` and the `power-mode`
/// command, kept in [`UiSettings::power`](crate::player::UiSettings::power).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PowerSetting {
    /// The full frame rate on mains power, a lower one for the small markers on
    /// battery, and lower still in the system's Low Power Mode.
    #[default]
    Auto,
    /// The full frame rate, whatever the power.
    Full,
    /// The lowest frame rates, whatever the power.
    Saver,
}

impl PowerSetting {
    /// Every setting, in the order `power-mode next` goes through them.
    pub const ALL: [PowerSetting; 3] = [PowerSetting::Auto, PowerSetting::Full, PowerSetting::Saver];

    /// The name used by the `power-mode` command, the config file and the user data.
    pub fn name(self) -> &'static str {
        match self {
            PowerSetting::Auto => "auto",
            PowerSetting::Full => "full",
            PowerSetting::Saver => "saver",
        }
    }

    /// The setting with this name, ignoring case.
    pub fn from_name(name: &str) -> Option<PowerSetting> {
        PowerSetting::ALL.into_iter().find(|setting| setting.name().eq_ignore_ascii_case(name))
    }

    /// The one after this, going round after the last.
    pub fn next(self) -> PowerSetting {
        let at = PowerSetting::ALL.iter().position(|setting| *setting == self).unwrap_or(0);
        PowerSetting::ALL[(at + 1) % PowerSetting::ALL.len()]
    }
}

/// An animation whose frame rate the `fps` command sets: what draws continuously, as
/// opposed to a transition, which always draws on every refresh of the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Animation {
    /// The spectrum in the player bar.
    Spectrum,
    /// The visualization behind the full-screen lyrics.
    Visual,
    /// A title too long for its place, scrolling.
    Marquee,
    /// The small markers that move with the music: the playing track's bars, the search
    /// popup's equalizer, the menu bar (or tray) panel's spectrum.
    Markers,
    /// The dots of an instrumental gap in the lyrics.
    Gap,
}

impl Animation {
    /// Every animation, in the order the `fps` note lists them.
    pub const ALL: [Animation; 5] =
        [Animation::Spectrum, Animation::Visual, Animation::Marquee, Animation::Markers, Animation::Gap];

    /// The name used by the `fps` command and the user data.
    pub fn name(self) -> &'static str {
        match self {
            Animation::Spectrum => "spectrum",
            Animation::Visual => "visual",
            Animation::Marquee => "marquee",
            Animation::Markers => "markers",
            Animation::Gap => "gap",
        }
    }

    /// The animation with this name, ignoring case.
    pub fn from_name(name: &str) -> Option<Animation> {
        Animation::ALL.into_iter().find(|animation| animation.name().eq_ignore_ascii_case(name))
    }
}

/// The frame rate of an [`Animation`], set by the `fps` command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameRate {
    /// honeyamp's own rate for it.
    #[default]
    Default,
    /// Every refresh of the display.
    Vsync,
    /// One frame per this many display refreshes.
    VsyncDivided(u16),
    /// At most this many frames a second, from 1 to [`FrameRate::MAX`].
    Fps(u16),
}

impl FrameRate {
    /// The highest rate that can be set.
    pub const MAX: u16 = 240;

    /// The rate as the `fps` command and the user data write it: `default`, `vsync` or
    /// the number.
    pub fn name(self) -> String {
        match self {
            FrameRate::Default => "default".to_string(),
            FrameRate::Vsync => "vsync".to_string(),
            FrameRate::VsyncDivided(divisor) => format!("vsync/{divisor}"),
            FrameRate::Fps(fps) => fps.to_string(),
        }
    }

    /// The rate written as `name`, ignoring case; `None` for anything else, a number
    /// out of range included.
    pub fn from_name(name: &str) -> Option<FrameRate> {
        if name.eq_ignore_ascii_case("default") {
            Some(FrameRate::Default)
        } else if name.eq_ignore_ascii_case("vsync") {
            Some(FrameRate::Vsync)
        } else if let Some((base, divisor)) = name.split_once('/') {
            if !base.trim().eq_ignore_ascii_case("vsync") {
                return None;
            }
            match divisor.trim().parse::<u16>().ok()? {
                1 => Some(FrameRate::Vsync),
                divisor @ 2..=FrameRate::MAX => Some(FrameRate::VsyncDivided(divisor)),
                _ => None,
            }
        } else {
            name.parse().ok().filter(|fps| (1..=FrameRate::MAX).contains(fps)).map(FrameRate::Fps)
        }
    }
}

/// The frame rate of every [`Animation`]: [`UiSettings::fps`](crate::player::UiSettings::fps).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameRates([FrameRate; Animation::ALL.len()]);

impl FrameRates {
    /// The rate of `animation`.
    pub fn get(&self, animation: Animation) -> FrameRate {
        self.0[animation as usize]
    }

    /// Sets the rate of `animation`.
    pub fn set(&mut self, animation: Animation, rate: FrameRate) {
        self.0[animation as usize] = rate;
    }
}

/// Where to go from the playing track (`goto-playing`), the keyboard selection
/// (`goto-cursor`), or a search result (`open-in-window`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Facet {
    /// The artist, in the view that groups by artist.
    Artist,
    /// The release year, in the view that groups by year.
    Year,
    /// The first genre, in the view that groups by genre.
    Genre,
    /// The album, in the view that groups nothing.
    Album,
}

impl Facet {
    /// Every supported facet.
    pub const ALL: [Facet; 4] = [Facet::Artist, Facet::Year, Facet::Genre, Facet::Album];

    /// The name used in commands.
    pub fn name(self) -> &'static str {
        match self {
            Facet::Artist => "artist",
            Facet::Year => "year",
            Facet::Genre => "genre",
            Facet::Album => "album",
        }
    }

    /// The facet with this name, ignoring case.
    pub fn from_name(name: &str) -> Option<Facet> {
        Facet::ALL.into_iter().find(|facet| facet.name().eq_ignore_ascii_case(name))
    }
}

/// A change of the library grid's zoom level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zoom {
    /// One step larger.
    In,
    /// One step smaller.
    Out,
    /// Back to 100 %.
    Reset,
}

/// Turning a setting on, off, or to the other state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Switch {
    /// Turn it on.
    On,
    /// Turn it off.
    Off,
    /// Turn it on when it is off, off when it is on.
    #[default]
    Toggle,
}

impl Switch {
    /// Whether the setting is on afterwards, given whether it is on now.
    pub fn apply(self, on: bool) -> bool {
        match self {
            Switch::On => true,
            Switch::Off => false,
            Switch::Toggle => !on,
        }
    }
}

/// What `debug` does: shows or hides the overlay of frame times and resource use, or
/// records a trace of what the app does for some seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugAction {
    /// Show, hide or toggle the overlay.
    Overlay(Switch),
    /// Record a trace for this many seconds, from 1 to [`DebugAction::MAX_TRACE_SECONDS`].
    Trace(u32),
}

/// What `build-caches` does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheBuildAction {
    /// Work out what building the caches would take (disk space, time, where they go)
    /// and ask whether to start: in the main window a card that Return confirms; from
    /// the command line interface, the estimate printed.
    #[default]
    Ask,
    /// Start building at once, in the background.
    Start,
    /// Fetch only missing artist pictures.
    Pictures,
    /// Fetch only missing synced lyrics.
    Lyrics,
    /// Stop the build that runs. What was built stays; the next build goes on from there.
    Stop,
}

impl CacheBuildAction {
    /// The argument that writes the action: none for [`CacheBuildAction::Ask`].
    pub fn name(self) -> Option<&'static str> {
        match self {
            CacheBuildAction::Ask => None,
            CacheBuildAction::Start => Some("start"),
            CacheBuildAction::Pictures => Some("pictures"),
            CacheBuildAction::Lyrics => Some("lyrics"),
            CacheBuildAction::Stop => Some("stop"),
        }
    }
}

/// Where to look for lyrics for the playing track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LyricsChoice {
    /// Prefer synced lyrics, using LRCLIB if needed.
    #[default]
    Auto,
    /// Keep showing local lyrics even when LRCLIB has synced lyrics.
    Local,
}

impl LyricsChoice {
    /// The spelling used by `lyrics-source` and in user data.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Local => "local",
        }
    }

    /// The source with this name, ignoring case.
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Auto, Self::Local].into_iter().find(|choice| choice.name().eq_ignore_ascii_case(name))
    }
}

/// What `lyrics-fetch` asks LRCLIB for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LyricsFetchScope {
    /// The playing track, asked again even when an earlier answer is in the cache.
    #[default]
    Current,
    /// Every track of the selected album without local synced lyrics, asked again even
    /// when an earlier answer found nothing.
    Album,
}

impl LyricsFetchScope {
    /// The argument that writes the scope: none for [`LyricsFetchScope::Current`].
    pub fn name(self) -> Option<&'static str> {
        match self {
            LyricsFetchScope::Current => None,
            LyricsFetchScope::Album => Some("album"),
        }
    }
}

impl DebugAction {
    /// The longest trace, in seconds: a trace is for a moment that misbehaves, and its
    /// events are kept in memory until it is written.
    pub const MAX_TRACE_SECONDS: u32 = 120;
    /// The length of `debug trace` without a number.
    pub const DEFAULT_TRACE_SECONDS: u32 = 5;
}

/// A command with its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    // Playback.
    /// Pause when playing, play otherwise.
    PlayPause,
    /// Resume the queue for the selected music library.
    ResumeLibrary,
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
    /// Go to the first track of the next album of the queue, see [`Queue::next_album`].
    ///
    /// [`Queue::next_album`]: crate::queue::Queue::next_album
    NextAlbum,
    /// Restart the album, or go to the previous album of the queue near its start, see
    /// [`Queue::previous_album`].
    ///
    /// [`Queue::previous_album`]: crate::queue::Queue::previous_album
    PreviousAlbum,
    /// Seek, in milliseconds.
    Seek(Change),
    /// Seek to the start of the next line of the synced lyrics, or of the line sung now
    /// (the one before it, near the start of that line), as `previous` does with tracks.
    SeekLine(LineStep),
    /// Set or change the volume, in percent.
    Volume(Change),
    /// Mute or unmute.
    ToggleMute,
    /// Open Sound or change its settings.
    Sound(sound::SoundCommand),
    /// Set the shuffle mode, or cycle through the modes when `None`.
    Shuffle(Option<Shuffle>),
    /// Set the repeat mode, or cycle through the modes when `None`.
    Repeat(Option<Repeat>),

    // Queue.
    /// Play the selected album at once, replacing the queue.
    PlayAlbum,
    /// Play the selected album or group at once, replacing the queue.
    PlaySelection,
    /// Queue the selected album or track to play after the current track.
    PlayNext,
    /// Add the selected album or track to the end of the queue.
    QueueAdd,
    /// Toggle the selected music source item's like.
    Like,
    /// Toggle the player heart regardless of the selection.
    LikePlaying,
    /// Start a radio station using the selected service track.
    TrackWave,
    /// Play the track of the selected lyric line from that line; any other selection plays
    /// as `activate` would. Enter plays a lyric line's track from its start.
    PlayFromLine,
    /// Add a random album to the end of the queue.
    QueueRandomAlbum,
    /// Remove the selected queue entry.
    QueueRemove,
    /// Move the selected track or album earlier.
    QueueMoveUp,
    /// Move the selected track or album later.
    QueueMoveDown,
    /// Empty the queue.
    QueueClear,
    /// Restore the queue before the last edit or explicit play request.
    Undo,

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
    /// Open the selected album or group.
    Open,
    /// Close the popup or palette, or step back in the main window.
    Close,
    /// Play or open the selection.
    Activate,
    /// Select the next filter match.
    SearchNext,
    /// Select the previous filter match.
    SearchPrevious,
    /// Move the keyboard focus to an area.
    Focus(Area),
    /// Move the keyboard focus into a side panel, whatever it shows (`focus left`,
    /// `focus right`).
    FocusPanel(Panel),
    /// Scroll the view back to the keyboard cursor, without moving it.
    RevealCursor,
    /// Move the focus to the queue, with its cursor on the playing track.
    GotoQueueCurrent,
    /// Move the focus to the lyrics, with their cursor on the line sung now.
    GotoLyricsCurrent,
    /// Go back one step after following a link (to an artist, a year, a genre).
    Back,
    /// Move the keyboard focus to the next area.
    FocusNext,
    /// Move the keyboard focus to the previous area.
    FocusPrevious,
    /// Select the playing album in the view (or the group that holds it).
    GotoPlaying,
    /// Open the source of the playing track and focus its row.
    GotoPlayingTrack,
    /// Show the full track title, artist and album of the current track.
    ShowPlayingDetails,
    /// Copies the object named by the keyboard cursor.
    CopySelection,
    /// Copy a track file or an album or artist ZIP.
    CopyFile,
    /// Download a streaming track, album or playlist to the library.
    Download,
    /// Keep the selected service item available without a connection.
    KeepOffline,
    /// Save the whole open album or playlist without starting it.
    KeepListOffline,
    /// Copy the selected track without changing its tags.
    CopyOriginal,
    /// Open the menu on the item at the keyboard cursor.
    ContextMenu,
    /// Open the selected album or track's folder in the system file manager.
    OpenFolder,
    /// Toggle the mark on the album or track under the cursor.
    Visual,
    /// Start or finish adding a range to the selection.
    VisualRange,
    /// Show or hide the ordered list of marked albums and tracks.
    SelectionOrder,
    /// Add the selection or the item under the cursor to a playlist.
    AddToPlaylist,
    /// Create a playlist.
    NewPlaylist,
    /// Switch to the view that arranges by `facet` and go to the playing album there:
    /// its album artist's, year's or first genre's group open in a view that groups by
    /// it, or for [`Facet::Album`] the album open in a view that groups nothing, with the
    /// playing track under the cursor (`goto-playing artist`).
    GotoPlayingIn(Facet),
    /// Go to the album, artist, year or genre of the item under the cursor.
    GotoCursor(Facet),

    // Panels and views.
    /// Show or hide a side panel.
    TogglePanel(Panel),
    /// Show or hide the format of the playing track in the player bar.
    ToggleFormatInfo,
    /// Show or hide the tag warnings of the selected album (an artist matched
    /// by name, no MusicBrainz ID, no loudness tags), when it has any.
    TagNotes,
    /// Show the lyrics over the whole window, or go back.
    ToggleLyricsFullscreen,
    /// Set the visualization behind the full-screen lyrics, or go to the next one when
    /// `None`.
    LyricsVisual(Option<LyricsVisual>),
    /// Choose word or line highlighting, or toggle it when `None`.
    LyricsSync(Option<LyricsSync>),
    /// Choose an animation for instrumental tracks, or toggle it when `None`.
    Instrumental(Option<Instrumental>),
    /// Show or hide the waveform in the seek bar.
    ToggleWaveform,
    /// Show or hide the spectrum visualiser.
    ToggleSpectrum,
    /// Set how often what moves with the music draws, or go to the next setting when
    /// `None`.
    Power(Option<PowerSetting>),
    /// Set the frame rate of an animation, or, when `None`, show the rates of all.
    Fps(Option<(Animation, FrameRate)>),
    /// Resize covers in the library grid.
    Zoom(Zoom),
    /// Change the interface language.
    Language(honeyamp_i18n::Language),
    /// Total interface scale in percent.
    UiScale(u16),
    /// The spectrum in full-screen lyrics, independent of the background.
    LyricsBars(Switch),
    /// Show the spectrum with this many bars.
    LyricsBarCount(u8),
    /// Switch to the browse view with this name, or with this number (`1` is the first)
    /// when no view has the name.
    View(String),
    /// Switch to the next browse view.
    NextView,
    /// Choose a visible or hidden tab by name in the current library or service.
    TabList,
    /// Switch to the previous browse view.
    PreviousView,

    // Search and lyrics.
    /// Open or focus the search popup, optionally with a query.
    Search(Option<String>),
    /// Open the search popup, or close it when it is open: what the global hotkey does.
    ToggleSearchPopup,
    /// Filter the current library view as the user types, optionally with a starting query.
    Filter(Option<String>),
    /// Remove the filter of the current view.
    FilterClear,
    /// Set the order of the units the filter keeps, or switch to the other when `None`.
    FilterOrder(Option<FilterOrder>),
    /// Set or change the current track's lyric offset, in milliseconds.
    LyricsOffset(Change),
    /// Remember the lyrics source for the current track.
    LyricsSource(LyricsChoice),
    /// Toggle a persistent instrumental override for the playing track.
    ForceInstrumental,
    /// Set or change the correction of the output delay kept for the output device in
    /// use, in milliseconds: how much later than the system reports the sound is heard.
    OutputDelay(Change),
    /// Ask LRCLIB for synced lyrics: for the playing track, or for the tracks of the
    /// selected album that have none of their own.
    LyricsFetch(LyricsFetchScope),

    // App.
    /// Control network access for honeyamp and sandboxed plugins.
    Network(Switch),
    /// Limit background streaming and search traffic.
    DataSaver(Switch),
    /// Refresh the active music service collection.
    Sync,
    /// Show or hide the tag warnings about missing MusicBrainz IDs, for libraries that
    /// were never tagged with them.
    MusicbrainzWarnings(Switch),
    /// Show artist pictures (the Artists view's tiles, the search popup's artist
    /// results), or the covers instead, with no picture looked up.
    ArtistPictures(Switch),
    /// Open the `:` command palette.
    CommandLine,
    /// Show help, for one command or all of them.
    Help(Option<String>),
    /// Bring the main window to the front.
    ShowWindow,
    /// From the search popup: close it, bring the main window to the front and show the
    /// selected result there (its album open, a track under the cursor), or with a facet
    /// what the result belongs to: its album with the track under the cursor, its
    /// artist's, year's or first genre's group (`open-in-window artist`).
    ShowInWindow(Option<Facet>),
    /// From the search popup: choose the result in this row, counted from 1 across the
    /// sections starting with the first fully visible result. Choose it as with Enter
    /// (`pick-result 3`) or add it to the queue as with Shift+Enter (`pick-result 3 queue`).
    PickResult {
        /// The row, from 1.
        row: u8,
        /// Whether it goes to the queue instead.
        queue: bool,
    },
    /// Close the active player window.
    CloseWindow,
    /// Minimize the main window.
    Minimize,
    /// Hide the application.
    Hide,
    /// Switch the main window to full screen and back.
    ToggleFullscreen,
    /// Open the config file in the system's editor.
    OpenConfig,
    /// Open the folder with local crash reports.
    CrashLogs,
    /// Read the config file again.
    ReloadConfig,
    /// Scan the library folders again for changes.
    Rescan,
    /// Build the caches of the whole library in the background (waveforms, covers), ask
    /// first, or stop the build.
    CacheBuild(CacheBuildAction),
    /// Choose a library folder or inspect listening history sync.
    HistorySync,
    /// Stop exchanging plays without deleting history.
    HistorySyncOff,
    /// Add a folder to the library folders in the config file and scan it.
    LibraryAdd(String),
    /// Remove a folder from the library folders in the config file and rescan.
    LibraryRemove(String),
    /// Merge history and portable preferences from a copy of the user data.
    MergeData(String),
    /// Start the player at login, in the menu bar or tray without its window, or stop
    /// doing so. The system's login items are where this is kept, not the config.
    LaunchAtLogin(Switch),
    /// Show the About card: the version, the thanks, the links.
    About,
    /// Ask GitHub for the latest stable version without installing it.
    CheckUpdates,
    /// Open settings inside the player.
    Settings,
    /// Run an action declared by an enabled plugin.
    Plugin {
        /// Plugin manifest identifier.
        id: String,
        /// Action identifier within the plugin.
        action: String,
    },
    /// The overlay of frame times and resource use, or a trace to a file.
    Debug(DebugAction),
    /// Quit the player.
    Quit,
}

impl Command {
    /// Open Sound on the equalizer page, as `:eq` does.
    pub const OPEN_SOUND: Self = Self::Sound(sound::SoundCommand::Open(sound::SoundPage::Equalizer));
    /// Preview the current output's correction, or search for a different model.
    pub const PREVIEW_AUTOEQ: Self = Self::Sound(sound::SoundCommand::AutoEq);

    /// The name of the command, as [`commands`] lists it.
    pub fn name(&self) -> &'static str {
        match self {
            Command::PlayPause => "play-pause",
            Command::ResumeLibrary => "resume-library",
            Command::Play => "play",
            Command::Pause => "pause",
            Command::Stop => "stop",
            Command::Next => "next",
            Command::Previous => "previous",
            Command::NextAlbum => "next-album",
            Command::PreviousAlbum => "previous-album",
            Command::Seek(_) => "seek",
            Command::SeekLine(_) => "seek-line",
            Command::Volume(_) => "volume",
            Command::ToggleMute => "mute",
            Command::Sound(command) => command.name(),
            Command::Shuffle(_) => "shuffle",
            Command::Repeat(_) => "repeat",
            Command::PlayAlbum => "play-album",
            Command::PlaySelection => "play-selection",
            Command::PlayNext => "play-next",
            Command::QueueAdd => "queue-add",
            Command::Like => "like",
            Command::TrackWave => "track-wave",
            Command::LikePlaying => "like-playing",
            Command::PlayFromLine => "play-from-line",
            Command::QueueRandomAlbum => "queue-random-album",
            Command::QueueRemove => "queue-remove",
            Command::QueueMoveUp => "queue-move-up",
            Command::QueueMoveDown => "queue-move-down",
            Command::QueueClear => "queue-clear",
            Command::Undo => "undo",
            Command::Move(_) => "move",
            Command::Top => "top",
            Command::Bottom => "bottom",
            Command::Page(_) => "page",
            Command::HalfPage(_) => "half-page",
            Command::Open => "open",
            Command::Close => "close",
            Command::Activate => "activate",
            Command::SearchNext => "filter-next",
            Command::SearchPrevious => "filter-previous",
            Command::Focus(_) | Command::FocusPanel(_) => "focus",
            Command::RevealCursor => "scroll-to-cursor",
            Command::GotoQueueCurrent => "goto-queue",
            Command::GotoLyricsCurrent => "goto-lyrics",
            Command::Back => "back",
            Command::FocusNext => "focus-next",
            Command::FocusPrevious => "focus-previous",
            Command::GotoPlayingTrack => "goto-playing-track",
            Command::GotoPlaying | Command::GotoPlayingIn(_) => "goto-playing",
            Command::ShowPlayingDetails => "show-playing-details",
            Command::CopySelection => "copy-selection",
            Command::CopyFile => "copy-file",
            Command::Download => "download",
            Command::KeepOffline => "keep-offline",
            Command::KeepListOffline => "keep-list-offline",
            Command::CopyOriginal => "copy-original",
            Command::ContextMenu => "context-menu",
            Command::Visual => "visual",
            Command::VisualRange => "visual-range",
            Command::SelectionOrder => "selection-order",
            Command::AddToPlaylist => "add-to-playlist",
            Command::NewPlaylist => "new-playlist",
            Command::OpenFolder => "open-folder",
            Command::GotoCursor(_) => "goto-cursor",
            Command::TogglePanel(_) => "toggle-panel",
            Command::ToggleFormatInfo => "toggle-format-info",
            Command::TagNotes => "tag-warnings",
            Command::ToggleLyricsFullscreen => "toggle-lyrics-fullscreen",
            Command::LyricsVisual(_) => "lyrics-visual",
            Command::LyricsSync(_) => "lyrics-sync",
            Command::Instrumental(_) => "instrumental",
            Command::ToggleWaveform => "toggle-waveform",
            Command::ToggleSpectrum => "toggle-spectrum",
            Command::Power(_) => "power-mode",
            Command::Fps(_) => "fps",
            Command::Zoom(_) => "zoom",
            Command::Language(_) => "language",
            Command::UiScale(_) => "ui-scale",
            Command::LyricsBars(_) | Command::LyricsBarCount(_) => "lyrics-bars",
            Command::View(_) => "view",
            Command::TabList => "tab-list",
            Command::NextView => "next-view",
            Command::PreviousView => "previous-view",
            Command::Search(_) => "search",
            Command::ToggleSearchPopup => "search-popup",
            Command::Filter(_) => "filter",
            Command::FilterClear => "filter-clear",
            Command::FilterOrder(_) => "filter-order",
            Command::LyricsOffset(_) => "lyrics-offset",
            Command::LyricsSource(_) => "lyrics-source",
            Command::ForceInstrumental => "force-instrumental",
            Command::OutputDelay(_) => "output-delay",
            Command::LyricsFetch(_) => "lyrics-fetch",
            Command::Network(_) => "network",
            Command::DataSaver(_) => "data-saver",
            Command::Sync => "sync",
            Command::MusicbrainzWarnings(_) => "musicbrainz-warnings",
            Command::ArtistPictures(_) => "artist-pictures",
            Command::CommandLine => "command-palette",
            Command::Help(_) => "help",
            Command::ShowWindow => "show-window",
            Command::ShowInWindow(_) => "open-in-window",
            Command::PickResult { .. } => "pick-result",
            Command::CloseWindow => "close-window",
            Command::Minimize => "minimize",
            Command::Hide => "hide",
            Command::ToggleFullscreen => "toggle-fullscreen",
            Command::OpenConfig => "open-config",
            Command::CrashLogs => "crash-logs",
            Command::ReloadConfig => "reload-config",
            Command::Rescan => "rescan-library",
            Command::CacheBuild(_) => "build-caches",
            Command::HistorySync | Command::HistorySyncOff => "history-sync",
            Command::LibraryAdd(_) => "library-add",
            Command::LibraryRemove(_) => "library-remove",
            Command::MergeData(_) => "merge-data",
            Command::LaunchAtLogin(_) => "launch-at-login",
            Command::About => "about",
            Command::CheckUpdates => "check-updates",
            Command::Settings => "settings",
            Command::Debug(_) => "debug",
            Command::Plugin { .. } => "plugin",
            Command::Quit => "quit",
        }
    }
}

impl Command {
    /// A short label of what this command, with its arguments, does: for a which-key popup
    /// and the key sheet, where the registry's description is too general (`view: Artists`
    /// rather than "Switch to the browse view with this name or number").
    ///
    /// ```
    /// use honeyamp_core::command::parse;
    ///
    /// assert_eq!(parse("view Artists")?.label(), "switch to Artists");
    /// assert_eq!(parse("goto-queue")?.label(), "playing track in queue");
    /// assert_eq!(parse("pick-result 3")?.label(), "play or open result 3");
    /// assert_eq!(parse("pick-result 4 queue")?.label(), "add result 4 to the queue");
    /// assert_eq!(parse("goto-playing year")?.label(), "playing album's year");
    /// assert_eq!(parse("next")?.label(), "next track");
    /// # Ok::<(), honeyamp_core::command::ParseError>(())
    /// ```
    pub fn label(&self) -> String {
        let key = match self {
            Command::Plugin { id, action } => return format!("{id} · {action}"),
            &Self::OPEN_SOUND => "sound-title",
            &Self::PREVIEW_AUTOEQ => return "AutoEq".into(),
            // Distinguish bindings such as `eq on` and `eq off` in the key sheet.
            Command::Sound(action) if !matches!(action, sound::SoundCommand::Open(_)) => return self.to_string(),
            Command::View(name) => {
                return honeyamp_i18n::format("key-view", &[("name", honeyamp_i18n::view_name(name).into())]);
            }
            Command::Focus(Area::Grid) => "key-focus-grid",
            Command::Focus(Area::Queue) => "key-focus-queue",
            Command::Focus(Area::Lyrics) => "key-focus-lyrics",
            Command::FocusPanel(Panel::Left) => "key-focus-left",
            Command::FocusPanel(Panel::Right) => "key-focus-right",
            Command::GotoQueueCurrent => "key-goto-queue",
            Command::GotoLyricsCurrent => "key-goto-lyrics",
            Command::GotoPlaying => "key-goto-playing",
            Command::GotoPlayingTrack => "key-goto-playing-track",
            Command::ShowPlayingDetails => "key-playing-details",
            Command::GotoPlayingIn(Facet::Album) => "key-playing-album",
            Command::GotoPlayingIn(Facet::Artist) => "key-playing-artist",
            Command::GotoPlayingIn(Facet::Year) => "key-playing-year",
            Command::GotoPlayingIn(Facet::Genre) => "key-playing-genre",
            Command::GotoCursor(Facet::Artist) => "key-selected-artist",
            Command::GotoCursor(Facet::Year) => "key-selected-year",
            Command::GotoCursor(Facet::Genre) => "key-selected-genre",
            Command::GotoCursor(Facet::Album) => "key-selected-album",
            Command::ShowInWindow(Some(Facet::Artist)) => "key-result-artist",
            Command::ShowInWindow(Some(Facet::Year)) => "key-result-year",
            Command::ShowInWindow(Some(Facet::Genre)) => "key-result-genre",
            Command::ShowInWindow(Some(Facet::Album)) => "key-result-album",
            Command::ShowInWindow(None) => "key-show-in-window",
            Command::PickResult { row, queue } => {
                let key = if *queue { "key-queue-result" } else { "key-pick-result" };
                return honeyamp_i18n::format(key, &[("row", row.to_string().into())]);
            }
            Command::Back => "key-back",
            Command::RevealCursor => "key-reveal-cursor",
            Command::Search(_) => "key-search",
            Command::ToggleSearchPopup => "key-search-popup",
            Command::Filter(_) => "key-filter",
            Command::FilterClear => "key-filter-clear",
            Command::FilterOrder(None) => "key-filter-order",
            Command::FilterOrder(Some(FilterOrder::Relevance)) => "key-order-relevance",
            Command::FilterOrder(Some(FilterOrder::View)) => "key-order-view",
            Command::SearchNext => "key-filter-next",
            Command::SearchPrevious => "key-filter-previous",
            Command::CommandLine => "key-palette",
            Command::ToggleLyricsFullscreen => "key-lyrics-fullscreen",
            Command::TagNotes => "key-tag-notes",
            Command::Previous => "key-previous",
            Command::Next => "key-next",
            Command::NextAlbum => "key-next-album",
            Command::PreviousAlbum => "key-previous-album",
            Command::PlayAlbum => "key-play-album",
            Command::PlaySelection => "key-play-selection",
            Command::PlayNext => "key-play-next",
            Command::QueueAdd => "key-queue-add",
            Command::Like => "key-like",
            Command::TrackWave => "key-track-wave",
            Command::LikePlaying => "key-like-playing",
            Command::QueueRandomAlbum => "key-queue-random",
            Command::QueueRemove => "key-queue-remove",
            Command::QueueMoveUp => "key-queue-up",
            Command::QueueMoveDown => "key-queue-down",
            Command::QueueClear => "key-queue-clear",
            Command::Undo => "key-undo",
            Command::PlayFromLine => "key-play-from-line",
            Command::SeekLine(LineStep::Next) => "key-line-next",
            Command::SeekLine(LineStep::Previous) => "key-line-previous",
            // Commands bound with several arguments: each key says which way it goes.
            Command::Move(Direction::Left) => "key-move-left",
            Command::Move(Direction::Down) => "key-move-down",
            Command::Move(Direction::Up) => "key-move-up",
            Command::Move(Direction::Right) => "key-move-right",
            Command::Page(Vertical::Up) => "key-page-up",
            Command::Page(Vertical::Down) => "key-page-down",
            Command::HalfPage(Vertical::Up) => "key-half-page-up",
            Command::HalfPage(Vertical::Down) => "key-half-page-down",
            Command::Seek(Change::By(step)) if *step > 0 => "key-seek-ahead",
            Command::Seek(Change::By(_)) => "key-seek-back",
            Command::Volume(Change::By(step)) if *step > 0 => "key-volume-up",
            Command::Volume(Change::By(_)) => "key-volume-down",
            Command::LyricsOffset(Change::By(step)) if *step > 0 => "key-lyrics-later",
            Command::LyricsOffset(Change::By(_)) => "key-lyrics-earlier",
            Command::LyricsOffset(Change::To(0)) => "key-lyrics-reset",
            Command::LyricsSource(LyricsChoice::Local) => "key-lyrics-local",
            Command::LyricsSource(LyricsChoice::Auto) => "key-lyrics-auto",
            Command::Zoom(Zoom::In) => "key-zoom-in",
            Command::Zoom(Zoom::Out) => "key-zoom-out",
            Command::Zoom(Zoom::Reset) => "key-zoom-reset",
            Command::TogglePanel(Panel::Left) => "key-panel-left",
            Command::TogglePanel(Panel::Right) => "key-panel-right",
            Command::Top => "key-top",
            Command::Bottom => "key-bottom",
            Command::TabList => "key-tab-list",
            Command::NextView => "key-next-view",
            Command::PreviousView => "key-previous-view",
            Command::Rescan => "key-rescan",
            Command::HistorySyncOff => "key-sync-off",
            Command::Debug(DebugAction::Overlay(_)) => "key-debug",
            Command::Debug(DebugAction::Trace(_)) => "key-trace",
            _ => return registry::find(self.name()).map_or("", CommandSpec::localized_description).to_string(),
        };
        honeyamp_i18n::tr(key).to_string()
    }
}

impl fmt::Display for Command {
    /// Writes the command as text that [`parse`] reads back to the same command.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())?;
        match self {
            Command::HistorySyncOff => f.write_str(" off"),
            Command::Plugin { id, action } => write!(f, " {id} {action}"),
            Command::Seek(change) => write!(f, " {}", args::SeekText(*change)),
            Command::Volume(change) => write!(f, " {}", args::VolumeText(*change)),
            Command::Sound(command) => command.write_args(f),
            Command::LyricsOffset(change) => write!(f, " {}", args::SecondsText(*change)),
            Command::LyricsSource(choice) => write!(f, " {}", choice.name()),
            Command::OutputDelay(change) => write!(f, " {}", args::DelayText(*change)),
            Command::Shuffle(Some(mode)) => write!(f, " {}", mode.name()),
            Command::Repeat(Some(mode)) => write!(f, " {}", mode.name()),
            Command::Move(direction) => write!(f, " {}", args::direction_name(*direction)),
            Command::SeekLine(step) => write!(f, " {}", args::line_step_name(*step)),
            Command::Page(vertical) | Command::HalfPage(vertical) => write!(f, " {}", args::vertical_name(*vertical)),
            Command::Focus(area) => write!(f, " {}", args::area_name(*area)),
            Command::TogglePanel(panel) | Command::FocusPanel(panel) => write!(f, " {}", args::panel_name(*panel)),
            Command::LyricsVisual(visual) => write!(f, " {}", visual.map_or(args::NEXT, LyricsVisual::name)),
            Command::Power(setting) => write!(f, " {}", setting.map_or(args::NEXT, PowerSetting::name)),
            Command::Fps(Some((animation, rate))) => write!(f, " {} {}", animation.name(), rate.name()),
            Command::LyricsSync(Some(mode)) => write!(f, " {}", mode.name()),
            Command::Instrumental(Some(mode)) => write!(f, " {}", mode.name()),
            Command::FilterOrder(Some(order)) => write!(f, " {}", order.name()),
            Command::GotoPlayingIn(facet) | Command::GotoCursor(facet) | Command::ShowInWindow(Some(facet)) => {
                write!(f, " {}", facet.name())
            }
            Command::PickResult { row, queue } => write!(f, " {row}{}", if *queue { " queue" } else { "" }),
            Command::Language(lang) => write!(f, " {}", lang.code()),
            Command::UiScale(percent) => write!(f, " {percent}"),
            Command::LyricsBarCount(count) => write!(f, " {count}"),
            Command::Zoom(zoom) => write!(f, " {}", args::zoom_name(*zoom)),
            Command::LaunchAtLogin(switch)
            | Command::LyricsBars(switch)
            | Command::Network(switch)
            | Command::DataSaver(switch)
            | Command::MusicbrainzWarnings(switch)
            | Command::ArtistPictures(switch)
            | Command::Debug(DebugAction::Overlay(switch)) => {
                write!(f, " {}", args::switch_name(*switch))
            }
            Command::LyricsFetch(scope) => match scope.name() {
                Some(name) => write!(f, " {name}"),
                None => Ok(()),
            },
            Command::Debug(DebugAction::Trace(seconds)) => write!(f, " trace {seconds}"),
            Command::CacheBuild(action) => match action.name() {
                Some(name) => write!(f, " {name}"),
                None => Ok(()),
            },
            Command::View(name)
            | Command::LibraryAdd(name)
            | Command::LibraryRemove(name)
            | Command::MergeData(name) => {
                write!(f, " {name}")
            }
            Command::Search(Some(text)) | Command::Filter(Some(text)) | Command::Help(Some(text)) => {
                write!(f, " {text}")
            }
            _ => Ok(()),
        }
    }
}
