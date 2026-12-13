//! Transactional plugin packages. Approval is bound to the exact package bytes.
//! This store is private to the profile and is never imported with listening history.

use std::{collections::BTreeMap, path::Path};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::{Manifest, Package, interfaces};

mod sources;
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

pub struct Registry(Connection);

#[derive(Clone, Debug)]
pub struct Installed {
    pub manifest: Manifest,
    /// Validated values, including defaults for settings without an override.
    pub settings: BTreeMap<String, Value>,
    pub digest: [u8; 32],
    pub enabled: bool,
    pub source: String,
    pub rollback: bool,
}

impl Registry {
    pub fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS packages(
            id TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, binary BLOB NOT NULL,
            digest BLOB NOT NULL, manifest BLOB NOT NULL, approved BLOB, previous BLOB
        );
        CREATE TABLE IF NOT EXISTS selections(interface TEXT PRIMARY KEY NOT NULL, provider TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS settings(id TEXT PRIMARY KEY NOT NULL, overrides BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS sources(
            id TEXT PRIMARY KEY NOT NULL, url TEXT NOT NULL, trust BLOB NOT NULL,
            active INTEGER NOT NULL, metadata BLOB, signature BLOB
        );",
        )?;
        Ok(Self(connection))
    }

    pub fn list(&self) -> Result<Vec<Installed>> {
        list(&self.0)
    }

    pub fn get(&self, id: &str) -> Result<Installed> {
        self.list()?.into_iter().find(|p| p.manifest.id == id).ok_or(Error::Missing)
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
        let mut plugin = list(&tx)?.into_iter().find(|p| p.manifest.id == id).ok_or(Error::Missing)?;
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
        tx.commit()?;
        Ok(())
    }

    /// Local packages cannot claim an identity reserved by a pinned catalog.
    /// A new install is disabled. A replacement needs fresh approval.
    pub fn install(&mut self, package: &Package, source: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        if tx.prepare("SELECT 1 FROM sources WHERE id=?1")?.exists([source])? {
            return Err(Error::Conflict);
        }
        Self::store(tx, package, source)
    }

    fn store(tx: rusqlite::Transaction<'_>, package: &Package, source: &str) -> Result<()> {
        let m = package.manifest();
        let installed = list(&tx)?;
        if let Some(old) = installed.iter().find(|p| p.manifest.id == m.id) {
            if old.source != source || m.version.cmp_precedence(&old.manifest.version).is_le() {
                return Err(Error::Conflict);
            }
            migrate_settings(&tx, m)?;
        } else if installed.len() >= 256 {
            return Err(Error::Invalid("too many installed plugins".into()));
        }
        let manifest = serde_json::to_vec(m).map_err(|e| Error::Invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO packages(id,source,binary,digest,manifest) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(id) DO UPDATE SET previous=binary, binary=excluded.binary,
            digest=excluded.digest, manifest=excluded.manifest, approved=NULL",
            params![m.id, source, package.bytes(), package.digest(), manifest],
        )?;
        disable_dependents(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn approve(&mut self, id: &str, reviewed: [u8; 32]) -> Result<()> {
        let tx = self.0.transaction()?;
        if tx.execute("UPDATE packages SET approved=digest WHERE id=?1 AND digest=?2", params![id, reviewed])? != 1 {
            return Err(Error::Changed);
        }
        sources::check_digest(&tx, id, reviewed)?;
        resolve(&tx)?;
        tx.commit()?;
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
            let plugin = list(&tx)?
                .into_iter()
                .find(|p| p.manifest.id == provider && p.manifest.provides.contains_key(interface))
                .ok_or(Error::Missing)?;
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
        let tx = self.0.transaction()?;
        sources::check_digest(&tx, id, checked)?;
        migrate_settings(&tx, package.manifest())?;
        let manifest = serde_json::to_vec(package.manifest()).map_err(|e| Error::Invalid(e.to_string()))?;
        if tx.execute("UPDATE packages SET binary=previous,previous=NULL,manifest=?2,digest=?3,approved=NULL WHERE id=?1 AND previous=?4",
            params![id,manifest,checked,package.bytes()])?!=1{return Err(Error::Changed)}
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

fn list(conn: &Connection) -> Result<Vec<Installed>> {
    let mut statement = conn.prepare(
        "SELECT manifest,digest,approved IS digest,source,previous IS NOT NULL,overrides
         FROM packages LEFT JOIN settings USING(id) ORDER BY id",
    )?;
    let mut cursor = statement.query([])?;
    let mut plugins = Vec::new();
    while let Some(row) = cursor.next()? {
        let manifest = Manifest::parse(row.get_ref(0)?.as_blob().map_err(|e| Error::Invalid(e.to_string()))?)
            .map_err(Error::Invalid)?;
        let mut saved = row.get_ref(5)?.as_blob().map(overrides).unwrap_or_default();
        let settings = manifest
            .settings
            .iter()
            .map(|(key, setting)| {
                let value = saved.remove(key).filter(|v| setting.accepts(v)).unwrap_or_else(|| setting.default.clone());
                (key.clone(), value)
            })
            .collect();
        plugins.push(Installed {
            manifest,
            settings,
            digest: row.get(1)?,
            enabled: row.get(2)?,
            source: row.get(3)?,
            rollback: row.get(4)?,
        });
    }
    Ok(plugins)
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
