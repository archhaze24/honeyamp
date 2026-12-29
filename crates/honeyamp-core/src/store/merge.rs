//! Imports listening history and portable preferences from another user store.

use std::fmt;

use crate::command::CommandUsage;
use crate::command::usage::COMMAND_USAGE_SETTING;
use crate::paths::sqlite_read_only_uri;

use super::*;

/// Changes applied while merging another copy of the user data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeReport {
    /// Listening events added.
    pub plays: usize,
    /// Listening events already present by ID, or by track and start time for legacy plays.
    pub duplicate_plays: usize,
    /// Lyric offsets added or updated, including resets.
    pub lyric_offsets: usize,
    /// Search picks added or replaced.
    pub search_picks: usize,
    /// Command scores added or replaced.
    pub command_scores: usize,
    /// Portable preferences added or updated.
    pub settings: usize,
}

impl fmt::Display for MergeReport {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "Merged {} plays, {} lyric offsets, {} search picks, {} command scores, {} settings ({} duplicate plays skipped)",
            self.plays, self.lyric_offsets, self.search_picks, self.command_scores, self.settings, self.duplicate_plays
        )
    }
}

// Display features and browsing preferences travel. Volume, mute, window and browse
// position, zoom, performance and network settings are local. Unknown keys stay local.
fn portable_setting(key: &str) -> bool {
    matches!(
        key,
        "ui.format_info"
            | "ui.waveform"
            | "ui.spectrum"
            | "ui.lyrics_visual"
            | "ui.lyrics_sync"
            | "ui.instrumental"
            | "ui.filter_order"
            | "ui.musicbrainz_warnings"
            | "ui.artist_pictures"
    )
}

impl UserStore {
    /// Merges a read-only copy of another honeyamp user store in one transaction.
    /// Older schemas contribute the tables they have, with no timestamps on old values.
    pub fn merge_from(&mut self, path: impl AsRef<Path>) -> Result<MergeReport, StoreError> {
        let path = path.as_ref();
        let uri = sqlite_read_only_uri(path)?;
        self.conn.execute("ATTACH DATABASE ?1 AS incoming", [uri])?;
        let merged = merge_attached(&mut self.conn, path);
        let detached = self.conn.execute_batch("DETACH DATABASE incoming");
        merged.and_then(|report| {
            detached?;
            Ok(report)
        })
    }
}

fn merge_attached(conn: &mut Connection, path: &Path) -> Result<MergeReport, StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read the source schema first so the header and data refer to the same snapshot.
    let _: i64 = tx.query_row("SELECT COUNT(*) FROM incoming.sqlite_schema", [], |row| row.get(0))?;
    let application_id: i32 = tx.query_row("PRAGMA incoming.application_id", [], |row| row.get(0))?;
    let version: i64 = tx.query_row("PRAGMA incoming.user_version", [], |row| row.get(0))?;
    if application_id != APPLICATION_ID || version < 1 {
        return Err(StoreError::ForeignDatabase { path: path.to_path_buf() });
    }
    if version > SCHEMA_VERSION {
        return Err(StoreError::NewerSchema { path: path.to_path_buf(), found: version, supported: SCHEMA_VERSION });
    }

    let now = SystemTime::now();
    let (plays, duplicate_plays) = merge_plays(&tx, version)?;
    let mut report =
        MergeReport { plays, duplicate_plays, lyric_offsets: merge_offsets(&tx, version)?, ..Default::default() };
    if version >= 2 {
        (report.settings, report.command_scores) = merge_settings(&tx, version, now)?;
    }
    if version >= 3 {
        report.search_picks = merge_picks(&tx, now)?;
    }
    tx.commit()?;
    Ok(report)
}

fn merge_plays(tx: &Connection, version: i64) -> Result<(usize, usize), StoreError> {
    let event_id = if version >= 5 { "p.event_id" } else { "NULL" };
    let merged = tx.execute(
        &format!(
            "WITH normalised AS (
                 SELECT COALESCE(t.new_key, p.track_key) AS track, COALESCE(a.new_key, p.album_key) AS album,
                        p.started_at_ms AS started, p.heard_ms AS heard, p.id, {event_id} AS event_id
                 FROM incoming.plays p
                 LEFT JOIN main.key_moves t ON t.kind = 'track' AND t.old_key = p.track_key
                 LEFT JOIN main.key_moves a ON a.kind = 'album' AND a.old_key = p.album_key
             ), unique_plays AS (
                 SELECT track, album, started, heard, event_id,
                        ROW_NUMBER() OVER (PARTITION BY track, started, event_id ORDER BY heard DESC, id) AS rank
                 FROM normalised
             )
             INSERT INTO main.plays(track_key, album_key, started_at_ms, heard_ms, event_id)
             SELECT track, album, started, heard, event_id FROM unique_plays src
             WHERE src.event_id IS NOT NULL OR (src.rank = 1 AND NOT EXISTS (
                 SELECT 1 FROM main.plays local WHERE local.event_id IS NULL
                     AND local.track_key = src.track AND local.started_at_ms = src.started
             ))
             ON CONFLICT(event_id) WHERE event_id IS NOT NULL DO NOTHING"
        ),
        [],
    )?;
    let total: i64 = tx.query_row("SELECT COUNT(*) FROM incoming.plays", [], |row| row.get(0))?;
    let total = usize::try_from(total).map_err(|_| StoreError::TimeOutOfRange)?;
    Ok((merged, total - merged))
}

fn merge_offsets(tx: &Connection, version: i64) -> Result<usize, StoreError> {
    let timestamp = if version >= 4 { "src.updated_at_ms" } else { "0" };
    Ok(tx.execute(
        &format!(
            "INSERT INTO main.lyric_offsets(track_key, offset_ms, updated_at_ms)
             SELECT COALESCE(t.new_key, src.track_key), src.offset_ms, {timestamp}
             FROM incoming.lyric_offsets src
             LEFT JOIN main.key_moves t ON t.kind = 'track' AND t.old_key = src.track_key
             WHERE true
             ORDER BY src.track_key = COALESCE(t.new_key, src.track_key) DESC, src.track_key
             ON CONFLICT(track_key) DO UPDATE SET offset_ms = excluded.offset_ms, updated_at_ms = excluded.updated_at_ms
             WHERE excluded.updated_at_ms > lyric_offsets.updated_at_ms"
        ),
        [],
    )?)
}

fn merge_settings(tx: &Connection, version: i64, now: SystemTime) -> Result<(usize, usize), StoreError> {
    let timestamp = if version >= 4 { "updated_at_ms" } else { "0" };
    let mut entries = tx.prepare(&format!("SELECT key, value, {timestamp} FROM incoming.settings"))?;
    let mut rows = entries.query([])?;
    let mut settings = 0;
    let mut command_scores = 0;
    let mut save = tx.prepare(
        "INSERT INTO main.settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms
         WHERE excluded.updated_at_ms > settings.updated_at_ms",
    )?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let value: String = row.get(1)?;
        let at: i64 = row.get(2)?;
        if key == COMMAND_USAGE_SETTING {
            let text: Option<String> =
                tx.query_row("SELECT value FROM main.settings WHERE key = ?1", [&key], |r| r.get(0)).optional()?;
            let mut local = text.as_deref().map(CommandUsage::from_setting).unwrap_or_default();
            command_scores = local.merge_max(CommandUsage::from_setting(&value), now);
            if command_scores > 0 {
                tx.execute(
                    "INSERT INTO main.settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms",
                    params![key, local.to_setting(), time_to_millis(now)?],
                )?;
            }
        } else if portable_setting(&key) {
            settings += save.execute(params![key, value, at])?;
        }
    }
    Ok((settings, command_scores))
}

fn merge_picks(tx: &Connection, now: SystemTime) -> Result<usize, StoreError> {
    let mut incoming = tx.prepare(
        "SELECT src.query, CASE WHEN move.new_key IS NULL THEN src.target ELSE move.kind || ':' || move.new_key END,
                src.weight, src.picked_at_ms
         FROM incoming.search_picks src
         LEFT JOIN main.key_moves move
           ON move.kind = substr(src.target, 1, instr(src.target, ':') - 1)
           AND move.old_key = substr(src.target, instr(src.target, ':') + 1)
         ORDER BY move.new_key IS NOT NULL, src.target",
    )?;
    let mut rows = incoming.query([])?;
    let mut read = tx.prepare("SELECT weight, picked_at_ms FROM main.search_picks WHERE query = ?1 AND target = ?2")?;
    let mut write = tx.prepare(
        "INSERT INTO main.search_picks(query, target, weight, picked_at_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(query, target) DO UPDATE SET weight = excluded.weight, picked_at_ms = excluded.picked_at_ms",
    )?;
    let mut merged = 0;
    let weight_at = |weight, at| -> Result<f64, StoreError> {
        let pick = SearchPick { query: String::new(), target: String::new(), weight, picked_at: millis_to_time(at)? };
        Ok(pick.weight_at(now))
    };
    while let Some(row) = rows.next()? {
        let query: String = row.get(0)?;
        let target: String = row.get(1)?;
        let weight: f64 = row.get(2)?;
        let at: i64 = row.get(3)?;
        if !weight.is_finite() || weight <= 0.0 {
            continue;
        }
        let local: Option<(f64, i64)> = read.query_row([&query, &target], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        if let Some((local_weight, local_at)) = local
            && weight_at(local_weight, local_at)? >= weight_at(weight, at)?
        {
            continue;
        }
        merged += write.execute(params![query, target, weight, at])?;
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(track: &str, album: &str, at: u64) -> Play {
        Play {
            track_key: track.to_string(),
            album_key: album.to_string(),
            started_at: UNIX_EPOCH + Duration::from_millis(at),
            heard: Duration::from_secs(30),
        }
    }

    fn offset(store: &UserStore, key: &str, value: i64, at: i64) {
        store
            .conn
            .execute(
                "INSERT INTO lyric_offsets(track_key, offset_ms, updated_at_ms) VALUES (?1, ?2, ?3)",
                params![key, value, at],
            )
            .unwrap();
    }

    #[test]
    fn merges_divergent_copies_and_can_repeat_the_merge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other # 100%.sqlite");
        let mut local = UserStore::open(dir.path().join("local.sqlite")).unwrap();
        let mut source = UserStore::open(&path).unwrap();
        let session = |second| Session {
            queue: QueueSnapshot {
                entries: Vec::new(),
                order: Vec::new(),
                cursor: Cursor::Gap(0),
                shuffle: Shuffle::Off,
            },
            position: Duration::from_secs(second),
        };
        local.save_session(&session(10)).unwrap();
        source.save_session(&session(20)).unwrap();
        for store in [&local, &source] {
            store.record_play(&play("shared", "album", 100)).unwrap();
            offset(store, "tied", 5, 10);
        }
        local.record_play(&play("local", "album", 200)).unwrap();
        source.record_play(&play("remote", "album", 300)).unwrap();
        offset(&local, "newer", 25, 30);
        offset(&source, "newer", 10, 20);
        offset(&local, "reset", 80, 10);
        offset(&source, "reset", 0, 20);
        source.conn.execute("UPDATE lyric_offsets SET offset_ms = 9 WHERE track_key = 'tied'", []).unwrap();
        source.set_setting("ui.waveform", "false").unwrap();
        for key in [
            "volume",
            "muted",
            "output_delay_correction:device",
            "ui.window_frame",
            "ui.browse_state",
            "ui.fps.spectrum",
            "ui.power",
            "ui.zoom",
            "network",
            "unknown",
        ] {
            local.set_setting(key, "local").unwrap();
            source.set_setting(key, "source").unwrap();
        }
        local.set_setting("ui.format_info", "true").unwrap();
        source.set_setting("ui.format_info", "false").unwrap();
        source
            .conn
            .execute("UPDATE settings SET updated_at_ms = updated_at_ms + 1000 WHERE key = 'ui.format_info'", [])
            .unwrap();
        let now = SystemTime::now();
        let pick = |weight, picked_at| SearchPick { query: "q".into(), target: "track:x".into(), weight, picked_at };
        local.save_search_pick(&pick(4.0, now - SearchPick::HALF_LIFE)).unwrap();
        source.save_search_pick(&pick(3.0, now)).unwrap();
        let mut usage = CommandUsage::default();
        for _ in 0..4 {
            usage.record("next", now - crate::command::usage::HALF_LIFE);
        }
        local.set_setting(COMMAND_USAGE_SETTING, &usage.to_setting()).unwrap();
        let mut usage = CommandUsage::default();
        for _ in 0..3 {
            usage.record("next", now);
        }
        usage.record("previous", now);
        source.set_setting(COMMAND_USAGE_SETTING, &usage.to_setting()).unwrap();
        drop(source);
        let original = std::fs::read(&path).unwrap();

        assert_eq!(
            local.merge_from(&path).unwrap(),
            MergeReport {
                plays: 1,
                duplicate_plays: 1,
                lyric_offsets: 1,
                search_picks: 1,
                command_scores: 2,
                settings: 2
            },
        );
        assert_eq!(local.album_play_count("album").unwrap(), 3);
        assert_eq!(local.load_session().unwrap(), Some(session(10)));
        assert_eq!(local.lyric_offset("tied").unwrap(), 5);
        assert_eq!(local.lyric_offset("newer").unwrap(), 25);
        assert_eq!(local.lyric_offset("reset").unwrap(), 0);
        assert_eq!(local.setting("ui.waveform").unwrap().as_deref(), Some("false"));
        assert_eq!(local.setting("ui.format_info").unwrap().as_deref(), Some("false"));
        for key in [
            "volume",
            "muted",
            "output_delay_correction:device",
            "ui.window_frame",
            "ui.browse_state",
            "ui.fps.spectrum",
            "ui.power",
            "ui.zoom",
            "network",
            "unknown",
        ] {
            assert_eq!(local.setting(key).unwrap().as_deref(), Some("local"), "{key}");
        }
        assert_eq!(local.search_picks().unwrap()[0].weight, 3.0);
        let usage = CommandUsage::from_setting(&local.setting(COMMAND_USAGE_SETTING).unwrap().unwrap());
        assert_eq!(usage.top(3, now), ["next", "previous"]);
        assert!((usage.line_score("next", now) - 3.0).abs() < 1e-6);
        assert_eq!(local.merge_from(&path).unwrap(), MergeReport { duplicate_plays: 2, ..Default::default() });
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn rejects_foreign_and_future_stores_and_detaches_after_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.sqlite");
        let source = UserStore::open(&path).unwrap();
        let mut local = UserStore::open(":memory:").unwrap();
        source.record_play(&play("track", "album", 100)).unwrap();
        source.conn.pragma_update(None, "application_id", 9).unwrap();
        assert!(matches!(local.merge_from(&path), Err(StoreError::ForeignDatabase { .. })));
        source.conn.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        source.conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
        assert!(matches!(local.merge_from(&path), Err(StoreError::NewerSchema { .. })));

        source.conn.pragma_update(None, "user_version", SCHEMA_VERSION).unwrap();
        source.conn.execute_batch("ALTER TABLE lyric_offsets RENAME TO invalid_schema").unwrap();
        assert!(local.merge_from(&path).is_err());
        assert_eq!(local.track_play_count("track").unwrap(), 0, "partial merge rolled back");
        source.conn.execute_batch("ALTER TABLE invalid_schema RENAME TO lyric_offsets").unwrap();
        assert_eq!(local.merge_from(path).unwrap().plays, 1);
    }

    #[test]
    fn old_schema_rows_follow_the_keys_already_migrated_locally() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.sqlite");
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch(MIGRATIONS[0]).unwrap();
        raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        raw.pragma_update(None, "user_version", 1).unwrap();
        let old_track = TrackKey::from_names("Artist", "Album", 1, Some(1), "Song");
        let old_album = AlbumKey::from_names("Artist", "Album");
        let mbid = honeyamp_library::Mbid::parse("8a1b37fd-2856-40c9-92d9-522a68d44cbb").unwrap();
        let track = TrackKey::from_mbid(mbid);
        let album = AlbumKey::from_mbid(mbid);
        raw.execute(
            "INSERT INTO plays(track_key, album_key, started_at_ms, heard_ms) VALUES (?1, ?2, 100, 30)",
            [old_track.to_string(), old_album.to_string()],
        )
        .unwrap();
        raw.execute("INSERT INTO lyric_offsets VALUES (?1, 200)", [old_track.to_string()]).unwrap();
        let mut local = UserStore::open(":memory:").unwrap();
        local
            .move_keys(&KeyMoves {
                tracks: vec![(old_track, track)],
                albums: vec![(old_album, album)],
                ..Default::default()
            })
            .unwrap();
        let report = local.merge_from(&path).unwrap();
        assert_eq!((report.plays, report.lyric_offsets), (1, 1));
        assert_eq!(local.track_play_count(&track.to_string()).unwrap(), 1);
        assert_eq!(local.album_play_count(&album.to_string()).unwrap(), 1);
        assert_eq!(local.lyric_offset(&track.to_string()).unwrap(), 200);
        assert_eq!(local.track_play_count(&old_track.to_string()).unwrap(), 0);
        assert_eq!(local.merge_from(&path).unwrap(), MergeReport { duplicate_plays: 1, ..Default::default() });
        let version: i64 = raw.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 1);
    }
}
