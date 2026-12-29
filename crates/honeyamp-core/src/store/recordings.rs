//! Remember the sound of FLACs that the profile still refers to. The queue
//! and playlists can outlive both of the rebuildable library indexes.

use honeyamp_library::{SavedRecording, TrackKey};

use super::{StoreError, UserStore};
use crate::catalog::Catalog;

// Keep these sparse rows in settings so older releases can open the same profile.
// Do the set difference in SQLite. An unchanged collection needs no writes.
const CHANGES: &str = "
    WITH used(track) AS (
        SELECT track_key FROM session_entries WHERE remote_json IS NULL
        UNION SELECT track_key FROM playlist_entries WHERE provider IS NULL
        UNION SELECT track_key FROM plays
        UNION SELECT track_key FROM lyric_offsets
        UNION SELECT substr(key, length('lyrics_source:') + 1) FROM settings WHERE key GLOB 'lyrics_source:*'
        UNION SELECT substr(target, length('track:') + 1) FROM search_picks WHERE target GLOB 'track:*'
    ), saved(track) AS (
        SELECT substr(key, length('flac:') + 1) FROM settings WHERE key GLOB 'flac:*'
    )
    SELECT track, 1 FROM used WHERE track NOT IN saved
    UNION ALL SELECT track, 0 FROM saved WHERE track NOT IN used";

impl UserStore {
    /// Called by the writer after the final session save, never on a playback tick.
    pub(crate) fn remember_recordings(&mut self, catalog: &Catalog) -> Result<(), StoreError> {
        if catalog.library().missing_recordings().is_empty()
            && !catalog.library().tracks.iter().any(|t| t.flac_signature.is_some())
            && !self.conn.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key GLOB 'flac:*')", [], |row| {
                row.get::<_, bool>(0)
            })?
        {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        let changes = tx
            .prepare(CHANGES)?
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        {
            let mut remove = tx.prepare("DELETE FROM settings WHERE key = 'flac:' || ?1")?;
            let mut insert = tx.prepare("INSERT INTO settings (key, value) VALUES ('flac:' || ?1, ?2)")?;
            for (key, add) in changes {
                if !add {
                    remove.execute([&key])?;
                } else if let Ok(track) = key.parse()
                    && let Some(recording) = catalog.saved_recording(track)
                    && let Ok(value) = serde_json::to_string(&recording)
                {
                    insert.execute([&key, &value])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Read off the player thread, at most once per run with file changes.
    pub(crate) fn saved_recordings(&self) -> Result<Vec<(TrackKey, SavedRecording)>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT key, value FROM settings WHERE key GLOB 'flac:*'")?;
        let mut rows = stmt.query([])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let value: String = row.get(1)?;
            if let Some(key) = key.strip_prefix("flac:").and_then(|s| s.parse().ok())
                && let Ok(saved) = serde_json::from_str(&value)
            {
                entries.push((key, saved));
            }
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testlib::{AlbumSpec, library};
    use honeyamp_library::{Codec, Mbid};
    use std::sync::Arc;

    fn collection() -> Catalog {
        let catalog = library(&[AlbumSpec::new("Dusk", "Juniper", 2004)
            .tracks(&["One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"])]);
        let mut library = catalog.library().as_ref().clone();
        for (i, track) in library.tracks.iter_mut().enumerate().take(8) {
            track.audio.codec = Codec::Flac;
            track.flac_signature = Some([u8::try_from(i + 1).unwrap(); 16]);
        }
        library.tracks[7].release_track_mbid = Some(Mbid([1; 16]));
        Catalog::new(Arc::new(library))
    }

    #[test]
    fn only_remember_flacs_the_profile_still_uses() {
        let mut store = UserStore::open(":memory:").unwrap();
        let catalog = collection();
        let keys: Vec<_> = catalog.library().tracks.iter().map(|t| t.key).collect();
        let key = |n: usize| keys[n].to_string();
        store
            .conn
            .execute(
                "INSERT INTO session_entries(library, list_index, play_position, track_key, album_key, path)
             VALUES ('',0,0,?1,'album','file'), ('',1,1,?1,'album','file')",
                [key(0)],
            )
            .unwrap();
        store.conn.execute("INSERT INTO playlists(name) VALUES ('Return')", []).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO playlist_entries(playlist_id, position, provider, track_key)
             VALUES (1,0,NULL,?1), (1,1,'service',?2)",
                [key(1), key(6)],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO plays(track_key, album_key, started_at_ms, heard_ms) VALUES (?1,'album',1,1)",
                [key(2)],
            )
            .unwrap();
        for index in [3, 7, 8] {
            store.set_lyric_offset(&key(index), 750).unwrap();
        }
        store.set_setting(&super::super::lyrics_source_setting(&key(4)), "local").unwrap();
        store.conn.execute("INSERT INTO search_picks VALUES ('query','track:' || ?1,1,0)", [key(5)]).unwrap();
        store.remember_recordings(&catalog).unwrap();
        let mut saved: Vec<_> = store.saved_recordings().unwrap().into_iter().map(|(key, _)| key).collect();
        saved.sort_unstable();
        let mut expected = keys[..6].to_vec();
        expected.sort_unstable();
        assert_eq!(saved, expected);

        let writes = store.conn.total_changes();
        store.remember_recordings(&catalog).unwrap();
        assert_eq!(store.conn.total_changes(), writes);
        store.conn.execute("DELETE FROM session_entries", []).unwrap();
        let offline = Catalog::new(Arc::default());
        store.remember_recordings(&offline).unwrap();
        let remaining = store.saved_recordings().unwrap();
        assert_eq!(remaining.len(), 5);
        assert!(remaining.iter().all(|(k, _)| *k != keys[0]));
    }
}
