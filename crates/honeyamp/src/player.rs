//! The seam between the application shell and the player.
//!
//! The shell owns windows, keys, the popup, the tray and the socket; everything about
//! music (the library, the queue, playback, search) is behind the [`Player`] trait.
//! The dispatcher hands it the playback and queue commands ([`PlayerCommand`]) and the
//! albums, tracks, queue entries and search results the user picks in the windows
//! ([`Pick`]), and asks it for the tracks of an album that is opened and for search
//! results. The player shows what it does through the methods of
//! [`MainWindow`](crate::main_window::MainWindow), which it is handed whenever the
//! window opens ([`Player::window_opened`]); covers come from a sibling,
//! [`CoverProvider`](crate::covers::CoverProvider).
//!
//! [`StubPlayer`] stands in until a real player is wired in: it plays nothing, knows
//! no albums and answers every request with [`PlayerError::NotWired`].

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, BorrowAppContext, Global, SharedString, WeakEntity};
use honeyamp_core::command::{Command, Facet};
use honeyamp_core::config::Config;
use honeyamp_core::library::{Library, TrackId};
use honeyamp_core::player::CacheEstimate;
use honeyamp_core::queue::{EntryId, Placement};
use honeyamp_core::share_archive::{ArchivePlan, ArtistArchivePlan, TrackPlan};
use honeyamp_core::store::PlaylistTrack;
use honeyamp_core::task::{TaskKind, TaskProgress};
use honeyamp_ui::album_grid::{AlbumDetails, AlbumKey, GroupDetails};
use honeyamp_ui::search_popup::SearchSection;

use crate::dispatch::{Route, route};
use crate::main_window::MainWindow;

/// A command for the player: one whose [`route`] is [`Route::Player`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerCommand {
    command: Command,
    count: u16,
    pub(crate) seek_target: Option<EntryId>,
}

impl PlayerCommand {
    /// Wraps a command that belongs to the player; any other command is given back.
    pub fn new(command: Command) -> Result<PlayerCommand, Command> {
        if route(&command) == Route::Player {
            Ok(PlayerCommand { command, count: 1, seek_target: None })
        } else {
            Err(command)
        }
    }

    pub(crate) fn with_count(mut self, count: u32) -> Self {
        self.count = count.clamp(1, 9999) as u16;
        self
    }

    pub(crate) fn count(&self) -> u16 {
        self.count
    }

    /// The command.
    pub fn command(&self) -> &Command {
        &self.command
    }
}

/// Something the user picked in a window, named by the id the player gave it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// A whole album of the grid.
    Album {
        /// The album.
        album: AlbumKey,
    },
    /// A group tile of the grid. Played, an artist's tile plays their albums oldest
    /// first, a year's or a genre's tile its albums by release date; another group
    /// (a decade) plays its first album.
    Group {
        /// The group's tile.
        group: AlbumKey,
    },
    /// A track of an album of the grid (an index into the tracks of its
    /// [`AlbumDetails`]). Played, its album plays from it; queued, the track alone
    /// is queued.
    AlbumTrack {
        /// The album.
        album: AlbumKey,
        /// The track.
        track: usize,
    },
    /// A whole queue entry ([`honeyamp_ui::queue::QueueAlbum::id`]): played, it plays
    /// from its first track; removed, all its tracks go.
    QueueAlbum {
        /// The entry.
        entry: u64,
    },
    /// A track of a queue entry ([`honeyamp_ui::queue::QueueAlbum::id`]).
    QueueTrack {
        /// The entry.
        entry: u64,
        /// The track within the entry.
        track: usize,
    },
    /// A search result ([`honeyamp_ui::search_popup::SearchRow::id`]).
    SearchResult {
        /// The result.
        id: u64,
    },
}

impl Pick {
    /// Only library albums and tracks are valid in a manual selection.
    pub(crate) fn validate_selection(picks: &[Pick]) -> Result<(), PlayerError> {
        let valid =
            !picks.is_empty() && picks.iter().all(|pick| matches!(pick, Pick::Album { .. } | Pick::AlbumTrack { .. }));
        valid.then_some(()).ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-selection") })
    }
}

/// Where a followed link leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// A detail page within the approved source that supplied the track.
    Source((String, [u8; 32]), String, Option<String>),
    /// A saved playlist, identified independently of its name and position.
    Playlist(i64),
    /// Select the source playlist, optionally focusing a specific occurrence.
    PlayingPlaylist {
        /// Saved list ID.
        id: i64,
        /// Saved row ID for a jump directly to the playing track.
        entry: Option<i64>,
    },
    /// A tile of a view (an artist, a year, a genre), to be selected and opened.
    Unit {
        /// The name of the view.
        view: String,
        /// The tile in that view.
        unit: AlbumKey,
    },
    /// An album, to be opened in a view that shows it with the cursor on a track:
    /// the current view if the album is one of its tiles, else `view`.
    Album {
        /// The view of albums to show it in when the current view has no tile of it.
        view: String,
        /// The album.
        album: AlbumKey,
        /// The track to put the cursor on, an index into the album's tracks.
        track: usize,
    },
    /// The live filter with this text, in the current view: an artist without a group
    /// of their own (a guest), whose albums it shows.
    Filter(String),
}

/// Indexed files from which to build a ZIP.
#[derive(Clone, PartialEq, Eq)]
pub enum ShareArchive {
    /// The indexed music, cover and sidecar lyrics for one release.
    Album(Arc<ArchivePlan>),
    /// The artist's credited releases in the library.
    Artist(Arc<ArtistArchivePlan>),
}

/// One audio file or a plan for a ZIP.
#[derive(Clone, PartialEq, Eq)]
pub enum ShareItem {
    /// One track, at the same path playback uses.
    Track {
        /// Playback path, also used to copy the original.
        path: PathBuf,
        /// Track, artist and album to identify a prepared copy after the selection changes.
        label: String,
        /// Indexed file and any local sources of missing tags.
        plan: Option<Arc<TrackPlan>>,
    },
    /// A snapshot of the archive inputs.
    Archive(ShareArchive),
}

impl ShareItem {
    pub(crate) fn track(path: PathBuf, plan: Option<TrackPlan>, title: &str, artist: &str, album: &str) -> Self {
        let label = [title, artist, album].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        Self::Track { path, plan: plan.map(Arc::new), label }
    }

    pub(crate) fn library_track(library: &Library, id: TrackId) -> Option<Self> {
        let track = library.track(id)?;
        let plan = TrackPlan::new(library, id)?;
        Some(Self::track(
            plan.path().to_owned(),
            Some(plan),
            &track.title,
            &track.artist,
            &library.album(track.album)?.title,
        ))
    }
}

/// Where the listener is in the main window, to come back to when it opens again (in
/// the same run or after a restart): the view, the selected tile, the open tile and
/// the album open in it, the track under the cursor, how far the grid is scrolled and
/// the area with the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub struct BrowsePlace {
    /// The name of the view.
    pub view: String,
    /// The selected tile.
    pub selected: Option<AlbumKey>,
    /// The open tile: an album, or a group.
    pub open: Option<AlbumKey>,
    /// The album open in the open group.
    pub inner: Option<AlbumKey>,
    /// The track under the cursor in the open album, an index into its tracks.
    pub track: Option<usize>,
    /// How far the grid is scrolled, in logical pixels.
    pub scroll: f32,
    /// The area with the keyboard.
    pub focus: honeyamp_core::command::Area,
}

/// The results of a search, ready for the popup.
#[derive(Clone, Default)]
pub struct SearchResults {
    /// The results in sections.
    pub sections: Vec<SearchSection>,
    /// The note at the right of the search field, such as `597 matches`.
    pub summary: SharedString,
    /// The current query has not returned yet. Any rows shown belong to an earlier query.
    pub pending: bool,
}

/// Why the player did not do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlayerError {
    /// No player is wired into the app yet.
    #[error("{} · {what}", honeyamp_i18n::tr("error-not-ready"))]
    NotWired {
        /// What was asked for, for the message.
        what: String,
    },
    /// What was picked is not in the library (any more): it changed meanwhile.
    #[error("{} · {what}", honeyamp_i18n::tr("error-gone"))]
    Gone {
        /// What was picked, for the message.
        what: &'static str,
    },
}

/// The player behind the shell.
///
/// Every method runs on the main thread with the whole app at hand. The dispatcher
/// calls [`Player::run`], [`Player::play`], [`Player::enqueue`] and
/// [`Player::remove`] outside of any window update, so they may update the main
/// window at once. [`Player::selection`], [`Player::album_details`], [`Player::group_details`],
/// [`Player::follow_link`], [`Player::search`] and [`Player::filter`] are called while
/// the main window or the popup is being updated: they only answer or start work, and
/// must not update those windows synchronously.
pub trait Player: 'static {
    /// Handle for measuring and clearing streamed media on a background worker.
    fn media_cache(&self) -> Option<honeyamp_core::media_cache::MediaCache> {
        None
    }

    /// Background access to lyrics for tracks saved by the listener.
    fn offline_lyrics(&self) -> Option<honeyamp_core::player::OfflineLyrics> {
        None
    }

    /// Search and artwork handles for album suggestions on a worker.
    fn album_search(&self) -> Option<(honeyamp_core::player::AlbumSearch, honeyamp_core::library::covers::CoverCache)> {
        None
    }

    /// An immutable view for off-thread queries.
    fn snapshot(&self) -> Option<Snapshot> {
        None
    }

    /// Forward a provider selection or a change to its live permissions.
    fn source_request(&mut self, _request: honeyamp_core::player::Request) {}

    /// On return, use the core's position and remaining queue time for the first frame.
    fn main_visibility(&mut self, _visible: bool) -> Option<(f32, SharedString)> {
        None
    }

    /// The main window has opened (at start, or again after it was closed): the
    /// player keeps the handle and shows its current state there through the
    /// methods of [`MainWindow`].
    fn window_opened(&mut self, window: WeakEntity<MainWindow>, cx: &mut App);

    /// Runs a playback or queue command: play, pause, next, seek, volume, shuffle, a
    /// random album, clearing the queue, the lyric offset.
    fn run(&mut self, command: PlayerCommand, cx: &mut App) -> Result<(), PlayerError>;

    /// Plays what was picked, replacing the queue; a queue track is jumped to. A lyric
    /// line found by a search plays its track from the start.
    fn play(&mut self, pick: Pick, cx: &mut App) -> Result<(), PlayerError>;

    /// Plays what was picked as [`Player::play`] does, except that a lyric line found
    /// by a search plays its track from that line.
    fn play_from_line(&mut self, pick: Pick, cx: &mut App) -> Result<(), PlayerError> {
        self.play(pick, cx)
    }

    /// Adds what was picked to the queue, after the current track or at the end.
    fn enqueue(&mut self, pick: Pick, placement: Placement, cx: &mut App) -> Result<(), PlayerError>;

    /// Queue the selected albums or tracks in display order. Without a placement,
    /// replace the queue and play only those items.
    fn selection(&mut self, picks: Vec<Pick>, placement: Option<Placement>, cx: &mut App) -> Result<(), PlayerError>;

    /// Resolve a complete ordered selection without changing playback or the queue.
    fn playlist_tracks(&self, _picks: Vec<Pick>) -> Option<Vec<PlaylistTrack>> {
        None
    }

    /// Removes a track from the queue ([`Pick::QueueTrack`]); an entry left without
    /// tracks goes with it.
    fn remove(&mut self, pick: Pick, cx: &mut App) -> Result<(), PlayerError>;

    /// Remove exact queue occurrences, even if album blocks have changed.
    fn remove_entries(&mut self, _: Vec<u64>, _: &mut App) -> Result<(), PlayerError> {
        Err(PlayerError::NotWired { what: honeyamp_i18n::tr("app-the-queue").into() })
    }

    /// Moves queue entries by stable identity. Preview players have no editable queue.
    fn move_queue(&mut self, _movement: &honeyamp_ui::queue::QueueMove) {}

    /// Change the listening history folder after confirmation.
    fn set_history_sync(&mut self, _root: Option<PathBuf>) {}

    /// Current library roots and history status from the running player.
    fn history_sync(&self) -> Option<(Vec<PathBuf>, honeyamp_core::player::HistorySync)> {
        None
    }

    /// The stable identities of the tracks currently in a queue block, in display order.
    fn queue_menu_entries(&self, _block: u64) -> Option<Vec<u64>> {
        None
    }

    /// Asks LRCLIB for the lyrics of the picked album's tracks that have no `.lrc` file
    /// (`lyrics-fetch album`). Only sends the request: safe while a window is updated.
    fn fetch_album_lyrics(&mut self, _pick: Pick, _cx: &mut App) -> Result<(), PlayerError> {
        Err(PlayerError::NotWired { what: honeyamp_i18n::tr("app-fetching").into() })
    }

    /// The tracks and the line of facts of an album the user opens in the grid (a tile,
    /// or an album of an open group), or `None` if it is not an album. Tracks that the
    /// live filter matched are marked.
    fn album_details(&mut self, album: AlbumKey, cx: &mut App) -> Option<AlbumDetails>;

    /// The albums of a group the user opens in the grid, or `None` if the key is not a
    /// group of the current view.
    fn group_details(&mut self, _group: AlbumKey, _cx: &mut App) -> Option<GroupDetails> {
        None
    }

    /// Keeps where the listener is in the main window: a window that opens again, in
    /// this run or after a restart, is put back there
    /// ([`MainWindow::restore_place`]).
    fn save_place(&mut self, _place: BrowsePlace, _cx: &mut App) {}

    /// Keeps how often and how lately each command was run from a palette, for the
    /// palettes after a restart ([`crate::palette::load_usage`] hands them back).
    fn save_command_usage(&mut self, _usage: honeyamp_core::command::CommandUsage, _cx: &mut App) {}

    /// Where a search result is in the views, to be shown there: its album with its
    /// track, or an artist's group. `None` when it is nowhere (any more).
    fn locate(&mut self, _pick: Pick, _cx: &mut App) -> Option<LinkTarget> {
        None
    }

    /// Where what a search result belongs to is in the views (`show-in-window` with a
    /// facet): its album with its track, or the group of its artist, year or first
    /// genre. An artist's, a year's or a genre's result has only itself. `None` when the
    /// result has no such thing, or no view shows it.
    fn locate_related(&mut self, _pick: Pick, _facet: Facet, _cx: &mut App) -> Option<LinkTarget> {
        None
    }

    /// The folder holding a picked album or track.
    fn folder_for(&mut self, _pick: Pick) -> Option<std::path::PathBuf> {
        None
    }

    /// The name of what was picked, with its artist after `separator` where available.
    /// `None` when there is none to give.
    fn describe(&mut self, _pick: Pick, _separator: &str, _cx: &mut App) -> Option<String> {
        None
    }

    /// Resolves what the file-copy action can share for this selection.
    fn file_to_share(&mut self, _pick: Pick) -> Option<Result<ShareItem, honeyamp_core::share_archive::ArchiveError>> {
        None
    }

    /// Where a link in the line under an album's title leads
    /// ([`honeyamp_ui::album_grid::MetaPart::link`]), or `None` if nowhere any more.
    fn follow_link(&mut self, _link: u64, _cx: &mut App) -> Option<LinkTarget> {
        None
    }

    /// Where `goto-playing` with a facet leads: the group of the playing album's artist,
    /// year or first genre in a view that groups by it, or the playing album with its
    /// track. `None` when nothing plays or no view shows it.
    fn playing_target(&mut self, _facet: Facet, _cx: &mut App) -> Option<LinkTarget> {
        None
    }

    /// Searches the library for the popup. Results that change later (covers
    /// arriving) are handed in with [`crate::app::update_search_results`].
    fn search(&mut self, query: &str, thumbnail_side: u32, cx: &mut App) -> SearchResults;

    /// The search popup closed or became a command palette.
    fn end_search(&mut self) {}

    /// Refresh the popup after an edit or a change to playlist visibility.
    fn playlists_changed(&mut self) {}

    /// Filters the current view by what is typed in the filter field of the main
    /// window, on every keystroke; empty text shows the whole view. The matching tiles
    /// arrive later through [`MainWindow::set_filtered`].
    fn filter(&mut self, _text: &str, _cx: &mut App) {}

    /// The song behind the first lyric hit in the selected tile of this live filter.
    fn filter_line(&self, _query: &str, _tile: AlbumKey) -> Option<Pick> {
        None
    }

    /// The config file was read again (`reload-config`): library folders, playback
    /// settings and views may have changed.
    fn config_changed(&mut self, _config: &Config, _cx: &mut App) {}

    /// Permissions can be revoked even if a config reload would fail.
    fn permissions_changed(&mut self) {}

    /// The app is about to end: save what must outlive it. The process may end without
    /// running destructors (macOS), so this is the last chance.
    fn quitting(&mut self, _cx: &mut App) {}

    /// Keeps where the main window is for the next start, in the user store. A player
    /// without a store keeps nothing.
    fn save_window_frame(&mut self, _frame: honeyamp_core::store::WindowFrame, _cx: &mut App) {}

    /// The audio engine's counters, for the debug overlay; `None` without an engine.
    fn engine_stats(&mut self, _cx: &mut App) -> Option<honeyamp_core::audio::EngineReading> {
        None
    }

    /// Works out what building the caches of the whole library would take, and hands
    /// it to `done` (after a second or so), or reports why it failed.
    /// Call it outside of any window update: `done` may run at once.
    fn estimate_caches(&mut self, done: EstimateDone, cx: &mut App) {
        done(Err(honeyamp_i18n::tr("app-cache").into()), cx);
    }

    /// Merges the user data and returns a receiver for the result, if supported.
    fn merge_data(&mut self, _path: std::path::PathBuf, _cx: &mut App) -> Option<MergeResult> {
        None
    }

    /// How far long-running work of this kind is, while it runs.
    fn task(&mut self, _kind: TaskKind, _cx: &mut App) -> Option<TaskProgress> {
        None
    }
}

pub(crate) fn named(title: &str, artist: &str, separator: &str) -> String {
    if artist.is_empty() { title.to_owned() } else { format!("{title}{separator}{artist}") }
}

/// A clipboard label from the model, with the displayed title as a fallback.
pub(crate) fn clipboard_text(pick: Pick, title: &str, cx: &mut App) -> String {
    if matches!(pick, Pick::Group { .. }) {
        return title.to_owned();
    }
    with(cx, |player, cx| player.describe(pick, " - ", cx)).unwrap_or_else(|| title.to_owned())
}

/// Takes what building the caches would take ([`Player::estimate_caches`]).
pub type EstimateDone = Box<dyn FnOnce(Result<Arc<CacheEstimate>, String>, &mut App)>;

/// Completion of a user data merge requested by the terminal.
pub type MergeResult = std::sync::mpsc::Receiver<Result<String, String>>;

/// The player of an app without one: plays nothing and knows no albums.
#[derive(Clone, Copy, Debug, Default)]
pub struct StubPlayer;

impl Player for StubPlayer {
    fn window_opened(&mut self, _: WeakEntity<MainWindow>, _: &mut App) {}

    fn run(&mut self, command: PlayerCommand, _: &mut App) -> Result<(), PlayerError> {
        Err(PlayerError::NotWired { what: format!("`{}`", command.command()) })
    }

    fn play(&mut self, _: Pick, _: &mut App) -> Result<(), PlayerError> {
        Err(PlayerError::NotWired { what: "playback".into() })
    }

    fn enqueue(&mut self, _: Pick, _: Placement, _: &mut App) -> Result<(), PlayerError> {
        Err(PlayerError::NotWired { what: honeyamp_i18n::tr("app-the-queue").into() })
    }

    fn selection(&mut self, _: Vec<Pick>, _: Option<Placement>, _: &mut App) -> Result<(), PlayerError> {
        Err(PlayerError::NotWired { what: honeyamp_i18n::tr("app-the-queue").into() })
    }

    fn remove(&mut self, _: Pick, _: &mut App) -> Result<(), PlayerError> {
        Err(PlayerError::NotWired { what: honeyamp_i18n::tr("app-the-queue").into() })
    }

    fn album_details(&mut self, _: AlbumKey, _: &mut App) -> Option<AlbumDetails> {
        None
    }

    fn search(&mut self, _: &str, _: u32, _: &mut App) -> SearchResults {
        SearchResults { summary: honeyamp_i18n::tr("app-no-library").into(), ..SearchResults::default() }
    }
}

/// The app's player.
struct PlayerSlot(Box<dyn Player>);

impl Global for PlayerSlot {}

/// Makes `player` the app's player.
pub(crate) fn install(player: Box<dyn Player>, cx: &mut App) {
    cx.set_global(PlayerSlot(player));
}

/// Shared state at the time of a query. Serialization happens outside the UI thread.
pub struct Snapshot {
    pub(crate) listen: Option<(u64, std::time::Duration)>,
    pub(crate) state: Arc<honeyamp_core::player::PlayerState>,
    pub(crate) catalog: Arc<honeyamp_core::catalog::Catalog>,
    pub(crate) position: std::time::Duration,
}

/// Runs `f` with the app's player. The player must have been [installed](install).
pub(crate) fn with<R>(cx: &mut App, f: impl FnOnce(&mut dyn Player, &mut App) -> R) -> R {
    cx.update_global::<PlayerSlot, _>(|slot, cx| f(slot.0.as_mut(), cx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::command::{Change, Panel};

    #[test]
    fn only_player_commands_are_wrapped() {
        assert!(PlayerCommand::new(Command::PlayPause).is_ok());
        assert!(PlayerCommand::new(Command::Seek(Change::By(10_000))).is_ok());
        assert_eq!(PlayerCommand::new(Command::Quit), Err(Command::Quit));
        assert_eq!(PlayerCommand::new(Command::TogglePanel(Panel::Left)), Err(Command::TogglePanel(Panel::Left)));
    }
}
