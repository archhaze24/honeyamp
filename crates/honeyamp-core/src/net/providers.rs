//! The host owns network policy, request pacing and binary downloads. A grant
//! revoked and reissued between two steps never revives a pending lookup.
use super::{Gate, HttpError, MAX_BODY, Service};
use honeyamp_plugins::{Host, Manifest, Registry, invoke_linked};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;

/// Why an installed plugin cannot perform an automatic lookup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LookupIssue {
    InterfaceVersion,
    PackageVersion,
    RuntimeOrDependency,
    Permissions,
}

/// Installed lookup providers share an existing service grant and cache.
/// They must use the same endpoints and cannot delegate access to dependencies.
pub fn compatible_lookup(interface: &str, candidate: &Manifest) -> bool {
    lookup_issue(interface, candidate).is_none()
}

/// Settings uses the same checks as the lookup worker. Parsing the built-in
/// manifests once keeps the check cheap while the review card animates.
pub fn lookup_issue(interface: &str, candidate: &Manifest) -> Option<LookupIssue> {
    let base = match interface {
        "honeyamp.lyrics" => super::bundled_provider(false),
        "honeyamp.artist-picture" => super::bundled_provider(true),
        _ => return Some(LookupIssue::InterfaceVersion),
    };
    if candidate.provides.get(interface).is_none_or(|v| v.major != 1 || !v.pre.is_empty()) {
        return Some(LookupIssue::InterfaceVersion);
    }
    if candidate.id == base.id && candidate.version.cmp_precedence(&base.version).is_lt() {
        return Some(LookupIssue::PackageVersion);
    }
    if candidate.runtime != base.runtime || !candidate.requires.is_empty() {
        return Some(LookupIssue::RuntimeOrDependency);
    }
    (candidate.permissions != base.permissions).then_some(LookupIssue::Permissions)
}

type Blob = Option<(String, Vec<u8>)>;

struct Lookup<'a> {
    gate: &'a Gate,
    service: Service,
    grant: u64,
    network: u64,
    blob: Blob,
    requested: bool,
    installed: Option<(Registry, String, String, [u8; 32])>,
}

impl<'a> Lookup<'a> {
    fn new(gate: &'a Gate, service: Service) -> Self {
        Self {
            gate,
            service,
            grant: gate.permissions.for_service(service).0.load(Ordering::Acquire),
            network: gate.switch.0.load(Ordering::Acquire),
            blob: None,
            requested: false,
            installed: None,
        }
    }

    fn current(&self) -> bool {
        self.installed.as_ref().is_none_or(|(db, interface, id, digest)| {
            db.selections().is_ok_and(|routes| routes.get(interface) == Some(id))
                && db.get(id).is_ok_and(|p| p.enabled && p.digest == *digest)
        })
    }

    fn allowed(&self) -> bool {
        self.grant % 2 == 1
            && self.gate.is_on()
            && self.network == self.gate.switch.0.load(Ordering::Acquire)
            && self.grant == self.gate.permissions.for_service(self.service).0.load(Ordering::Acquire)
    }

    fn run(
        &mut self,
        manifest: &[u8],
        handler: fn(&[u8]) -> Vec<u8>,
        interface: &str,
        params: Value,
    ) -> Result<Value, HttpError> {
        if !self.allowed() || !self.current() {
            return Err(HttpError::Offline);
        }
        let manifest = Manifest::parse(manifest).map_err(HttpError::Transport)?;
        // A catalog entry or a matching ID alone cannot redirect a lookup.
        // Explicit selection and fresh package consent are both required.
        let mut installed = None;
        if let Some(path) = self.gate.registry.as_ref().filter(|p| p.is_file()) {
            let db = Registry::open(path).map_err(|e| HttpError::Transport(e.to_string()))?;
            if let Some(id) = db.selections().map_err(|e| HttpError::Transport(e.to_string()))?.remove(interface)
                && let Ok(entry) = db.get(&id)
                && entry.enabled
                && compatible_lookup(interface, &entry.manifest)
            {
                let digest = entry.digest;
                let live = Registry::open(path).map_err(|e| HttpError::Transport(e.to_string()))?;
                self.installed = Some((live, interface.to_owned(), id, digest));
                let response =
                    db.invoke_selected_matching(interface, "lookup", params.clone(), self, |_, hash| hash == digest);
                // Never re-send a request after the guest has reached the network.
                // A broken guest that failed before I/O can safely yield to the bundled handler.
                if !self.allowed() || !self.current() {
                    return Err(HttpError::Offline);
                }
                installed = match response {
                    Ok(value) => value,
                    Err(_) if !self.requested => None,
                    Err(e) => return Err(HttpError::Transport(e)),
                };
                if installed.is_none() {
                    self.installed = None;
                }
            }
        }
        let result = match installed {
            Some(result) => Ok(result),
            None => invoke_linked(&manifest, handler, interface, "lookup", params, self),
        };
        if !self.allowed() || !self.current() {
            return Err(HttpError::Offline);
        }
        result.map_err(HttpError::Transport)
    }
}

impl Host for Lookup<'_> {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if !self.allowed() || !self.current() {
            return Err("offline".into());
        }
        let host = params["host"].as_str().ok_or("missing host")?;
        let path = params["path"].as_str().ok_or("missing path")?;
        if !path.starts_with('/') || path.starts_with("//") || path.len() > 8192 {
            return Err("invalid path".into());
        }
        let service = match host {
            "lrclib.net" => Service::Lrclib,
            "musicbrainz.org" => Service::MusicBrainz,
            "www.wikidata.org" => Service::Wikidata,
            "commons.wikimedia.org" | "upload.wikimedia.org" => Service::Commons,
            _ => return Err("unrecognized service".into()),
        };
        if (service == Service::Lrclib) != (self.service == Service::Lrclib) {
            return Err("wrong grant".into());
        }
        self.requested = true;
        let response = self
            .gate
            .get_while(service, &format!("https://{host}{path}"), &|| self.current())
            .map_err(|e| e.to_string())?;
        if !self.allowed() || !self.current() {
            return Err("offline".into());
        }
        let status = response.status;
        match method {
            "http.get" if response.body.len() <= 256 * 1024 => {
                let text = String::from_utf8(response.body).map_err(|_| "invalid UTF-8")?;
                Ok(json!({"status":status,"text":text}))
            }
            "http.blob" if self.blob.is_none() && response.body.len() as u64 <= MAX_BODY => {
                let handle = "image-1";
                if status == 200 {
                    self.blob = Some((handle.to_owned(), response.body))
                }
                Ok(json!({"status":status,"blob":handle}))
            }
            _ => Err("unsupported or oversized response".into()),
        }
    }
}

pub(super) fn lyrics(gate: &Gate, params: Value) -> Result<Value, HttpError> {
    Lookup::new(gate, Service::Lrclib).run(
        honeyamp_lrclib::MANIFEST,
        honeyamp_lrclib::invoke,
        "honeyamp.lyrics",
        params,
    )
}

pub(super) fn picture(gate: &Gate, params: Value) -> Result<(Value, Blob), HttpError> {
    let mut lookup = Lookup::new(gate, Service::Commons);
    let response = lookup.run(
        honeyamp_artist_pictures::MANIFEST,
        honeyamp_artist_pictures::invoke,
        "honeyamp.artist-picture",
        params,
    )?;
    Ok((response, lookup.blob))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{NetworkSwitch, fixture::Fixtures};
    use honeyamp_plugins::Package;
    use std::{path::PathBuf, sync::Arc};

    fn fallback(_: &[u8]) -> Vec<u8> {
        br#"{"result":{"kind":"fallback"}}"#.to_vec()
    }

    #[test]
    fn compatible_providers_cannot_expand_existing_grants() {
        let mut m = Manifest::parse(honeyamp_lrclib::MANIFEST).unwrap();
        m.id = "example.lyrics".into();
        assert!(compatible_lookup("honeyamp.lyrics", &m));
        assert!(!compatible_lookup("honeyamp.artist-picture", &m));
        m.permissions.insert(honeyamp_plugins::Permission::Network("example.org".into()));
        assert!(!compatible_lookup("honeyamp.lyrics", &m));
        assert_eq!(lookup_issue("honeyamp.lyrics", &m), Some(LookupIssue::Permissions));
    }

    #[test]
    fn lookup_rejections_explain_the_same_policy_as_the_worker() {
        for (interface, manifest) in [
            ("honeyamp.lyrics", honeyamp_lrclib::MANIFEST),
            ("honeyamp.artist-picture", honeyamp_artist_pictures::MANIFEST),
        ] {
            let base = Manifest::parse(manifest).unwrap();
            assert_eq!(lookup_issue(interface, &base), None);
            let mut older = base.clone();
            older.version = "0.0.1".parse().unwrap();
            assert_eq!(lookup_issue(interface, &older), Some(LookupIssue::PackageVersion));
            older.id = "example.alternative".into();
            assert_eq!(lookup_issue(interface, &older), None);
            for version in ["2.0.0", "1.1.0-alpha.1"] {
                older.provides.insert(interface.into(), version.parse().unwrap());
                assert_eq!(lookup_issue(interface, &older), Some(LookupIssue::InterfaceVersion));
            }
            let mut native = base.clone();
            native.runtime = honeyamp_plugins::Runtime::Native;
            assert_eq!(lookup_issue(interface, &native), Some(LookupIssue::RuntimeOrDependency));
            let mut linked = base.clone();
            linked.requires.insert("example.helper".into(), serde_json::from_value(json!({"version":"*"})).unwrap());
            assert_eq!(lookup_issue(interface, &linked), Some(LookupIssue::RuntimeOrDependency));
            let mut missing = base;
            missing.permissions.clear();
            assert_eq!(lookup_issue(interface, &missing), Some(LookupIssue::Permissions));
        }
    }

    #[test]
    fn guest_failure_before_network_io_falls_back_to_bundled_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plugins.sqlite");
        let mut db = Registry::open(&path).unwrap();
        let fixtures = Arc::new(Fixtures::default());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true)).with_registry(Some(path));
        let manifest = honeyamp_lrclib::MANIFEST;
        let mut m = Manifest::parse(manifest).unwrap();
        m.id = "example.broken".into();
        let package = Package::build(&m, b"\0asm\x01\0\0\0").unwrap();
        db.install(&package, "local").unwrap();
        db.approve(&m.id, package.digest()).unwrap();
        db.select("honeyamp.lyrics", Some(&m.id)).unwrap();
        let reply = Lookup::new(&gate, Service::Lrclib).run(manifest, fallback, "honeyamp.lyrics", json!({})).unwrap();
        assert_eq!(reply["kind"], "fallback");
        assert!(fixtures.asked().is_empty());
    }

    #[test]
    #[ignore = "set HONEYAMP_TEST_LRCLIB_WASM to the release plugin"]
    fn installed_lrclib_decodes_a_song_with_word_timings() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("plugins.sqlite");
        let mut db = Registry::open(&db_path).unwrap();
        let manifest = Manifest::parse(honeyamp_lrclib::MANIFEST).unwrap();
        let wasm = std::fs::read(std::env::var_os("HONEYAMP_TEST_LRCLIB_WASM").unwrap()).unwrap();
        let package = Package::build(&manifest, &wasm).unwrap();
        db.install(&package, "local").unwrap();
        db.approve(&manifest.id, package.digest()).unwrap();
        db.select("honeyamp.lyrics", Some(&manifest.id)).unwrap();
        let fixtures = Arc::new(Fixtures::default());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true)).with_registry(Some(db_path));
        let mut yaml = String::from("version: '1.0'\nmetadata: {artist: Sky, title: Rain}\nlines:\n");
        for i in 0..60 {
            let start = i * 3000;
            yaml.push_str(&format!(
                "  - text: 'Slow rain'\n    start_ms: {start}\n    words:\n      - {{text: 'Slow ', start_ms: {start}}}\n      - {{text: rain, start_ms: {}}}\n",
                start + 1200
            ));
        }
        fixtures.answer("https://lrclib.net/api/get", 200, json!({"lyricsfile":yaml}).to_string());
        let query = crate::net::lrclib::Query {
            artist: "Sky".into(),
            title: "Rain".into(),
            album: "Air".into(),
            duration_s: Some(180),
        };
        let found = crate::net::lrclib::fetch(&gate, &query).unwrap();
        assert!(matches!(found, crate::net::lrclib::Found::Lyricsfile(file)
            if file.lines.len() == 60 && file.lines[59].words[1].start_ms == 178200));
    }

    #[test]
    #[ignore = "build the Wasm examples first"]
    fn installed_metadata_packages_take_over_only_after_selection() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let examples = root
            .join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()))
            .join("wasm32-unknown-unknown/debug/examples");
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("plugins.sqlite");
        let mut db = Registry::open(&db_path).unwrap();
        let fixtures = Arc::new(Fixtures::default());
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true)).with_registry(Some(db_path.clone()));
        fixtures.answer("https://lrclib.net/api/get", 200, r#"{"instrumental":true}"#);
        fixtures.answer("https://www.wikidata.org/w/api.php?action=query", 200, r#"{"query":{"search":[]}}"#);
        for (service, manifest, interface, example, params, expected) in [
            (
                Service::Lrclib,
                honeyamp_lrclib::MANIFEST,
                "honeyamp.lyrics",
                "lrclib",
                json!({"title":"Rain","artist":"Sky","album":"Air","duration_s":100}),
                "instrumental",
            ),
            (
                Service::Commons,
                honeyamp_artist_pictures::MANIFEST,
                "honeyamp.artist-picture",
                "pictures",
                json!({"name":"Sky","mbid":"0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"}),
                "nothing",
            ),
        ] {
            let m = Manifest::parse(manifest).unwrap();
            let package = if let Some(dir) = std::env::var_os("HONEYAMP_TEST_PACKAGES") {
                let path = PathBuf::from(dir).join(format!("{}-{}.hamp", m.id, m.version));
                Package::parse(std::fs::read(path).unwrap()).unwrap()
            } else {
                Package::build(&m, &std::fs::read(examples.join(format!("{example}.wasm"))).unwrap()).unwrap()
            };
            let run = || {
                Lookup::new(&gate, service).run(manifest, fallback, interface, params.clone()).unwrap()["kind"].clone()
            };
            db.install(&package, "local").unwrap();
            assert_eq!(run(), "fallback");
            db.approve(&m.id, package.digest()).unwrap();
            assert_eq!(run(), "fallback");
            db.select(interface, Some(&m.id)).unwrap();
            assert_eq!(run(), expected);
            if service == Service::Lrclib {
                let outage = Arc::new(Fixtures::default());
                outage.answer("https://lrclib.net/api/get", 503, "");
                let unavailable =
                    Gate::unspaced(outage.clone(), NetworkSwitch::new(true)).with_registry(Some(db_path.clone()));
                assert!(Lookup::new(&unavailable, service).run(manifest, fallback, interface, params.clone()).is_err());
                assert_eq!(outage.asked().len(), 1);
            }
            db.revoke(&m.id).unwrap();
            assert_eq!(run(), "fallback");
        }
        assert_eq!(fixtures.asked().len(), 2);
    }
}
