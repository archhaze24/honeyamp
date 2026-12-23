//! Detached Ed25519 signatures cover the exact JSON bytes. Only the local
//! trust store may supply a source's pinned key and previous checkpoint.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Package;
use crate::manifest::{domain, identifier};

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub id: String,
    pub version: Version,
    pub url: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    schema: u32,
    source: String,
    revision: u64,
    expires: u64,
    releases: Vec<Release>,
    revoked: Vec<[u8; 32]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Names {
    schema: u32,
    source: String,
    names: Vec<ReleaseName>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseName {
    id: String,
    sha256: [u8; 32],
    name: String,
}

#[derive(Clone, Debug, Default)]
pub struct ReleaseNames(BTreeMap<[u8; 32], (String, String)>);

impl ReleaseNames {
    pub fn get(&self, release: &Release) -> Option<&str> {
        let (id, name) = self.0.get(&release.sha256)?;
        (id == &release.id).then_some(name)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceTrust {
    pub(crate) source: String,
    pub(crate) public_key: [u8; 32],
    pub(crate) revision: u64,
    metadata_digest: [u8; 32],
    revoked: BTreeSet<[u8; 32]>,
}

#[derive(Debug)]
pub struct VerifiedCatalog {
    public_key: [u8; 32],
    metadata_digest: [u8; 32],
    pub(crate) expires: u64,
    pub(crate) releases: Vec<Release>,
}

impl VerifiedCatalog {
    pub fn releases(&self) -> &[Release] {
        &self.releases
    }
}

pub(crate) fn download_url(url: &str) -> bool {
    let Some((host, path)) = url.strip_prefix("https://").and_then(|s| s.split_once('/')) else {
        return false;
    };
    domain(host) && !path.is_empty() && path.bytes().all(|c| c.is_ascii_graphic() && !matches!(c, b'\\' | b'#'))
}

impl SourceTrust {
    /// Pin a key obtained independently of the signed metadata.
    pub fn new(source: String, public_key: [u8; 32]) -> Result<Self, String> {
        if !identifier(&source) || !VerifyingKey::from_bytes(&public_key).is_ok_and(|key| !key.is_weak()) {
            return Err("invalid source identifier or signing key".into());
        }
        Ok(Self { source, public_key, revision: 0, metadata_digest: [0; 32], revoked: BTreeSet::new() })
    }

    pub fn is_revoked(&self, digest: &[u8; 32]) -> bool {
        self.revoked.contains(digest)
    }

    /// Browsing may use expired metadata. Only a refresh can advance the checkpoint.
    pub(crate) fn cached(&mut self, metadata: &[u8], signature: &[u8]) -> Result<VerifiedCatalog, String> {
        if self.metadata_digest != <[u8; 32]>::from(Sha256::digest(metadata)) {
            return Err("catalog cache does not match the saved checkpoint".into());
        }
        self.verify(metadata, signature, 0)
    }

    fn verify_signature(&self, metadata: &[u8], signature: &[u8]) -> Result<(), String> {
        if metadata.len() > crate::MAX_MESSAGE || !metadata.trim_ascii_start().starts_with(b"{") {
            return Err("invalid catalog size or format".into());
        }
        let key = VerifyingKey::from_bytes(&self.public_key).map_err(|_| "invalid source key")?;
        let signature = Signature::from_slice(signature).map_err(|_| "invalid signature length")?;
        key.verify_strict(metadata, &signature).map_err(|_| "invalid catalog signature".into())
    }

    pub(crate) fn names(&self, metadata: &[u8], signature: &[u8]) -> Result<ReleaseNames, String> {
        self.verify_signature(metadata, signature)?;
        let data: Names = serde_json::from_slice(metadata).map_err(|e| e.to_string())?;
        if data.schema != 1 || data.source != self.source {
            return Err("unsupported names schema or unexpected source".into());
        }
        let mut names = ReleaseNames::default();
        for ReleaseName { id, sha256, name } in data.names {
            if !identifier(&id)
                || name.trim().is_empty()
                || name.len() > 128
                || name.contains(char::is_control)
                || names.0.insert(sha256, (id, name)).is_some()
            {
                return Err("invalid or duplicate release name".into());
            }
        }
        Ok(names)
    }

    /// Times are Unix seconds. Persist the updated trust state before using
    /// the result. A failed refresh leaves the previous checkpoint intact.
    pub fn verify(&mut self, metadata: &[u8], signature: &[u8], now: u64) -> Result<VerifiedCatalog, String> {
        self.verify_signature(metadata, signature)?;
        let mut data: Metadata = serde_json::from_slice(metadata).map_err(|e| e.to_string())?;
        if data.schema != 1 || data.source != self.source {
            return Err("unsupported catalog schema or unexpected source".into());
        }
        if data.expires <= now {
            return Err("expired catalog".into());
        }
        let digest: [u8; 32] = Sha256::digest(metadata).into();
        if data.revision == 0
            || data.revision < self.revision
            || (data.revision == self.revision && digest != self.metadata_digest)
        {
            return Err("stale or conflicting catalog revision".into());
        }
        let mut seen = BTreeSet::new();
        for release in &data.releases {
            if !identifier(&release.id)
                || !download_url(&release.url)
                || !(1..=crate::package::MAX_PACKAGE as u64).contains(&release.size)
                || !seen.insert((&release.id, &release.version))
            {
                return Err("invalid or duplicate catalog release".into());
            }
        }
        self.revoked.extend(data.revoked);
        self.revision = data.revision;
        self.metadata_digest = digest;
        data.releases.retain(|release| !self.is_revoked(&release.sha256));
        Ok(VerifiedCatalog {
            public_key: self.public_key,
            metadata_digest: digest,
            expires: data.expires,
            releases: data.releases,
        })
    }

    /// Check the entire archive against the selected release at install time.
    pub fn check_package(
        &self,
        catalog: &VerifiedCatalog,
        selected: &Release,
        package: &Package,
        now: u64,
    ) -> Result<(), String> {
        if self.public_key != catalog.public_key
            || self.metadata_digest != catalog.metadata_digest
            || now >= catalog.expires
        {
            return Err("catalog is no longer current for this source".into());
        }
        let digest = package.digest();
        if self.is_revoked(&digest) {
            return Err("revoked plugin package".into());
        }
        let manifest = package.manifest();
        if !catalog.releases.contains(selected)
            || selected.id != manifest.id
            || selected.version != manifest.version
            || selected.size != package.bytes().len() as u64
            || selected.sha256 != digest
        {
            return Err("plugin package does not match the catalog".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::{Value, json};

    fn fixture() -> (SigningKey, SourceTrust, Package, Value) {
        let signer = SigningKey::from_bytes(&[1; 32]);
        let trust = SourceTrust::new("example".into(), signer.verifying_key().to_bytes()).unwrap();
        let manifest =
            crate::Manifest::parse(br#"{"api":1,"id":"example.a","name":"A","version":"1.0.0","runtime":"wasm"}"#)
                .unwrap();
        let package = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
        let data = json!({
            "schema": 1, "source": "example", "revision": 1, "expires": 100, "revoked": [],
            "releases": [{
                "id": manifest.id, "version": manifest.version, "url": "https://example.org/a.hamp",
                "size": package.bytes().len(), "sha256": package.digest()
            }]
        });
        (signer, trust, package, data)
    }

    fn refresh(trust: &mut SourceTrust, signer: &SigningKey, data: &Value) -> Result<VerifiedCatalog, String> {
        let bytes = serde_json::to_vec(data).unwrap();
        trust.verify(&bytes, &signer.sign(&bytes).to_bytes(), 50)
    }

    #[test]
    fn cached_names_require_the_source_signature_and_exact_release() {
        let (key, trust, package, data) = fixture();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.sqlite");
        let mut db = crate::registry::Registry::open(&path).unwrap();
        let url = "https://example.org/plugins.json";
        let catalog = serde_json::to_vec(&data).unwrap();
        db.connect_source(url, trust.public_key, &catalog, &key.sign(&catalog).to_bytes(), 50).unwrap();
        let mut release = db.sources().unwrap()[0].releases[0].clone();
        let mut names = json!({
            "schema": 1, "source": "example",
            "names": [{"id": release.id, "sha256": package.digest(), "name": "A (preview)"}],
        });
        let bytes = serde_json::to_vec(&names).unwrap();
        let sig = key.sign(&bytes).to_bytes();
        assert!(db.cache_names(url, &bytes, &[0; 64]).is_err());
        assert!(db.cache_names("https://example.org/other.json", &bytes, &sig).is_err());
        db.cache_names(url, &bytes, &sig).unwrap();
        drop(db);
        let db = crate::registry::Registry::open(&path).unwrap();
        let sources = db.sources().unwrap();
        let cached = &sources[0].names;
        assert_eq!(cached.get(&release), Some("A (preview)"));
        release.id.push('b');
        assert_eq!(cached.get(&release), None);
        release.id.pop();
        release.sha256[0] ^= 1;
        assert_eq!(cached.get(&release), None);
        rusqlite::Connection::open(path)
            .unwrap()
            .execute("UPDATE source_names SET signature=zeroblob(64)", [])
            .unwrap();
        let sources = db.sources().unwrap();
        assert_eq!(sources[0].names.get(&sources[0].releases[0]), None);

        let rejected = |names: &Value| {
            let bytes = serde_json::to_vec(names).unwrap();
            assert!(trust.names(&bytes, &key.sign(&bytes).to_bytes()).is_err());
        };
        names["source"] = json!("other");
        rejected(&names);
        names["source"] = json!("example");
        for invalid in [" ", "a\nb", &"a".repeat(129)] {
            names["names"][0]["name"] = json!(invalid);
            rejected(&names);
        }
    }

    #[test]
    fn requires_exact_bytes_pinned_signer_and_source() {
        let (key, mut trust, _, mut data) = fixture();
        let mut bytes = serde_json::to_vec(&data).unwrap();
        let signature = key.sign(&bytes).to_bytes();
        bytes.push(b' ');
        assert!(trust.verify(&bytes, &signature, 50).is_err());
        assert!(refresh(&mut trust, &SigningKey::from_bytes(&[2; 32]), &data).is_err());
        data["source"] = json!("another");
        assert!(refresh(&mut trust, &key, &data).is_err());
        assert!(SourceTrust::new("example".into(), [0; 32]).is_err());
    }

    #[test]
    fn rejects_rollback_equivocation_and_expiry_without_poisoning_state() {
        let (key, mut trust, package, mut data) = fixture();
        let first = refresh(&mut trust, &key, &data).unwrap();
        let selected = &first.releases()[0];
        assert!(trust.check_package(&first, selected, &package, 100).is_err());
        data["revision"] = json!(2);
        refresh(&mut trust, &key, &data).unwrap();
        assert!(trust.check_package(&first, selected, &package, 50).is_err());
        for (revision, expires) in [(1, 100), (2, 101), (3, 50)] {
            data["revision"] = json!(revision);
            data["expires"] = json!(expires);
            assert!(refresh(&mut trust, &key, &data).is_err());
        }
        data["revision"] = json!(2);
        data["expires"] = json!(100);
        let current = refresh(&mut trust, &key, &data).unwrap();
        trust.check_package(&current, selected, &package, 50).unwrap();
    }

    #[test]
    fn revocations_survive_restart_and_omission_in_later_metadata() {
        let (key, mut trust, package, mut data) = fixture();
        let selected: Release = serde_json::from_value(data["releases"][0].clone()).unwrap();
        data["revoked"] = json!([package.digest()]);
        let catalog = refresh(&mut trust, &key, &data).unwrap();
        assert!(catalog.releases().is_empty());
        let mut restored: SourceTrust = serde_json::from_slice(&serde_json::to_vec(&trust).unwrap()).unwrap();
        data["revoked"] = json!([]);
        assert!(refresh(&mut restored, &key, &data).is_err());
        data["revision"] = json!(2);
        let catalog = refresh(&mut restored, &key, &data).unwrap();
        assert!(restored.is_revoked(&package.digest()));
        assert!(catalog.releases().is_empty());
        assert!(restored.check_package(&catalog, &selected, &package, 50).is_err());
    }

    #[test]
    fn checks_all_four_release_fields() {
        for (field, value) in [
            ("id", json!("other")),
            ("version", json!("1.0.0+build")),
            ("size", json!(1)),
            ("sha256", json!(vec![0; 32])),
        ] {
            let (key, mut trust, package, mut data) = fixture();
            data["releases"][0][field] = value;
            let catalog = refresh(&mut trust, &key, &data).unwrap();
            assert!(trust.check_package(&catalog, &catalog.releases()[0], &package, 50).is_err());
        }
    }

    #[test]
    fn refuses_another_release_from_the_same_catalog() {
        let (key, mut trust, package, mut data) = fixture();
        let mut other = data["releases"][0].clone();
        other["version"] = json!("2.0.0");
        data["releases"].as_array_mut().unwrap().push(other);
        let catalog = refresh(&mut trust, &key, &data).unwrap();
        trust.check_package(&catalog, &catalog.releases()[0], &package, 50).unwrap();
        assert!(trust.check_package(&catalog, &catalog.releases()[1], &package, 50).is_err());
    }

    #[test]
    fn rejects_duplicate_releases_and_unsafe_addresses() {
        let (key, mut trust, _, mut data) = fixture();
        let release = &data["releases"][0];
        data["releases"] = json!([release, release]);
        assert!(refresh(&mut trust, &key, &data).is_err());
        for url in ["http://example.org/a", "https:///a", "https://a@b.org/a", "https://a.org/\na"] {
            assert!(!download_url(url));
        }
    }
}
