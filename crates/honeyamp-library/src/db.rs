//! The SQLite database: the store of record for what was read from the music files.
//!
//! One row per audio file, with the stamp it had when it was read and every tag the
//! model is built from; one row per folder cover; one row per computed cover colour. The
//! in-memory model is derived from these rows, so the database can always rebuild it, and
//! the database itself can always be rebuilt from the files.
//!
//! The database is versioned through `PRAGMA user_version`, which combines the version of
//! the schema with the version of the tag reader ([`tags::READER_VERSION`]): rows read by
//! an older reader are marked for rereading so the library stays available while a root
//! is offline. An incompatible or damaged database is rebuilt. A database that is merely
//! busy, full or read-only is left alone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode, Row, TransactionBehavior, params};

use crate::assemble::{DirKey, FileRecord};
use crate::ids::Mbid;
use crate::model::{
    AudioInfo, Codec, CoverKey, EmbeddedLyrics, EmbeddedPicture, FileStamp, Loudness, PartialDate, Rgb, Sidecar,
};
use crate::tags::{self, FileTags};

/// Change this when the schema or the meaning of a column changes.
/// Migrate known layouts and rebuild unsupported ones.
const SCHEMA_VERSION: i64 = 4;

/// What `PRAGMA user_version` holds: the schema and the tag reader that filled the rows.
const DATABASE_VERSION: i64 = (SCHEMA_VERSION << 16) | tags::READER_VERSION as i64;

/// How long a statement waits for another connection's lock before it gives up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// Separates the values of a multi-valued tag inside one text column (ASCII unit
/// separator).
const UNIT: char = '\u{1f}';

const SCHEMA: &str = "
CREATE TABLE roots(
    id INTEGER PRIMARY KEY,
    position INTEGER NOT NULL,
    path TEXT NOT NULL UNIQUE);
CREATE TABLE files(
    id INTEGER PRIMARY KEY,
    root INTEGER NOT NULL,
    dir TEXT NOT NULL,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    ctime_ns INTEGER NOT NULL,
    unsettled INTEGER NOT NULL,
    lrc_name TEXT,
    lrc_size INTEGER,
    lrc_mtime_ns INTEGER,
    lrc_ctime_ns INTEGER,
    error TEXT,
    codec INTEGER,
    sample_rate INTEGER,
    bit_depth INTEGER,
    bitrate_kbps INTEGER,
    channels INTEGER,
    duration_ms INTEGER,
    picture INTEGER,
    embedded_lyrics INTEGER,
    title TEXT,
    artist TEXT,
    artists TEXT,
    artist_mbids BLOB,
    artist_sort TEXT,
    album TEXT,
    album_artist TEXT,
    album_artist_mbids BLOB,
    album_artist_sort TEXT,
    album_mbid BLOB,
    release_group_mbid BLOB,
    recording_mbid BLOB,
    release_track_mbid BLOB,
    track_number INTEGER,
    disc_number INTEGER,
    disc_total INTEGER,
    date TEXT,
    original_date TEXT,
    genres TEXT,
    rg_track_gain REAL,
    rg_track_peak REAL,
    rg_album_gain REAL,
    rg_album_peak REAL,
    r128_track_gain INTEGER,
    r128_album_gain INTEGER,
    opus_header_gain INTEGER,
    flac_signature BLOB,
    UNIQUE(root, dir, name));
CREATE TABLE covers(
    root INTEGER NOT NULL,
    dir TEXT NOT NULL,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    ctime_ns INTEGER NOT NULL,
    PRIMARY KEY(root, dir)) WITHOUT ROWID;
CREATE TABLE cover_colours(
    key BLOB PRIMARY KEY,
    colour INTEGER NOT NULL) WITHOUT ROWID;
";

/// The columns of `files` in the order both the insert and the select use.
const FILE_COLUMNS: &str = "root, dir, name, size, mtime_ns, ctime_ns, unsettled, lrc_name, lrc_size, \
    lrc_mtime_ns, lrc_ctime_ns, error, codec, sample_rate, bit_depth, bitrate_kbps, channels, duration_ms, \
    picture, embedded_lyrics, title, artist, artists, artist_mbids, artist_sort, album, album_artist, album_artist_mbids, \
    album_artist_sort, album_mbid, release_group_mbid, recording_mbid, release_track_mbid, track_number, \
    disc_number, disc_total, date, original_date, genres, rg_track_gain, rg_track_peak, rg_album_gain, \
    rg_album_peak, r128_track_gain, r128_album_gain, opus_header_gain, flac_signature";

const FILE_PLACEHOLDERS: &str = "?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, \
    ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41, \
    ?42, ?43, ?44, ?45, ?46, ?47";

/// Everything the database holds.
#[derive(Debug, Default)]
pub(crate) struct Stored {
    /// The library roots, in the order they were configured. `FileRecord::root` and the
    /// keys of `covers` are positions in this list.
    pub roots: Vec<PathBuf>,
    pub files: Vec<FileRecord>,
    pub covers: HashMap<DirKey, Sidecar>,
    pub colours: HashMap<CoverKey, Rgb>,
}

/// A change to the stored files.
#[derive(Debug, Default)]
pub(crate) struct Delta<'a> {
    /// Records that are new or differ from what is stored.
    pub upserts: Vec<&'a FileRecord>,
    /// Files that are gone: root position, folder, name.
    pub deletes: Vec<(u32, &'a str, &'a str)>,
}

/// An open library database.
pub(crate) struct Db {
    path: PathBuf,
    conn: Connection,
}

/// Whether an error means that the database file is damaged or not what this build
/// expects, so that only starting it afresh helps. A database that is busy, locked, full,
/// read-only or cannot be reached right now is not damaged: deleting it would destroy
/// the data of another connection and gain nothing.
pub(crate) fn is_damage(error: &rusqlite::Error) -> bool {
    match error {
        rusqlite::Error::SqliteFailure(failure, _) => matches!(
            failure.code,
            // `Unknown` is SQLite's generic error, which the fixed statements here only
            // meet when the tables are not what they should be.
            ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase | ErrorCode::Unknown | ErrorCode::SchemaChanged
        ),
        rusqlite::Error::InvalidColumnType(..)
        | rusqlite::Error::FromSqlConversionFailure(..)
        | rusqlite::Error::IntegralValueOutOfRange(..)
        | rusqlite::Error::InvalidColumnIndex(_)
        | rusqlite::Error::InvalidColumnName(_) => true,
        _ => false,
    }
}

fn int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn codec_to_int(codec: Codec) -> i64 {
    match codec {
        Codec::Opus => 0,
        Codec::Flac => 1,
        Codec::Mp3 => 2,
        Codec::Aac => 3,
        Codec::Alac => 4,
        Codec::Wav => 5,
        Codec::Aiff => 6,
        Codec::Vorbis => 7,
        Codec::WavPack => 8,
        Codec::Ape => 9,
        Codec::Caf => 10,
        Codec::Musepack => 11,
    }
}

fn codec_from_int(value: i64) -> Option<Codec> {
    match value {
        0 => Some(Codec::Opus),
        1 => Some(Codec::Flac),
        2 => Some(Codec::Mp3),
        3 => Some(Codec::Aac),
        4 => Some(Codec::Alac),
        5 => Some(Codec::Wav),
        6 => Some(Codec::Aiff),
        7 => Some(Codec::Vorbis),
        8 => Some(Codec::WavPack),
        9 => Some(Codec::Ape),
        10 => Some(Codec::Caf),
        11 => Some(Codec::Musepack),
        _ => None,
    }
}

fn picture_to_int(picture: EmbeddedPicture) -> i64 {
    match picture {
        EmbeddedPicture::Unknown => 0,
        EmbeddedPicture::Absent => 1,
        EmbeddedPicture::Present => 2,
    }
}

fn picture_from_int(value: i64) -> EmbeddedPicture {
    match value {
        1 => EmbeddedPicture::Absent,
        2 => EmbeddedPicture::Present,
        _ => EmbeddedPicture::Unknown,
    }
}

fn join(values: &[String]) -> Option<String> {
    (!values.is_empty()).then(|| values.join(&UNIT.to_string()))
}

fn split(joined: Option<&str>) -> Vec<String> {
    joined.map_or_else(Vec::new, |joined| joined.split(UNIT).map(str::to_string).collect())
}

fn mbid_blob(id: &Option<Mbid>) -> Option<&[u8]> {
    id.as_ref().map(|id| id.0.as_slice())
}

fn mbids_blob(ids: &[Mbid]) -> Option<Vec<u8>> {
    (!ids.is_empty()).then(|| ids.iter().flat_map(|id| id.0).collect())
}

fn mbid_from(bytes: Option<&[u8]>) -> Option<Mbid> {
    Some(Mbid(bytes?.try_into().ok()?))
}

fn mbids_from(bytes: Option<&[u8]>) -> Vec<Mbid> {
    bytes.map_or_else(Vec::new, |bytes| bytes.as_chunks::<16>().0.iter().map(|chunk| Mbid(*chunk)).collect())
}

/// Typed access to the columns of one row, one after the other.
struct Columns<'a> {
    row: &'a Row<'a>,
    next: usize,
}

impl<'a> Columns<'a> {
    fn new(row: &'a Row<'a>) -> Columns<'a> {
        Columns { row, next: 0 }
    }

    fn value(&mut self) -> rusqlite::Result<ValueRef<'a>> {
        let at = self.next;
        self.next += 1;
        self.row.get_ref(at)
    }

    fn text(&mut self) -> rusqlite::Result<Option<&'a str>> {
        Ok(self.value()?.as_str_or_null()?)
    }

    fn string(&mut self) -> rusqlite::Result<Option<String>> {
        Ok(self.text()?.map(str::to_string))
    }

    fn blob(&mut self) -> rusqlite::Result<Option<&'a [u8]>> {
        Ok(self.value()?.as_blob_or_null()?)
    }

    fn integer(&mut self) -> rusqlite::Result<Option<i64>> {
        Ok(self.value()?.as_i64_or_null()?)
    }

    /// An integer column narrowed to the type the model uses; out-of-range is absent.
    fn number<T: TryFrom<i64>>(&mut self) -> rusqlite::Result<Option<T>> {
        Ok(self.integer()?.and_then(|value| T::try_from(value).ok()))
    }

    fn real(&mut self) -> rusqlite::Result<Option<f32>> {
        Ok(self.value()?.as_f64_or_null()?.map(|value| value as f32))
    }

    /// Three columns of size, modification time and change time.
    fn stamp(&mut self) -> rusqlite::Result<FileStamp> {
        Ok(FileStamp {
            size: self.number()?.unwrap_or_default(),
            mtime_ns: self.integer()?.unwrap_or_default(),
            changed_ns: self.integer()?.unwrap_or_default(),
        })
    }
}

/// Decodes one row of `files`. `Ok(None)` is a row that makes no sense (an unknown root or
/// codec): it is left out, and the file is simply read again.
fn record_from_row(row: &Row<'_>, root_positions: &HashMap<i64, u32>) -> rusqlite::Result<Option<FileRecord>> {
    let mut columns = Columns::new(row);
    let root = columns.integer()?.and_then(|id| root_positions.get(&id).copied());
    let (dir, name) = (columns.string()?, columns.string()?);
    let (Some(root), Some(dir), Some(name)) = (root, dir, name) else { return Ok(None) };
    let stamp = columns.stamp()?;
    let unsettled = columns.integer()?.unwrap_or(0) != 0;
    let lyrics_name = columns.string()?;
    let lyrics_stamp = columns.stamp()?;
    let lyrics = lyrics_name.map(|file_name| Sidecar { file_name, stamp: lyrics_stamp });

    let content = match columns.string()? {
        Some(error) => Err(error),
        None => {
            let Some(codec) = columns.integer()?.and_then(codec_from_int) else { return Ok(None) };
            let audio = AudioInfo {
                codec,
                sample_rate: columns.number()?.unwrap_or_default(),
                bit_depth: columns.number()?,
                bitrate_kbps: columns.number()?.unwrap_or_default(),
                channels: columns.number()?.unwrap_or_default(),
            };
            Ok(FileTags {
                audio,
                duration_ms: columns.number()?.unwrap_or_default(),
                picture: picture_from_int(columns.integer()?.unwrap_or(0)),
                embedded_lyrics: match columns.integer()? {
                    Some(1) => EmbeddedLyrics::Plain,
                    Some(2) => EmbeddedLyrics::Synced,
                    _ => EmbeddedLyrics::None,
                },
                title: columns.string()?,
                artist: columns.string()?,
                artists: split(columns.text()?),
                artist_mbids: mbids_from(columns.blob()?),
                artist_sort: columns.string()?,
                album: columns.string()?,
                album_artist: columns.string()?,
                album_artist_mbids: mbids_from(columns.blob()?),
                album_artist_sort: columns.string()?,
                album_mbid: mbid_from(columns.blob()?),
                release_group_mbid: mbid_from(columns.blob()?),
                recording_mbid: mbid_from(columns.blob()?),
                release_track_mbid: mbid_from(columns.blob()?),
                track_number: columns.number()?,
                disc_number: columns.number()?,
                disc_total: columns.number()?,
                date: columns.text()?.and_then(PartialDate::parse),
                original_date: columns.text()?.and_then(PartialDate::parse),
                genres: split(columns.text()?),
                loudness: Loudness {
                    replaygain_track_gain_db: columns.real()?,
                    replaygain_track_peak: columns.real()?,
                    replaygain_album_gain_db: columns.real()?,
                    replaygain_album_peak: columns.real()?,
                    r128_track_gain_q8: columns.number()?,
                    r128_album_gain_q8: columns.number()?,
                    opus_header_gain_q8: columns.number()?,
                },
                flac_signature: columns.blob()?.and_then(|bytes| bytes.try_into().ok()),
            })
        }
    };
    Ok(Some(FileRecord { root, dir, name, stamp, lyrics, unsettled, content }))
}

fn insert_record(statement: &mut rusqlite::Statement<'_>, root_id: i64, record: &FileRecord) -> rusqlite::Result<()> {
    let lyrics = record.lyrics.as_ref();
    let (error, tags) = match &record.content {
        Ok(tags) => (None, Some(tags)),
        Err(error) => (Some(error.as_str()), None),
    };
    let loudness = tags.map(|tags| tags.loudness).unwrap_or_default();
    statement.execute(params![
        root_id,
        record.dir,
        record.name,
        int(record.stamp.size),
        record.stamp.mtime_ns,
        record.stamp.changed_ns,
        record.unsettled,
        lyrics.map(|lyrics| lyrics.file_name.as_str()),
        lyrics.map(|lyrics| int(lyrics.stamp.size)),
        lyrics.map(|lyrics| lyrics.stamp.mtime_ns),
        lyrics.map(|lyrics| lyrics.stamp.changed_ns),
        error,
        tags.map(|tags| codec_to_int(tags.audio.codec)),
        tags.map(|tags| tags.audio.sample_rate),
        tags.and_then(|tags| tags.audio.bit_depth),
        tags.map(|tags| tags.audio.bitrate_kbps),
        tags.map(|tags| tags.audio.channels),
        tags.map(|tags| tags.duration_ms),
        tags.map(|tags| picture_to_int(tags.picture)),
        tags.map(|tags| match tags.embedded_lyrics {
            EmbeddedLyrics::None => 0,
            EmbeddedLyrics::Plain => 1,
            EmbeddedLyrics::Synced => 2,
        }),
        tags.and_then(|tags| tags.title.as_deref()),
        tags.and_then(|tags| tags.artist.as_deref()),
        tags.and_then(|tags| join(&tags.artists)),
        tags.and_then(|tags| mbids_blob(&tags.artist_mbids)),
        tags.and_then(|tags| tags.artist_sort.as_deref()),
        tags.and_then(|tags| tags.album.as_deref()),
        tags.and_then(|tags| tags.album_artist.as_deref()),
        tags.and_then(|tags| mbids_blob(&tags.album_artist_mbids)),
        tags.and_then(|tags| tags.album_artist_sort.as_deref()),
        tags.and_then(|tags| mbid_blob(&tags.album_mbid)),
        tags.and_then(|tags| mbid_blob(&tags.release_group_mbid)),
        tags.and_then(|tags| mbid_blob(&tags.recording_mbid)),
        tags.and_then(|tags| mbid_blob(&tags.release_track_mbid)),
        tags.and_then(|tags| tags.track_number),
        tags.and_then(|tags| tags.disc_number),
        tags.and_then(|tags| tags.disc_total),
        tags.and_then(|tags| tags.date).map(|date| date.to_string()),
        tags.and_then(|tags| tags.original_date).map(|date| date.to_string()),
        tags.and_then(|tags| join(&tags.genres)),
        loudness.replaygain_track_gain_db,
        loudness.replaygain_track_peak,
        loudness.replaygain_album_gain_db,
        loudness.replaygain_album_peak,
        loudness.r128_track_gain_q8,
        loudness.r128_album_gain_q8,
        loudness.opus_header_gain_q8,
        tags.and_then(|tags| tags.flac_signature.as_ref()).map(|bytes| bytes.as_slice()),
    ])?;
    Ok(())
}

impl Db {
    /// Opens the database at `path`, creating it if it does not exist.
    ///
    /// An incompatible or damaged database is replaced by an empty database; the
    /// returned note says why. An older reader with the same schema can keep its tracks
    /// until each file is scanned again. Any other failure (the
    /// database is locked by another connection beyond the busy timeout, the disk is full
    /// or read-only) is returned as it is, and the file is left alone.
    pub(crate) fn open(path: &Path) -> rusqlite::Result<(Db, Option<String>)> {
        match Self::open_existing(path) {
            Ok(conn) => Ok((Db { path: path.to_path_buf(), conn }, None)),
            Err(OpenFailure::Sqlite(error)) if !is_damage(&error) => Err(error),
            Err(reason) => {
                remove_database_files(path);
                let conn = Self::open_existing(path).map_err(OpenFailure::into_error)?;
                let note = match reason {
                    OpenFailure::Sqlite(error) => format!("the library database was unusable and was rebuilt: {error}"),
                    OpenFailure::Version(found) => format!(
                        "the library database had version {found} (this build uses {DATABASE_VERSION}) and was rebuilt"
                    ),
                };
                Ok((Db { path: path.to_path_buf(), conn }, Some(note)))
            }
        }
    }

    fn open_existing(path: &Path) -> Result<Connection, OpenFailure> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // Write-ahead logging with relaxed syncing: an interrupted write can lose the last
        // transaction, which a rescan repeats, but cannot damage the file.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))?;
        if version == 0 && tables == 0 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA} PRAGMA user_version = {DATABASE_VERSION}; COMMIT;"))?;
        } else if ((2 << 16)..DATABASE_VERSION).contains(&version) {
            let upgrade = match version >> 16 {
                2 => {
                    "ALTER TABLE files ADD COLUMN embedded_lyrics INTEGER;
                      ALTER TABLE files ADD COLUMN flac_signature BLOB;"
                }
                3 => "ALTER TABLE files ADD COLUMN flac_signature BLOB;",
                _ => "",
            };
            // Only FLAC tags changed since 0.4.0. Leave the other formats
            // alone, including any pending rereads for files still being copied.
            let affected = if version == (3 << 16) | 5 && tags::READER_VERSION == 6 {
                format!("WHERE codec = {}", codec_to_int(Codec::Flac))
            } else {
                String::new()
            };
            // Keep the playable rows, including files the next scan cannot reach.
            // Unreadable rows have no tags or track key to preserve and must be tried again.
            conn.execute_batch(&format!(
                "BEGIN IMMEDIATE;
                 {upgrade}
                 DELETE FROM files WHERE error IS NOT NULL;
                 UPDATE files SET unsettled = 1 {affected};
                 PRAGMA user_version = {DATABASE_VERSION};
                 COMMIT;"
            ))?;
        } else if version != DATABASE_VERSION {
            return Err(OpenFailure::Version(version));
        }
        Ok(conn)
    }

    /// Throws the database away and starts an empty one in its place. Only for a damaged
    /// database ([`is_damage`]): the files are deleted whoever else has them open.
    pub(crate) fn recreate(&mut self) -> rusqlite::Result<()> {
        // The old connection has to be closed before its files can be removed.
        let old = std::mem::replace(&mut self.conn, Connection::open_in_memory()?);
        drop(old);
        remove_database_files(&self.path);
        self.conn = Self::open_existing(&self.path).map_err(OpenFailure::into_error)?;
        Ok(())
    }

    /// Changes how long statements wait for another connection's lock.
    #[cfg(test)]
    pub(crate) fn set_busy_timeout(&self, timeout: Duration) -> rusqlite::Result<()> {
        self.conn.busy_timeout(timeout)
    }

    /// Loads everything.
    pub(crate) fn load(&self) -> rusqlite::Result<Stored> {
        let mut stored = Stored::default();
        let mut root_positions: HashMap<i64, u32> = HashMap::new();
        {
            let mut statement = self.conn.prepare("SELECT id, path FROM roots ORDER BY position, id")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let path: String = row.get(1)?;
                root_positions.insert(id, crate::model::index_u32(stored.roots.len()));
                stored.roots.push(PathBuf::from(path));
            }
        }
        {
            let count: i64 = self.conn.query_row("SELECT count(*) FROM files", [], |row| row.get(0))?;
            stored.files.reserve(usize::try_from(count).unwrap_or(0));
            let mut statement = self.conn.prepare(&format!("SELECT {FILE_COLUMNS} FROM files"))?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                if let Some(record) = record_from_row(row, &root_positions)? {
                    stored.files.push(record);
                }
            }
        }
        {
            let mut statement = self.conn.prepare("SELECT root, dir, name, size, mtime_ns, ctime_ns FROM covers")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let mut columns = Columns::new(row);
                let root = columns.integer()?.and_then(|id| root_positions.get(&id).copied());
                let (dir, file_name) = (columns.string()?, columns.string()?);
                let stamp = columns.stamp()?;
                if let (Some(root), Some(dir), Some(file_name)) = (root, dir, file_name) {
                    stored.covers.insert((root, dir), Sidecar { file_name, stamp });
                }
            }
        }
        {
            let mut statement = self.conn.prepare("SELECT key, colour FROM cover_colours")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let mut columns = Columns::new(row);
                let key = columns.blob()?.and_then(|bytes| <[u8; 16]>::try_from(bytes).ok());
                if let (Some(key), Some(colour)) = (key, columns.number::<u32>()?) {
                    stored.colours.insert(CoverKey(key), Rgb::from_u32(colour));
                }
            }
        }
        Ok(stored)
    }

    /// Makes the database hold `roots` (dropping the files of roots no longer listed),
    /// applies the file changes and replaces the folder covers, all in one transaction.
    ///
    /// Root positions in `delta` and `covers` refer to `roots`.
    pub(crate) fn apply(
        &mut self,
        roots: &[PathBuf],
        delta: &Delta<'_>,
        covers: &HashMap<DirKey, Sidecar>,
    ) -> rusqlite::Result<()> {
        // Wait for other writers before sync_roots reads the old rows.
        // Upgrading a read transaction can fail without waiting.
        let transaction = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let root_ids = sync_roots(&transaction, roots)?;
        let root_id = |position: u32| root_ids.get(position as usize).copied();
        {
            let mut delete = transaction.prepare("DELETE FROM files WHERE root = ?1 AND dir = ?2 AND name = ?3")?;
            for &(root, dir, name) in &delta.deletes {
                if let Some(id) = root_id(root) {
                    delete.execute(params![id, dir, name])?;
                }
            }
            let mut insert = transaction
                .prepare(&format!("INSERT OR REPLACE INTO files({FILE_COLUMNS}) VALUES ({FILE_PLACEHOLDERS})"))?;
            for record in &delta.upserts {
                if let Some(id) = root_id(record.root) {
                    insert_record(&mut insert, id, record)?;
                }
            }
            transaction.execute("DELETE FROM covers", [])?;
            let mut insert = transaction.prepare(
                "INSERT INTO covers(root, dir, name, size, mtime_ns, ctime_ns) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for ((root, dir), cover) in covers {
                if let Some(id) = root_id(*root) {
                    let stamp = cover.stamp;
                    insert.execute(params![
                        id,
                        dir,
                        cover.file_name,
                        int(stamp.size),
                        stamp.mtime_ns,
                        stamp.changed_ns
                    ])?;
                }
            }
        }
        transaction.commit()
    }

    /// Stores cover colours, replacing those already stored under the same keys.
    pub(crate) fn set_colours(&mut self, colours: &[(CoverKey, Rgb)]) -> rusqlite::Result<()> {
        let transaction = self.conn.transaction()?;
        {
            let mut insert =
                transaction.prepare("INSERT OR REPLACE INTO cover_colours(key, colour) VALUES (?1, ?2)")?;
            for (key, colour) in colours {
                insert.execute(params![key.0.as_slice(), colour.to_u32()])?;
            }
        }
        transaction.commit()
    }

    /// Forgets the colours of covers that no longer exist.
    pub(crate) fn delete_colours(&mut self, keys: &[CoverKey]) -> rusqlite::Result<()> {
        let transaction = self.conn.transaction()?;
        {
            let mut delete = transaction.prepare("DELETE FROM cover_colours WHERE key = ?1")?;
            for key in keys {
                delete.execute(params![key.0.as_slice()])?;
            }
        }
        transaction.commit()
    }
}

enum OpenFailure {
    Sqlite(rusqlite::Error),
    Version(i64),
}

impl OpenFailure {
    fn into_error(self) -> rusqlite::Error {
        match self {
            OpenFailure::Sqlite(error) => error,
            OpenFailure::Version(_) => rusqlite::Error::InvalidQuery,
        }
    }
}

impl From<rusqlite::Error> for OpenFailure {
    fn from(error: rusqlite::Error) -> OpenFailure {
        OpenFailure::Sqlite(error)
    }
}

/// Removes the database file and the files SQLite keeps next to it.
fn remove_database_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
}

/// Brings the `roots` table in line with `roots` and returns the row ID of each root, by
/// position. Files and covers of roots that are no longer listed are deleted.
fn sync_roots(conn: &Connection, roots: &[PathBuf]) -> rusqlite::Result<Vec<i64>> {
    let mut existing: HashMap<String, i64> = HashMap::new();
    {
        let mut statement = conn.prepare("SELECT id, path FROM roots")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            existing.insert(row.get(1)?, row.get(0)?);
        }
    }
    let mut ids = Vec::with_capacity(roots.len());
    for (position, root) in roots.iter().enumerate() {
        let path = root.to_string_lossy();
        let position = int(position as u64);
        match existing.remove(path.as_ref()) {
            Some(id) => {
                conn.execute("UPDATE roots SET position = ?1 WHERE id = ?2", params![position, id])?;
                ids.push(id);
            }
            None => {
                conn.execute("INSERT INTO roots(position, path) VALUES (?1, ?2)", params![position, path])?;
                ids.push(conn.last_insert_rowid());
            }
        }
    }
    for id in existing.into_values() {
        conn.execute("DELETE FROM files WHERE root = ?1", params![id])?;
        conn.execute("DELETE FROM covers WHERE root = ?1", params![id])?;
        conn.execute("DELETE FROM roots WHERE id = ?1", params![id])?;
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(codec: Codec) -> AudioInfo {
        AudioInfo { codec, sample_rate: 48_000, bit_depth: None, bitrate_kbps: 156, channels: 2 }
    }

    fn full_record() -> FileRecord {
        let id = Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0").expect("valid");
        let other = Mbid::parse("1f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0").expect("valid");
        FileRecord {
            root: 0,
            dir: "The Tin Foxes/1997 - Quiet Water".to_string(),
            name: "1-01. Тихий свет.flac".to_string(),
            stamp: FileStamp { size: 5_000_000_000, mtime_ns: 1_700_000_000_123_456_789, changed_ns: 1_700_000_001 },
            lyrics: Some(Sidecar {
                file_name: "1-01. Тихий свет.lrc".to_string(),
                stamp: FileStamp { size: 900, mtime_ns: -5, changed_ns: 7 },
            }),
            unsettled: true,
            content: Ok(FileTags {
                title: Some("Тихий свет".to_string()),
                artist: Some("The Tin Foxes feat. Mara Vale".to_string()),
                artists: vec!["The Tin Foxes".to_string(), "Mara Vale".to_string()],
                artist_mbids: vec![id, other],
                artist_sort: Some("Tin Foxes, The".to_string()),
                album: Some("Quiet Water".to_string()),
                album_artist: Some("The Tin Foxes".to_string()),
                album_artist_mbids: vec![id],
                album_artist_sort: Some("Tin Foxes, The".to_string()),
                album_mbid: Some(id),
                release_group_mbid: Some(other),
                recording_mbid: Some(other),
                release_track_mbid: Some(id),
                track_number: Some(1),
                disc_number: Some(2),
                disc_total: Some(3),
                date: PartialDate::parse("1997-03-11"),
                original_date: PartialDate::parse("1996-05"),
                genres: vec!["Dream Pop".to_string(), "Slowcore".to_string()],
                loudness: Loudness {
                    replaygain_track_gain_db: Some(-6.27),
                    replaygain_track_peak: Some(0.999_023),
                    replaygain_album_gain_db: Some(-6.92),
                    replaygain_album_peak: Some(1.0),
                    r128_track_gain_q8: Some(-1766),
                    r128_album_gain_q8: Some(i16::MIN),
                    opus_header_gain_q8: Some(-12),
                },
                audio: AudioInfo {
                    codec: Codec::Flac,
                    sample_rate: 44_100,
                    bit_depth: Some(16),
                    bitrate_kbps: 912,
                    channels: 2,
                },
                flac_signature: Some([18; 16]),
                duration_ms: 215_000,
                picture: EmbeddedPicture::Present,
                embedded_lyrics: EmbeddedLyrics::Synced,
            }),
        }
    }

    fn bare_record(root: u32, name: &str) -> FileRecord {
        FileRecord {
            root,
            dir: String::new(),
            name: name.to_string(),
            stamp: FileStamp { size: 1, mtime_ns: 2, changed_ns: 3 },
            lyrics: None,
            unsettled: false,
            content: Ok(FileTags::empty(audio(Codec::Opus))),
        }
    }

    fn broken_record() -> FileRecord {
        FileRecord { content: Err("not a readable Opus file: cut short".to_string()), ..bare_record(1, "broken.opus") }
    }

    fn sorted(mut files: Vec<FileRecord>) -> Vec<FileRecord> {
        files.sort_by(|a, b| (a.root, &a.dir, &a.name).cmp(&(b.root, &b.dir, &b.name)));
        files
    }

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from("/music/flac"), PathBuf::from("/music/opus")]
    }

    #[test]
    fn records_round_trip() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut db, note) = Db::open(&dir.path().join("library.sqlite")).expect("open");
        assert_eq!(note, None);
        let records = vec![full_record(), bare_record(1, "bare.opus"), broken_record()];
        let mut covers = HashMap::new();
        let stamp = FileStamp { size: 77, mtime_ns: 88, changed_ns: 99 };
        covers.insert(
            (0, "The Tin Foxes/1997 - Quiet Water".to_string()),
            Sidecar { file_name: "cover.jpg".to_string(), stamp },
        );
        db.apply(&roots(), &Delta { upserts: records.iter().collect(), deletes: Vec::new() }, &covers).expect("apply");
        let key = CoverKey([7; 16]);
        db.set_colours(&[(key, Rgb { r: 1, g: 2, b: 3 })]).expect("colours");

        let stored = db.load().expect("load");
        assert_eq!(stored.roots, roots());
        assert_eq!(sorted(stored.files), sorted(records));
        assert_eq!(stored.covers, covers);
        assert_eq!(stored.colours.get(&key), Some(&Rgb { r: 1, g: 2, b: 3 }));

        db.delete_colours(&[key]).expect("delete");
        assert!(db.load().expect("load").colours.is_empty());
    }

    #[test]
    fn upserts_replace_and_deletes_remove() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut db, _) = Db::open(&dir.path().join("library.sqlite")).expect("open");
        let first = [bare_record(0, "a.opus"), bare_record(0, "b.opus")];
        db.apply(&roots(), &Delta { upserts: first.iter().collect(), deletes: Vec::new() }, &HashMap::new())
            .expect("apply");

        let mut changed = bare_record(0, "a.opus");
        changed.stamp.size = 99;
        let delta = Delta { upserts: vec![&changed], deletes: vec![(0, "", "b.opus")] };
        db.apply(&roots(), &delta, &HashMap::new()).expect("apply");
        assert_eq!(db.load().expect("load").files, [changed]);
    }

    #[test]
    fn dropping_a_root_drops_its_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut db, _) = Db::open(&dir.path().join("library.sqlite")).expect("open");
        let records = [bare_record(0, "flac.opus"), bare_record(1, "opus.opus")];
        let mut covers = HashMap::new();
        let cover = Sidecar { file_name: "cover.jpg".to_string(), stamp: FileStamp::default() };
        covers.insert((0, String::new()), cover.clone());
        covers.insert((1, String::new()), cover.clone());
        db.apply(&roots(), &Delta { upserts: records.iter().collect(), deletes: Vec::new() }, &covers).expect("apply");

        // Only the second root stays, and it is now the first.
        let remaining = vec![PathBuf::from("/music/opus")];
        let mut covers = HashMap::new();
        covers.insert((0, String::new()), cover);
        db.apply(&remaining, &Delta::default(), &covers).expect("apply");
        let stored = db.load().expect("load");
        assert_eq!(stored.roots, remaining);
        assert_eq!(stored.files, [bare_record(0, "opus.opus")]);
        assert_eq!(stored.covers.len(), 1);
    }

    #[test]
    fn a_short_write_lock_does_not_drop_the_new_index() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("library.sqlite");
        let (mut db, _) = Db::open(&path).unwrap();
        let roots = vec![PathBuf::from("/music")];
        let covers = HashMap::new();
        db.apply(&roots, &Delta::default(), &covers).unwrap();

        let locker = Connection::open(&path).unwrap();
        locker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let unlock = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            locker.execute_batch("ROLLBACK").unwrap();
        });
        let file = bare_record(0, "Renamed.opus");
        let delta = Delta { upserts: vec![&file], deletes: Vec::new() };
        let result = db.apply(&roots, &delta, &covers);
        unlock.join().unwrap();
        result.expect("wait for the other writer");
        assert_eq!(db.load().unwrap().files, [file]);
    }

    #[test]
    fn garbage_and_other_versions_are_rebuilt() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("library.sqlite");
        std::fs::write(&path, b"this is not a database, not even close to one").expect("write");
        let (db, note) = Db::open(&path).expect("open");
        assert!(note.is_some_and(|note| note.contains("rebuilt")));
        assert!(db.load().expect("load").files.is_empty());
        drop(db);

        // Another schema, or rows written by another tag reader.
        for version in [DATABASE_VERSION + (1 << 16), DATABASE_VERSION + 1] {
            let conn = Connection::open(&path).expect("open raw");
            conn.pragma_update(None, "user_version", version).expect("set version");
            drop(conn);
            let (db, note) = Db::open(&path).expect("open");
            assert!(note.is_some_and(|note| note.contains("version")));
            assert!(db.load().expect("load").roots.is_empty());
        }
    }

    #[test]
    fn a_locked_database_is_an_error_not_damage() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("library.sqlite");
        let (mut db, _) = Db::open(&path).expect("open");
        let record = bare_record(0, "a.opus");
        db.apply(&roots(), &Delta { upserts: vec![&record], deletes: Vec::new() }, &HashMap::new()).expect("apply");

        // Another connection holds the write lock longer than this one waits.
        let other = Connection::open(&path).expect("open another connection");
        other.execute_batch("BEGIN EXCLUSIVE").expect("lock");
        db.set_busy_timeout(Duration::from_millis(20)).expect("timeout");
        let later = bare_record(0, "b.opus");
        let error = db
            .apply(&roots(), &Delta { upserts: vec![&later], deletes: Vec::new() }, &HashMap::new())
            .expect_err("the lock is held");
        assert!(!is_damage(&error), "{error}");
        other.execute_batch("ROLLBACK").expect("unlock");
        assert_eq!(db.load().expect("load").files, [record]);

        let not_a_database = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(26), None);
        assert!(is_damage(&not_a_database));
    }

    #[test]
    fn recreate_empties_the_database() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut db, _) = Db::open(&dir.path().join("library.sqlite")).expect("open");
        let record = bare_record(0, "a.opus");
        db.apply(&roots(), &Delta { upserts: vec![&record], deletes: Vec::new() }, &HashMap::new()).expect("apply");
        db.recreate().expect("recreate");
        let stored = db.load().expect("load");
        assert!(stored.files.is_empty() && stored.roots.is_empty());
    }
}
