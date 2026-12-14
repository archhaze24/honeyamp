//! Rules belong to playlists. They share the playlist's revision and commit.
use super::{PlaylistError, PlaylistItem, PlaylistSummary, Playlists, SUMMARY, name_of, summary};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

pub(in crate::store) const RULE_MIGRATION: &str = "
CREATE TABLE playlist_rules(
    playlist_id INTEGER PRIMARY KEY REFERENCES playlists(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    revision INTEGER NOT NULL,
    value BLOB NOT NULL);
CREATE INDEX playlist_rules_by_provider ON playlist_rules(provider);
";

impl Playlists<'_> {
    /// Snapshot the managed lists and their current revisions before a refresh.
    pub fn managed(&self, provider: &str) -> Result<Vec<(i64, i64, String)>, PlaylistError> {
        let conn = self.conn.as_deref().ok_or(PlaylistError::Disabled)?;
        let mut query = conn.prepare(
            "SELECT p.id,p.revision,p.name FROM playlist_rules r JOIN playlists p ON p.id=r.playlist_id
             WHERE p.library IS ?1 AND r.provider=?2 ORDER BY p.id",
        )?;
        Ok(query
            .query_map(params![self.library, provider], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// The saved revision predates any manual edits made since the last refresh.
    pub fn rule(&self, provider: &str, id: i64) -> Result<Option<(i64, Vec<u8>)>, PlaylistError> {
        let conn = self.conn.as_deref().ok_or(PlaylistError::Disabled)?;
        Ok(conn
            .query_row(
                "SELECT r.revision,r.value FROM playlist_rules r JOIN playlists p ON p.id=r.playlist_id
                 WHERE p.library IS ?1 AND r.provider=?2 AND p.id=?3",
                params![self.library, provider, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Run no guest code inside the transaction. Recheck cancellation after all
    /// entries have been validated, just before making the change visible.
    pub fn commit_rule(
        &mut self,
        provider: &str,
        target: Option<(i64, i64)>,
        name: Option<&str>,
        items: &[PlaylistItem],
        value: &[u8],
        current: impl FnOnce() -> bool,
    ) -> Result<PlaylistSummary, PlaylistError> {
        if value.len() > 512 * 1024 {
            return Err(PlaylistError::RuleQuota);
        }
        let library = self.library;
        let name = name.map(name_of).transpose()?;
        let (tx, id) = match target {
            Some((id, revision)) => {
                let tx = self.begin(id, revision)?;
                tx.execute(
                    "UPDATE playlists SET name=coalesce(?2,name),revision=revision+1 WHERE id=?1",
                    params![id, name],
                )?;
                (tx, id)
            }
            None => {
                let tx = self.connection()?.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let id = tx.query_row(
                    "INSERT INTO playlists(name,library) VALUES (?1,?2) RETURNING id",
                    params![name.ok_or(PlaylistError::InvalidName)?, library],
                    |row| row.get(0),
                )?;
                (tx, id)
            }
        };
        Self::write_entries(&tx, id, items)?;
        let result = tx.query_row(&format!("{SUMMARY} AND id=?2"), params![library, id], summary)?;
        if tx.execute(
            "INSERT INTO playlist_rules(playlist_id,provider,revision,value) VALUES (?1,?2,?3,?4)
             ON CONFLICT(playlist_id) DO UPDATE SET revision=excluded.revision,value=excluded.value
             WHERE provider=excluded.provider",
            params![id, provider, result.revision, value],
        )? != 1
        {
            return Err(PlaylistError::Stale);
        }
        let (count, bytes): (i64, i64) = tx.query_row(
            "SELECT count(*),sum(length(value)) FROM playlist_rules WHERE provider=?1",
            [provider],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count > 1024 || bytes > 4 * 1024 * 1024 {
            return Err(PlaylistError::RuleQuota);
        }
        if !current() {
            return Err(PlaylistError::Stale);
        }
        tx.commit()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{APPLICATION_ID, MIGRATIONS, UserStore};
    use rusqlite::Connection;

    #[test]
    fn migration_keeps_lists_and_rules_follow_their_owner_and_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let raw = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..12] {
            raw.execute_batch(migration).unwrap();
        }
        raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        raw.pragma_update(None, "user_version", 12).unwrap();
        raw.execute("INSERT INTO playlists(name) VALUES ('Mix')", []).unwrap();
        drop(raw);
        let mut store = UserStore::open(&path).unwrap();
        let mut lists = store.playlists(true);
        assert_eq!(lists.get(1).unwrap().summary.name, "Mix");
        assert!(lists.managed("rules").unwrap().is_empty());
        lists.commit_rule("rules", Some((1, 1)), None, &[], b"{}", || true).unwrap();
        lists.rename(1, 2, "New name").unwrap();
        drop(store);
        let mut store = UserStore::open(&path).unwrap();
        assert_eq!(store.playlists_for(true, Some("other")).rule("rules", 1).unwrap(), None);
        let mut lists = store.playlists(true);
        assert_eq!(lists.managed("rules").unwrap(), [(1, 3, "New name".to_owned())]);
        assert_eq!(lists.rule("rules", 1).unwrap(), Some((2, b"{}".to_vec())));
        assert_eq!(lists.rule("other", 1).unwrap(), None);
        assert!(lists.managed("other").unwrap().is_empty());
        assert!(lists.commit_rule("other", Some((1, 3)), None, &[], b"[]", || true).is_err());
        lists.delete(1, 3).unwrap();
        assert!(!store.conn.prepare("SELECT 1 FROM playlist_rules").unwrap().exists([]).unwrap());
    }

    #[test]
    fn a_quota_failure_rolls_back_creation_and_changes() {
        let mut store = UserStore::open(":memory:").unwrap();
        let mut lists = store.playlists(true);
        let bytes = vec![b'x'; 512 * 1024];
        for _ in 0..8 {
            lists.commit_rule("rules", None, Some("Mix"), &[], &bytes, || true).unwrap();
        }
        let result = lists.commit_rule("rules", None, Some("Extra"), &[], b"{}", || true);
        assert!(matches!(result, Err(PlaylistError::RuleQuota)));
        assert_eq!(lists.list().unwrap().len(), 8);
        let result = lists.commit_rule("rules", Some((1, 1)), Some("Edit"), &[], &[0; 512 * 1024 + 1], || true);
        assert!(matches!(result, Err(PlaylistError::RuleQuota)));
        assert_eq!(lists.get(1).unwrap().summary.name, "Mix");
        assert_eq!(lists.rule("rules", 1).unwrap(), Some((1, bytes)));
    }
}
