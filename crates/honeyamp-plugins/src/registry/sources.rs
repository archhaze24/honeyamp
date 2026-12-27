use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::{Error, Registry, Result, disable_dependents};
use crate::Package;
use crate::catalog::{Release, ReleaseNames, SourceTrust, VerifiedCatalog, download_url};

// Reserve the official identity even before its first publication. A manually
// trusted third-party key must never become the official trust root.
pub const OFFICIAL_ID: &str = "honeyamp.official";
pub const OFFICIAL_URL: &str =
    "https://raw.githubusercontent.com/archhaze24/honeyamp-plugins/main/catalog/plugins.json";
pub const OFFICIAL_KEY: [u8; 32] = [
    0x97, 0x5c, 0xb2, 0xca, 0x45, 0x28, 0x2d, 0x3d, 0x92, 0x3a, 0xb0, 0x14, 0xe8, 0x22, 0xfd, 0x32, 0x09, 0x40, 0x95,
    0xcd, 0x10, 0x4d, 0x0e, 0xee, 0x34, 0x10, 0xf0, 0x5c, 0xd2, 0xf9, 0x91, 0x5f,
];

fn official_identity(id: &str, url: &str, key: [u8; 32]) -> bool {
    if id == OFFICIAL_ID || url == OFFICIAL_URL {
        return id == OFFICIAL_ID && url == OFFICIAL_URL && OFFICIAL_KEY == key;
    }
    true
}

#[derive(Clone, Debug)]
pub struct Source {
    pub id: String,
    pub url: String,
    pub public_key: [u8; 32],
    /// Revision and expiry are zero until the first successful refresh.
    pub revision: u64,
    pub expires: u64,
    pub releases: Vec<Release>,
    pub names: ReleaseNames,
}

fn source_id(metadata: &[u8]) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Header {
        source: String,
    }
    if metadata.len() > crate::MAX_MESSAGE {
        return Err(Error::Changed);
    }
    let header: Header = serde_json::from_slice(metadata).map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(header.source)
}

fn encode(trust: &SourceTrust) -> Result<Vec<u8>> {
    serde_json::to_vec(trust).map_err(|e| Error::Invalid(e.to_string()))
}

fn decode(id: &str, bytes: &[u8]) -> Result<SourceTrust> {
    let trust: SourceTrust = serde_json::from_slice(bytes).map_err(|e| Error::Invalid(e.to_string()))?;
    if trust.source != id || (id == OFFICIAL_ID && OFFICIAL_KEY != trust.public_key) {
        return Err(Error::Changed);
    }
    Ok(trust)
}

fn cached(trust: &mut SourceTrust, row: &Row<'_>) -> Result<VerifiedCatalog> {
    let metadata: Vec<u8> = row.get("metadata")?;
    let signature: Vec<u8> = row.get("signature")?;
    trust.cached(&metadata, &signature).map_err(Error::Invalid)
}

pub(super) fn check_digest(conn: &Connection, plugin: &str, digest: [u8; 32]) -> Result<()> {
    if pinned_trust(conn, plugin)?.is_some_and(|trust| trust.is_revoked(&digest)) {
        return Err(Error::Disabled);
    }
    Ok(())
}

pub(super) fn pinned_trust(conn: &Connection, plugin: &str) -> Result<Option<SourceTrust>> {
    let mut statement =
        conn.prepare("SELECT s.id,s.active,s.trust FROM sources s JOIN packages p ON p.source=s.id WHERE p.id=?1")?;
    let mut rows = statement.query([plugin])?;
    if let Some(row) = rows.next()? {
        let trust = decode(&row.get::<_, String>(0)?, &row.get::<_, Vec<u8>>(2)?)?;
        if !row.get::<_, bool>(1)? {
            return Err(Error::Disabled);
        }
        return Ok(Some(trust));
    }
    Ok(None)
}

pub(super) fn check_release(tx: &Connection, id: &str, selected: &Release, package: &Package, now: u64) -> Result<()> {
    let mut statement = tx.prepare("SELECT * FROM sources WHERE id=?1 AND active=1 AND metadata IS NOT NULL")?;
    let mut rows = statement.query([id])?;
    let row = rows.next()?.ok_or(Error::Disabled)?;
    let mut trust = decode(id, &row.get::<_, Vec<u8>>("trust")?)?;
    let catalog = cached(&mut trust, row)?;
    trust.check_package(&catalog, selected, package, now).map_err(Error::Invalid)
}

impl Registry {
    /// Whether this exact package is installed and its source still permits it.
    /// Approval and dependency checks happen separately when enabling the plugin.
    pub fn package_available(&self, id: &str, digest: [u8; 32]) -> Result<bool> {
        let mut statement = self.0.prepare_cached("SELECT 1 FROM packages WHERE id=?1 AND digest=?2")?;
        // Keep the cursor open so both queries see the same registry snapshot.
        let mut rows = statement.query(params![id, digest])?;
        if rows.next()?.is_none() {
            return Ok(false);
        }
        match check_digest(&self.0, id, digest) {
            Ok(()) => Ok(true),
            Err(Error::Disabled) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// A removed source keeps its identity and checkpoint even after all packages are uninstalled.
    pub fn pin_source(&mut self, id: &str, url: &str, public_key: [u8; 32]) -> Result<()> {
        let tx = self.0.transaction()?;
        Self::pin(&tx, id, url, public_key)?;
        Ok(tx.commit()?)
    }

    /// Pin only after validating the first signed catalog. Reconnecting cannot
    /// reactivate a source if its checkpoint or signature check fails.
    pub fn connect_source(
        &mut self,
        url: &str,
        public_key: [u8; 32],
        metadata: &[u8],
        signature: &[u8],
        now: u64,
    ) -> Result<()> {
        let id = source_id(metadata)?;
        let tx = self.0.transaction()?;
        Self::pin(&tx, &id, url, public_key)?;
        Self::refresh(tx, &id, metadata, signature, now)
    }

    /// Optional display metadata never changes the catalog checkpoint.
    pub fn cache_names(&self, url: &str, metadata: &[u8], signature: &[u8]) -> Result<()> {
        let id = source_id(metadata)?;
        let bytes: Vec<u8> = self.0.query_row(
            "SELECT trust FROM sources WHERE id=?1 AND url=?2 AND active=1",
            params![id, url],
            |row| row.get(0),
        )?;
        decode(&id, &bytes)?.names(metadata, signature).map_err(Error::Invalid)?;
        self.0.execute(
            "INSERT OR REPLACE INTO source_names(id,metadata,signature) VALUES(?1,?2,?3)",
            params![id, metadata, signature],
        )?;
        Ok(())
    }

    fn pin(tx: &Transaction<'_>, id: &str, url: &str, public_key: [u8; 32]) -> Result<()> {
        if !official_identity(id, url, public_key)
            || matches!(id, "local" | "bundled" | "official")
            || !download_url(url)
            || !url.ends_with(".json")
            || url.contains('?')
        {
            return Err(Error::Invalid("reserved source or invalid catalog URL".into()));
        }
        let trust = SourceTrust::new(id.into(), public_key).map_err(Error::Invalid)?;
        let existing = tx
            .query_row("SELECT url,trust FROM sources WHERE id=?1", [id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()?;
        if let Some((saved_url, bytes)) = existing {
            if saved_url != url || decode(id, &bytes)?.public_key != public_key {
                return Err(Error::Invalid("source URL or signing key has changed".into()));
            }
            tx.execute("UPDATE sources SET active=1 WHERE id=?1", [id])?;
        } else {
            if tx.prepare("SELECT 1 FROM packages WHERE source=?1")?.exists([id])? {
                return Err(Error::Conflict);
            }
            tx.execute(
                "INSERT INTO sources(id,url,trust,active) VALUES(?1,?2,?3,1)",
                params![id, url, encode(&trust)?],
            )?;
        }
        Ok(())
    }

    /// Cached releases remain visible after expiry for offline browsing.
    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut statement = self.0.prepare(
            "SELECT s.*, n.metadata AS names, n.signature AS names_sig
             FROM sources s LEFT JOIN source_names n USING(id) WHERE s.active=1 ORDER BY s.id",
        )?;
        let mut rows = statement.query([])?;
        let mut sources = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get("id")?;
            let mut trust = decode(&id, &row.get::<_, Vec<u8>>("trust")?)?;
            let (expires, releases) = if trust.revision == 0 {
                (0, Vec::new())
            } else {
                let catalog = cached(&mut trust, row)?;
                (catalog.expires, catalog.releases)
            };
            let names = match (row.get::<_, Vec<u8>>("names"), row.get::<_, Vec<u8>>("names_sig")) {
                (Ok(data), Ok(sig)) => trust.names(&data, &sig).unwrap_or_default(),
                _ => ReleaseNames::default(),
            };
            sources.push(Source {
                names,
                id,
                url: row.get("url")?,
                public_key: trust.public_key,
                revision: trust.revision,
                expires,
                releases,
            });
        }
        Ok(sources)
    }

    pub fn refresh_source(&mut self, id: &str, metadata: &[u8], signature: &[u8], now: u64) -> Result<()> {
        Self::refresh(self.0.transaction()?, id, metadata, signature, now)
    }

    fn refresh(tx: Transaction<'_>, id: &str, metadata: &[u8], signature: &[u8], now: u64) -> Result<()> {
        let bytes: Vec<u8> = tx
            .query_row("SELECT trust FROM sources WHERE id=?1 AND active=1", [id], |r| r.get(0))
            .optional()?
            .ok_or(Error::Disabled)?;
        let mut trust = decode(id, &bytes)?;
        trust.verify(metadata, signature, now).map_err(Error::Invalid)?;
        tx.execute(
            "UPDATE sources SET trust=?2,metadata=?3,signature=?4 WHERE id=?1",
            params![id, encode(&trust)?, metadata, signature],
        )?;
        // A catalog can only revoke its own packages.
        for installed in super::list(&tx)? {
            if installed.source == id && installed.enabled && trust.is_revoked(&installed.digest) {
                tx.execute("UPDATE packages SET approved=NULL WHERE id=?1", [installed.manifest.id])?;
            }
        }
        disable_dependents(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Recheck the reviewed release under the same transaction that installs it disabled.
    pub fn install_release(&mut self, id: &str, selected: &Release, package: &Package, now: u64) -> Result<()> {
        self.install_reviewed(package, id, Some((selected, now)), false)
    }

    pub fn remove_source(&mut self, id: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        if tx.execute("UPDATE sources SET active=0 WHERE id=?1 AND active=1", [id])? != 1 {
            return Err(Error::Disabled);
        }
        tx.execute("UPDATE packages SET approved=NULL WHERE source=?1", [id])?;
        disable_dependents(&tx)?;
        tx.commit()?;
        Ok(())
    }
}
