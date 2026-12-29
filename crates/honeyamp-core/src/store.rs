//! The store of the user's own data: listening history, lyric offsets, the saved session,
//! the player's settings, the frame of the main window ([`WindowFrame`]) and the output
//! delay corrections of the output devices.
//!
//! Unlike the library cache this data cannot be rebuilt from anything, so the store never
//! deletes or recreates its database. A file it does not recognise, a schema newer than
//! this build knows, or a database that fails to open is reported as an error and left
//! untouched.
//!
//! The database is SQLite in WAL mode. Its schema is versioned with `PRAGMA user_version`
//! and upgraded by migrations, each applied in one transaction; `PRAGMA application_id`
//! marks the file as honeyamp's. Everything about tracks and albums is keyed by their
//! stable keys in text form, so the data survives moving and re-encoding files; output
//! devices are known by the name the system gives them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use honeyamp_library::{AlbumKey, KeyMoves, TrackKey};

use crate::browse::{GroupKey, UnitKey};
use crate::history::Play;
use crate::queue::{AlbumGroup, Cursor, QueueSnapshot, Shuffle, SnapshotEntry, Track};

mod history_sync;
mod merge;
mod playlists;
mod recordings;
mod setup;
pub use merge::MergeReport;
pub use playlists::{
    CoverLayer, MAX_PLAYLIST_COVER_BYTES, Playlist, PlaylistEntry, PlaylistError, PlaylistItem, PlaylistSummary,
    PlaylistTrack, Playlists, decode_playlist_cover,
};
pub(crate) use setup::DEFAULT_VISUAL;
pub use setup::SetupStatus;

/// Marks the database as honeyamp's user data (`hnyd` in ASCII).
const APPLICATION_ID: i32 = 0x686e_7964;

/// The schema migrations: entry `n` takes the schema from version `n` to `n + 1`.
const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE plays(
    id INTEGER PRIMARY KEY,
    track_key TEXT NOT NULL,
    album_key TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL,
    heard_ms INTEGER NOT NULL);
CREATE INDEX plays_by_track ON plays(track_key);
CREATE INDEX plays_by_album ON plays(album_key, started_at_ms);
CREATE INDEX plays_by_time ON plays(started_at_ms);
CREATE TABLE lyric_offsets(
    track_key TEXT PRIMARY KEY,
    offset_ms INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE session(
    id INTEGER PRIMARY KEY CHECK (id = 1),
    cursor_kind TEXT NOT NULL CHECK (cursor_kind IN ('at', 'gap')),
    cursor_position INTEGER NOT NULL,
    shuffle TEXT NOT NULL,
    position_ms INTEGER NOT NULL);
CREATE TABLE session_entries(
    list_index INTEGER PRIMARY KEY,
    play_position INTEGER NOT NULL,
    track_key TEXT NOT NULL,
    album_key TEXT NOT NULL,
    path TEXT NOT NULL,
    group_id INTEGER,
    group_size INTEGER);
",
    "
CREATE TABLE settings(
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL) WITHOUT ROWID;
",
    "
CREATE TABLE search_picks(
    query TEXT NOT NULL,
    target TEXT NOT NULL,
    weight REAL NOT NULL,
    picked_at_ms INTEGER NOT NULL,
    PRIMARY KEY (query, target)) WITHOUT ROWID;
",
    "
ALTER TABLE lyric_offsets ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE settings ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0;
DROP INDEX plays_by_track;
CREATE INDEX plays_by_track ON plays(track_key, started_at_ms);
CREATE TABLE key_moves(
    kind TEXT NOT NULL,
    old_key TEXT NOT NULL,
    new_key TEXT NOT NULL,
    PRIMARY KEY (kind, old_key)) WITHOUT ROWID;
",
    history_sync::MIGRATION,
    playlists::MIGRATION,
    "ALTER TABLE session_entries ADD COLUMN remote_json TEXT;
     ALTER TABLE playlist_entries ADD COLUMN remote_json TEXT;",
    "ALTER TABLE session_entries ADD COLUMN playlist_id INTEGER;
     ALTER TABLE session_entries ADD COLUMN playlist_name TEXT;",
    "ALTER TABLE session_entries ADD COLUMN source_playlist_id INTEGER;
     ALTER TABLE session_entries ADD COLUMN source_entry_id INTEGER;",
    playlists::COVER_MIGRATION,
    playlists::LIBRARY_MIGRATION,
    "
ALTER TABLE session RENAME TO old_session;
ALTER TABLE session_entries RENAME TO old_session_entries;
CREATE TABLE session(
    library TEXT PRIMARY KEY,
    active INTEGER NOT NULL,
    cursor_kind TEXT NOT NULL CHECK (cursor_kind IN ('at', 'gap')),
    cursor_position INTEGER NOT NULL,
    shuffle TEXT NOT NULL,
    position_ms INTEGER NOT NULL) WITHOUT ROWID;
CREATE UNIQUE INDEX active_session ON session(active) WHERE active = 1;
CREATE TABLE session_entries(
    library TEXT NOT NULL,
    list_index INTEGER NOT NULL,
    play_position INTEGER NOT NULL,
    track_key TEXT NOT NULL,
    album_key TEXT NOT NULL,
    path TEXT NOT NULL,
    group_id INTEGER,
    group_size INTEGER,
    remote_json TEXT,
    playlist_id INTEGER,
    playlist_name TEXT,
    source_playlist_id INTEGER,
    source_entry_id INTEGER,
    PRIMARY KEY (library, list_index)) WITHOUT ROWID;
INSERT INTO session SELECT '', 1, cursor_kind, cursor_position, shuffle, position_ms FROM old_session;
INSERT INTO session_entries SELECT '', * FROM old_session_entries;
DROP TABLE old_session_entries;
DROP TABLE old_session;",
    playlists::RULE_MIGRATION,
    // Older builds saved service picks on this computer under a provider ID.
    // Keep those lists reachable from Local when the service picker goes online.
    "UPDATE playlists SET library = NULL WHERE library IS NOT NULL;",
];

/// The settings key of the output delay correction of a device: the prefix and the device's
/// name. Kept among the settings rather than in a table of its own, so that the schema, and
/// with it the builds that can open the store, stays the same.
const OUTPUT_DELAY_CORRECTION_PREFIX: &str = "output_delay_correction:";

/// Per-track source preferences are sparse and specific to the local library.
pub(crate) fn lyrics_source_setting(track: &str) -> String {
    format!("lyrics_source:{track}")
}

/// How long [`UserStore::open`] keeps trying while another connection holds the database.
const OPEN_PATIENCE: Duration = Duration::from_secs(10);

/// The schema version this build writes and reads.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// What can go wrong with the user data store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The folder of the database cannot be created.
    #[error("cannot create the folder {path}: {source}")]
    CreateDir {
        /// The folder.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The file is not honeyamp's user data: another program's database, or not a database
    /// at all. It is left untouched.
    #[error("{path} is not a honeyamp user data file; it was left untouched")]
    ForeignDatabase {
        /// The file.
        path: PathBuf,
    },
    /// The database was written by a newer honeyamp. It is left untouched.
    #[error("{path} has schema version {found}, newer than the supported {supported}; it was left untouched")]
    NewerSchema {
        /// The file.
        path: PathBuf,
        /// The version found in the file.
        found: i64,
        /// The newest version this build knows.
        supported: i64,
    },
    /// SQLite failed.
    #[error("user data database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A track path that is not valid Unicode cannot be stored.
    #[error("the path {0:?} is not valid Unicode")]
    PathNotUnicode(PathBuf),
    /// A source filename could not be resolved.
    #[error("cannot resolve the path {path}: {source}")]
    ResolvePath {
        /// The given path.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The player cannot write to its user data file.
    #[error("the player has no writable user data file")]
    NoWritableStore,
    /// A time or duration outside the range the store can hold.
    #[error("a time or duration is out of range")]
    TimeOutOfRange,
    /// The saved session does not describe a queue; it is kept until replaced or cleared.
    #[error("the saved session is inconsistent: {0}")]
    CorruptSession(&'static str),
    /// The thread that writes the store cannot be started.
    #[error("cannot start writing {path}: {source}")]
    Writer {
        /// The store.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}

impl StoreError {
    /// Whether another connection held the database for too long: the operation may work
    /// when tried again.
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            StoreError::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
                if matches!(failure.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        )
    }
}

/// The setting that holds the frame of the main window.
pub(crate) const WINDOW_FRAME_SETTING: &str = "ui.window_frame";

/// Where the main window was and how large, saved so that it opens there again.
///
/// Positions and sizes are in the logical pixels (points) of the platform's screen
/// coordinates, as the interface reads them; which corner `x` and `y` name is the
/// interface's to keep consistent. The store only keeps the values it is given.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowFrame {
    /// The left edge.
    pub x: f32,
    /// The top (or bottom) edge, as the platform counts.
    pub y: f32,
    /// The width of the window, larger than zero.
    pub width: f32,
    /// The height of the window, larger than zero.
    pub height: f32,
    /// The display the window was on, as the interface names displays (a stable
    /// identifier where the platform has one, else the display's name); `None` when
    /// unknown. A window whose display is gone opens on the main one.
    pub display: Option<String>,
    /// Whether the window was maximized (zoomed); the frame is then the one to go back to.
    pub maximized: bool,
    /// Whether the window was in full screen; the frame is then the one to go back to.
    pub fullscreen: bool,
}

/// Why a stored [`WindowFrame`] cannot be read.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WindowFrameError {
    /// A value is missing.
    #[error("the window frame has no {0}")]
    Missing(&'static str),
    /// A value is not a number or flag, or out of range.
    #[error("the window frame has an invalid {field}: {value:?}")]
    Invalid {
        /// Which value.
        field: &'static str,
        /// The value as stored.
        value: String,
    },
}

impl WindowFrame {
    /// The frame in its stored form: `x y width height maximized fullscreen display`,
    /// flags as `0` or `1`, the display last (it may hold spaces) and left out when
    /// unknown. [`str::parse`] reads it back.
    ///
    /// ```
    /// use honeyamp_core::store::WindowFrame;
    ///
    /// let frame = WindowFrame {
    ///     x: -1280.0,
    ///     y: 25.5,
    ///     width: 1200.0,
    ///     height: 800.0,
    ///     display: Some("Studio Display".into()),
    ///     maximized: false,
    ///     fullscreen: true,
    /// };
    /// assert_eq!(frame.to_setting(), "-1280 25.5 1200 800 0 1 Studio Display");
    /// assert_eq!(frame.to_setting().parse(), Ok(frame));
    /// ```
    pub fn to_setting(&self) -> String {
        let flag = |on: bool| if on { '1' } else { '0' };
        let mut text = format!(
            "{} {} {} {} {} {}",
            self.x,
            self.y,
            self.width,
            self.height,
            flag(self.maximized),
            flag(self.fullscreen)
        );
        if let Some(display) = &self.display {
            text.push(' ');
            text.push_str(display);
        }
        text
    }
}

impl std::str::FromStr for WindowFrame {
    type Err = WindowFrameError;

    /// Reads the form [`WindowFrame::to_setting`] writes.
    fn from_str(text: &str) -> Result<WindowFrame, WindowFrameError> {
        let mut parts = text.splitn(7, ' ');
        let mut next =
            |field: &'static str| parts.next().filter(|part| !part.is_empty()).ok_or(WindowFrameError::Missing(field));
        let invalid = |field: &'static str, value: &str| WindowFrameError::Invalid { field, value: value.to_string() };
        let mut number = |field: &'static str, positive: bool| {
            let value = next(field)?;
            value
                .parse::<f32>()
                .ok()
                .filter(|number| number.is_finite() && (!positive || *number > 0.0))
                .ok_or_else(|| invalid(field, value))
        };
        let (x, y) = (number("x", false)?, number("y", false)?);
        let (width, height) = (number("width", true)?, number("height", true)?);
        let mut flag = |field: &'static str| match next(field)? {
            "0" => Ok(false),
            "1" => Ok(true),
            other => Err(invalid(field, other)),
        };
        let (maximized, fullscreen) = (flag("maximized")?, flag("fullscreen")?);
        let display = parts.next().filter(|display| !display.is_empty()).map(str::to_string);
        Ok(WindowFrame { x, y, width, height, display, maximized, fullscreen })
    }
}

/// A result the listener chose from search or the filter, for a query: what lifts it
/// within its tier the next time a similar query is typed.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchPick {
    /// The free text of the query as it was picked from, folded.
    pub query: String,
    /// What was picked, in the text form of [`crate::player::Target`] that the player
    /// writes (`album:<key>`, `track:<key>`, `artist:<key>`).
    pub target: String,
    /// How often it was picked, each pick counting 1 and fading by half every
    /// [`SearchPick::HALF_LIFE`], as of `picked_at`.
    pub weight: f64,
    /// When it was picked last.
    pub picked_at: SystemTime,
}

impl SearchPick {
    /// The time in which the weight of a pick halves.
    pub const HALF_LIFE: Duration = Duration::from_secs(21 * 24 * 60 * 60);
    /// Picks not renewed for this long are forgotten (a year, about 17 half-lives).
    pub const FORGET_AFTER_MS: i64 = 365 * 24 * 60 * 60 * 1000;

    /// The weight as of `now`: faded by the time since `picked_at`, never grown.
    pub fn weight_at(&self, now: SystemTime) -> f64 {
        let elapsed = now.duration_since(self.picked_at).unwrap_or_default();
        self.weight * 0.5f64.powf(elapsed.as_secs_f64() / SearchPick::HALF_LIFE.as_secs_f64())
    }
}

/// The setting that holds the browse state.
pub(crate) const BROWSE_STATE_SETTING: &str = "ui.browse_state";

/// The form version of a stored [`BrowseState`]; a value of another version counts as
/// none.
const BROWSE_STATE_VERSION: u32 = 1;

/// Where the listener was in the browse views: what the main window restores when it opens
/// again, after being closed or at the next start. The player starts in its view.
#[derive(Clone, Debug, PartialEq)]
pub struct BrowseState {
    /// The name of the view.
    pub view: String,
    /// The unit under the keyboard cursor.
    pub selected: Option<UnitKey>,
    /// The album open in the grid.
    pub open_album: Option<AlbumKey>,
    /// The group open in the grid.
    pub open_group: Option<GroupKey>,
    /// The track under the cursor in the open album.
    pub track_cursor: Option<TrackKey>,
    /// How far the grid was scrolled, in the interface's own unit.
    pub scroll: f32,
    /// The area with the keyboard focus, by the name `focus` takes (`grid`, `queue`,
    /// `lyrics`, `left`, `right`).
    pub focus: String,
}

/// A [`BrowseState`] in the form it is stored in.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredBrowse {
    version: u32,
    view: String,
    selected: Option<String>,
    open_album: Option<String>,
    open_group: Option<String>,
    track_cursor: Option<String>,
    scroll: f32,
    focus: String,
}

/// A group key as text: `artist:<key>`, `year:1997`, `decade:1990`, `genre:<name>`, `all`,
/// `unknown`.
fn group_text(key: &GroupKey) -> String {
    match key {
        GroupKey::All => "all".to_string(),
        GroupKey::Unknown => "unknown".to_string(),
        GroupKey::Artist(artist) => format!("artist:{artist}"),
        GroupKey::Year(year) => format!("year:{year}"),
        GroupKey::Decade(decade) => format!("decade:{decade}"),
        GroupKey::Genre(genre) => format!("genre:{genre}"),
    }
}

fn group_from_text(text: &str) -> Option<GroupKey> {
    Some(match text.split_once(':') {
        None if text == "all" => GroupKey::All,
        None if text == "unknown" => GroupKey::Unknown,
        Some(("artist", key)) => GroupKey::Artist(key.parse().ok()?),
        Some(("year", year)) => GroupKey::Year(year.parse().ok()?),
        Some(("decade", decade)) => GroupKey::Decade(decade.parse().ok()?),
        Some(("genre", genre)) => GroupKey::Genre(genre.to_string()),
        _ => return None,
    })
}

fn unit_text(key: &UnitKey) -> String {
    match key {
        UnitKey::Album(album) => format!("album:{album}"),
        UnitKey::Group(group) => format!("group:{}", group_text(group)),
    }
}

fn unit_from_text(text: &str) -> Option<UnitKey> {
    match text.split_once(':')? {
        ("album", key) => Some(UnitKey::Album(key.parse().ok()?)),
        ("group", group) => group_from_text(group).map(UnitKey::Group),
        _ => None,
    }
}

impl BrowseState {
    /// The state in its stored form, a small TOML document with a version.
    pub fn to_setting(&self) -> String {
        let stored = StoredBrowse {
            version: BROWSE_STATE_VERSION,
            view: self.view.clone(),
            selected: self.selected.as_ref().map(unit_text),
            open_album: self.open_album.map(|key| key.to_string()),
            open_group: self.open_group.as_ref().map(group_text),
            track_cursor: self.track_cursor.map(|key| key.to_string()),
            scroll: if self.scroll.is_finite() { self.scroll } else { 0.0 },
            focus: self.focus.clone(),
        };
        toml::to_string(&stored).unwrap_or_default()
    }

    /// Reads the form [`BrowseState::to_setting`] writes; `None` for anything else, a value
    /// of another version included. A key that no longer reads is left out.
    pub fn from_setting(text: &str) -> Option<BrowseState> {
        let stored: StoredBrowse = toml::from_str(text).ok()?;
        if stored.version != BROWSE_STATE_VERSION {
            return None;
        }
        Some(BrowseState {
            view: stored.view,
            selected: stored.selected.as_deref().and_then(unit_from_text),
            open_album: stored.open_album.and_then(|key| key.parse().ok()),
            open_group: stored.open_group.as_deref().and_then(group_from_text),
            track_cursor: stored.track_cursor.and_then(|key| key.parse().ok()),
            scroll: if stored.scroll.is_finite() { stored.scroll } else { 0.0 },
            focus: stored.focus,
        })
    }
}

/// The state saved on quit and restored on start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The queue.
    pub queue: QueueSnapshot,
    /// The playback position in the current track.
    pub position: Duration,
}

// Only the first restore of a pre-0.5 queue may use a path to split a key.
// Later a different recording could have replaced the file at that path.
const LEGACY_QUEUE: &str = "library.legacy_queue.v1";

pub(crate) struct StoredSession {
    pub library: String,
    pub session: Session,
    pub legacy: bool,
}

/// The user data store. See the [module documentation](self).
#[derive(Debug)]
pub struct UserStore {
    conn: Connection,
    /// Queue rows committed by this connection and SQLite's data_version at that time.
    saved_queue: Option<(Arc<QueueSnapshot>, i64)>,
}

impl UserStore {
    /// Opens the store at `path`, creating it and its folder when missing and upgrading an
    /// older schema.
    ///
    /// Only creating or upgrading the schema takes the write lock; opening a current store
    /// only reads. While another connection holds the database, opening keeps trying for a
    /// while and then fails with an error for which [`StoreError::is_busy`] holds.
    pub fn open(path: impl AsRef<Path>) -> Result<UserStore, StoreError> {
        Self::open_with_patience(path.as_ref(), OPEN_PATIENCE)
    }

    /// Like [`open`](UserStore::open), giving up on a busy database after `patience`.
    pub fn open_with_patience(path: &Path, patience: Duration) -> Result<UserStore, StoreError> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|source| StoreError::CreateDir { path: dir.to_path_buf(), source })?;
        }
        let deadline = std::time::Instant::now() + patience;
        let mut pause = Duration::from_millis(5);
        loop {
            match Self::open_once(path, patience) {
                // SQLite answers some lock conflicts at once instead of waiting (when waiting
                // could deadlock): try again until the patience runs out.
                Err(error) if error.is_busy() && std::time::Instant::now() < deadline => {
                    std::thread::sleep(pause);
                    pause = (pause * 2).min(Duration::from_millis(200));
                }
                result => return result,
            }
        }
    }

    fn open_once(path: &Path, patience: Duration) -> Result<UserStore, StoreError> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(patience.min(Duration::from_secs(5)))?;
        let foreign_if_not_sqlite = |error: StoreError| match error {
            // Reading the header fails for files that are not SQLite databases at all.
            StoreError::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
                if failure.code == rusqlite::ErrorCode::NotADatabase =>
            {
                StoreError::ForeignDatabase { path: path.to_path_buf() }
            }
            other => other,
        };
        let identity = read_identity(&mut conn).map_err(foreign_if_not_sqlite)?;
        identity.check(path)?;
        if identity.version < SCHEMA_VERSION {
            migrate(&mut conn, path)?;
        }
        let mode: String = conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(UserStore { conn, saved_queue: None })
    }

    /// A setting stored with [`set_setting`](UserStore::set_setting), if any.
    pub fn setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0)).optional()?)
    }

    pub(crate) fn lyrics_sources(&self) -> Result<HashMap<TrackKey, String>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT key, value FROM settings WHERE key GLOB 'lyrics_source:*'")?;
        let mut rows = stmt.query([])?;
        let mut sources = HashMap::new();
        while let Some(row) = rows.next()? {
            let setting: String = row.get(0)?;
            if let Some(track) = setting.strip_prefix("lyrics_source:").and_then(|key| key.parse().ok()) {
                sources.insert(track, row.get(1)?);
            }
        }
        Ok(sources)
    }

    /// The frame of the main window saved last with
    /// [`set_window_frame`](UserStore::set_window_frame) or
    /// [`Request::SaveWindowFrame`](crate::player::Request::SaveWindowFrame), to restore
    /// it at start. `None` when none was saved, or when the stored value cannot be read
    /// (written by another version): the window then opens where the platform puts it.
    pub fn window_frame(&self) -> Result<Option<WindowFrame>, StoreError> {
        Ok(self.setting(WINDOW_FRAME_SETTING)?.and_then(|text| text.parse().ok()))
    }

    /// Stores the frame of the main window, replacing the one stored before.
    pub fn set_window_frame(&self, frame: &WindowFrame) -> Result<(), StoreError> {
        self.set_setting(WINDOW_FRAME_SETTING, &frame.to_setting())
    }

    /// Where the listener was in the browse views, saved last with
    /// [`set_browse_state`](UserStore::set_browse_state) or
    /// [`Request::SaveBrowseState`](crate::player::Request::SaveBrowseState). `None` when
    /// nothing was saved or the stored value cannot be read (another version wrote it).
    pub fn browse_state(&self) -> Result<Option<BrowseState>, StoreError> {
        Ok(self.setting(BROWSE_STATE_SETTING)?.and_then(|text| BrowseState::from_setting(&text)))
    }

    /// Stores where the listener is in the browse views, replacing what was stored.
    pub fn set_browse_state(&self, state: &BrowseState) -> Result<(), StoreError> {
        self.set_setting(BROWSE_STATE_SETTING, &state.to_setting())
    }

    /// Every pick from search results, in no particular order.
    pub fn search_picks(&self) -> Result<Vec<SearchPick>, StoreError> {
        let mut statement = self.conn.prepare("SELECT query, target, weight, picked_at_ms FROM search_picks")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, f64>(2)?, row.get::<_, i64>(3)?))
        })?;
        let mut picks = Vec::new();
        for row in rows {
            let (query, target, weight, at) = row?;
            picks.push(SearchPick { query, target, weight, picked_at: millis_to_time(at)? });
        }
        Ok(picks)
    }

    /// Stores a pick from search results, replacing the one for the same query and target,
    /// and forgets the picks not renewed for [`SearchPick::FORGET_AFTER_MS`].
    pub fn save_search_pick(&self, pick: &SearchPick) -> Result<(), StoreError> {
        let at = time_to_millis(pick.picked_at)?;
        self.conn.execute(
            "INSERT INTO search_picks(query, target, weight, picked_at_ms) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(query, target) DO UPDATE SET weight = excluded.weight, picked_at_ms = excluded.picked_at_ms",
            params![pick.query, pick.target, pick.weight, at],
        )?;
        let faded = at.saturating_sub(SearchPick::FORGET_AFTER_MS);
        self.conn.execute("DELETE FROM search_picks WHERE picked_at_ms < ?1", [faded])?;
        Ok(())
    }

    /// Stores a setting of the player, such as the volume.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms",
            params![key, value, time_to_millis(SystemTime::now())?],
        )?;
        Ok(())
    }

    /// Adds a play to the history.
    pub fn record_play(&self, play: &Play) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO plays(track_key, album_key, started_at_ms, heard_ms) VALUES (?1, ?2, ?3, ?4)",
            params![play.track_key, play.album_key, time_to_millis(play.started_at)?, duration_to_millis(play.heard)?],
        )?;
        Ok(())
    }

    /// How many times a track was played.
    pub fn track_play_count(&self, track_key: &str) -> Result<u64, StoreError> {
        self.count("SELECT COUNT(*) FROM plays WHERE track_key = ?1", track_key)
    }

    /// How many plays the tracks of an album have, together.
    pub fn album_play_count(&self, album_key: &str) -> Result<u64, StoreError> {
        self.count("SELECT COUNT(*) FROM plays WHERE album_key = ?1", album_key)
    }

    fn count(&self, sql: &str, key: &str) -> Result<u64, StoreError> {
        let count: i64 = self.conn.query_row(sql, [key], |row| row.get(0))?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// The play count of every track ever played, by track key.
    pub fn track_play_counts(&self) -> Result<HashMap<String, u64>, StoreError> {
        self.counts("SELECT track_key, COUNT(*) FROM plays GROUP BY track_key")
    }

    /// The play count of every album ever played (the plays of its tracks together), by
    /// album key.
    pub fn album_play_counts(&self) -> Result<HashMap<String, u64>, StoreError> {
        self.counts("SELECT album_key, COUNT(*) FROM plays GROUP BY album_key")
    }

    fn counts(&self, sql: &str) -> Result<HashMap<String, u64>, StoreError> {
        let mut statement = self.conn.prepare(sql)?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        let mut counts = HashMap::new();
        for row in rows {
            let (key, count) = row?;
            counts.insert(key, u64::try_from(count).unwrap_or(0));
        }
        Ok(counts)
    }

    /// Albums that should stay out of :dig, even if they are the only match.
    pub fn hidden_dig_albums(&self, now: SystemTime) -> Result<HashSet<AlbumKey>, StoreError> {
        let mut query = self
            .conn
            .prepare("SELECT key FROM settings WHERE key GLOB 'dig_hidden:*' AND CAST(value AS INTEGER) > ?1")?;
        let mut hidden = HashSet::new();
        let mut rows = query.query([time_to_millis(now)?])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            if let Some(album) = key.strip_prefix("dig_hidden:").and_then(|id| id.parse().ok()) {
                hidden.insert(album);
            }
        }
        Ok(hidden)
    }

    /// Hide or restore an album without adding a play to the listener's history.
    pub fn set_dig_hidden(&mut self, album: AlbumKey, hide: bool, now: SystemTime) -> Result<(), StoreError> {
        let now = time_to_millis(now)?;
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM settings WHERE key GLOB 'dig_hidden:*' AND CAST(value AS INTEGER) <= ?1", [now])?;
        let album = album.to_string();
        let current: Option<String> = tx
            .query_row("SELECT new_key FROM key_moves WHERE kind = 'album' AND old_key = ?1", [&album], |row| {
                row.get(0)
            })
            .optional()?;
        let key = format!("dig_hidden:{}", current.as_ref().unwrap_or(&album));
        if hide {
            let until = now.checked_add(30 * 86_400_000).ok_or(StoreError::TimeOutOfRange)?;
            tx.execute(
                "INSERT OR REPLACE INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3)",
                params![key, until.to_string(), now],
            )?;
        } else {
            tx.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// When each album was last played, by album key, for sorting by "last played".
    pub fn albums_last_played(&self) -> Result<HashMap<String, SystemTime>, StoreError> {
        let mut statement = self.conn.prepare("SELECT album_key, MAX(started_at_ms) FROM plays GROUP BY album_key")?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        let mut last = HashMap::new();
        for row in rows {
            let (key, millis) = row?;
            last.insert(key, millis_to_time(millis)?);
        }
        Ok(last)
    }

    /// The most recently played albums with the time each was last played, newest first.
    pub fn recently_played_albums(&self, limit: usize) -> Result<Vec<(String, SystemTime)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT album_key, MAX(started_at_ms) AS last FROM plays GROUP BY album_key ORDER BY last DESC LIMIT ?1",
        )?;
        let rows =
            statement.query_map([limit_param(limit)], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        let mut albums = Vec::new();
        for row in rows {
            let (key, millis) = row?;
            albums.push((key, millis_to_time(millis)?));
        }
        Ok(albums)
    }

    /// The most recent plays, newest first.
    pub fn recent_plays(&self, limit: usize) -> Result<Vec<Play>, StoreError> {
        Ok(self.plays_before(None, limit)?.into_iter().map(|(_, play)| play).collect())
    }

    /// Read plays strictly before a (start time in Unix milliseconds, row ID) cursor.
    /// The ID keeps plays with identical timestamps distinct across page boundaries.
    pub fn plays_before(&self, before: Option<(i64, i64)>, limit: usize) -> Result<Vec<(i64, Play)>, StoreError> {
        let (started_at, id) = before.unwrap_or((i64::MAX, i64::MAX));
        let mut statement = self.conn.prepare(
            "SELECT id, track_key, album_key, started_at_ms, heard_ms FROM plays
             WHERE (started_at_ms, id) < (?1, ?2)
             ORDER BY started_at_ms DESC, id DESC LIMIT ?3",
        )?;
        let mut rows = statement.query([started_at, id, limit_param(limit)])?;
        let mut plays = Vec::new();
        while let Some(row) = rows.next()? {
            let heard = u64::try_from(row.get::<_, i64>(4)?).map_err(|_| StoreError::TimeOutOfRange)?;
            let play = Play {
                track_key: row.get(1)?,
                album_key: row.get(2)?,
                started_at: millis_to_time(row.get(3)?)?,
                heard: Duration::from_millis(heard),
            };
            plays.push((row.get(0)?, play));
        }
        Ok(plays)
    }

    /// Return the count and latest start time in Unix milliseconds for each requested
    /// track, in request order. All lookups see the same history snapshot.
    pub fn track_history(&mut self, keys: &[String]) -> Result<Vec<(i64, Option<i64>)>, StoreError> {
        let tx = self.conn.transaction()?;
        let mut statement = tx.prepare("SELECT COUNT(*), MAX(started_at_ms) FROM plays WHERE track_key = ?1")?;
        let mut counts = Vec::with_capacity(keys.len());
        for key in keys {
            counts.push(statement.query_row([key], |row| Ok((row.get(0)?, row.get(1)?)))?);
        }
        drop(statement);
        tx.commit()?;
        Ok(counts)
    }

    /// The lyric offset of a track in milliseconds; positive shows lines later. 0 when none
    /// was set.
    pub fn lyric_offset(&self, track_key: &str) -> Result<i64, StoreError> {
        let offset = self
            .conn
            .query_row("SELECT offset_ms FROM lyric_offsets WHERE track_key = ?1", [track_key], |row| row.get(0))
            .optional()?;
        Ok(offset.unwrap_or(0))
    }

    /// Sets the lyric offset of a track in milliseconds. A reset to 0 is stored so
    /// merging an older copy cannot restore the previous offset.
    pub fn set_lyric_offset(&self, track_key: &str, offset_ms: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO lyric_offsets(track_key, offset_ms, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(track_key) DO UPDATE SET offset_ms = excluded.offset_ms, updated_at_ms = excluded.updated_at_ms",
            params![track_key, offset_ms, time_to_millis(SystemTime::now())?],
        )?;
        Ok(())
    }

    /// A tag edit can free a name for another recording. Redirect old imports
    /// only while the original key is absent from the local library.
    pub(crate) fn reclaim_keys(&mut self, catalog: &crate::catalog::Catalog) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        let mut active = Vec::new();
        {
            let mut query = tx.prepare("SELECT kind, old_key FROM key_moves")?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let kind: String = row.get(0)?;
                let key: String = row.get(1)?;
                let present = match kind.as_str() {
                    "track" => key.parse().ok().and_then(|k| catalog.playlist_track(k)).is_some(),
                    "album" => key.parse().ok().and_then(|k| catalog.album(k)).is_some(),
                    _ => false,
                };
                if present {
                    active.push([kind, key]);
                }
            }
        }
        if !active.is_empty() {
            let mut remove = tx.prepare("DELETE FROM key_moves WHERE kind = ?1 AND old_key = ?2")?;
            for keys in active {
                remove.execute(keys)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Moves everything kept under the old keys to the new ones, in one transaction: the
    /// plays, lyric offsets and sources, the saved session and the search picks. For a track that
    /// has a lyric offset under both keys, the one under the new key stays.
    pub fn move_keys(&mut self, moves: &KeyMoves) -> Result<(), StoreError> {
        self.saved_queue = None;
        let transaction = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        remember_key_moves(&transaction, "track", &moves.tracks)?;
        remember_key_moves(&transaction, "album", &moves.albums)?;
        // A 0.4.0 session can name two different masters under one key.
        // Only the queue records which file was used for each occurrence.
        for (path, (old, new)) in &moves.split_files {
            if let Some(path) = path.to_str() {
                transaction.execute(
                    "UPDATE session_entries SET track_key = ?3 WHERE path = ?1 AND track_key = ?2 AND remote_json IS NULL",
                    params![path, old.to_string(), new.to_string()],
                )?;
            }
        }
        for (old, new) in &moves.tracks {
            let (old, new) = (old.to_string(), new.to_string());
            playlists::move_track(&transaction, &old, &new)?;
            // Only legacy plays use the track and timestamp as their identity.
            transaction.execute(
                "DELETE FROM plays AS old WHERE track_key = ?1 AND old.event_id IS NULL AND EXISTS (
                     SELECT 1 FROM plays AS new WHERE new.track_key = ?2 AND new.event_id IS NULL
                       AND new.started_at_ms = old.started_at_ms
                 )",
                [&old, &new],
            )?;
            transaction.execute("UPDATE plays SET track_key = ?2 WHERE track_key = ?1", [&old, &new])?;
            transaction.execute(
                "INSERT OR IGNORE INTO lyric_offsets(track_key, offset_ms, updated_at_ms)
                 SELECT ?2, offset_ms, updated_at_ms FROM lyric_offsets WHERE track_key = ?1",
                [&old, &new],
            )?;
            transaction.execute("DELETE FROM lyric_offsets WHERE track_key = ?1", [&old])?;
            let old_source = lyrics_source_setting(&old);
            transaction.execute(
                "UPDATE OR IGNORE settings SET key = ?2 WHERE key = ?1",
                [&old_source, &lyrics_source_setting(&new)],
            )?;
            transaction.execute("DELETE FROM settings WHERE key = ?1", [&old_source])?;
            transaction.execute("UPDATE session_entries SET track_key = ?2 WHERE track_key = ?1", [&old, &new])?;
            move_pick_target(&transaction, &format!("track:{old}"), &format!("track:{new}"))?;
        }
        for (old, new) in &moves.albums {
            let (old, new) = (old.to_string(), new.to_string());
            transaction.execute("UPDATE plays SET album_key = ?2 WHERE album_key = ?1", [&old, &new])?;
            transaction.execute("UPDATE session_entries SET album_key = ?2 WHERE album_key = ?1", [&old, &new])?;
            let hidden = format!("dig_hidden:{old}");
            transaction.execute(
                "INSERT INTO settings(key, value, updated_at_ms)
                 SELECT ?2, value, updated_at_ms FROM settings WHERE key = ?1
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms
                 WHERE CAST(excluded.value AS INTEGER) > CAST(settings.value AS INTEGER)",
                [&hidden, &format!("dig_hidden:{new}")],
            )?;
            transaction.execute("DELETE FROM settings WHERE key = ?1", [&hidden])?;
            move_pick_target(&transaction, &format!("album:{old}"), &format!("album:{new}"))?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The correction of the output delay for the output device named `device`, in
    /// milliseconds: what the sound is later (positive) or earlier than the system reports
    /// for it. 0 when none was set.
    pub fn output_delay_correction(&self, device: &str) -> Result<i32, StoreError> {
        let key = format!("{OUTPUT_DELAY_CORRECTION_PREFIX}{device}");
        // A value another version wrote in a form this one does not read counts as none.
        Ok(self.setting(&key)?.and_then(|value| value.parse().ok()).unwrap_or(0))
    }

    /// Sets the correction of the output delay for the device named `device`, in
    /// milliseconds; 0 removes it.
    pub fn set_output_delay_correction(&self, device: &str, correction_ms: i32) -> Result<(), StoreError> {
        let key = format!("{OUTPUT_DELAY_CORRECTION_PREFIX}{device}");
        if correction_ms == 0 {
            self.conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
            Ok(())
        } else {
            self.set_setting(&key, &correction_ms.to_string())
        }
    }

    /// Saves the session, replacing the previous one in a single transaction.
    pub fn save_session(&mut self, session: &Session) -> Result<(), StoreError> {
        self.write_session("", &session.queue, session.queue.cursor, session.position, None)
    }

    pub(crate) fn save_playback(
        &mut self,
        library: &str,
        queue: &Arc<QueueSnapshot>,
        cursor: Cursor,
        position: Duration,
    ) -> Result<(), StoreError> {
        self.write_session(library, queue, cursor, position, Some(queue))
    }

    fn write_session(
        &mut self,
        library: &str,
        queue: &QueueSnapshot,
        cursor: Cursor,
        position: Duration,
        identity: Option<&Arc<QueueSnapshot>>,
    ) -> Result<(), StoreError> {
        let (kind, at) = match cursor {
            Cursor::At(at) => ("at", to_i64(at)?),
            Cursor::Gap(at) => ("gap", to_i64(at)?),
        };
        let millis = duration_to_millis(position)?;
        // Check for other writers under the write lock. Local changes to the
        // session invalidate saved_queue directly, including retagged keys.
        let transaction = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = transaction.pragma_query_value(None, "data_version", |row| row.get(0))?;
        let previous_queue = if let (Some((saved, previous)), Some(current)) = (&self.saved_queue, identity)
            && *previous == version
            && (Arc::ptr_eq(saved, current)
                || (saved.shuffle == queue.shuffle
                    && saved.entries.len() == queue.entries.len()
                    && saved.order == queue.order))
            && transaction.execute(
                "UPDATE session SET cursor_kind = ?1, cursor_position = ?2, position_ms = ?3
                 WHERE active = 1 AND library = ?4",
                params![kind, at, millis, library],
            )? == 1
        {
            if Arc::ptr_eq(saved, current) {
                transaction.commit()?;
                return Ok(());
            }
            Some(saved)
        } else {
            if library.is_empty() {
                transaction.execute("DELETE FROM settings WHERE key = ?1", [LEGACY_QUEUE])?;
            }
            transaction.execute("DELETE FROM session_entries WHERE library = ?1", [library])?;
            transaction.execute("UPDATE session SET active = 0 WHERE active = 1 AND library != ?1", [library])?;
            transaction.execute(
                "INSERT OR REPLACE INTO session(library, active, cursor_kind, cursor_position, shuffle, position_ms)
                 VALUES (?5, 1, ?1, ?2, ?3, ?4)",
                params![kind, at, queue.shuffle.name(), millis, library],
            )?;
            None
        };
        let mut play_positions = vec![None; queue.entries.len()];
        for (position, &index) in queue.order.iter().enumerate() {
            match play_positions.get_mut(index) {
                Some(slot @ None) => *slot = Some(position),
                _ => return Err(StoreError::CorruptSession("the play order is not a permutation")),
            }
        }
        {
            let mut insert = transaction.prepare(
                "INSERT OR REPLACE INTO session_entries(list_index, play_position, track_key, album_key, path, \
                 group_id, group_size, remote_json, playlist_id, playlist_name, source_playlist_id, source_entry_id, library) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for (index, (entry, position)) in queue.entries.iter().zip(&play_positions).enumerate() {
                // List index identifies the occurrence even if several rows share a track key.
                if let Some(saved) = previous_queue
                    && saved.entries[index].matches_row(&entry.track, entry.group, entry.playlist.as_ref())
                {
                    continue;
                }
                let position = position.ok_or(StoreError::CorruptSession("the play order misses a track"))?;
                let path =
                    entry.track.path.to_str().ok_or_else(|| StoreError::PathNotUnicode(entry.track.path.clone()))?;
                let (group_id, group_size) = match entry.group {
                    Some(group) => (Some(to_i64_u64(group.id)?), Some(to_i64(group.size)?)),
                    None => (None, None),
                };
                let origin = entry.playlist.as_ref().and_then(|p| p.origin);
                insert.execute(params![
                    to_i64(index)?,
                    to_i64(position)?,
                    entry.track.key,
                    entry.track.album_key,
                    path,
                    group_id,
                    group_size,
                    entry
                        .track
                        .remote
                        .as_deref()
                        .map(serde_json::to_string)
                        .transpose()
                        .map_err(|_| StoreError::CorruptSession("invalid source metadata"))?,
                    entry.playlist.as_ref().map(|p| to_i64_u64(p.id)).transpose()?,
                    entry.playlist.as_ref().map(|p| p.name.as_ref()),
                    origin.map(|(playlist, _)| playlist),
                    origin.map(|(_, entry)| entry),
                    library,
                ])?;
            }
        }
        transaction.commit()?;
        self.saved_queue = identity.map(|queue| (queue.clone(), version));
        Ok(())
    }

    /// Loads the saved session, if there is one. A session that does not describe a queue
    /// is an error and stays stored; [`clear_session`](UserStore::clear_session) removes
    /// it. Pass the queue to [`Queue::from_snapshot`](crate::queue::Queue::from_snapshot),
    /// which checks the rest.
    pub fn load_session(&mut self) -> Result<Option<Session>, StoreError> {
        Ok(self.load_session_for(None)?.map(|saved| saved.session))
    }

    /// None selects the last active library. The empty key denotes Local.
    pub(crate) fn load_session_for(&mut self, library: Option<&str>) -> Result<Option<StoredSession>, StoreError> {
        let transaction = self.conn.transaction()?;
        let header = transaction
            .query_row(
                "SELECT cursor_kind, cursor_position, shuffle, position_ms, library FROM session
                 WHERE library = ?1 OR (?1 IS NULL AND active = 1)",
                [library],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((cursor_kind, cursor_position, shuffle, position_ms, library)) = header else {
            return Ok(None);
        };
        let cursor_position =
            usize::try_from(cursor_position).map_err(|_| StoreError::CorruptSession("negative position"))?;
        let cursor = match cursor_kind.as_str() {
            "at" => Cursor::At(cursor_position),
            "gap" => Cursor::Gap(cursor_position),
            _ => return Err(StoreError::CorruptSession("unknown cursor kind")),
        };
        let shuffle = Shuffle::from_name(&shuffle).ok_or(StoreError::CorruptSession("unknown shuffle mode"))?;
        let position =
            u64::try_from(position_ms).map_err(|_| StoreError::CorruptSession("negative playback position"))?;

        let mut statement = transaction.prepare(
            "SELECT list_index, play_position, track_key, album_key, path, group_id, group_size, remote_json, \
             playlist_id, playlist_name, source_playlist_id, source_entry_id \
             FROM session_entries WHERE library = ?1 ORDER BY list_index",
        )?;
        let rows = statement.query_map([&library], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                Track {
                    remote: None,
                    key: row.get(2)?,
                    album_key: row.get(3)?,
                    path: PathBuf::from(row.get::<_, String>(4)?),
                },
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<i64>>(10)?,
                row.get::<_, Option<i64>>(11)?,
            ))
        })?;
        let mut entries = Vec::new();
        let mut play_positions = Vec::new();
        for (expected, row) in rows.enumerate() {
            let (index, play_position, mut track, group_id, group_size, remote, playlist_id, name, source, entry) =
                row?;
            if let Some(json) = remote {
                let item: crate::net::playback::Remote =
                    serde_json::from_str(&json).map_err(|_| StoreError::CorruptSession("invalid source metadata"))?;
                if !track.path.as_os_str().is_empty()
                    || track.key != item.key().to_string()
                    || track.album_key != item.album_key().to_string()
                {
                    return Err(StoreError::CorruptSession("mismatched source identity"));
                }
                track.remote = Some(std::sync::Arc::new(item));
            }
            if usize::try_from(index).ok() != Some(expected) {
                return Err(StoreError::CorruptSession("the track list has gaps"));
            }
            let group = match (group_id, group_size) {
                (None, None) => None,
                (Some(id), Some(size)) => Some(AlbumGroup {
                    id: u64::try_from(id).map_err(|_| StoreError::CorruptSession("negative album group"))?,
                    size: usize::try_from(size).map_err(|_| StoreError::CorruptSession("negative album size"))?,
                }),
                _ => return Err(StoreError::CorruptSession("half an album group")),
            };
            let origin = match (source, entry) {
                (None, None) => None,
                (Some(id), Some(entry)) => Some((id, entry)),
                _ => return Err(StoreError::CorruptSession("incomplete playlist origin")),
            };
            let playlist = match (playlist_id, name) {
                (None, None) if origin.is_none() => None,
                (Some(id), Some(name)) if group.is_none() => Some(crate::queue::PlaylistGroup {
                    id: u64::try_from(id).map_err(|_| StoreError::CorruptSession("negative playlist group"))?,
                    name: name.into(),
                    origin,
                }),
                _ => return Err(StoreError::CorruptSession("invalid playlist group")),
            };
            entries.push(SnapshotEntry { track, group, playlist });
            play_positions.push(play_position);
        }
        let mut order = vec![None; entries.len()];
        for (index, position) in play_positions.into_iter().enumerate() {
            let slot = usize::try_from(position).ok().and_then(|position| order.get_mut(position));
            match slot {
                Some(slot @ None) => *slot = Some(index),
                _ => return Err(StoreError::CorruptSession("the play order is not a permutation")),
            }
        }
        let order = order.into_iter().collect::<Option<Vec<usize>>>();
        let order = order.ok_or(StoreError::CorruptSession("the play order is not a permutation"))?;
        let session = Session {
            queue: QueueSnapshot { entries, order, cursor, shuffle },
            position: Duration::from_millis(position),
        };
        let legacy = library.is_empty()
            && transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1)",
                [LEGACY_QUEUE],
                |row| row.get::<_, bool>(0),
            )?;
        Ok(Some(StoredSession { library, session, legacy }))
    }

    /// Removes all saved playback sessions.
    pub fn clear_session(&mut self) -> Result<(), StoreError> {
        self.saved_queue = None;
        let transaction = self.conn.transaction()?;
        transaction.execute("DELETE FROM session_entries", [])?;
        transaction.execute("DELETE FROM session", [])?;
        transaction.execute("DELETE FROM settings WHERE key = ?1", [LEGACY_QUEUE])?;
        transaction.commit()?;
        Ok(())
    }
}

/// Imports and late playlist writes look up an old key only once. Redirect
/// earlier names in the same transaction, including when a rename is undone.
fn remember_key_moves<K: ToString>(conn: &Connection, kind: &str, moves: &[(K, K)]) -> Result<(), StoreError> {
    if moves.is_empty() {
        return Ok(());
    }
    let mut redirect: HashMap<_, _> = moves.iter().map(|(old, new)| (old.to_string(), new.to_string())).collect();
    let mut remove = conn.prepare("DELETE FROM key_moves WHERE kind = ?1 AND old_key = ?2")?;
    for new in redirect.values() {
        remove.execute([kind, new])?;
    }
    // Scan the existing rows once per batch, even when retagging a whole library.
    let mut aliases = conn.prepare("SELECT old_key, new_key FROM key_moves WHERE kind = ?1")?;
    let mut rows = aliases.query([kind])?;
    while let Some(row) = rows.next()? {
        if let Some(new) = redirect.get(&row.get::<_, String>(1)?) {
            let new = new.clone();
            redirect.entry(row.get(0)?).or_insert(new);
        }
    }
    let mut insert = conn.prepare("INSERT OR REPLACE INTO key_moves(kind, old_key, new_key) VALUES (?1, ?2, ?3)")?;
    for (old, new) in redirect {
        insert.execute([kind, &old, &new])?;
    }
    Ok(())
}

/// What the header and the schema say about a database file.
struct Identity {
    application_id: i32,
    version: i64,
    objects: i64,
}

impl Identity {
    /// Refuses files that are not honeyamp's user data and schemas newer than this build.
    fn check(&self, path: &Path) -> Result<(), StoreError> {
        let foreign = || StoreError::ForeignDatabase { path: path.to_path_buf() };
        if self.application_id == 0 {
            // A new, empty file is fine; anything else without the mark belongs to someone else.
            return if self.version == 0 && self.objects == 0 { Ok(()) } else { Err(foreign()) };
        }
        if self.application_id != APPLICATION_ID {
            return Err(foreign());
        }
        if self.version > SCHEMA_VERSION {
            return Err(StoreError::NewerSchema {
                path: path.to_path_buf(),
                found: self.version,
                supported: SCHEMA_VERSION,
            });
        }
        Ok(())
    }
}

/// Reads the identity of the database as one consistent snapshot: inside a transaction, so
/// that another process committing a migration in between cannot make a new file look like
/// somebody else's.
fn read_identity(conn: &mut Connection) -> Result<Identity, StoreError> {
    let transaction = conn.transaction()?;
    let identity = identity_in(&transaction)?;
    transaction.commit()?;
    Ok(identity)
}

fn identity_in(conn: &Connection) -> Result<Identity, StoreError> {
    // The count comes first: it starts the read transaction that the header reads share.
    let objects: i64 = conn.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| row.get(0))?;
    let application_id: i32 = conn.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(Identity { application_id, version, objects })
}

/// Applies the migrations the database lacks, all in one write transaction. The identity
/// is checked again inside it, so two processes opening a new file at once neither both
/// migrate it nor take each other's work for a foreign database.
/// Moves the search picks of one target to another; a query that picked both keeps the
/// weight of the new one.
fn move_pick_target(transaction: &rusqlite::Transaction<'_>, old: &str, new: &str) -> Result<(), StoreError> {
    transaction.execute("UPDATE OR IGNORE search_picks SET target = ?2 WHERE target = ?1", [old, new])?;
    transaction.execute("DELETE FROM search_picks WHERE target = ?1", [old])?;
    Ok(())
}

fn migrate(conn: &mut Connection, path: &Path) -> Result<(), StoreError> {
    let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let identity = identity_in(&transaction)?;
    identity.check(path)?;
    let mut version = identity.version;
    while version < SCHEMA_VERSION {
        let step = usize::try_from(version).ok().and_then(|v| MIGRATIONS.get(v));
        let step = step.ok_or_else(|| StoreError::ForeignDatabase { path: path.to_path_buf() })?;
        transaction.execute_batch(step)?;
        version += 1;
    }
    if identity.application_id == 0 {
        setup::mark_new(&transaction)?;
    } else if identity.version <= 5 {
        // 0.4.0 and earlier stored one key for identically tagged FLAC masters.
        // The user can restore that database independently of the library cache.
        transaction.execute(
            "INSERT OR IGNORE INTO settings (key, value) SELECT ?1, '1' WHERE EXISTS (SELECT 1 FROM session_entries)",
            [LEGACY_QUEUE],
        )?;
    }
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.pragma_update(None, "user_version", version)?;
    transaction.commit()?;
    Ok(())
}

fn to_i64(value: usize) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::CorruptSession("a number is too large to store"))
}

fn to_i64_u64(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::CorruptSession("a number is too large to store"))
}

fn limit_param(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn time_to_millis(time: SystemTime) -> Result<i64, StoreError> {
    let since_epoch = time.duration_since(UNIX_EPOCH).map_err(|_| StoreError::TimeOutOfRange)?;
    duration_to_millis(since_epoch)
}

fn duration_to_millis(duration: Duration) -> Result<i64, StoreError> {
    i64::try_from(duration.as_millis()).map_err(|_| StoreError::TimeOutOfRange)
}

fn millis_to_time(millis: i64) -> Result<SystemTime, StoreError> {
    let millis = u64::try_from(millis).map_err(|_| StoreError::TimeOutOfRange)?;
    UNIX_EPOCH.checked_add(Duration::from_millis(millis)).ok_or(StoreError::TimeOutOfRange)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID_A: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    const ID_B: &str = "1f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    fn temp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("nested").join("user-data.sqlite");
        (dir, path)
    }

    fn at(millis: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(millis)
    }

    fn play(track: &str, album: &str, started: u64) -> Play {
        Play {
            track_key: track.into(),
            album_key: album.into(),
            started_at: at(started),
            heard: Duration::from_millis(123_456),
        }
    }

    fn session() -> Session {
        let track = |key: &str, album: &str| Track {
            remote: None,
            key: key.into(),
            album_key: album.into(),
            path: PathBuf::from(format!("/music/Артист/{key}.opus")),
        };
        Session {
            queue: QueueSnapshot {
                entries: vec![
                    SnapshotEntry {
                        track: track("h:01", "mb:a"),
                        group: Some(AlbumGroup { id: 4, size: 2 }),
                        playlist: None,
                    },
                    SnapshotEntry {
                        track: track("h:02", "mb:a"),
                        group: Some(AlbumGroup { id: 4, size: 2 }),
                        playlist: None,
                    },
                    SnapshotEntry {
                        track: track("h:03", "mb:b"),
                        group: None,
                        playlist: Some(crate::queue::PlaylistGroup { id: 5, name: "Mix".into(), origin: None }),
                    },
                ],
                order: vec![0, 2, 1],
                cursor: Cursor::At(1),
                shuffle: Shuffle::Tracks,
            },
            position: Duration::from_millis(61_250),
        }
    }

    #[test]
    fn creates_a_new_store_in_wal_mode() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        let mode: String = store.conn.pragma_query_value(None, "journal_mode", |row| row.get(0)).expect("mode");
        assert_eq!(mode, "wal");
        let version: i64 = store.conn.pragma_query_value(None, "user_version", |row| row.get(0)).expect("version");
        assert_eq!(version, SCHEMA_VERSION);
        drop(store);
        assert!(path.exists());
        UserStore::open(&path).expect("reopens");
    }

    #[test]
    fn history_round_trip_and_queries() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        store.record_play(&play("t1", "a", 1_000)).expect("recorded");
        store.record_play(&play("t2", "a", 2_000)).expect("recorded");
        store.record_play(&play("t1", "a", 3_000)).expect("recorded");
        store.record_play(&play("t9", "b", 2_500)).expect("recorded");
        drop(store);

        let store = UserStore::open(&path).expect("reopens");
        assert_eq!(store.track_play_count("t1").expect("count"), 2);
        assert_eq!(store.track_play_count("never").expect("count"), 0);
        assert_eq!(store.album_play_count("a").expect("count"), 3);
        let tracks = store.track_play_counts().expect("counts");
        assert_eq!((tracks["t1"], tracks["t2"], tracks["t9"], tracks.len()), (2, 1, 1, 3));
        let albums = store.album_play_counts().expect("counts");
        assert_eq!((albums["a"], albums["b"]), (3, 1));
        let last = store.albums_last_played().expect("last");
        assert_eq!((last["a"], last["b"]), (at(3_000), at(2_500)));
        assert_eq!(
            store.recently_played_albums(10).expect("recent"),
            vec![("a".to_string(), at(3_000)), ("b".to_string(), at(2_500))]
        );
        assert_eq!(store.recently_played_albums(1).expect("recent").len(), 1);
        let recent = store.recent_plays(2).expect("recent");
        assert_eq!(recent, vec![play("t1", "a", 3_000), play("t9", "b", 2_500)]);
    }

    #[test]
    fn times_outside_the_range_are_refused() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        let mut early = play("t", "a", 0);
        early.started_at = UNIX_EPOCH - Duration::from_secs(1);
        assert!(matches!(store.record_play(&early), Err(StoreError::TimeOutOfRange)));
        let mut long = play("t", "a", 0);
        long.heard = Duration::MAX;
        assert!(matches!(store.record_play(&long), Err(StoreError::TimeOutOfRange)));
    }

    #[test]
    fn lyric_offsets() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        assert_eq!(store.lyric_offset("t").expect("offset"), 0);
        store.set_lyric_offset("t", -350).expect("set");
        store.set_lyric_offset("u", 1_200).expect("set");
        store.set_lyric_offset("u", 900).expect("set");
        assert_eq!(store.lyric_offset("t").expect("offset"), -350);
        assert_eq!(store.lyric_offset("u").expect("offset"), 900);
        store.set_lyric_offset("t", 0).expect("reset");
        assert_eq!(store.lyric_offset("t").expect("offset"), 0);
        let reset: (i64, i64) = store
            .conn
            .query_row("SELECT offset_ms, updated_at_ms FROM lyric_offsets WHERE track_key = 't'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .expect("stored reset");
        assert_eq!(reset.0, 0);
        assert!(reset.1 > 0);
    }

    #[test]
    fn dig_hides_only_until_the_deadline_and_follows_an_album_move() {
        let (_dir, path) = temp();
        let album = AlbumKey::from_names("The Tin Foxes", "Quiet Water");
        let later = AlbumKey::from_names("The Tin Foxes", "Lanterns");
        let moved = AlbumKey::from_mbid(honeyamp_library::Mbid::parse(ID_B).unwrap());
        let expiry = 1_000 + 30 * 86_400_000;
        UserStore::open(&path).unwrap().set_dig_hidden(album, true, at(1_000)).unwrap();
        let mut store = UserStore::open(&path).unwrap();
        assert_eq!(store.hidden_dig_albums(at(expiry - 1)).unwrap(), HashSet::from([album]));
        assert!(store.hidden_dig_albums(at(expiry)).unwrap().is_empty());
        store.set_dig_hidden(later, true, at(expiry)).unwrap();
        assert!(store.setting(&format!("dig_hidden:{album}")).unwrap().is_none());
        store.set_dig_hidden(album, true, at(expiry)).unwrap();
        store.move_keys(&KeyMoves { albums: vec![(album, moved)], ..Default::default() }).unwrap();
        assert_eq!(store.hidden_dig_albums(at(expiry)).unwrap(), HashSet::from([moved, later]));
        store.set_dig_hidden(album, false, at(expiry)).unwrap();
        assert_eq!(store.hidden_dig_albums(at(expiry)).unwrap(), HashSet::from([later]));
        assert!(store.albums_last_played().unwrap().is_empty());
        assert!(store.album_play_counts().unwrap().is_empty());
    }

    #[test]
    fn data_follows_keys_that_gained_musicbrainz_ids() {
        let (_dir, path) = temp();
        let mut store = UserStore::open(&path).expect("opens");
        let old_track = TrackKey::from_names("The Tin Foxes", "Quiet Water", 1, Some(1), "Lanterns");
        let other_track = TrackKey::from_names("The Tin Foxes", "Quiet Water", 1, Some(2), "Harbour");
        let new_track = TrackKey::from_mbid(honeyamp_library::Mbid::parse(ID_A).expect("id"));
        let old_album = AlbumKey::from_names("The Tin Foxes", "Quiet Water");
        let new_album = AlbumKey::from_mbid(honeyamp_library::Mbid::parse(ID_B).expect("id"));
        let (ot, nt, xt, oa, na) = (
            old_track.to_string(),
            new_track.to_string(),
            other_track.to_string(),
            old_album.to_string(),
            new_album.to_string(),
        );
        store.record_play(&play(&ot, &oa, 1_000)).expect("play");
        store.record_play(&play(&ot, &oa, 2_000)).expect("play");
        store.record_play(&play(&xt, &oa, 3_000)).expect("play");
        store.set_lyric_offset(&ot, 250).expect("offset");
        store.set_setting(&lyrics_source_setting(&ot), "local").expect("source");
        let pick = |target: String| SearchPick { query: "lan".into(), target, weight: 1.0, picked_at: at(5_000) };
        store.save_search_pick(&pick(format!("track:{ot}"))).expect("pick");
        store.save_search_pick(&pick(format!("album:{oa}"))).expect("pick");

        let moves = KeyMoves {
            tracks: vec![(old_track, new_track)],
            albums: vec![(old_album, new_album)],
            ..Default::default()
        };
        store.move_keys(&moves).expect("moved");
        assert_eq!(store.track_play_count(&nt).expect("count"), 2);
        assert_eq!(store.track_play_count(&ot).expect("count"), 0);
        assert_eq!(store.track_play_count(&xt).expect("count"), 1, "the other track keeps its plays");
        assert_eq!(store.album_play_count(&na).expect("count"), 3, "the album takes every play of its tracks");
        assert_eq!(store.album_play_count(&oa).expect("count"), 0);
        assert_eq!(store.lyric_offset(&nt).expect("offset"), 250);
        assert_eq!(store.lyric_offset(&ot).expect("offset"), 0);
        assert_eq!(store.setting(&lyrics_source_setting(&ot)).expect("source"), None);
        assert_eq!(store.setting(&lyrics_source_setting(&nt)).expect("source").as_deref(), Some("local"));
        let mut targets: Vec<String> = store.search_picks().expect("picks").into_iter().map(|p| p.target).collect();
        targets.sort();
        assert_eq!(targets, [format!("album:{na}"), format!("track:{nt}")]);
        // Moving again finds nothing to move.
        store.move_keys(&moves).expect("moved");
        assert_eq!(store.track_play_count(&nt).expect("count"), 2);
    }

    #[test]
    fn imported_tracks_follow_multiple_corrections_and_undoing_a_rename() {
        let (_dir, path) = temp();
        let mut store = UserStore::open(&path).expect("opens");
        let key = |title| TrackKey::from_names("Juniper", "Night", 1, Some(1), title);
        let (a, b, c) = (key("Lullaby"), key("Berceuse"), key("Voci"));
        let target = |store: &UserStore, from: TrackKey| {
            store
                .conn
                .query_row(
                    "SELECT new_key FROM key_moves WHERE kind = 'track' AND old_key = ?1",
                    [from.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .expect("lookup")
        };
        for (old, new) in [(a, b), (b, c), (c, a), (a, c)] {
            store.move_keys(&KeyMoves { tracks: vec![(old, new)], ..Default::default() }).expect("move");
            assert_eq!(target(&store, new), None);
            assert_eq!(target(&store, old), Some(new.to_string()));
            if old != a {
                for key in [a, b, c].into_iter().filter(|&key| key != new) {
                    assert_eq!(target(&store, key), Some(new.to_string()));
                }
            }
        }
    }

    #[test]
    fn output_delay_corrections_are_kept_per_device() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        assert_eq!(store.output_delay_correction("AirPods Pro").expect("read"), 0);
        store.set_output_delay_correction("AirPods Pro", 140).expect("set");
        store.set_output_delay_correction("MacBook Air Speakers", -20).expect("set");
        store.set_output_delay_correction("AirPods Pro", 160).expect("changed");
        drop(store);
        let store = UserStore::open(&path).expect("reopens");
        assert_eq!(store.output_delay_correction("AirPods Pro").expect("read"), 160);
        assert_eq!(store.output_delay_correction("MacBook Air Speakers").expect("read"), -20);
        assert_eq!(store.output_delay_correction("airpods pro").expect("read"), 0, "names are exact");
        store.set_output_delay_correction("MacBook Air Speakers", 0).expect("reset");
        assert_eq!(store.output_delay_correction("MacBook Air Speakers").expect("read"), 0);
        let rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM settings WHERE key LIKE 'output_delay_correction:%'", [], |r| r.get(0))
            .expect("count");
        assert_eq!(rows, 1);
        // A value that is not a number of milliseconds counts as none.
        store.set_setting("output_delay_correction:odd", "lots").expect("stored");
        assert_eq!(store.output_delay_correction("odd").expect("read"), 0);
    }

    fn remote_track() -> crate::net::playback::Remote {
        let stream = honeyamp_plugins::source::Stream {
            sequential: true,
            buffered: false,
            url: "https://cdn.example.org/test.wav?token=transient".into(),
            title: "Night".into(),
            album: "Moon".into(),
            artist: "Sky".into(),
            duration_ms: 4321,
            liked: None,
            actions: None,
            artwork: Some(serde_json::from_str(r#""https://cdn.example.org/art?token=transient""#).unwrap()),
            artist_id: Some("artist:a".into()),
            album_id: Some("album:b".into()),
            album_artist: Some("Cloud & Friends".into()),
            genre: Some("Ambient".into()),
            year: Some(2021),
            disc: Some(2),
            number: Some(12),
            bitrate_kbps: Some(192),
            extension: "wav".into(),
        };
        crate::net::playback::Remote::new("example.music".into(), [13; 32], "SongA".into(), &stream)
    }

    #[test]
    fn a_new_sign_in_keeps_tracks_but_retires_station_state_and_old_actions() {
        use crate::queue::{Queue, Selection};
        use std::sync::Arc;
        for previous in [None, Some(4), Some(5)] {
            let mut item = remote_track();
            item.session = previous;
            item.station_id = Some("old".into());
            item.radio_cursor = Some("next".into());
            item.event_context = Some("feedback".into());
            item.liked = Some(true);
            item.actions = Some(vec!["unlike".into()]);
            let grants = std::collections::HashMap::from([(
                item.provider.clone(),
                crate::player::StreamGrant::new(item.digest, 5),
            )]);
            let mut queue = Queue::new();
            let saved = Arc::new(item);
            queue.apply_selection(vec![Selection::Track(saved.clone().queued())], None);
            let occurrence = queue.entry_id(0);
            let changed = previous != Some(5);
            assert_eq!(queue.upgrade_streams(&grants), changed);
            let entry = queue.track(0).unwrap().remote.as_ref().unwrap();
            assert_eq!(entry.id, saved.id);
            assert_eq!(entry.title, saved.title);
            assert_eq!(entry.session, Some(5));
            assert_eq!(entry.radio_cursor.is_none(), changed);
            assert_eq!(entry.station_id.is_none(), changed);
            assert_eq!(entry.event_context.is_none(), changed);
            assert_eq!(entry.liked.is_none(), changed);
            assert_eq!(entry.actions.is_none(), changed);
            assert_eq!(entry.artwork.is_none(), changed);
            assert_eq!(queue.entry_id(0), occurrence);
            assert!(!queue.upgrade_streams(&grants));
            assert!(queue.upgrade_streams(&Default::default()));
            let entry = queue.track(0).unwrap().remote.as_ref().unwrap();
            assert!(entry.session.is_none() && entry.artwork.is_none() && entry.radio_cursor.is_none());
            assert_eq!(entry.id, saved.id);
            assert!(!queue.upgrade_streams(&Default::default()));
        }
    }

    #[test]
    fn restored_streams_keep_the_provider_and_position_without_the_url() {
        let (_dir, path) = temp();
        let mut store = UserStore::open(&path).unwrap();
        let mut saved = session();
        let mut remote = remote_track().in_session(u64::MAX);
        remote.collection = Some(crate::net::playback::CollectionArt::History);
        assert_eq!((remote.year, remote.disc, remote.number), (Some(2021), Some(2), Some(12)));
        let mut stored = remote.clone();
        stored.artwork = None;
        let stored = std::sync::Arc::new(stored);
        let remote = std::sync::Arc::new(remote);
        let entries = [
            PlaylistTrack::Stream(remote.clone()),
            PlaylistTrack::Local(remote.key()),
            PlaylistTrack::Stream(remote.clone()),
        ];
        let playlist = store.playlists(true).create_with_tracks("Mixed", &entries).unwrap();
        assert_eq!(playlist.entries[0].track, PlaylistTrack::Stream(stored.clone()));
        assert_eq!(playlist.entries[1].track, entries[1]);
        assert_eq!(playlist.entries[2].track, PlaylistTrack::Stream(stored.clone()));
        let data: String = store
            .conn
            .query_row("SELECT remote_json FROM playlist_entries WHERE position=0", [], |row| row.get(0))
            .unwrap();
        assert!(!data.contains("token") && !data.contains("cdn.example.org"));
        saved.queue.entries[2].track = remote.queued();
        saved.queue.entries[2].playlist.as_mut().unwrap().origin = Some((playlist.summary.id, playlist.entries[2].id));
        saved.queue.cursor = Cursor::At(2);
        store.save_session(&saved).unwrap();
        let data: String = store
            .conn
            .query_row("SELECT remote_json FROM session_entries WHERE list_index=2", [], |row| row.get(0))
            .unwrap();
        assert!(!data.contains("token") && !data.contains("cdn.example.org"));
        drop(store);
        saved.queue.entries[2].track = stored.queued();
        assert_eq!(UserStore::open(&path).unwrap().load_session().unwrap(), Some(saved));
    }

    #[test]
    fn session_round_trip() {
        let (_dir, path) = temp();
        let mut store = UserStore::open(&path).expect("opens");
        assert_eq!(store.load_session().expect("loads"), None);
        store.save_session(&session()).expect("saved");
        drop(store);
        let mut store = UserStore::open(&path).expect("reopens");
        assert_eq!(store.load_session().expect("loads"), Some(session()));

        // Saving again replaces the old session entirely.
        let mut shorter = session();
        shorter.queue.entries.truncate(1);
        shorter.queue.order = vec![0];
        shorter.queue.cursor = Cursor::Gap(1);
        shorter.queue.shuffle = Shuffle::Off;
        store.save_session(&shorter).expect("saved");
        assert_eq!(store.load_session().expect("loads"), Some(shorter));

        let empty = Session {
            queue: QueueSnapshot { entries: vec![], order: vec![], cursor: Cursor::Gap(0), shuffle: Shuffle::Albums },
            position: Duration::ZERO,
        };
        store.save_session(&empty).expect("saved");
        assert_eq!(store.load_session().expect("loads"), Some(empty));
        store.clear_session().expect("cleared");
        assert_eq!(store.load_session().expect("loads"), None);
    }

    #[test]
    fn session_progress_writes_one_row_even_when_the_cursor_moves() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut original = session();
        original.queue.entries = original.queue.entries.into_iter().cycle().take(10_000).collect();
        original.queue.order = (0..10_000).rev().collect();
        let queue = Arc::new(original.queue);
        let changes = |store: &UserStore| -> i64 {
            store.conn.query_row("SELECT total_changes()", [], |row| row.get(0)).unwrap()
        };
        let before = changes(&store);
        store.save_playback("", &queue, queue.cursor, original.position).unwrap();
        let first = changes(&store);
        assert_eq!(first - before, 10_001);
        for cursor in [queue.cursor, Cursor::At(2), Cursor::Gap(3)] {
            store.save_playback("", &queue, cursor, Duration::ZERO).unwrap();
        }
        assert_eq!(changes(&store) - first, 3);
        let saved = store.load_session().unwrap().unwrap();
        assert_eq!(saved.queue.cursor, Cursor::Gap(3));
        assert_eq!(saved.queue.entries, queue.entries);
        assert_eq!(saved.queue.order, queue.order);
        assert_eq!(saved.position, Duration::ZERO);
    }

    #[test]
    fn session_refresh_writes_only_the_changed_occurrence() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut item = remote_track();
        item.artwork = None;
        let entry = SnapshotEntry { track: Arc::new(item.clone()).queued(), group: None, playlist: None };
        let mut queue = crate::queue::Queue::from_snapshot(
            QueueSnapshot {
                entries: vec![entry; 2273],
                order: (0..2273).rev().collect(),
                cursor: Cursor::At(0),
                shuffle: Shuffle::Tracks,
            },
            fastrand::Rng::with_seed(1),
        )
        .unwrap();
        let before = Arc::new(queue.snapshot());
        store.save_playback("music", &before, before.cursor, Duration::ZERO).unwrap();
        let changes = |store: &UserStore| -> i64 {
            store.conn.query_row("SELECT total_changes()", [], |row| row.get(0)).unwrap()
        };
        let initial = changes(&store);
        let mut transient = remote_track();
        transient.liked = Some(true);
        transient.actions = Some(vec!["unlike".into()]);
        queue.refresh_remote(0, Arc::new(transient));
        assert!(queue.matches_contents(&before));
        item.bitrate_kbps = Some(320);
        queue.refresh_remote(1, Arc::new(item));
        assert!(!queue.matches_contents(&before));
        drop(before);
        let updated = Arc::new(queue.snapshot());
        store.save_playback("music", &updated, updated.cursor, Duration::ZERO).unwrap();
        assert_eq!(changes(&store) - initial, 2);
        let saved = store.load_session().unwrap().unwrap().queue;
        assert_eq!(saved.entries[0], saved.entries[2]);
        assert_eq!(saved.entries[1], updated.entries[1]);
        assert_eq!(saved.order, updated.order);
    }

    #[test]
    fn session_row_changes_stay_in_the_active_library() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut queue = Arc::new(session().queue);
        store.save_playback("first", &queue, queue.cursor, Duration::ZERO).unwrap();
        store.save_playback("second", &queue, queue.cursor, Duration::ZERO).unwrap();
        Arc::make_mut(&mut queue).entries[2].playlist.as_mut().unwrap().origin = Some((4, 8));
        store.save_playback("second", &queue, queue.cursor, Duration::ZERO).unwrap();
        assert_eq!(store.load_session().unwrap().unwrap().queue, *queue);
        assert_eq!(store.load_session_for(Some("first")).unwrap().unwrap().session.queue, session().queue);
    }

    #[test]
    fn session_progress_after_an_external_write_replaces_the_whole_queue() {
        let (_dir, path) = temp();
        let mut store = UserStore::open(&path).unwrap();
        let other = UserStore::open(&path).unwrap();
        let queue = Arc::new(session().queue);
        store.save_playback("", &queue, queue.cursor, Duration::ZERO).unwrap();
        other.conn.execute("UPDATE session_entries SET track_key = 'another'", []).unwrap();
        store.save_playback("", &queue, queue.cursor, session().position).unwrap();
        assert_eq!(store.load_session().unwrap(), Some(session()));
    }

    #[test]
    fn failed_session_write_cannot_mark_an_unsaved_queue_as_persisted() {
        let mut store = UserStore::open(":memory:").unwrap();
        let previous = Arc::new(session().queue);
        store.save_playback("", &previous, previous.cursor, session().position).unwrap();
        let mut changed = session();
        changed.queue.entries[0].track.key = "replacement".into();
        let queue = Arc::new(changed.queue.clone());
        store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER fail_save BEFORE INSERT ON session_entries
                 BEGIN SELECT RAISE(ABORT, 'save failed'); END;",
            )
            .unwrap();
        assert!(store.save_playback("", &queue, queue.cursor, Duration::ZERO).is_err());
        assert_eq!(store.load_session().unwrap(), Some(session()));
        store.conn.execute_batch("DROP TRIGGER fail_save").unwrap();
        store.save_playback("", &queue, queue.cursor, changed.position).unwrap();
        assert_eq!(store.load_session().unwrap(), Some(changed));
    }

    #[test]
    fn a_failed_save_keeps_the_old_session() {
        let (_dir, path) = temp();
        let mut store = UserStore::open(&path).expect("opens");
        store.save_session(&session()).expect("saved");
        let mut bad = session();
        bad.queue.order = vec![0, 0, 1];
        assert!(matches!(store.save_session(&bad), Err(StoreError::CorruptSession(_))));
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let mut bad = session();
            bad.queue.entries[2].track.path = PathBuf::from(std::ffi::OsStr::from_bytes(b"/music/\xff.opus"));
            assert!(matches!(store.save_session(&bad), Err(StoreError::PathNotUnicode(_))));
        }
        assert_eq!(store.load_session().expect("loads"), Some(session()));
    }

    #[test]
    fn a_corrupt_session_is_reported_and_kept() {
        let (_dir, path) = temp();
        let mut store = UserStore::open(&path).expect("opens");
        store.save_session(&session()).expect("saved");
        store.conn.execute("UPDATE session_entries SET play_position = 0", []).expect("corrupted");
        assert!(matches!(store.load_session(), Err(StoreError::CorruptSession(_))));
        let rows: i64 = store.conn.query_row("SELECT COUNT(*) FROM session_entries", [], |r| r.get(0)).expect("count");
        assert_eq!(rows, 3);
        store.conn.execute("UPDATE session SET shuffle = 'sideways'", []).expect("corrupted");
        assert!(matches!(store.load_session(), Err(StoreError::CorruptSession("unknown shuffle mode"))));
        store.clear_session().expect("cleared");
        assert_eq!(store.load_session().expect("loads"), None);
    }

    #[test]
    fn newer_schema_is_refused_and_left_alone() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        store.record_play(&play("t", "a", 1)).expect("recorded");
        store.conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1).expect("bumped");
        drop(store);
        match UserStore::open(&path) {
            Err(StoreError::NewerSchema { found, supported, .. }) => {
                assert_eq!((found, supported), (SCHEMA_VERSION + 1, SCHEMA_VERSION));
            }
            other => panic!("expected NewerSchema, got {other:?}"),
        }
        let raw = Connection::open(&path).expect("raw open");
        let plays: i64 = raw.query_row("SELECT COUNT(*) FROM plays", [], |r| r.get(0)).expect("count");
        assert_eq!(plays, 1);
    }

    #[test]
    fn foreign_files_are_refused_and_left_alone() {
        let (dir, _) = temp();
        // Another program's database.
        let other = dir.path().join("other.sqlite");
        let raw = Connection::open(&other).expect("raw open");
        raw.execute_batch("CREATE TABLE notes(text TEXT); INSERT INTO notes VALUES ('keep me');").expect("filled");
        drop(raw);
        assert!(matches!(UserStore::open(&other), Err(StoreError::ForeignDatabase { .. })));
        let raw = Connection::open(&other).expect("raw open");
        let text: String = raw.query_row("SELECT text FROM notes", [], |r| r.get(0)).expect("kept");
        assert_eq!(text, "keep me");

        // A database marked by another application.
        let marked = dir.path().join("marked.sqlite");
        let raw = Connection::open(&marked).expect("raw open");
        raw.pragma_update(None, "application_id", 42).expect("marked");
        drop(raw);
        assert!(matches!(UserStore::open(&marked), Err(StoreError::ForeignDatabase { .. })));

        // Not a database at all.
        let garbage = dir.path().join("garbage.sqlite");
        let bytes = b"this is not an SQLite database, just some text that must survive".repeat(100);
        std::fs::write(&garbage, &bytes).expect("written");
        let error = UserStore::open(&garbage).expect_err("refused");
        assert!(matches!(error, StoreError::ForeignDatabase { .. }), "{error:?}");
        assert_eq!(std::fs::read(&garbage).expect("read"), bytes);
    }

    #[test]
    fn only_a_committed_local_queue_replaces_the_version_5_file_keys() {
        let (_dir, path) = temp();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = Connection::open(&path).unwrap();
        for step in &MIGRATIONS[..5] {
            raw.execute_batch(step).unwrap();
        }
        raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        raw.pragma_update(None, "user_version", 5).unwrap();
        raw.execute("INSERT INTO session VALUES (1, 'at', 0, 'off', 42)", []).unwrap();
        raw.execute("INSERT INTO session_entries VALUES (0, 0, 'track', 'album', 'file', NULL, NULL)", []).unwrap();
        drop(raw);
        let mut store = UserStore::open(&path).unwrap();
        assert!(store.load_session_for(None).unwrap().unwrap().legacy);
        let saved = session();
        store.save_playback("music", &Arc::new(saved.queue.clone()), saved.queue.cursor, saved.position).unwrap();
        assert!(!store.load_session_for(None).unwrap().unwrap().legacy);
        let mut invalid = saved.clone();
        invalid.queue.order.clear();
        assert!(store.save_session(&invalid).is_err());
        drop(store);

        let mut store = UserStore::open(&path).unwrap();
        let local = store.load_session_for(Some("")).unwrap().unwrap();
        assert!(local.legacy);
        assert_eq!(local.session.position, Duration::from_millis(42));
        store.save_session(&saved).unwrap();
        assert!(!store.load_session_for(None).unwrap().unwrap().legacy);
    }

    #[test]
    fn version_8_playlist_blocks_have_no_saved_origin() {
        let (_dir, path) = temp();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = Connection::open(&path).unwrap();
        for step in &MIGRATIONS[..8] {
            raw.execute_batch(step).unwrap();
        }
        raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        raw.pragma_update(None, "user_version", 8).unwrap();
        raw.execute("INSERT INTO session VALUES (1, 'at', 0, 'off', 42)", []).unwrap();
        raw.execute(
            "INSERT INTO session_entries VALUES (0, 0, 'track', 'album', 'file', NULL, NULL, NULL, 7, 'Mix')",
            [],
        )
        .unwrap();
        drop(raw);
        let saved = UserStore::open(&path).unwrap().load_session().unwrap().unwrap();
        let block = saved.queue.entries[0].playlist.as_ref().unwrap();
        assert_eq!((block.id, block.name.as_ref(), block.origin), (7, "Mix", None));
    }

    #[test]
    fn opens_a_version_1_database() {
        let (_dir, path) = temp();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        let raw = Connection::open(&path).expect("raw open");
        raw.execute_batch(MIGRATIONS[0]).expect("schema v1");
        raw.pragma_update(None, "application_id", APPLICATION_ID).expect("marked");
        raw.pragma_update(None, "user_version", 1).expect("versioned");
        raw.execute("INSERT INTO lyric_offsets VALUES ('t', 250)", []).expect("row");
        raw.execute("INSERT INTO session VALUES (1, 'at', 0, 'off', 42)", []).unwrap();
        raw.execute("INSERT INTO session_entries VALUES (0, 0, 'track', 'album', 'file', 1, 1)", []).unwrap();
        drop(raw);
        let mut store = UserStore::open(&path).expect("opens");
        let saved = store.load_session().unwrap().unwrap();
        assert_eq!(saved.queue.entries[0].playlist, None);
        assert_eq!(saved.queue.entries[0].group, Some(AlbumGroup { id: 1, size: 1 }));
        assert_eq!(store.lyric_offset("t").expect("offset"), 250);
        let timestamp: i64 = store
            .conn
            .query_row("SELECT updated_at_ms FROM lyric_offsets WHERE track_key = 't'", [], |r| r.get(0))
            .expect("migrated timestamp");
        assert_eq!(timestamp, 0);
        // Upgraded: the settings of version 2 work.
        store.set_setting("volume", "40").expect("stored");
        assert_eq!(store.setting("volume").expect("read").as_deref(), Some("40"));
        let timestamp: i64 = store
            .conn
            .query_row("SELECT updated_at_ms FROM settings WHERE key = 'volume'", [], |r| r.get(0))
            .expect("settings timestamp");
        assert!(timestamp > 0);
    }

    #[test]
    fn settings_round_trip() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        assert_eq!(store.setting("muted").expect("read"), None);
        store.set_setting("muted", "true").expect("stored");
        store.set_setting("muted", "false").expect("replaced");
        drop(store);
        let store = UserStore::open(&path).expect("reopens");
        assert_eq!(store.setting("muted").expect("read").as_deref(), Some("false"));
    }

    #[test]
    fn the_window_frame_round_trips() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        assert_eq!(store.window_frame().expect("read"), None);
        let frame = WindowFrame {
            x: 0.0,
            y: 37.25,
            width: 960.0,
            height: 600.0,
            display: Some("  Dell  U2720Q ".into()),
            maximized: true,
            fullscreen: false,
        };
        store.set_window_frame(&frame).expect("stored");
        let moved = WindowFrame { x: -1920.0, display: None, ..frame.clone() };
        store.set_window_frame(&moved).expect("replaced");
        drop(store);
        let store = UserStore::open(&path).expect("reopens");
        assert_eq!(store.window_frame().expect("read"), Some(moved));
        // The display keeps its spaces.
        assert_eq!(frame.to_setting().parse::<WindowFrame>(), Ok(frame));
        // A value this build cannot read is no frame, not an error.
        store.set_setting(WINDOW_FRAME_SETTING, "a b c").expect("stored");
        assert_eq!(store.window_frame().expect("read"), None);
    }

    #[test]
    fn the_browse_state_round_trips_and_a_foreign_one_is_none() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        assert_eq!(store.browse_state().expect("read"), None);
        let album = AlbumKey::from_names("The Tin Foxes", "Quiet Water");
        let state = BrowseState {
            view: "Artists".into(),
            selected: Some(UnitKey::Group(GroupKey::Genre("post-rock".into()))),
            open_album: Some(album),
            open_group: Some(GroupKey::Artist(honeyamp_library::ArtistKey::from_name("The Tin Foxes"))),
            track_cursor: Some(TrackKey::from_names("The Tin Foxes", "Quiet Water", 1, Some(2), "Paper")),
            scroll: 512.25,
            focus: "queue".into(),
        };
        store.set_browse_state(&state).expect("stored");
        drop(store);
        let store = UserStore::open(&path).expect("reopens");
        assert_eq!(store.browse_state().expect("read"), Some(state.clone()));
        for group in [GroupKey::All, GroupKey::Unknown, GroupKey::Year(1997), GroupKey::Decade(1990)] {
            let state = BrowseState { selected: Some(UnitKey::Group(group)), ..state.clone() };
            assert_eq!(BrowseState::from_setting(&state.to_setting()), Some(state));
        }
        let unit = BrowseState { selected: Some(UnitKey::Album(album)), scroll: f32::NAN, ..state.clone() };
        let back = BrowseState::from_setting(&unit.to_setting()).expect("readable");
        assert_eq!((back.selected, back.scroll), (Some(UnitKey::Album(album)), 0.0));
        // Another version, or something else entirely, is no state.
        let other = state.to_setting().replace("version = 1", "version = 2");
        assert_eq!(BrowseState::from_setting(&other), None);
        store.set_setting(BROWSE_STATE_SETTING, "not toml [").expect("stored");
        assert_eq!(store.browse_state().expect("read"), None);
        // A key that no longer reads is left out, the rest kept.
        let broken = state.to_setting().replace("album:", "albun:");
        assert_eq!(BrowseState::from_setting(&broken).map(|state| state.view), Some("Artists".to_string()));
    }

    #[test]
    fn search_picks_round_trip_and_old_ones_are_forgotten() {
        let (_dir, path) = temp();
        let store = UserStore::open(&path).expect("opens");
        assert!(store.search_picks().expect("read").is_empty());
        let pick = SearchPick { query: "low".into(), target: "album:h:1".into(), weight: 1.0, picked_at: at(1_000) };
        store.save_search_pick(&pick).expect("stored");
        let renewed = SearchPick { weight: 1.75, picked_at: at(2_000), ..pick.clone() };
        store.save_search_pick(&renewed).expect("replaced");
        assert_eq!(store.search_picks().expect("read"), std::slice::from_ref(&renewed));
        let year = Duration::from_millis(SearchPick::FORGET_AFTER_MS as u64);
        let much_later = SearchPick { query: "fen".into(), picked_at: at(3_000) + year, ..renewed.clone() };
        store.save_search_pick(&much_later).expect("stored");
        assert_eq!(store.search_picks().expect("read"), [much_later], "the old pick is forgotten");
        // The weight halves every half-life and never grows.
        assert!((renewed.weight_at(renewed.picked_at + SearchPick::HALF_LIFE) - 0.875).abs() < 1e-9);
        assert_eq!(renewed.weight_at(at(0)), 1.75);
    }

    #[test]
    fn broken_window_frames_say_what_is_wrong() {
        let parse = |text: &str| text.parse::<WindowFrame>();
        assert_eq!(parse(""), Err(WindowFrameError::Missing("x")));
        assert_eq!(parse("1 2 3"), Err(WindowFrameError::Missing("height")));
        assert_eq!(parse("1 2 3 4 0"), Err(WindowFrameError::Missing("fullscreen")));
        assert_eq!(parse("x 2 3 4 0 0"), Err(WindowFrameError::Invalid { field: "x", value: "x".into() }));
        assert_eq!(parse("1 2 0 4 0 0"), Err(WindowFrameError::Invalid { field: "width", value: "0".into() }));
        assert_eq!(parse("1 2 3 -4 0 0"), Err(WindowFrameError::Invalid { field: "height", value: "-4".into() }));
        assert_eq!(parse("1 NaN 3 4 0 0"), Err(WindowFrameError::Invalid { field: "y", value: "NaN".into() }));
        assert_eq!(parse("1 2 3 4 yes 0"), Err(WindowFrameError::Invalid { field: "maximized", value: "yes".into() }));
        assert_eq!(parse("1  2 3 4 0 0"), Err(WindowFrameError::Missing("y")), "one space between values");
        assert_eq!(parse("1 2 3 4 0 1").map(|frame| (frame.fullscreen, frame.display)), Ok((true, None)));
        assert_eq!(
            WindowFrameError::Invalid { field: "x", value: "q".into() }.to_string(),
            "the window frame has an invalid x: \"q\""
        );
    }

    #[test]
    fn opening_a_current_store_does_not_wait_for_another_writer() {
        let (_dir, path) = temp();
        drop(UserStore::open(&path).expect("opens"));
        let writer = Connection::open(&path).expect("another connection");
        writer
            .execute_batch("BEGIN IMMEDIATE; INSERT INTO lyric_offsets(track_key, offset_ms) VALUES ('x', 1);")
            .expect("holds the lock");
        let started = std::time::Instant::now();
        let store = UserStore::open(&path).expect("opens while the other one writes");
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        assert_eq!(store.lyric_offset("x").expect("reads"), 0, "the other write is not committed");
        let busy = UserStore::open_with_patience(&path, Duration::from_millis(50)).map(|store| {
            store.conn.busy_timeout(Duration::from_millis(50)).expect("timeout");
            store.set_lyric_offset("y", 5)
        });
        assert!(busy.expect("opens").expect_err("the writer holds the lock").is_busy());
        writer.execute_batch("COMMIT").expect("released");
        store.set_lyric_offset("y", 5).expect("written once the lock is free");
    }

    #[test]
    fn processes_creating_the_store_at_once_all_succeed() {
        let dir = tempfile::tempdir().expect("temp dir");
        for round in 0..60 {
            let path = dir.path().join(format!("user-data-{round}.sqlite"));
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
            let openers: Vec<_> = (0..3)
                .map(|_| {
                    let (path, barrier) = (path.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        barrier.wait();
                        UserStore::open(&path).map(|_| ()).map_err(|error| error.to_string())
                    })
                })
                .collect();
            for opener in openers {
                opener.join().expect("joined").expect("every opener succeeds");
            }
        }
    }
}
