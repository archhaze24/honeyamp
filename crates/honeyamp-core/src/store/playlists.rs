//! Local playlists. Play history sync and user data merges leave these tables alone.
//! A playlist entry identifies one occurrence of a track, including duplicates.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{StoreError, TrackKey, UserStore};

mod covers;
mod rules;
pub use covers::{CoverLayer, MAX_PLAYLIST_COVER_BYTES, decode_playlist_cover};
pub(super) use rules::RULE_MIGRATION;

// Keep existing lists, including mixed ones, in the local library. A provider
// can change its package digest without losing its playlists.
pub(super) const LIBRARY_MIGRATION: &str = "
ALTER TABLE playlists ADD COLUMN library TEXT CHECK (library IS NULL OR length(library) > 0);
CREATE INDEX playlists_by_library ON playlists(library);
";

pub(super) const COVER_MIGRATION: &str = "
CREATE TABLE playlist_covers(
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    user_selected INTEGER NOT NULL CHECK (user_selected IN (0, 1)),
    image BLOB NOT NULL,
    PRIMARY KEY (playlist_id, user_selected)) WITHOUT ROWID;
";

// A deleted playlist or entry must never acquire the identity of a later one.
// NULL provider denotes a library track, so every provider name remains available.
pub(super) const MIGRATION: &str = "
CREATE TABLE playlists(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL CHECK (length(name) > 0),
    revision INTEGER NOT NULL DEFAULT 1 CHECK (typeof(revision) = 'integer' AND revision > 0));
CREATE TABLE playlist_entries(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id INTEGER NOT NULL REFERENCES playlists(id),
    position INTEGER NOT NULL,
    provider TEXT CHECK (provider IS NULL OR length(provider) > 0),
    track_key TEXT NOT NULL CHECK (length(track_key) > 0),
    UNIQUE(playlist_id, position));
CREATE INDEX playlist_local_tracks ON playlist_entries(track_key, playlist_id) WHERE provider IS NULL;
";

/// A track remains in its playlist even while the source is unavailable.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PlaylistTrack {
    Local(TrackKey),
    Provider { provider: String, id: String },
    Stream(std::sync::Arc<crate::net::playback::Remote>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistEntry {
    pub id: i64,
    pub track: PlaylistTrack,
}

/// Reorder by entry ID or add a new occurrence. Omitted entries are removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistItem {
    Existing(i64),
    New(PlaylistTrack),
}

/// Names can repeat. The ID survives renaming and reordering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub revision: i64,
    pub entry_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    pub summary: PlaylistSummary,
    pub entries: Vec<PlaylistEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum PlaylistError {
    #[error("playlists are disabled")]
    Disabled,
    #[error("playlist no longer exists")]
    NotFound,
    #[error("the playlist has changed since it was opened")]
    Stale,
    #[error("playlist rule quota exceeded")]
    RuleQuota,
    #[error("a playlist needs a name")]
    InvalidName,
    #[error("use a JPEG or PNG up to 8 MiB and 4096 pixels per side")]
    InvalidCover,
    #[error("the provider and track ID must both be present")]
    InvalidTrack,
    #[error("playlist entry {0} is unknown or repeated")]
    InvalidEntry(i64),
    #[error("invalid local track key in playlist")]
    InvalidKey,
    #[error("playlist database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// Access to the playlist feature for one user store.
pub struct Playlists<'a> {
    conn: Option<&'a mut Connection>,
    library: Option<&'a str>,
}

impl UserStore {
    /// Disabling access leaves every playlist intact.
    pub fn playlists(&mut self, enabled: bool) -> Playlists<'_> {
        self.playlists_for(enabled, None)
    }

    /// None selects local playlists. Other libraries use their stable provider ID.
    pub fn playlists_for<'a>(&'a mut self, enabled: bool, library: Option<&'a str>) -> Playlists<'a> {
        Playlists { conn: enabled.then_some(&mut self.conn), library }
    }
}

fn name_of(name: &str) -> Result<&str, PlaylistError> {
    let name = name.trim();
    if name.is_empty() || name.contains('\0') {
        return Err(PlaylistError::InvalidName);
    }
    Ok(name)
}

const SUMMARY: &str = "SELECT id, name, revision,
    (SELECT COUNT(*) FROM playlist_entries WHERE playlist_id = playlists.id)
    FROM playlists WHERE library IS ?1";

fn summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<PlaylistSummary> {
    Ok(PlaylistSummary {
        id: row.get(0)?,
        name: row.get(1)?,
        revision: row.get(2)?,
        entry_count: row.get::<_, i64>(3)? as usize,
    })
}

fn read(tx: &Transaction<'_>, library: Option<&str>, id: i64) -> Result<Playlist, PlaylistError> {
    let summary = tx
        .query_row(&format!("{SUMMARY} AND id = ?2"), params![library, id], summary)
        .optional()?
        .ok_or(PlaylistError::NotFound)?;
    let mut statement = tx.prepare(
        "SELECT id, provider, track_key, remote_json FROM playlist_entries WHERE playlist_id = ?1 ORDER BY position",
    )?;
    let mut entries = Vec::with_capacity(summary.entry_count);
    let mut rows = statement.query([id])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(2)?;
        let track = match row.get::<_, Option<String>>(1)? {
            Some(provider) => {
                if let Some(data) = row.get::<_, Option<String>>(3)? {
                    let item: crate::net::playback::Remote =
                        serde_json::from_str(&data).map_err(|_| PlaylistError::InvalidTrack)?;
                    if item.id != key || item.provider != provider {
                        return Err(PlaylistError::InvalidTrack);
                    }
                    PlaylistTrack::Stream(item.into())
                } else {
                    PlaylistTrack::Provider { provider, id: key }
                }
            }
            None => PlaylistTrack::Local(key.parse().map_err(|_| PlaylistError::InvalidKey)?),
        };
        entries.push(PlaylistEntry { id: row.get(0)?, track });
    }
    Ok(Playlist { summary, entries })
}

fn insert_list(tx: &Transaction<'_>, library: Option<&str>, name: &str) -> Result<i64, PlaylistError> {
    Ok(tx.query_row(
        "INSERT INTO playlists(name, library) VALUES (?1, ?2) RETURNING id",
        params![name_of(name)?, library],
        |row| row.get(0),
    )?)
}

fn insert_tracks<'a>(
    tx: &Transaction<'_>,
    id: i64,
    tracks: impl Iterator<Item = (usize, &'a PlaylistTrack)>,
) -> Result<(), PlaylistError> {
    let mut insert = tx.prepare(
        "INSERT INTO playlist_entries(playlist_id, position, provider, track_key, remote_json)
         VALUES (?1, ?2, ?3, CASE WHEN ?3 IS NULL THEN
            COALESCE((SELECT new_key FROM key_moves WHERE kind = 'track' AND old_key = ?4), ?4)
            ELSE ?4 END, ?5)",
    )?;
    for (position, track) in tracks {
        match track {
            PlaylistTrack::Local(key) => {
                insert.execute(params![id, position as i64, None::<&str>, key.to_string(), None::<&str>])?;
            }
            PlaylistTrack::Provider { provider, id: key } => {
                if [provider, key].iter().any(|text| text.trim().is_empty() || text.contains('\0')) {
                    return Err(PlaylistError::InvalidTrack);
                }
                insert.execute(params![id, position as i64, provider, key, None::<&str>])?;
            }
            PlaylistTrack::Stream(remote) => {
                let data = serde_json::to_string(remote.as_ref()).map_err(|_| PlaylistError::InvalidTrack)?;
                insert.execute(params![id, position as i64, remote.provider, remote.id, data])?;
            }
        }
    }
    Ok(())
}

impl Playlists<'_> {
    fn connection(&mut self) -> Result<&mut Connection, PlaylistError> {
        self.conn.as_deref_mut().ok_or(PlaylistError::Disabled)
    }

    /// Check the revision under the write lock, before touching any entries.
    fn begin(&mut self, id: i64, revision: i64) -> Result<Transaction<'_>, PlaylistError> {
        let library = self.library;
        let tx = self.connection()?.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i64 = tx
            .query_row("SELECT revision FROM playlists WHERE id = ?1 AND library IS ?2", params![id, library], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or(PlaylistError::NotFound)?;
        if current != revision {
            return Err(PlaylistError::Stale);
        }
        Ok(tx)
    }

    /// Summaries in creation order, with no need to read track metadata.
    pub fn list(&self) -> Result<Vec<PlaylistSummary>, PlaylistError> {
        let conn = self.conn.as_deref().ok_or(PlaylistError::Disabled)?;
        let mut statement = conn.prepare(&format!("{SUMMARY} ORDER BY id"))?;
        Ok(statement.query_map([self.library], summary)?.collect::<Result<_, _>>()?)
    }

    /// Read the revision and its entries in one snapshot.
    pub fn get(&mut self, id: i64) -> Result<Playlist, PlaylistError> {
        let library = self.library;
        let tx = self.connection()?.transaction()?;
        let playlist = read(&tx, library, id)?;
        tx.commit()?;
        Ok(playlist)
    }

    pub fn create(&mut self, name: &str) -> Result<Playlist, PlaylistError> {
        self.create_with_tracks(name, &[])
    }

    /// Create the playlist and its initial entries in a single revision.
    pub fn create_with_tracks(&mut self, name: &str, tracks: &[PlaylistTrack]) -> Result<Playlist, PlaylistError> {
        let library = self.library;
        let tx = self.connection()?.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = insert_list(&tx, library, name)?;
        insert_tracks(&tx, id, tracks.iter().enumerate())?;
        let playlist = read(&tx, library, id)?;
        tx.commit()?;
        Ok(playlist)
    }

    /// Import the keys just read from the saved files. A track can reappear with
    /// its old key after a retag, so only ordinary edits follow past key moves.
    /// A retry reuses an identical list. Cancellation rolls back the entire import.
    pub fn import_scanned(
        &mut self,
        name: &str,
        tracks: &[TrackKey],
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<i64>, PlaylistError> {
        let name = name_of(name)?;
        if tracks.is_empty() {
            return Err(PlaylistError::InvalidTrack);
        }
        let library = self.library;
        let tx = self.connection()?.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut candidates = tx.prepare(&format!("{SUMMARY} AND name = ?2"))?;
            for candidate in candidates.query_map(params![library, name], summary)? {
                if cancelled() {
                    return Ok(None);
                }
                let candidate = candidate?;
                if candidate.entry_count == tracks.len()
                    && read(&tx, library, candidate.id)?
                        .entries
                        .iter()
                        .zip(tracks)
                        .all(|(entry, key)| entry.track == PlaylistTrack::Local(*key))
                {
                    return Ok(Some(candidate.id));
                }
            }
        }
        let id = insert_list(&tx, library, name)?;
        {
            let mut insert =
                tx.prepare("INSERT INTO playlist_entries(playlist_id, position, track_key) VALUES (?1, ?2, ?3)")?;
            for (position, key) in tracks.iter().enumerate() {
                if cancelled() {
                    return Ok(None);
                }
                insert.execute(params![id, position as i64, key.to_string()])?;
            }
        }
        if cancelled() {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(id))
    }

    /// Append in selection order without rewriting existing entries.
    pub fn append(&mut self, id: i64, revision: i64, tracks: &[PlaylistTrack]) -> Result<Playlist, PlaylistError> {
        let library = self.library;
        let tx = self.begin(id, revision)?;
        if !tracks.is_empty() {
            let start: i64 = tx.query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_entries WHERE playlist_id = ?1",
                [id],
                |row| row.get(0),
            )?;
            insert_tracks(&tx, id, (start as usize..).zip(tracks))?;
            tx.execute("UPDATE playlists SET revision = revision + 1 WHERE id = ?1", [id])?;
        }
        let playlist = read(&tx, library, id)?;
        tx.commit()?;
        Ok(playlist)
    }

    pub fn rename(&mut self, id: i64, revision: i64, name: &str) -> Result<Playlist, PlaylistError> {
        let library = self.library;
        let tx = self.begin(id, revision)?;
        tx.execute(
            "UPDATE playlists SET name = ?2, revision = revision + 1 WHERE id = ?1",
            params![id, name_of(name)?],
        )?;
        let playlist = read(&tx, library, id)?;
        tx.commit()?;
        Ok(playlist)
    }

    pub fn delete(&mut self, id: i64, revision: i64) -> Result<(), PlaylistError> {
        let tx = self.begin(id, revision)?;
        tx.execute("DELETE FROM playlist_entries WHERE playlist_id = ?1", [id])?;
        tx.execute("DELETE FROM playlists WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Commit the complete desired order. An existing entry must belong to this
    /// playlist and can appear only once. New items may repeat any track.
    pub fn replace_entries(
        &mut self,
        id: i64,
        revision: i64,
        items: &[PlaylistItem],
    ) -> Result<Playlist, PlaylistError> {
        let library = self.library;
        let tx = self.begin(id, revision)?;
        Self::write_entries(&tx, id, items)?;
        tx.execute("UPDATE playlists SET revision = revision + 1 WHERE id = ?1", [id])?;
        let playlist = read(&tx, library, id)?;
        tx.commit()?;
        Ok(playlist)
    }

    fn write_entries(tx: &Transaction<'_>, id: i64, items: &[PlaylistItem]) -> Result<(), PlaylistError> {
        // Park previous positions below zero to allow arbitrary swaps under
        // the unique constraint. Only unclaimed old entries remain there.
        tx.execute("UPDATE playlist_entries SET position = -1 - position WHERE playlist_id = ?1", [id])?;
        {
            let mut retain = tx.prepare(
                "UPDATE playlist_entries SET position = ?3 WHERE playlist_id = ?1 AND id = ?2 AND position < 0",
            )?;
            for (position, item) in items.iter().enumerate() {
                if let PlaylistItem::Existing(entry) = item
                    && retain.execute(params![id, entry, position as i64])? != 1
                {
                    return Err(PlaylistError::InvalidEntry(*entry));
                }
            }
        }
        let additions = items.iter().enumerate().filter_map(|(position, item)| match item {
            PlaylistItem::New(track) => Some((position, track)),
            PlaylistItem::Existing(_) => None,
        });
        insert_tracks(tx, id, additions)?;
        tx.execute("DELETE FROM playlist_entries WHERE playlist_id = ?1 AND position < 0", [id])?;
        Ok(())
    }
}

/// Follow a retag in the library transaction, even if the playlist UI is off.
/// Provider IDs may happen to match a local key and are always left alone.
pub(super) fn move_track(tx: &Transaction<'_>, old: &str, new: &str) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE playlists SET revision = revision + 1 WHERE id IN
         (SELECT playlist_id FROM playlist_entries WHERE provider IS NULL AND track_key = ?1)",
        [old],
    )?;
    tx.execute("UPDATE playlist_entries SET track_key = ?2 WHERE provider IS NULL AND track_key = ?1", [old, new])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{APPLICATION_ID, MIGRATIONS};
    use PlaylistItem::{Existing, New};
    use PlaylistTrack::{Local, Provider};
    use honeyamp_library::KeyMoves;

    fn key(title: &str) -> TrackKey {
        TrackKey::from_names("The Tin Foxes", "Quiet Water", 1, Some(1), title)
    }

    #[test]
    fn create_and_append_preserve_selection_order_and_existing_occurrences() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut lists = store.playlists(true);
        let local = Local(key("One"));
        let remote = Provider { provider: "source".into(), id: "two".into() };
        let initial = [local.clone(), remote.clone(), local.clone()];
        let created = lists.create_with_tracks("Mix", &initial).unwrap();
        let id = created.summary.id;
        assert_eq!(created.summary.revision, 1);
        assert_eq!(created.summary.entry_count, initial.len());
        assert!(created.entries.iter().map(|entry| &entry.track).eq(&initial));
        assert_ne!(created.entries[0].id, created.entries[2].id);
        let added = [remote.clone(), local, remote];
        let updated = lists.append(id, created.summary.revision, &added).unwrap();
        assert_eq!(updated.summary.revision, 2);
        assert_eq!(updated.summary.entry_count, initial.len() + added.len());
        assert_eq!(updated.entries[..initial.len()], created.entries);
        assert!(updated.entries[initial.len()..].iter().map(|entry| &entry.track).eq(&added));
        assert_ne!(updated.entries[3].id, updated.entries[5].id);
        assert_eq!(lists.append(id, updated.summary.revision, &[]).unwrap(), updated);
    }

    #[test]
    fn invalid_track_rolls_back_creation_or_the_whole_append() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut lists = store.playlists(true);
        let tracks = [Local(key("One")), Provider { provider: "source".into(), id: " ".into() }];
        assert!(matches!(lists.create_with_tracks("Mix", &tracks), Err(PlaylistError::InvalidTrack)));
        assert!(lists.list().unwrap().is_empty());
        let saved = lists.create_with_tracks("Mix", &tracks[..1]).unwrap();
        let id = saved.summary.id;
        assert!(matches!(lists.append(id, saved.summary.revision, &tracks), Err(PlaylistError::InvalidTrack)));
        assert_eq!(lists.get(id).unwrap(), saved);
    }

    #[test]
    fn previous_service_picker_lists_move_to_local_once_without_merging_names_or_occurrences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let mut store = UserStore::open(&path).unwrap();
        let local = store.playlists(true).create_with_tracks("Mix", &[Local(key("One"))]).unwrap();
        let track = Provider { provider: "service".into(), id: "two".into() };
        let mut service = store.playlists_for(true, Some("service"));
        let saved = service.create_with_tracks("First", &[track.clone(), track]).unwrap();
        let saved = service.rename(saved.summary.id, saved.summary.revision, "Mix").unwrap();
        store.conn.pragma_update(None, "user_version", 13).unwrap();
        drop(store);

        let mut store = UserStore::open(&path).unwrap();
        let mut lists = store.playlists(true);
        assert_eq!(lists.get(local.summary.id).unwrap(), local);
        assert_eq!(lists.get(saved.summary.id).unwrap(), saved);
        let mut service = store.playlists_for(true, Some("service"));
        assert!(service.list().unwrap().is_empty());
        let new = service.create("API list").unwrap();
        drop(store);

        let mut store = UserStore::open(&path).unwrap();
        assert_eq!(store.playlists(true).list().unwrap().len(), 2);
        assert_eq!(store.playlists_for(true, Some("service")).get(new.summary.id).unwrap(), new);
    }

    #[test]
    fn upgrading_preserves_user_data_and_duplicate_entries_survive_reordering_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let raw = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..5] {
            raw.execute_batch(migration).unwrap();
        }
        raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        raw.pragma_update(None, "user_version", 5).unwrap();
        raw.execute("INSERT INTO settings(key, value) VALUES ('volume', '35')", []).unwrap();
        drop(raw);
        let mut store = UserStore::open(&path).unwrap();
        assert_eq!(store.setting("volume").unwrap().as_deref(), Some("35"));
        let mut lists = store.playlists(true);
        assert!(lists.list().unwrap().is_empty());
        assert!(matches!(lists.create("   "), Err(PlaylistError::InvalidName)));
        let a = lists.create("  Mix  ").unwrap().summary;
        let b = lists.create("Mix").unwrap().summary;
        assert_eq!(a.name, "Mix");
        assert_eq!(lists.list().unwrap(), [a.clone(), b.clone()]);
        let track = Local(key("One"));
        let added = lists.replace_entries(a.id, a.revision, &[New(track.clone()), New(track.clone())]).unwrap();
        let first = &added.entries[0];
        let second = &added.entries[1];
        assert_ne!(first.id, second.id);
        let reordered =
            lists.replace_entries(a.id, added.summary.revision, &[Existing(second.id), Existing(first.id)]).unwrap();
        assert_eq!(reordered.entries, [second.clone(), first.clone()]);
        let renamed = lists.rename(a.id, reordered.summary.revision, "Late").unwrap();
        assert_eq!(renamed.summary.entry_count, 2);
        assert_eq!(renamed.summary.name, "Late");
        drop(store);
        let mut store = UserStore::open(&path).unwrap();
        let mut lists = store.playlists(true);
        assert_eq!(lists.get(a.id).unwrap(), renamed);
        assert_eq!(lists.list().unwrap(), [renamed.summary.clone(), b.clone()]);
        let replaced = lists.replace_entries(a.id, renamed.summary.revision, &[New(track)]).unwrap();
        assert!(replaced.entries[0].id > second.id);
        lists.delete(a.id, replaced.summary.revision).unwrap();
        assert!(matches!(lists.get(a.id), Err(PlaylistError::NotFound)));
        lists.delete(b.id, b.revision).unwrap();
        assert!(lists.create("Mix").unwrap().summary.id > b.id);
    }

    #[test]
    fn stale_writers_and_invalid_entries_leave_the_entire_playlist_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let mut first = UserStore::open(&path).unwrap();
        let mut second = UserStore::open(&path).unwrap();
        let mut lists = first.playlists(true);
        let mut other = second.playlists(true);
        let a = lists.create("A").unwrap().summary;
        let b = lists.create("B").unwrap().summary;
        let stale = other.get(a.id).unwrap().summary;
        let track = New(Local(key("One")));
        let saved = lists.replace_entries(a.id, a.revision, std::slice::from_ref(&track)).unwrap();
        let foreign = lists.replace_entries(b.id, b.revision, std::slice::from_ref(&track)).unwrap();
        assert!(matches!(other.rename(a.id, stale.revision, "Old"), Err(PlaylistError::Stale)));
        assert!(matches!(other.append(a.id, stale.revision, &[Local(key("Two"))]), Err(PlaylistError::Stale)));
        assert!(matches!(other.replace_entries(a.id, stale.revision, &[]), Err(PlaylistError::Stale)));
        assert!(matches!(other.delete(a.id, stale.revision), Err(PlaylistError::Stale)));
        let entry = Existing(saved.entries[0].id);
        for bad in
            [entry.clone(), Existing(foreign.entries[0].id), New(Provider { provider: " ".into(), id: "1".into() })]
        {
            let edit = [track.clone(), entry.clone(), bad];
            assert!(lists.replace_entries(a.id, saved.summary.revision, &edit).is_err());
            assert_eq!(other.get(a.id).unwrap(), saved);
            assert_eq!(other.get(b.id).unwrap(), foreign);
        }
        let empty = lists.replace_entries(a.id, saved.summary.revision, &[]).unwrap();
        assert_eq!(empty.summary.entry_count, 0);
        assert!(empty.entries.is_empty());
    }

    #[test]
    fn disabling_keeps_entries_and_track_moves_only_change_local_keys() {
        let mut store = UserStore::open(":memory:").unwrap();
        let old = key("Old");
        let new = key("New");
        let remote = Provider { provider: "local".into(), id: old.to_string() };
        let mut lists = store.playlists(true);
        let a = lists.create("Mix").unwrap().summary;
        let entries = [New(Local(old)), New(remote.clone()), New(Local(old))];
        let before = lists.replace_entries(a.id, a.revision, &entries).unwrap();
        let mut disabled = store.playlists(false);
        assert!(matches!(disabled.list(), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.get(a.id), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.create("B"), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.create_with_tracks("B", &[Local(old)]), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.append(a.id, before.summary.revision, &[Local(old)]), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.rename(a.id, before.summary.revision, "B"), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.replace_entries(a.id, before.summary.revision, &[]), Err(PlaylistError::Disabled)));
        assert!(matches!(disabled.delete(a.id, before.summary.revision), Err(PlaylistError::Disabled)));
        assert_eq!(store.playlists(true).get(a.id).unwrap(), before);
        store.move_keys(&KeyMoves { tracks: vec![(old, new)], ..Default::default() }).unwrap();
        let mut lists = store.playlists(true);
        let after = lists.get(a.id).unwrap();
        assert_eq!(after.summary.revision, before.summary.revision + 1);
        for (i, expected) in [Local(new), remote, Local(new)].into_iter().enumerate() {
            assert_eq!(after.entries[i].id, before.entries[i].id);
            assert_eq!(after.entries[i].track, expected);
        }
        let added = lists.replace_entries(a.id, after.summary.revision, &[New(Local(old))]).unwrap();
        assert_eq!(added.entries[0].track, Local(new));
    }

    #[test]
    fn a_reused_title_can_be_added_alongside_the_retagged_song() {
        use crate::testlib::{AlbumSpec, library};

        let mut store = UserStore::open(":memory:").unwrap();
        let both = library(&[AlbumSpec::new("Night", "Juniper", 2001).tracks(&["Lullaby", "Berceuse"])]);
        let old = both.library().tracks[0].key;
        let new = both.library().tracks[1].key;
        let id = store.playlists(true).create_with_tracks("Mix", &[Local(old)]).unwrap().summary.id;
        store.move_keys(&KeyMoves { tracks: vec![(old, new)], ..Default::default() }).unwrap();
        store.reclaim_keys(&both).unwrap();
        let mut lists = store.playlists(true);
        let revision = lists.get(id).unwrap().summary.revision;
        let result = lists.append(id, revision, &[Local(old)]).unwrap();
        assert_eq!(result.entries[0].track, Local(new));
        assert_eq!(result.entries[1].track, Local(old));
    }

    #[test]
    fn importing_a_rescanned_key_preserves_occurrences_and_ignores_past_moves() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("lists.sqlite");
        let mut store = UserStore::open(&db).unwrap();
        let old = key("Old");
        let new = key("New");
        store.move_keys(&KeyMoves { tracks: vec![(old, new)], ..Default::default() }).unwrap();
        let mut lists = store.playlists(true);
        let other = lists.create_with_tracks("Mix", &[Local(old), Local(old)]).unwrap();
        assert_eq!(other.entries[0].track, Local(new));
        let tracks = [old, old];
        let calls = std::cell::Cell::new(0);
        let cancelled = || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        };
        assert_eq!(lists.import_scanned("Mix", &tracks, cancelled).unwrap(), None);
        assert_eq!(lists.list().unwrap().len(), 1);
        let id = lists.import_scanned(" Mix ", &tracks, || false).unwrap().unwrap();
        assert_ne!(id, other.summary.id);
        drop(store);
        let mut reopened = UserStore::open(&db).unwrap();
        let mut lists = reopened.playlists(true);
        let saved = lists.get(id).unwrap();
        assert_eq!(lists.import_scanned("Mix", &tracks, || false).unwrap(), Some(id));
        assert_eq!(lists.list().unwrap().len(), 2);
        assert_eq!(lists.get(id).unwrap(), saved);
        assert_eq!(lists.get(other.summary.id).unwrap(), other);
        assert!(saved.entries.iter().map(|e| &e.track).eq([&Local(old), &Local(old)]));
        assert_ne!(saved.entries[0].id, saved.entries[1].id);
    }

    #[test]
    fn merging_history_never_transfers_or_replaces_playlists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.db");
        let mut local = UserStore::open(":memory:").unwrap();
        let own = local.playlists(true).create("Mine").unwrap();
        let mut source = UserStore::open(&path).unwrap();
        source.playlists(true).create("Other").unwrap();
        source.playlists(true).create("Another").unwrap();
        drop(source);
        local.merge_from(path).unwrap();
        assert_eq!(local.playlists(true).list().unwrap(), [own.summary]);
    }
}
