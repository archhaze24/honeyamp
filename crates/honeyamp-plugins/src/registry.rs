//! Transactional plugin packages. Approval is bound to the exact package bytes.
//! This store is private to the profile and is never imported with listening history.

use std::{cell::OnceCell, collections::BTreeMap, path::Path};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::{Manifest, Package, interfaces};

mod sources;
mod storage;
pub use sources::{OFFICIAL_ID, OFFICIAL_KEY, OFFICIAL_URL, Source};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("plugin database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("invalid plugin: {0}")]
    Invalid(String),
    #[error("the installed package has changed")]
    Changed,
    #[error("plugin is not installed")]
    Missing,
    #[error("plugin is disabled")]
    Disabled,
    #[error("only a newer version from the same source can replace a plugin")]
    Conflict,
    #[error(transparent)]
    Dependency(#[from] interfaces::ResolveError),
}

type Result<T> = std::result::Result<T, Error>;

pub struct Registry(Connection, Option<crate::wasm::ModuleCache>);

enum Approval {
    Disabled,
    Fresh,
    KeepAccount(AccountUpdate),
}

/// A review of two specific builds and the current profile's grant.
/// The opaque address is not proof of a live session in the system keychain.
#[derive(Clone, PartialEq)]
pub struct AccountUpdate {
    previous: [u8; 32],
    replacement: [u8; 32],
    catalog: Option<String>,
    grant: Option<String>,
    keep_by_default: bool,
}

impl AccountUpdate {
    /// Only a catalog update without additional access may start checked.
    pub fn keep_by_default(&self) -> bool {
        self.keep_by_default
    }
}

fn account_update(conn: &Connection, package: &Package, previous: [u8; 32]) -> Result<Option<AccountUpdate>> {
    let m = package.manifest();
    let old = get(conn, &m.id)?;
    if old.digest != previous {
        return Err(Error::Changed);
    }
    if !old.enabled
        || old.source != "local"
        || old.manifest.runtime != crate::manifest::Runtime::Wasm
        || m.runtime != old.manifest.runtime
        || m.version.cmp_precedence(&old.manifest.version).is_le()
        || conn.prepare("SELECT 1 FROM sources WHERE id='local'")?.exists([])?
    {
        return Ok(None);
    }
    let (Some(mut before), Some(after)) = (old.manifest.account, &m.account) else { return Ok(None) };
    // Radio endpoints are permissions reviewed with the new build, not OAuth registration fields.
    before.radio_post.clone_from(&after.radio_post);
    if &before != after {
        return Ok(None);
    }
    let grant = conn
        .query_row(
            "SELECT key FROM account_keys JOIN packages USING(id) WHERE id=?1 AND digest=?2 AND approved=digest",
            params![m.id, previous],
            |row| row.get(0),
        )
        .optional()?;
    Ok(grant.map(|grant| AccountUpdate {
        previous,
        replacement: package.digest(),
        catalog: None,
        grant: Some(grant),
        keep_by_default: false,
    }))
}

fn catalog_update(conn: &Connection, package: &Package, source: &str) -> Result<Option<AccountUpdate>> {
    let m = package.manifest();
    let old = match get(conn, &m.id) {
        Ok(old) => old,
        Err(Error::Missing) => return Ok(None),
        Err(e) => return Err(e),
    };
    let before = &old.manifest;
    if !old.enabled
        || old.source != source
        || m.runtime != before.runtime
        || m.api != before.api
        || m.version.cmp_precedence(&before.version).is_le()
        || m.permissions.difference(&before.permissions).any(|p| {
            m.runtime != crate::manifest::Runtime::Wasm
                || m.account.is_none()
                || !matches!(p, crate::Permission::AudioRedirect(_))
        })
        || m.account != before.account
        || m.session_fields() != before.session_fields()
        || m.provides != before.provides
        || m.requires != before.requires
        || m.mp3_export_folder != before.mp3_export_folder
        || m.subscriptions.iter().any(|&topic| !before.subscribes(topic))
        || adds_service_startup(before, m)
    {
        return Ok(None);
    }
    let grant = conn.query_row("SELECT key FROM account_keys WHERE id=?1", [&m.id], |row| row.get(0)).optional()?;
    if grant.is_some() != m.has_account() {
        return Err(Error::Changed);
    }
    Ok(Some(AccountUpdate {
        previous: old.digest,
        replacement: package.digest(),
        catalog: Some(source.to_owned()),
        keep_by_default: m.permissions.is_subset(&before.permissions),
        grant,
    }))
}

// A native service can start without another click, even when its permissions
// are unchanged. A new trigger can also reuse an existing setting override.
fn adds_service_startup(before: &Manifest, after: &Manifest) -> bool {
    after.actions.iter().any(|(id, action)| {
        let Some(key) = &action.start_when else { return false };
        before.actions.get(id).and_then(|a| a.start_when.as_ref()) != Some(key)
            || (after.settings[key].default == true && before.settings[key].default != true)
    })
}

#[derive(Clone, Debug)]
pub struct RollbackTarget {
    pub version: semver::Version,
    pub digest: [u8; 32],
}

#[derive(Clone, Debug)]
pub struct Installed {
    pub manifest: Manifest,
    /// Validated values, including defaults for settings without an override.
    pub settings: BTreeMap<String, Value>,
    pub digest: [u8; 32],
    pub enabled: bool,
    /// The current playback session, absent while disabled or changing accounts.
    pub session: Option<u64>,
    pub source: String,
    pub rollback: Option<RollbackTarget>,
    /// Builds whose queued track IDs the current approved source can resume.
    pub queue_predecessors: Vec<[u8; 32]>,
}

// Backfill once. Grant checks and dependency resolution must not hash package payloads.
fn migrate_history(conn: &mut Connection) -> Result<()> {
    let version = |db: &Connection| db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0));
    if version(conn)? >= 3 {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if version(&tx)? == 0 {
        tx.execute_batch(
            "ALTER TABLE packages ADD COLUMN previous_digest BLOB;
             ALTER TABLE packages ADD COLUMN previous_version TEXT;
             PRAGMA user_version=1;",
        )?;
        let mut stmt = tx.prepare("SELECT id,previous FROM packages WHERE previous IS NOT NULL")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if let Ok(package) = Package::parse(row.get(1)?)
                && package.manifest().id == id
            {
                tx.execute(
                    "UPDATE packages SET previous_digest=?2,previous_version=?3 WHERE id=?1",
                    params![id, package.digest(), package.manifest().version.to_string()],
                )?;
            }
        }
    }
    if version(&tx)? == 1 {
        tx.execute_batch(
            "CREATE TABLE queue_predecessors(id TEXT NOT NULL, digest BLOB NOT NULL, UNIQUE(id,digest));
             CREATE TRIGGER clear_queue_predecessors AFTER UPDATE OF approved ON packages
                WHEN NEW.approved IS NULL BEGIN DELETE FROM queue_predecessors WHERE id=NEW.id; END;
             CREATE TRIGGER remove_queue_predecessors AFTER DELETE ON packages
                BEGIN DELETE FROM queue_predecessors WHERE id=OLD.id; END;
             PRAGMA user_version=2;",
        )?;
        // Existing profiles have no transfer history. Recover stable IDs only for a
        // version-only manifest change, never an old grant or an executable.
        let mut stmt = tx.prepare(
            "SELECT id,manifest,previous,previous_digest FROM packages
             WHERE approved=digest AND previous_digest IS NOT NULL",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let Ok(mut current) = Manifest::parse(&row.get::<_, Vec<u8>>(1)?) else { continue };
            if current.id != id
                || current.runtime != crate::manifest::Runtime::Wasm
                || !current.provides.contains_key(crate::source::PLAYBACK)
            {
                continue;
            }
            let Ok(old) = Package::parse(row.get(2)?) else { continue };
            if old.digest() != row.get::<_, [u8; 32]>(3)?
                || current.version.cmp_precedence(&old.manifest().version).is_le()
            {
                continue;
            }
            current.version.clone_from(&old.manifest().version);
            let encode = |m: &Manifest| serde_json::to_value(m).map_err(|e| Error::Invalid(e.to_string()));
            if encode(&current)? == encode(old.manifest())? {
                remember_queue(&tx, &id, old.digest())?;
            }
        }
    }
    if version(&tx)? == 2 {
        // Old cache entries have no session identity. Disabled accounts have no key either.
        let mut stmt = tx.prepare("SELECT id,manifest FROM packages")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if serde_json::from_slice::<Value>(&row.get::<_, Vec<u8>>(1)?).is_ok_and(|m| m["account"].is_object()) {
                tx.execute("DELETE FROM plugin_storage WHERE id=?1 AND area='cache'", [row.get::<_, String>(0)?])?;
            }
        }
        tx.execute_batch("PRAGMA user_version=3;")?;
    }
    Ok(tx.commit()?)
}

fn remember_queue(conn: &Connection, id: &str, digest: [u8; 32]) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO queue_predecessors VALUES(?1,?2)", params![id, digest])?;
    conn.execute(
        "DELETE FROM queue_predecessors WHERE rowid IN
        (SELECT rowid FROM queue_predecessors WHERE id=?1 ORDER BY rowid DESC LIMIT -1 OFFSET 32)",
        [id],
    )?;
    Ok(())
}

impl Registry {
    pub fn open(path: &Path) -> Result<Self> {
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS packages(
            id TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, binary BLOB NOT NULL,
            digest BLOB NOT NULL, manifest BLOB NOT NULL, approved BLOB, previous BLOB
        );
        -- Keep live checks off the overflow pages of the executable in packages.binary.
        CREATE INDEX IF NOT EXISTS stream_grants ON packages(id,digest,approved,manifest);
        CREATE TABLE IF NOT EXISTS selections(interface TEXT PRIMARY KEY NOT NULL, provider TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS account_keys(
            id TEXT PRIMARY KEY NOT NULL, key TEXT NOT NULL DEFAULT (lower(hex(randomblob(24))))
        );
        CREATE TABLE IF NOT EXISTS retired_accounts(key TEXT PRIMARY KEY NOT NULL);
        CREATE TABLE IF NOT EXISTS media_epochs(
            id TEXT PRIMARY KEY NOT NULL, session INTEGER NOT NULL DEFAULT (abs(random())),
            pages INTEGER NOT NULL DEFAULT (abs(random())), changing INTEGER NOT NULL DEFAULT 0
        );
        CREATE TRIGGER IF NOT EXISTS reset_media_grant AFTER UPDATE OF approved ON packages
            WHEN NEW.approved IS NULL BEGIN
                DELETE FROM media_epochs WHERE id=NEW.id;
                INSERT INTO media_epochs(id) VALUES(NEW.id);
            END;
        CREATE TRIGGER IF NOT EXISTS reset_media_install AFTER INSERT ON packages
            BEGIN
                DELETE FROM media_epochs WHERE id=NEW.id;
                INSERT INTO media_epochs(id) VALUES(NEW.id);
            END;
        CREATE TRIGGER IF NOT EXISTS reset_media_logout AFTER DELETE ON account_keys
            BEGIN
                DELETE FROM media_epochs WHERE id=OLD.id;
                INSERT INTO media_epochs(id) VALUES(OLD.id);
            END;
        CREATE TRIGGER IF NOT EXISTS retire_account AFTER DELETE ON account_keys
            BEGIN INSERT OR IGNORE INTO retired_accounts(key) VALUES(OLD.key); END;
        CREATE TRIGGER IF NOT EXISTS remove_account_key AFTER DELETE ON packages
            BEGIN DELETE FROM account_keys WHERE id=OLD.id; END;
        CREATE TRIGGER IF NOT EXISTS revoke_account_key AFTER UPDATE OF approved ON packages
            WHEN NEW.approved IS NULL BEGIN DELETE FROM account_keys WHERE id=OLD.id; END;
        CREATE TABLE IF NOT EXISTS settings(id TEXT PRIMARY KEY NOT NULL, overrides BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS plugin_storage(
            revision INTEGER PRIMARY KEY AUTOINCREMENT,
            id TEXT NOT NULL, area TEXT NOT NULL, key TEXT NOT NULL, value BLOB NOT NULL,
            UNIQUE(id,area,key)
        );
        CREATE TRIGGER IF NOT EXISTS clear_cache_on_logout AFTER DELETE ON account_keys
            BEGIN DELETE FROM plugin_storage WHERE id=OLD.id AND area='cache'; END;
        CREATE TRIGGER IF NOT EXISTS clear_cache_on_login AFTER INSERT ON media_epochs
            WHEN NEW.changing=1 BEGIN DELETE FROM plugin_storage WHERE id=NEW.id AND area='cache'; END;
        CREATE TABLE IF NOT EXISTS sources(
            id TEXT PRIMARY KEY NOT NULL, url TEXT NOT NULL, trust BLOB NOT NULL,
            active INTEGER NOT NULL, metadata BLOB, signature BLOB
        );
        CREATE TABLE IF NOT EXISTS source_names(
            id TEXT PRIMARY KEY NOT NULL REFERENCES sources(id), metadata BLOB NOT NULL, signature BLOB NOT NULL
        );",
        )?;
        migrate_history(&mut connection)?;
        Ok(Self(connection, None))
    }

    /// Reuse compiled Wasm between page requests. The broker still checks the
    /// installed bytes, selection and live permissions for every request.
    pub fn with_module_cache(mut self, cache: &crate::wasm::ModuleCache) -> Self {
        self.1 = Some(cache.clone());
        self
    }

    pub(crate) fn module_cache(&self) -> Option<&crate::wasm::ModuleCache> {
        self.1.as_ref()
    }

    pub fn list(&self) -> Result<Vec<Installed>> {
        list(&self.0)
    }

    pub fn get(&self, id: &str) -> Result<Installed> {
        get(&self.0, id)
    }

    /// Pass None to restore the manifest default. Only the player can write preferences.
    pub fn set_setting(&mut self, id: &str, key: &str, value: Option<Value>) -> Result<()> {
        self.write_setting(id, None, key, value)
    }

    /// Reject changes made against a settings page from a different package.
    pub fn set_reviewed_setting(&mut self, id: &str, digest: [u8; 32], key: &str, value: Option<Value>) -> Result<()> {
        self.write_setting(id, Some(digest), key, value)
    }

    fn write_setting(&mut self, id: &str, digest: Option<[u8; 32]>, key: &str, value: Option<Value>) -> Result<()> {
        let tx = self.0.transaction()?;
        let mut plugin = get(&tx, id)?;
        if digest.is_some_and(|expected| expected != plugin.digest) {
            return Err(Error::Changed);
        }
        let setting = plugin.manifest.settings.get(key).ok_or_else(|| Error::Invalid("unknown setting".into()))?;
        if let Some(value) = value {
            if !setting.accepts(&value) {
                return Err(Error::Invalid("invalid setting value".into()));
            }
            plugin.settings.insert(key.to_owned(), value);
        } else {
            plugin.settings.remove(key);
        }
        save_overrides(&tx, &plugin.manifest, plugin.settings)?;
        tx.execute(
            "INSERT INTO media_epochs(id,session) VALUES(?1,0) ON CONFLICT(id) DO UPDATE SET pages=excluded.pages",
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Local packages cannot claim an identity reserved by a pinned catalog.
    /// A new install is disabled. A replacement needs fresh approval.
    pub fn install(&mut self, package: &Package, source: &str) -> Result<()> {
        self.install_reviewed(package, source, None, false)
    }

    /// Recheck the catalog and grant the reviewed package access in the same transaction.
    /// A fresh install must never silently approve a replacement.
    pub fn install_reviewed(
        &mut self,
        package: &Package,
        source: &str,
        release: Option<(&crate::catalog::Release, u64)>,
        enable: bool,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        if let Some((selected, now)) = release {
            sources::check_release(&tx, source, selected, package, now)?;
        } else if tx.prepare("SELECT 1 FROM sources WHERE id=?1")?.exists([source])? {
            return Err(Error::Conflict);
        }
        Self::store(tx, package, source, if enable { Approval::Fresh } else { Approval::Disabled })
    }

    /// Only a signed release from the same pin with no additional access can keep approval by default.
    pub fn review_catalog_update(
        &self,
        package: &Package,
        source: &str,
        release: &crate::catalog::Release,
        now: u64,
    ) -> Result<Option<AccountUpdate>> {
        sources::check_release(&self.0, source, release, package, now)?;
        catalog_update(&self.0, package, source)
    }

    /// Recheck both the signed release and the grant the user saw before replacing either build.
    pub fn install_catalog_update(
        &mut self,
        package: &Package,
        source: &str,
        release: &crate::catalog::Release,
        now: u64,
        consent: AccountUpdate,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        sources::check_release(&tx, source, release, package, now)?;
        if catalog_update(&tx, package, source)?.as_ref() != Some(&consent) {
            return Err(Error::Changed);
        }
        Self::store(tx, package, source, Approval::KeepAccount(consent))
    }

    /// Check eligibility before asking whether to grant the replacement access to the saved account.
    pub fn review_account_update(&self, package: &Package, old_digest: [u8; 32]) -> Result<Option<AccountUpdate>> {
        account_update(&self.0, package, old_digest)
    }

    /// Only after explicit consent to enable this build with all its permissions and the saved account.
    pub fn install_with_account(&mut self, package: &Package, consent: AccountUpdate) -> Result<()> {
        let tx = self.0.transaction()?;
        if account_update(&tx, package, consent.previous)?.as_ref() != Some(&consent) {
            return Err(Error::Changed);
        }
        Self::store(tx, package, "local", Approval::KeepAccount(consent))
    }

    fn store(tx: rusqlite::Transaction<'_>, package: &Package, source: &str, approval: Approval) -> Result<()> {
        package.check_platform().map_err(Error::Invalid)?;
        let m = package.manifest();
        let previous = match get(&tx, &m.id) {
            Ok(old) => Some(old),
            Err(Error::Missing) => None,
            Err(e) => return Err(e),
        };
        if let Some(old) = &previous {
            if matches!(approval, Approval::Fresh) {
                return Err(Error::Changed);
            }
            if old.source != source || m.version.cmp_precedence(&old.manifest.version).is_le() {
                return Err(Error::Conflict);
            }
            migrate_settings(&tx, m)?;
        } else if tx.query_row("SELECT count(*) FROM packages", [], |row| row.get::<_, i64>(0))? >= 256 {
            return Err(Error::Invalid("too many installed plugins".into()));
        }
        let manifest = serde_json::to_vec(m).map_err(|e| Error::Invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO packages(id,source,binary,digest,manifest) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(id) DO UPDATE SET previous=binary, previous_digest=digest, previous_version=?6,
            binary=excluded.binary,
            digest=excluded.digest, manifest=excluded.manifest, approved=?7",
            params![
                m.id,
                source,
                package.bytes(),
                package.digest(),
                manifest,
                previous.as_ref().map(|p| p.manifest.version.to_string()),
                match &approval {
                    Approval::KeepAccount(review) => Some(review.replacement),
                    _ => None,
                }
            ],
        )?;
        match approval {
            Approval::Fresh => Self::grant(&tx, &m.id, package.digest())?,
            Approval::KeepAccount(review) => {
                if m.provides.contains_key(crate::source::PLAYBACK)
                    && previous.is_some_and(|p| p.manifest.api == m.api && p.manifest.provides == m.provides)
                {
                    remember_queue(&tx, &m.id, review.previous)?;
                } else {
                    tx.execute("DELETE FROM queue_predecessors WHERE id=?1", [&m.id])?;
                }
                resolve(&tx)?;
            }
            Approval::Disabled => disable_dependents(&tx)?,
        }
        tx.commit()?;
        Ok(())
    }

    pub fn approve(&mut self, id: &str, reviewed: [u8; 32]) -> Result<()> {
        let tx = self.0.transaction()?;
        Self::grant(&tx, id, reviewed)?;
        tx.commit()?;
        Ok(())
    }

    fn grant(tx: &Connection, id: &str, reviewed: [u8; 32]) -> Result<()> {
        if tx.execute("UPDATE packages SET approved=digest WHERE id=?1 AND digest=?2", params![id, reviewed])? != 1 {
            return Err(Error::Changed);
        }
        sources::check_digest(tx, id, reviewed)?;
        if get(tx, id)?.manifest.has_account() {
            tx.execute("INSERT OR IGNORE INTO account_keys(id) VALUES(?1)", [id])?;
        }
        resolve(tx)?;
        Ok(())
    }

    // Resident actions can poll on every frame. Recheck the live grant on both
    // sides of every exchange, but validate a matching manifest only once.
    // Both lookups need the covering index. A lookup by id alone can otherwise
    // walk through the executable's overflow pages to reach the grant.
    pub(crate) fn resident_session(&self, package: &Package, verified: &OnceCell<Vec<u8>>) -> Result<Option<u64>> {
        let mut query = self.0.prepare_cached(
            "SELECT manifest, CASE WHEN coalesce(changing,0)=0 THEN coalesce(session,0) END,
                    digest=?2 AND approved IS digest
             FROM packages INDEXED BY stream_grants LEFT JOIN media_epochs USING(id)
             WHERE id=?1",
        )?;
        let mut rows = query.query(params![package.manifest().id, package.digest()])?;
        let row = rows.next()?.ok_or(Error::Missing)?;
        if !row.get::<_, bool>(2)? {
            return Err(Error::Disabled);
        }
        let bytes = row.get_ref(0)?.as_blob().map_err(|e| Error::Invalid(e.to_string()))?;
        if let Some(expected) = verified.get() {
            if bytes != expected {
                return Err(Error::Changed);
            }
        } else {
            // Older registries may have serialized defaults differently.
            let expected = serde_json::to_vec(package.manifest()).map_err(|e| Error::Invalid(e.to_string()))?;
            if bytes != expected {
                let parsed = Manifest::parse(bytes).map_err(Error::Invalid)?;
                if serde_json::to_vec(&parsed).map_err(|e| Error::Invalid(e.to_string()))? != expected {
                    return Err(Error::Changed);
                }
            }
            verified.get_or_init(|| bytes.to_vec());
        }
        Ok(row.get::<_, Option<i64>>(1)?.map(|session| session as u64))
    }

    pub(crate) fn plugin_settings(&self, package: &Package) -> Result<BTreeMap<String, Value>> {
        let mut query = self.0.prepare_cached(
            "SELECT overrides, digest=?2 AND approved IS digest
             FROM packages INDEXED BY stream_grants LEFT JOIN settings USING(id)
             WHERE id=?1",
        )?;
        let mut rows = query.query(params![package.manifest().id, package.digest()])?;
        let row = rows.next()?.ok_or(Error::Missing)?;
        if !row.get::<_, bool>(1)? {
            return Err(Error::Disabled);
        }
        Ok(effective_settings(package.manifest(), row.get_ref(0)?.as_blob().ok()))
    }

    /// Scope cached responses to the current approval, settings and sign-in.
    /// A failed lookup means callers must bypass the cache.
    pub fn cache_epoch(&self, id: &str, digest: [u8; 32]) -> Result<u64> {
        self.media_epochs(id, digest).map(|(_, pages)| pages)
    }

    /// Check the live grant on each read. Only reuse the interpretation of
    /// the manifest while its bytes match the one checked for this host.
    pub fn into_stream_check(
        self,
        id: String,
        digest: [u8; 32],
        session: u64,
        account: Option<String>,
        domain: String,
    ) -> impl FnMut() -> Result<()> {
        let mut verified: Option<Vec<u8>> = None;
        move || {
            let mut query = self.0.prepare_cached(
                "SELECT manifest FROM packages LEFT JOIN media_epochs USING(id) LEFT JOIN account_keys USING(id)
                 WHERE id=?1 AND digest=?2 AND approved=digest AND coalesce(changing,0)=0
                   AND coalesce(session,0)=?3 AND key IS ?4",
            )?;
            let mut rows = query.query(params![id, digest, session as i64, account])?;
            let row = rows.next()?.ok_or(Error::Disabled)?;
            let bytes = row.get_ref(0)?.as_blob().map_err(|e| Error::Invalid(e.to_string()))?;
            if let Some(expected) = &verified {
                if bytes != expected {
                    return Err(Error::Changed);
                }
            } else {
                // The live row keeps the same read snapshot open for the host check.
                if !self.stream_allowed(&id, digest, &domain) {
                    return Err(Error::Changed);
                }
                verified = Some(bytes.to_owned());
            }
            Ok(())
        }
    }

    /// Editing a display preference must not stop an active stream.
    pub fn session_epoch(&self, id: &str, digest: [u8; 32]) -> Result<u64> {
        self.media_epochs(id, digest).map(|(session, _)| session)
    }

    fn media_epochs(&self, id: &str, digest: [u8; 32]) -> Result<(u64, u64)> {
        self.0
            .query_row(
                "SELECT coalesce(session,0),coalesce(pages,0) FROM packages LEFT JOIN media_epochs USING(id)
             WHERE id=?1 AND digest=?2 AND approved=digest AND coalesce(changing,0)=0",
                params![id, digest],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
            )
            .optional()?
            .ok_or(Error::Disabled)
    }

    /// Call under the per-account lock. Never hold a SQLite transaction across a
    /// keychain operation. If interrupted, skip cache hits until the next sign-in.
    pub fn replace_session<T>(&self, id: &str, digest: [u8; 32], key: &str, save: impl FnOnce() -> T) -> Result<T> {
        let session: i64 = self
            .0
            .query_row(
                "INSERT OR REPLACE INTO media_epochs(id,changing)
                 SELECT id,1 FROM packages JOIN account_keys USING(id)
                 WHERE id=?1 AND digest=?2 AND approved=digest AND key=?3 RETURNING session",
                params![id, digest, key],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::Changed)?;
        let result = save();
        if self.0.execute(
            "UPDATE media_epochs SET changing=0 WHERE id=?1 AND session=?3
             AND EXISTS(SELECT 1 FROM account_keys WHERE id=?1 AND key=?2)",
            params![id, key, session],
        )? != 1
        {
            return Err(Error::Changed);
        }
        Ok(result)
    }

    /// Opaque keychain address. A new approval after revocation gets a fresh address.
    pub fn account_key(&self, id: &str, digest: [u8; 32]) -> Result<String> {
        // Login needs the address while it replaces the saved session.
        self.account_key_at(id, digest, None)
    }

    pub(crate) fn account_key_at(&self, id: &str, digest: [u8; 32], session: Option<u64>) -> Result<String> {
        self.0
            .query_row(
                "SELECT key FROM account_keys JOIN packages USING(id) LEFT JOIN media_epochs USING(id)
                 WHERE id=?1 AND digest=?2 AND approved=digest
                 AND (?3 IS NULL OR (coalesce(changing,0)=0 AND coalesce(session,0)=?3))",
                params![id, digest, session.map(|epoch| epoch as i64)],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::Disabled)
    }

    pub fn sign_out(&mut self, id: &str, digest: [u8; 32]) -> Result<String> {
        let old = self.account_key(id, digest)?;
        self.rotate_account(id, digest, &old, |_| true)?;
        Ok(old)
    }

    /// Prepare a fresh credential slot before taking the database write lock.
    /// Publish it only if the caller still owns the original grant.
    pub fn rotate_account(
        &mut self,
        id: &str,
        digest: [u8; 32],
        key: &str,
        prepare: impl FnOnce(&str) -> bool,
    ) -> Result<()> {
        self.rotate_account_if(id, digest, key, prepare, || true)
    }

    /// Check time-sensitive consent immediately before committing. The check runs
    /// inside the registry transaction and must not wait on I/O or call the plugin.
    pub fn rotate_account_if(
        &mut self,
        id: &str,
        digest: [u8; 32],
        key: &str,
        prepare: impl FnOnce(&str) -> bool,
        confirm: impl FnOnce() -> bool,
    ) -> Result<()> {
        let next: String = self.0.query_row("SELECT lower(hex(randomblob(24)))", [], |r| r.get(0))?;
        if !prepare(&next) {
            return Err(Error::Changed);
        }
        let tx = self.0.transaction()?;
        if tx.execute(
            "DELETE FROM account_keys WHERE id=?1 AND key=?3 AND EXISTS(
            SELECT 1 FROM packages WHERE id=?1 AND digest=?2 AND approved=digest)",
            params![id, digest, key],
        )? != 1
        {
            return Err(Error::Changed);
        }
        tx.execute("INSERT INTO account_keys(id,key) VALUES(?1,?2)", params![id, next])?;
        if !confirm() {
            return Err(Error::Changed);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn retired_accounts(&self) -> Result<Vec<String>> {
        let mut query = self.0.prepare("SELECT key FROM retired_accounts LIMIT 256")?;
        Ok(query.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn account_removed(&self, key: &str) -> Result<()> {
        self.0.execute("DELETE FROM retired_accounts WHERE key=?1", [key])?;
        Ok(())
    }

    pub fn revoke(&mut self, id: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        if tx.execute("UPDATE packages SET approved=NULL WHERE id=?1", [id])? != 1 {
            return Err(Error::Missing);
        }
        disable_dependents(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn uninstall(&mut self, id: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        if tx.execute("DELETE FROM packages WHERE id=?1", [id])? != 1 {
            return Err(Error::Missing);
        }
        tx.execute("DELETE FROM settings WHERE id=?1", [id])?;
        tx.execute("DELETE FROM plugin_storage WHERE id=?1", [id])?;
        // Keep explicit provider selections pinned. Removing a provider must
        // not silently route its calls to a different package.
        disable_dependents(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn selections(&self) -> Result<BTreeMap<String, String>> {
        selections(&self.0)
    }

    pub fn select(&mut self, interface: &str, provider: Option<&str>) -> Result<()> {
        let tx = self.0.transaction()?;
        if let Some(provider) = provider {
            let plugin = get(&tx, provider)?;
            if !plugin.manifest.provides.contains_key(interface) {
                return Err(Error::Missing);
            }
            if !plugin.enabled {
                return Err(Error::Disabled);
            }
            tx.execute(
                "INSERT OR REPLACE INTO selections(interface,provider) VALUES(?1,?2)",
                params![interface, provider],
            )?;
        } else {
            tx.execute("DELETE FROM selections WHERE interface=?1", [interface])?;
        }
        resolve(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn resolution(&self) -> Result<interfaces::Resolution> {
        resolve(&self.0)
    }

    pub(crate) fn authorized(&self, id: &str) -> Result<Package> {
        let (bytes, digest): (Vec<u8>, [u8; 32]) = self
            .0
            .query_row("SELECT binary,digest FROM packages WHERE id=?1 AND approved=digest", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or(Error::Disabled)?;
        let package = Package::parse(bytes).map_err(Error::Invalid)?;
        if package.manifest().id != id || package.digest() != digest {
            return Err(Error::Changed);
        }
        Ok(package)
    }

    pub fn previous(&self, id: &str) -> Result<Package> {
        let bytes: Vec<u8> = self
            .0
            .query_row("SELECT previous FROM packages WHERE id=?1 AND previous IS NOT NULL", [id], |r| r.get(0))
            .optional()?
            .ok_or(Error::Missing)?;
        Package::parse(bytes).map_err(Error::Invalid)
    }

    /// Roll back only to a reviewed package still allowed by its source.
    pub fn rollback(&mut self, id: &str, checked: [u8; 32]) -> Result<()> {
        let package = self.previous(id)?;
        if package.manifest().id != id || package.digest() != checked {
            return Err(Error::Changed);
        }
        package.check_platform().map_err(Error::Invalid)?;
        let tx = self.0.transaction()?;
        sources::check_digest(&tx, id, checked)?;
        migrate_settings(&tx, package.manifest())?;
        let manifest = serde_json::to_vec(package.manifest()).map_err(|e| Error::Invalid(e.to_string()))?;
        if tx.execute(
            "UPDATE packages SET binary=previous,previous=NULL,previous_digest=NULL,previous_version=NULL,
             manifest=?2,digest=?3,approved=NULL WHERE id=?1 AND previous=?4",
            params![id, manifest, checked, package.bytes()],
        )? != 1
        {
            return Err(Error::Changed);
        }
        disable_dependents(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

fn overrides(bytes: &[u8]) -> BTreeMap<String, Value> {
    serde_json::from_slice(bytes).unwrap_or_default()
}

fn migrate_settings(conn: &Connection, manifest: &Manifest) -> Result<()> {
    let bytes: Option<Vec<u8>> =
        conn.query_row("SELECT overrides FROM settings WHERE id=?1", [&manifest.id], |r| r.get(0)).optional()?;
    if let Some(bytes) = bytes {
        save_overrides(conn, manifest, overrides(&bytes))?;
    }
    Ok(())
}

fn save_overrides(conn: &Connection, manifest: &Manifest, mut values: BTreeMap<String, Value>) -> Result<()> {
    values.retain(|key, value| {
        manifest.settings.get(key).is_some_and(|setting| setting.accepts(value) && value != &setting.default)
    });
    if values.is_empty() {
        conn.execute("DELETE FROM settings WHERE id=?1", [&manifest.id])?;
    } else {
        let bytes = serde_json::to_vec(&values).map_err(|e| Error::Invalid(e.to_string()))?;
        conn.execute("INSERT OR REPLACE INTO settings(id,overrides) VALUES(?1,?2)", params![manifest.id, bytes])?;
    }
    Ok(())
}

const INSTALLED: &str =
    "SELECT manifest,digest,approved IS digest,source,previous_digest,overrides,previous_version,id,
     CASE WHEN approved=digest AND coalesce(changing,0)=0 THEN coalesce(session,0) END
     FROM packages LEFT JOIN settings USING(id) LEFT JOIN media_epochs USING(id)";

fn get(conn: &Connection, id: &str) -> Result<Installed> {
    let mut statement = conn.prepare(&format!("{INSTALLED} WHERE id=?1"))?;
    let mut cursor = statement.query([id])?;
    installed(conn, cursor.next()?.ok_or(Error::Missing)?)
}

fn list(conn: &Connection) -> Result<Vec<Installed>> {
    let mut statement = conn.prepare(&format!("{INSTALLED} ORDER BY id"))?;
    let mut cursor = statement.query([])?;
    let mut plugins = Vec::new();
    while let Some(row) = cursor.next()? {
        plugins.push(installed(conn, row)?);
    }
    Ok(plugins)
}

fn effective_settings(manifest: &Manifest, bytes: Option<&[u8]>) -> BTreeMap<String, Value> {
    let mut saved = bytes.map(overrides).unwrap_or_default();
    manifest
        .settings
        .iter()
        .map(|(key, setting)| {
            let value = saved.remove(key).filter(|v| setting.accepts(v)).unwrap_or_else(|| setting.default.clone());
            (key.clone(), value)
        })
        .collect()
}

fn installed(conn: &Connection, row: &rusqlite::Row<'_>) -> Result<Installed> {
    let manifest = Manifest::parse(row.get_ref(0)?.as_blob().map_err(|e| Error::Invalid(e.to_string()))?)
        .map_err(Error::Invalid)?;
    let settings = effective_settings(&manifest, row.get_ref(5)?.as_blob().ok());
    if row.get::<_, String>(7)? != manifest.id {
        return Err(Error::Changed);
    }
    let mut trust = None;
    let rollback = if let Some(digest) = row.get(4)? {
        match sources::pinned_trust(conn, &manifest.id) {
            Ok(source) if source.as_ref().is_none_or(|s| !s.is_revoked(&digest)) => {
                trust = source;
                Some(RollbackTarget { digest, version: row.get::<_, String>(6)?.parse().map_err(|_| Error::Changed)? })
            }
            Ok(_) | Err(Error::Disabled) => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let enabled = row.get(2)?;
    let mut queue_predecessors = Vec::new();
    if enabled && rollback.is_some() && manifest.provides.contains_key(crate::source::PLAYBACK) {
        let mut query = conn.prepare_cached("SELECT digest FROM queue_predecessors WHERE id=?1")?;
        for digest in query.query_map([&manifest.id], |r| r.get(0))? {
            let digest = digest?;
            if trust.as_ref().is_none_or(|s| !s.is_revoked(&digest)) {
                queue_predecessors.push(digest);
            }
        }
    }
    Ok(Installed {
        manifest,
        settings,
        digest: row.get(1)?,
        enabled,
        session: row.get::<_, Option<i64>>(8)?.map(|session| session as u64),
        source: row.get(3)?,
        rollback,
        queue_predecessors,
    })
}

fn selections(conn: &Connection) -> Result<BTreeMap<String, String>> {
    let mut statement = conn.prepare("SELECT interface,provider FROM selections")?;
    Ok(statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
}

fn resolve(conn: &Connection) -> Result<interfaces::Resolution> {
    let enabled: Vec<_> = list(conn)?.into_iter().filter(|p| p.enabled).map(|p| p.manifest).collect();
    Ok(interfaces::resolve(&enabled, &selections(conn)?)?)
}

fn disable_dependents(conn: &Connection) -> Result<()> {
    loop {
        match resolve(conn) {
            Ok(_) => return Ok(()),
            Err(Error::Dependency(interfaces::ResolveError::Missing { caller, .. })) => {
                conn.execute("UPDATE packages SET approved=NULL WHERE id=?1", [caller])?;
            }
            Err(other) => return Err(other),
        }
    }
}
