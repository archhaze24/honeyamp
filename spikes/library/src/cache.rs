//! Cache formats under test: relational SQLite, a flat postcard snapshot, and the same
//! snapshot stored as one SQLite blob.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};

use crate::model::{Album, Artist, Format, Gain, GainKind, Library, LyricLine, LyricsStore, Mbid, Track, TrackLyrics};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Separator for multi-valued text columns (ASCII unit separator).
const UNIT: char = '\u{1f}';

const SCHEMA: &str = "
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT) WITHOUT ROWID;
CREATE TABLE genres(id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE artists(
    id INTEGER PRIMARY KEY, name TEXT NOT NULL, sort_name TEXT, mbid BLOB,
    album_count INTEGER NOT NULL, track_count INTEGER NOT NULL);
CREATE TABLE albums(
    id INTEGER PRIMARY KEY, dir TEXT NOT NULL, title TEXT NOT NULL, album_artist TEXT NOT NULL,
    album_artist_sort TEXT, artist INTEGER NOT NULL, date TEXT, original_date TEXT,
    folder_year INTEGER, mb_album BLOB, mb_release_group BLOB, mb_album_artists BLOB,
    genres BLOB, has_cover INTEGER NOT NULL, first_track INTEGER NOT NULL,
    track_count INTEGER NOT NULL, disc_count INTEGER NOT NULL);
CREATE TABLE tracks(
    id INTEGER PRIMARY KEY, album INTEGER NOT NULL, file_name TEXT NOT NULL,
    format INTEGER NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL, title TEXT NOT NULL,
    artist TEXT NOT NULL, artists TEXT, artist_sort TEXT, disc INTEGER NOT NULL,
    track INTEGER NOT NULL, duration_ms INTEGER NOT NULL, mb_recording BLOB, mb_track BLOB,
    mb_artists BLOB, genres BLOB, date TEXT, original_date TEXT, gain_kind INTEGER NOT NULL,
    track_gain REAL, album_gain REAL, track_peak REAL, album_peak REAL,
    header_gain INTEGER NOT NULL, has_lrc INTEGER NOT NULL);
CREATE TABLE lyrics(track INTEGER PRIMARY KEY, offset_ms INTEGER NOT NULL, lines BLOB NOT NULL);
CREATE TABLE snapshot(name TEXT PRIMARY KEY, data BLOB NOT NULL) WITHOUT ROWID;
";

fn mbid_blob(id: &Option<Mbid>) -> Option<&[u8]> {
    id.as_ref().map(|m| m.0.as_slice())
}

fn mbids_blob(ids: &[Mbid]) -> Option<Vec<u8>> {
    (!ids.is_empty()).then(|| ids.iter().flat_map(|m| m.0).collect())
}

fn genres_blob(genres: &[u16]) -> Option<Vec<u8>> {
    (!genres.is_empty()).then(|| genres.iter().flat_map(|g| g.to_le_bytes()).collect())
}

fn join(values: &[String]) -> Option<String> {
    (!values.is_empty()).then(|| values.join(&UNIT.to_string()))
}

fn read_mbid(bytes: Option<&[u8]>) -> Option<Mbid> {
    Some(Mbid(bytes?.try_into().ok()?))
}

fn read_mbids(bytes: Option<&[u8]>) -> Vec<Mbid> {
    bytes.map_or_else(Vec::new, |b| b.chunks_exact(16).filter_map(|c| Some(Mbid(c.try_into().ok()?))).collect())
}

fn read_genres(bytes: Option<&[u8]>) -> Vec<u16> {
    bytes.map_or_else(Vec::new, |b| b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect())
}

/// Writes the library (and the lyrics, as one blob per track) into a fresh SQLite file.
pub fn save_sqlite(path: &Path, lib: &Library, lyrics: &LyricsStore) -> Result<()> {
    let _ = std::fs::remove_file(path);
    let mut conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF;")?;
    conn.execute_batch(SCHEMA)?;
    let tx = conn.transaction()?;
    tx.execute("INSERT INTO meta VALUES ('root', ?1)", params![lib.root])?;
    {
        let mut st = tx.prepare("INSERT INTO genres VALUES (?1, ?2)")?;
        for (i, g) in lib.genres.iter().enumerate() {
            st.execute(params![i as i64, g])?;
        }
        let mut st = tx.prepare("INSERT INTO artists VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
        for (i, a) in lib.artists.iter().enumerate() {
            st.execute(params![i as i64, a.name, a.sort_name, mbid_blob(&a.mbid), a.album_count, a.track_count])?;
        }
        let mut st = tx.prepare(
            "INSERT INTO albums VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )?;
        for (i, a) in lib.albums.iter().enumerate() {
            st.execute(params![
                i as i64,
                a.dir,
                a.title,
                a.album_artist,
                a.album_artist_sort,
                a.artist,
                a.date,
                a.original_date,
                a.folder_year,
                mbid_blob(&a.mb_album),
                mbid_blob(&a.mb_release_group),
                mbids_blob(&a.mb_album_artists),
                genres_blob(&a.genres),
                a.has_cover,
                a.first_track,
                a.track_count,
                a.disc_count
            ])?;
        }
        let mut st = tx.prepare(
            "INSERT INTO tracks VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
        )?;
        for (i, t) in lib.tracks.iter().enumerate() {
            st.execute(params![
                i as i64,
                t.album,
                t.file_name,
                t.format as u8,
                t.size as i64,
                t.mtime,
                t.title,
                t.artist,
                join(&t.artists),
                t.artist_sort,
                t.disc,
                t.track,
                t.duration_ms,
                mbid_blob(&t.mb_recording),
                mbid_blob(&t.mb_track),
                mbids_blob(&t.mb_artists),
                genres_blob(&t.genres),
                t.date,
                t.original_date,
                t.gain.kind as u8,
                t.gain.track_gain_db,
                t.gain.album_gain_db,
                t.gain.track_peak,
                t.gain.album_peak,
                t.gain.header_gain_q8,
                t.has_lrc
            ])?;
        }
        let mut st = tx.prepare("INSERT INTO lyrics VALUES (?1, ?2, ?3)")?;
        for t in &lyrics.tracks {
            st.execute(params![t.track, t.offset_ms, postcard::to_stdvec(&t.lines)?])?;
        }
        let mut st = tx.prepare("INSERT INTO snapshot VALUES (?1, ?2)")?;
        st.execute(params!["library", postcard::to_stdvec(lib)?])?;
        st.execute(params!["lyrics", postcard::to_stdvec(lyrics)?])?;
    }
    tx.commit()?;
    Ok(())
}

fn open_read_only(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    // Map the file instead of copying pages through the page cache.
    conn.pragma_update(None, "mmap_size", 1_i64 << 30)?;
    Ok(conn)
}

/// Loads the library from the relational tables.
pub fn load_sqlite(path: &Path) -> Result<Library> {
    let conn = open_read_only(path)?;
    let mut lib = Library {
        root: conn.query_row("SELECT value FROM meta WHERE key = 'root'", [], |r| r.get(0))?,
        ..Library::default()
    };

    let count = |table: &str| -> Result<usize> {
        let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
        Ok(n as usize)
    };

    let mut st = conn.prepare("SELECT name FROM genres ORDER BY id")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        lib.genres.push(r.get(0)?);
    }

    lib.artists.reserve_exact(count("artists")?);
    let mut st = conn.prepare("SELECT name, sort_name, mbid, album_count, track_count FROM artists ORDER BY id")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        lib.artists.push(Artist {
            name: r.get(0)?,
            sort_name: r.get(1)?,
            mbid: read_mbid(r.get_ref(2)?.as_blob_or_null()?),
            album_count: r.get(3)?,
            track_count: r.get(4)?,
        });
    }

    lib.albums.reserve_exact(count("albums")?);
    let mut st = conn.prepare(
        "SELECT dir, title, album_artist, album_artist_sort, artist, date, original_date,
                folder_year, mb_album, mb_release_group, mb_album_artists, genres, has_cover,
                first_track, track_count, disc_count
         FROM albums ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        lib.albums.push(Album {
            dir: r.get(0)?,
            title: r.get(1)?,
            album_artist: r.get(2)?,
            album_artist_sort: r.get(3)?,
            artist: r.get(4)?,
            date: r.get(5)?,
            original_date: r.get(6)?,
            folder_year: r.get(7)?,
            mb_album: read_mbid(r.get_ref(8)?.as_blob_or_null()?),
            mb_release_group: read_mbid(r.get_ref(9)?.as_blob_or_null()?),
            mb_album_artists: read_mbids(r.get_ref(10)?.as_blob_or_null()?),
            genres: read_genres(r.get_ref(11)?.as_blob_or_null()?),
            has_cover: r.get(12)?,
            first_track: r.get(13)?,
            track_count: r.get(14)?,
            disc_count: r.get(15)?,
        });
    }

    lib.tracks.reserve_exact(count("tracks")?);
    let mut st = conn.prepare(
        "SELECT album, file_name, format, size, mtime, title, artist, artists, artist_sort,
                disc, track, duration_ms, mb_recording, mb_track, mb_artists, genres, date,
                original_date, gain_kind, track_gain, album_gain, track_peak, album_peak,
                header_gain, has_lrc
         FROM tracks ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let artists = match r.get_ref(7)?.as_str_or_null()? {
            Some(joined) => joined.split(UNIT).map(str::to_string).collect(),
            None => Vec::new(),
        };
        lib.tracks.push(Track {
            album: r.get(0)?,
            file_name: r.get(1)?,
            format: Format::from_u8(r.get(2)?),
            size: r.get::<_, i64>(3)? as u64,
            mtime: r.get(4)?,
            title: r.get(5)?,
            artist: r.get(6)?,
            artists,
            artist_sort: r.get(8)?,
            disc: r.get(9)?,
            track: r.get(10)?,
            duration_ms: r.get(11)?,
            mb_recording: read_mbid(r.get_ref(12)?.as_blob_or_null()?),
            mb_track: read_mbid(r.get_ref(13)?.as_blob_or_null()?),
            mb_artists: read_mbids(r.get_ref(14)?.as_blob_or_null()?),
            genres: read_genres(r.get_ref(15)?.as_blob_or_null()?),
            date: r.get(16)?,
            original_date: r.get(17)?,
            gain: Gain {
                kind: GainKind::from_u8(r.get(18)?),
                track_gain_db: r.get(19)?,
                album_gain_db: r.get(20)?,
                track_peak: r.get(21)?,
                album_peak: r.get(22)?,
                header_gain_q8: r.get(23)?,
            },
            has_lrc: r.get(24)?,
        });
    }
    Ok(lib)
}

/// Loads the lyrics from their per-track blobs.
pub fn load_sqlite_lyrics(path: &Path) -> Result<LyricsStore> {
    let conn = open_read_only(path)?;
    let mut store = LyricsStore::default();
    let mut st = conn.prepare("SELECT track, offset_ms, lines FROM lyrics ORDER BY track")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let lines: Vec<LyricLine> = postcard::from_bytes(r.get_ref(2)?.as_blob()?)?;
        store.tracks.push(TrackLyrics { track: r.get(0)?, offset_ms: r.get(1)?, lines });
    }
    Ok(store)
}

/// Loads the library from the postcard blob stored inside the SQLite file.
pub fn load_sqlite_snapshot(path: &Path) -> Result<Library> {
    let conn = open_read_only(path)?;
    let mut st = conn.prepare("SELECT data FROM snapshot WHERE name = 'library'")?;
    let mut rows = st.query([])?;
    let row = rows.next()?.ok_or("no library snapshot")?;
    Ok(postcard::from_bytes(row.get_ref(0)?.as_blob()?)?)
}

pub fn save_postcard<T: serde::Serialize>(path: &Path, value: &T) -> Result<usize> {
    let bytes = postcard::to_stdvec(value)?;
    std::fs::write(path, &bytes)?;
    Ok(bytes.len())
}

pub fn load_postcard<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = std::fs::read(path)?;
    Ok(postcard::from_bytes(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Library, LyricsStore) {
        let id = Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0");
        let lib = Library {
            root: "/music".to_string(),
            genres: vec!["Dream Pop".to_string(), "Slowcore".to_string()],
            artists: vec![Artist {
                name: "The Tin Foxes".to_string(),
                sort_name: Some("Tin Foxes, The".to_string()),
                mbid: id,
                album_count: 1,
                track_count: 2,
            }],
            albums: vec![Album {
                dir: "The Tin Foxes/1997 - Quiet Water".to_string(),
                title: "Quiet Water".to_string(),
                album_artist: "The Tin Foxes".to_string(),
                album_artist_sort: None,
                artist: 0,
                date: Some("1997-03-11".to_string()),
                original_date: None,
                folder_year: Some(1997),
                mb_album: id,
                mb_release_group: None,
                mb_album_artists: vec![id.unwrap(), id.unwrap()],
                genres: vec![0, 1],
                has_cover: true,
                first_track: 0,
                track_count: 2,
                disc_count: 1,
            }],
            tracks: vec![
                Track {
                    album: 0,
                    file_name: "1-01. Harbor.opus".to_string(),
                    format: Format::Opus,
                    size: 5_000_000_000,
                    mtime: 1_700_000_000,
                    title: "Harbor".to_string(),
                    artist: "The Tin Foxes & Mara Vale".to_string(),
                    artists: vec!["The Tin Foxes".to_string(), "Mara Vale".to_string()],
                    artist_sort: None,
                    disc: 1,
                    track: 1,
                    duration_ms: 215_000,
                    mb_recording: id,
                    mb_track: None,
                    mb_artists: vec![id.unwrap()],
                    genres: vec![1],
                    date: Some("1997".to_string()),
                    original_date: Some("1996".to_string()),
                    gain: Gain {
                        kind: GainKind::R128,
                        track_gain_db: Some(-6.5),
                        album_gain_db: Some(-7.25),
                        track_peak: None,
                        album_peak: None,
                        header_gain_q8: -12,
                    },
                    has_lrc: true,
                },
                Track {
                    album: 0,
                    file_name: "1-02. Тихий свет.flac".to_string(),
                    format: Format::Flac,
                    title: "Тихий свет".to_string(),
                    artist: "The Tin Foxes".to_string(),
                    gain: Gain {
                        kind: GainKind::ReplayGain,
                        track_gain_db: Some(-6.25),
                        album_gain_db: None,
                        track_peak: Some(0.5),
                        album_peak: None,
                        header_gain_q8: 0,
                    },
                    ..Track::default()
                },
            ],
        };
        let lyrics = LyricsStore {
            tracks: vec![TrackLyrics {
                track: 0,
                offset_ms: -120,
                lines: vec![
                    LyricLine { time_ms: 1_000, text: "paper boats".to_string() },
                    LyricLine { time_ms: 4_500, text: String::new() },
                ],
            }],
        };
        (lib, lyrics)
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("library-spike-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn sqlite_round_trip() {
        let (lib, lyrics) = sample();
        let path = temp_path("round-trip.sqlite");
        save_sqlite(&path, &lib, &lyrics).unwrap();
        assert_eq!(load_sqlite(&path).unwrap(), lib);
        assert_eq!(load_sqlite_snapshot(&path).unwrap(), lib);
        assert_eq!(load_sqlite_lyrics(&path).unwrap(), lyrics);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn postcard_round_trip() {
        let (lib, lyrics) = sample();
        let path = temp_path("round-trip.postcard");
        save_postcard(&path, &lib).unwrap();
        assert_eq!(load_postcard::<Library>(&path).unwrap(), lib);
        save_postcard(&path, &lyrics).unwrap();
        assert_eq!(load_postcard::<LyricsStore>(&path).unwrap(), lyrics);
        std::fs::remove_file(&path).unwrap();
    }
}
