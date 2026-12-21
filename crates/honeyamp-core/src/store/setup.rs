//! First-run state and provider grants belong to this installation. The setup key
//! stays outside the list of settings imported by `merge_from`.

use super::{StoreError, UserStore};

const KEY: &str = "setup.v1";
// An installation default must not replace a listener's choice during a library merge.
pub(crate) const DEFAULT_VISUAL: &str = "local.default_lyrics_visual";

/// What remains of first-run setup for this profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStatus {
    /// A new profile, including one opened only in the background.
    New,
    /// An existing profile without a recognized permission decision.
    Upgrade,
    /// Setup finished or skipped. The global network switch still applies.
    Complete {
        /// Permission to fetch lyrics from LRCLIB.
        lyrics: bool,
        /// Permission to contact artist picture providers.
        pictures: bool,
    },
}

/// Seed only during creation, under the same lock as the schema. Older profiles
/// have no marker, even when upgrading through several schema versions.
pub(super) fn mark_new(transaction: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    transaction.execute("INSERT INTO settings(key, value) VALUES (?1, 'new')", [KEY])?;
    transaction.execute("INSERT INTO settings(key, value) VALUES (?1, 'aurora')", [DEFAULT_VISUAL])?;
    Ok(())
}

impl UserStore {
    /// Read the local setup decision. Unknown values require fresh consent.
    pub fn setup_status(&self) -> Result<SetupStatus, StoreError> {
        Ok(match self.setting(KEY)?.as_deref() {
            Some("new") => SetupStatus::New,
            Some("none") => SetupStatus::Complete { lyrics: false, pictures: false },
            Some("lyrics") => SetupStatus::Complete { lyrics: true, pictures: false },
            Some("pictures") => SetupStatus::Complete { lyrics: false, pictures: true },
            Some("lyrics,pictures") => SetupStatus::Complete { lyrics: true, pictures: true },
            _ => SetupStatus::Upgrade,
        })
    }

    /// Save completion and both grants in a single write.
    pub fn finish_setup(&self, lyrics: bool, pictures: bool) -> Result<(), StoreError> {
        let value = match (lyrics, pictures) {
            (false, false) => "none",
            (true, false) => "lyrics",
            (false, true) => "pictures",
            (true, true) => "lyrics,pictures",
        };
        self.set_setting(KEY, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{APPLICATION_ID, MIGRATIONS};

    #[test]
    fn new_and_completed_setup_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.db");
        let store = UserStore::open(&path).unwrap();
        assert_eq!(store.setup_status().unwrap(), SetupStatus::New);
        assert_eq!(store.setting(DEFAULT_VISUAL).unwrap().as_deref(), Some("aurora"));
        store.set_setting("network", "true").unwrap();
        drop(store);
        assert_eq!(UserStore::open(&path).unwrap().setup_status().unwrap(), SetupStatus::New);
        for (lyrics, pictures) in [(true, false), (false, true), (true, true), (false, false)] {
            UserStore::open(&path).unwrap().finish_setup(lyrics, pictures).unwrap();
            let store = UserStore::open(&path).unwrap();
            assert_eq!(store.setup_status().unwrap(), SetupStatus::Complete { lyrics, pictures });
            assert_eq!(store.setting("network").unwrap().as_deref(), Some("true"));
        }
    }

    #[test]
    fn unmarked_profiles_need_consent_even_with_network_enabled() {
        for version in [2, MIGRATIONS.len()] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("user.db");
            let raw = rusqlite::Connection::open(&path).unwrap();
            for step in &MIGRATIONS[..version] {
                raw.execute_batch(step).unwrap();
            }
            raw.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
            raw.pragma_update(None, "user_version", version as i64).unwrap();
            raw.execute("INSERT INTO settings(key, value) VALUES ('network', 'true')", []).unwrap();
            drop(raw);
            let store = UserStore::open(&path).unwrap();
            assert_eq!(store.setup_status().unwrap(), SetupStatus::Upgrade);
            assert_eq!(store.setting(DEFAULT_VISUAL).unwrap(), None);
            assert_eq!(store.setting("network").unwrap().as_deref(), Some("true"));
            store.set_setting(KEY, "lyrics,pictures,unknown").unwrap();
            assert_eq!(store.setup_status().unwrap(), SetupStatus::Upgrade);
        }
    }

    #[test]
    fn merging_never_imports_grants() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.db");
        let mut local = UserStore::open(":memory:").unwrap();
        UserStore::open(&path).unwrap().finish_setup(true, true).unwrap();
        assert_eq!(local.merge_from(&path).unwrap().settings, 0);
        assert_eq!(local.setup_status().unwrap(), SetupStatus::New);
    }
}
