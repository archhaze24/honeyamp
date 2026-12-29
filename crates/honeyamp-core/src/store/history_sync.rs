//! Durable publication and import of individual listening events.

use super::*;
use crate::history_sync::Event;

// The play itself is the outbox row. A single insert makes its ID and pending
// destination durable together. Keep the original keys until acknowledgment:
// a retag between publication and retry must not change the journal record.
pub(super) const MIGRATION: &str = "
ALTER TABLE plays ADD COLUMN event_id TEXT
    CHECK (event_id IS NULL OR (length(event_id) = 32 AND event_id NOT GLOB '*[^0-9a-f]*'));
ALTER TABLE plays ADD COLUMN publish_to TEXT;
ALTER TABLE plays ADD COLUMN pending_track_key TEXT;
ALTER TABLE plays ADD COLUMN pending_album_key TEXT;
CREATE UNIQUE INDEX plays_by_event ON plays(event_id) WHERE event_id IS NOT NULL;
CREATE INDEX plays_to_publish ON plays(publish_to) WHERE publish_to IS NOT NULL;
";

impl UserStore {
    pub(crate) fn record_synced_play(&self, play: &Play, root: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO plays(track_key, album_key, started_at_ms, heard_ms,
                               event_id, publish_to, pending_track_key, pending_album_key)
             VALUES (?1, ?2, ?3, ?4, lower(hex(randomblob(16))), ?5, ?1, ?2)",
            params![
                play.track_key,
                play.album_key,
                time_to_millis(play.started_at)?,
                duration_to_millis(play.heard)?,
                root
            ],
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pending_plays(&self, root: &str, limit: usize) -> Result<Vec<Event>, StoreError> {
        Ok(self.pending_after(root, 0, limit)?.into_iter().map(|(_, event)| event).collect())
    }

    pub(crate) fn pending_after(&self, root: &str, after: i64, limit: usize) -> Result<Vec<(i64, Event)>, StoreError> {
        let mut pending = self.conn.prepare(
            "SELECT event_id, pending_track_key, pending_album_key, started_at_ms, heard_ms, id
             FROM plays WHERE publish_to = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
        )?;
        let rows = pending.query_map(params![root, after, limit_param(limit)], |row| {
            Ok((
                row.get(5)?,
                Event {
                    id: row.get(0)?,
                    track_key: row.get(1)?,
                    album_key: row.get(2)?,
                    started_at_ms: row.get(3)?,
                    heard_ms: row.get(4)?,
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn mark_published(&self, id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE plays SET publish_to = NULL, pending_track_key = NULL, pending_album_key = NULL
             WHERE event_id = ?1 AND publish_to IS NOT NULL",
            [id],
        )?;
        Ok(())
    }

    pub(crate) fn import_play(&self, event: &Event) -> Result<bool, StoreError> {
        millis_to_time(event.started_at_ms)?;
        if event.heard_ms < 0 {
            return Err(StoreError::TimeOutOfRange);
        }
        let inserted = self.conn.execute(
            "INSERT INTO plays(event_id, track_key, album_key, started_at_ms, heard_ms)
             VALUES (?1,
                     COALESCE((SELECT new_key FROM key_moves WHERE kind = 'track' AND old_key = ?2), ?2),
                     COALESCE((SELECT new_key FROM key_moves WHERE kind = 'album' AND old_key = ?3), ?3),
                     ?4, ?5)
             ON CONFLICT(event_id) WHERE event_id IS NOT NULL DO NOTHING",
            params![event.id, event.track_key, event.album_key, event.started_at_ms, event.heard_ms],
        )?;
        Ok(inserted == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(track: &str, album: &str) -> Play {
        Play {
            track_key: track.into(),
            album_key: album.into(),
            started_at: UNIX_EPOCH + Duration::from_secs(123),
            heard: Duration::from_secs(35),
        }
    }

    #[test]
    fn upgrading_leaves_old_plays_local_and_retries_only_for_their_original_root() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.sqlite");
        let old = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..4] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        old.pragma_update(None, "user_version", 4).unwrap();
        old.execute(
            "INSERT INTO plays(track_key, album_key, started_at_ms, heard_ms) VALUES ('track','album',1,30)",
            [],
        )
        .unwrap();
        drop(old);

        let store = UserStore::open(&path).unwrap();
        let listen = play("track", "album");
        store.record_play(&listen).unwrap();
        store.record_synced_play(&listen, "one").unwrap();
        store.record_synced_play(&listen, "two").unwrap();
        let pending = store.pending_plays("one", 10).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id.len(), 32);
        assert!(pending[0].id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(pending[0].started_at_ms, 123_000);
        assert_eq!(pending[0].heard_ms, 35_000);
        drop(store);

        let store = UserStore::open(&path).unwrap();
        assert_eq!(store.pending_plays("one", 10).unwrap(), pending);
        assert!(!store.import_play(&pending[0]).unwrap());
        store.mark_published(&pending[0].id).unwrap();
        drop(store);
        let store = UserStore::open(&path).unwrap();
        assert!(store.pending_plays("one", 10).unwrap().is_empty());
        assert_eq!(store.pending_plays("two", 10).unwrap().len(), 1);
        assert!(!store.import_play(&pending[0]).unwrap());
        assert_eq!(store.track_play_count("track").unwrap(), 4);
    }

    #[test]
    fn invalid_events_do_not_claim_an_id_or_add_a_play() {
        let store = UserStore::open(":memory:").unwrap();
        let event = Event {
            id: "0123456789abcdef".repeat(2),
            track_key: "track".into(),
            album_key: "album".into(),
            started_at_ms: 123_000,
            heard_ms: 35_000,
        };
        assert!(store.import_play(&Event { started_at_ms: -1, ..event.clone() }).is_err());
        assert!(store.import_play(&Event { heard_ms: -1, ..event.clone() }).is_err());
        assert!(store.import_play(&Event { id: "g".repeat(32), ..event.clone() }).is_err());
        assert!(store.import_play(&event).unwrap());
        assert_eq!(store.recent_plays(10).unwrap(), [play("track", "album")]);
    }

    #[test]
    fn retagging_preserves_distinct_ids_and_the_unacknowledged_payload() {
        let mut local = UserStore::open(":memory:").unwrap();
        let remote = UserStore::open(":memory:").unwrap();
        let old_track = TrackKey::from_names("Artist", "Album", 1, Some(1), "Song");
        let old_album = AlbumKey::from_names("Artist", "Album");
        let mbid = honeyamp_library::Mbid::parse("8a1b37fd-2856-40c9-92d9-522a68d44cbb").unwrap();
        let track = TrackKey::from_mbid(mbid);
        let album = AlbumKey::from_mbid(mbid);
        let old = play(&old_track.to_string(), &old_album.to_string());
        let new = play(&track.to_string(), &album.to_string());
        local.record_synced_play(&old, "root").unwrap();
        let pending = local.pending_plays("root", 1).unwrap();
        remote.record_synced_play(&new, "root").unwrap();
        remote.record_synced_play(&old, "root").unwrap();
        let incoming = remote.pending_plays("root", 2).unwrap();
        assert!(local.import_play(&incoming[0]).unwrap());
        local
            .move_keys(&KeyMoves {
                tracks: vec![(old_track, track)],
                albums: vec![(old_album, album)],
                ..Default::default()
            })
            .unwrap();
        assert!(local.import_play(&incoming[1]).unwrap());
        assert!(!local.import_play(&incoming[1]).unwrap());
        assert_eq!(local.pending_plays("root", 10).unwrap(), pending);
        assert_eq!(local.recent_plays(10).unwrap(), vec![new; 3]);
        assert!(remote.import_play(&pending[0]).unwrap());
        assert_eq!(remote.pending_plays("root", 10).unwrap(), incoming);
    }

    #[test]
    fn manual_merge_carries_ids_but_never_copies_publication_requests() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.sqlite");
        let second = dir.path().join("second.sqlite");
        let source = UserStore::open(&path).unwrap();
        let listen = play("track", "album");
        for _ in 0..2 {
            source.record_play(&listen).unwrap();
            source.record_synced_play(&listen, "one").unwrap();
        }
        let events = source.pending_plays("one", 10).unwrap();
        assert_ne!(events[0].id, events[1].id);
        drop(source);
        let mut local = UserStore::open(&second).unwrap();
        assert!(local.import_play(&events[0]).unwrap());
        let report = local.merge_from(&path).unwrap();
        assert_eq!((report.plays, report.duplicate_plays), (2, 2));
        assert_eq!(local.merge_from(&path).unwrap().duplicate_plays, 4);
        assert!(local.pending_plays("one", 10).unwrap().is_empty());
        drop(local);

        let mut third = UserStore::open(":memory:").unwrap();
        assert_eq!(third.merge_from(&second).unwrap().plays, 3);
        for event in events {
            assert!(!third.import_play(&event).unwrap());
        }
        assert_eq!(third.album_play_count("album").unwrap(), 3);
    }
}
