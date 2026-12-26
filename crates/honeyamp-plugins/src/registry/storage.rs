//! Per-plugin JSON data and cache. Both areas are plaintext and unsuitable for secrets.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

use super::{Error, Registry};

const MAX_KEYS: usize = 1024;
const MAX_VALUE: usize = 512 * 1024;
const MAX_AREA: usize = 4 * 1024 * 1024;

impl Registry {
    pub(crate) fn storage(
        &self,
        id: &str,
        digest: [u8; 32],
        epoch: Option<u64>,
        method: &str,
        params: Value,
    ) -> super::Result<Value> {
        let invalid = || Error::Invalid("invalid storage request".into());
        let Value::Object(mut fields) = params else { return Err(invalid()) };
        let Some(Value::String(area)) = fields.remove("area") else { return Err(invalid()) };
        if !matches!(area.as_str(), "data" | "cache") {
            return Err(invalid());
        }
        let write = matches!(method, "storage.set" | "storage.remove");
        let behavior = if write { TransactionBehavior::Immediate } else { TransactionBehavior::Deferred };
        let tx = Transaction::new_unchecked(&self.0, behavior)?;
        // Check the grant in the same snapshot as the read or under the write lock.
        if let Some(expected) = epoch {
            if self.session_epoch(id, digest)? != expected {
                return Err(Error::Changed);
            }
        } else if !tx
            .prepare("SELECT 1 FROM packages WHERE id=?1 AND digest=?2 AND approved=digest")?
            .exists(params![id, digest])?
        {
            return Err(Error::Disabled);
        }

        if method == "storage.list" && fields.is_empty() {
            let mut query = tx.prepare("SELECT key FROM plugin_storage WHERE id=?1 AND area=?2 ORDER BY key")?;
            let keys =
                query.query_map(params![id, area], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            return Ok(json!({"keys":keys}));
        }
        let Some(Value::String(key)) = fields.remove("key") else { return Err(invalid()) };
        if key.len() > 128 || !crate::settings::valid_text(&key, 128) {
            return Err(invalid());
        }
        let entry = params![id, area, key];
        if method == "storage.get" && fields.is_empty() {
            let row: Option<(i64, Vec<u8>)> = tx
                .query_row(
                    "SELECT revision,value FROM plugin_storage WHERE id=?1 AND area=?2 AND key=?3",
                    entry,
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((revision, bytes)) = row else { return Ok(json!({"revision":0,"value":null})) };
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| Error::Invalid("invalid stored JSON".into()))?;
            return Ok(json!({"revision":revision,"value":value}));
        }

        if let Some(expected) = fields.remove("if_revision") {
            let expected = expected.as_i64().filter(|n| *n >= 0).ok_or_else(invalid)?;
            let revision: Option<i64> = tx
                .query_row("SELECT revision FROM plugin_storage WHERE id=?1 AND area=?2 AND key=?3", entry, |row| {
                    row.get(0)
                })
                .optional()?;
            if expected != revision.unwrap_or_default() {
                return Err(Error::Invalid("storage revision changed".into()));
            }
        }
        let result = match method {
            "storage.remove" if fields.is_empty() => {
                let count = tx.execute("DELETE FROM plugin_storage WHERE id=?1 AND area=?2 AND key=?3", entry)?;
                json!({"removed":count != 0})
            }
            "storage.set" if fields.len() == 1 => {
                let value = serde_json::to_vec(fields.get("value").ok_or_else(invalid)?).map_err(|_| invalid())?;
                if value.len() > MAX_VALUE {
                    return Err(Error::Invalid("storage value too large".into()));
                }
                // A replacement gets a new revision, even after removal and recreation.
                tx.execute(
                    "INSERT OR REPLACE INTO plugin_storage(id,area,key,value) VALUES(?1,?2,?3,?4)",
                    params![id, area, key, value],
                )?;
                let (count, bytes): (i64, i64) = tx.query_row(
                    "SELECT count(*),sum(length(value)) FROM plugin_storage WHERE id=?1 AND area=?2",
                    params![id, area],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                if count > MAX_KEYS as i64 || bytes > MAX_AREA as i64 {
                    return Err(Error::Invalid("storage quota exceeded".into()));
                }
                json!({"revision":tx.last_insert_rowid()})
            }
            _ => return Err(invalid()),
        };
        tx.commit()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Manifest, Package};

    fn install(db: &mut Registry, id: &str, version: &str) -> [u8; 32] {
        let manifest = json!({"api":1,"id":id,"version":version,"runtime":"wasm","name":"Rules"});
        let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        let package = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
        db.install(&package, "local").unwrap();
        db.approve(id, package.digest()).unwrap();
        package.digest()
    }

    #[test]
    fn isolates_profiles_plugins_and_areas_and_checks_fresh_approval() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.db");
        let mut db = Registry::open(&path).unwrap();
        let old = install(&mut db, "rules", "1.0.0");
        let other = install(&mut db, "other", "1.0.0");
        let data = json!({"area":"data","key":"playlist"});
        let set = json!({"area":"data","key":"playlist","value":{"id":7}});
        db.storage("rules", old, None, "storage.set", set.clone()).unwrap();
        drop(db);
        let mut db = Registry::open(&path).unwrap();
        let mut profile = Registry::open(":memory:".as_ref()).unwrap();
        install(&mut profile, "rules", "1.0.0");
        let missing = json!({"revision":0,"value":null});
        assert_eq!(profile.storage("rules", old, None, "storage.get", data.clone()).unwrap(), missing);
        assert_eq!(db.storage("other", other, None, "storage.get", data.clone()).unwrap(), missing);
        let cache = json!({"area":"cache","key":"playlist"});
        assert_eq!(db.storage("rules", old, None, "storage.get", cache).unwrap(), missing);
        db.revoke("rules").unwrap();
        assert!(db.storage("rules", old, None, "storage.set", set).is_err());
        let new = install(&mut db, "rules", "1.1.0");
        assert!(db.storage("rules", old, None, "storage.get", data.clone()).is_err());
        assert_eq!(db.storage("rules", new, None, "storage.get", data.clone()).unwrap()["value"]["id"], 7);
        db.rollback("rules", old).unwrap();
        assert!(db.storage("rules", old, None, "storage.get", data.clone()).is_err());
        db.approve("rules", old).unwrap();
        assert_eq!(db.storage("rules", old, None, "storage.get", data.clone()).unwrap()["value"]["id"], 7);
        db.uninstall("rules").unwrap();
        install(&mut db, "rules", "1.0.0");
        assert_eq!(db.storage("rules", old, None, "storage.get", data).unwrap(), missing);
    }

    #[test]
    fn stale_cache_operations_cannot_observe_or_change_the_new_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.db");
        let mut db = Registry::open(&path).unwrap();
        let manifest = json!({
            "api":1,"id":"music","version":"1.0.0","runtime":"wasm","name":"Music",
            "permissions":[{"network":"music.example.org"}],
            "account":{
                "authorization":"https://music.example.org/authorize","token_url":"https://music.example.org/token",
                "api_host":"music.example.org","scope":""
            },
            "actions":{
                "login":{"mode":"login","label":"Connect","description":"Sign in"},
                "logout":{"mode":"logout","label":"Disconnect","description":"Sign out"}
            }
        });
        let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        let package = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
        db.install_reviewed(&package, "local", None, true).unwrap();
        let digest = package.digest();
        let session = || Some(db.session_epoch("music", digest).unwrap());
        let old = session();
        let key = db.account_key("music", digest).unwrap();
        let read = json!({"area":"cache","key":"page"});
        let write = json!({"area":"cache","key":"page","value":2});
        let stale = || {
            for (method, params) in [
                ("storage.get", read.clone()),
                ("storage.set", json!({"area":"cache","key":"page","value":1})),
                ("storage.list", json!({"area":"cache"})),
                ("storage.remove", read.clone()),
            ] {
                assert!(matches!(
                    db.storage("music", digest, old, method, params),
                    Err(Error::Changed | Error::Disabled)
                ));
            }
        };
        let settings = Registry::open(&path).unwrap();
        settings.replace_session("music", digest, &key, stale).unwrap();
        db.storage("music", digest, session(), "storage.set", write).unwrap();
        stale();
        assert_eq!(db.storage("music", digest, session(), "storage.get", read).unwrap()["value"], 2);
    }

    #[test]
    fn conditional_changes_reject_stale_revisions_even_after_recreation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.db");
        let mut db = Registry::open(&path).unwrap();
        let digest = install(&mut db, "rules", "1.0.0");
        let second = Registry::open(&path).unwrap();
        let first = json!({"area":"data","key":"a","value":null,"if_revision":0});
        let result = db.storage("rules", digest, None, "storage.set", first.clone()).unwrap();
        assert!(second.storage("rules", digest, None, "storage.set", first.clone()).is_err());
        let remove = json!({"area":"data","key":"a","if_revision":result["revision"]});
        assert_eq!(second.storage("rules", digest, None, "storage.remove", remove.clone()).unwrap()["removed"], true);
        second.storage("rules", digest, None, "storage.set", first).unwrap();
        assert!(db.storage("rules", digest, None, "storage.remove", remove).is_err());
        let list = db.storage("rules", digest, None, "storage.list", json!({"area":"data"})).unwrap();
        assert_eq!(list, json!({"keys":["a"]}));
    }

    #[test]
    fn rejects_invalid_requests_and_rolls_back_excess_data() {
        let mut db = Registry::open(":memory:".as_ref()).unwrap();
        let digest = install(&mut db, "rules", "1.0.0");
        let set = |params| db.storage("rules", digest, None, "storage.set", params);
        for invalid in [
            json!({"area":"secrets","key":"x","value":0}),
            json!({"area":"data","key":"x","value":0,"id":"other"}),
            json!({"area":"data","key":"x"}),
            json!({"area":"data","key":"","value":0}),
            json!({"area":"data","key":"x".repeat(129),"value":0}),
            json!({"area":"data","key":"x","value":"x".repeat(MAX_VALUE)}),
        ] {
            assert!(set(invalid).is_err());
        }
        let full = "x".repeat(MAX_VALUE - 2);
        for index in 0..MAX_AREA / MAX_VALUE {
            set(json!({"area":"data","key":index.to_string(),"value":full})).unwrap();
        }
        assert!(set(json!({"area":"data","key":"extra","value":0})).is_err());
        set(json!({"area":"cache","key":"extra","value":0})).unwrap();
        set(json!({"area":"data","key":"0","value":0})).unwrap();
        set(json!({"area":"data","key":"extra","value":0,"if_revision":0})).unwrap();
    }
}
