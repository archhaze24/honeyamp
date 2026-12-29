use ed25519_dalek::{Signer, SigningKey};
use honeyamp_plugins::{Manifest, Package, Permission, Registry, Runtime, catalog::Release, registry::Error};
use serde_json::json;

const URL: &str = "https://example.org/plugins.json";

fn package(version: &str) -> Package {
    let manifest = json!({
        "api": 1, "id": "one", "name": "One", "version": version, "runtime": "wasm",
        "provides": { "lyrics": "1.0.0" }
    });
    let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap()
}

fn refresh(
    registry: &mut Registry,
    signer: &SigningKey,
    revision: u64,
    package: &Package,
    revoked: &[[u8; 32]],
) -> Result<(), Error> {
    let release = Release {
        id: package.manifest().id.clone(),
        version: package.manifest().version.clone(),
        url: "https://example.org/one.hamp".into(),
        size: package.bytes().len() as u64,
        sha256: package.digest(),
    };
    let bytes = serde_json::to_vec(&json!({
        "schema": 1, "source": "example", "revision": revision, "expires": 100,
        "releases": [release], "revoked": revoked
    }))
    .unwrap();
    registry.refresh_source("example", &bytes, &signer.sign(&bytes).to_bytes(), 50)
}

#[test]
fn official_catalog_requires_all_three_pinned_values() -> Result<(), Error> {
    use honeyamp_plugins::registry::{OFFICIAL_ID, OFFICIAL_KEY, OFFICIAL_URL};
    let mut registry = Registry::open(":memory:".as_ref())?;
    let other = SigningKey::from_bytes(&[1; 32]).verifying_key().to_bytes();
    assert!(registry.pin_source(OFFICIAL_ID, OFFICIAL_URL, other).is_err());
    assert!(registry.pin_source(OFFICIAL_ID, URL, OFFICIAL_KEY).is_err());
    assert!(registry.pin_source("evil", OFFICIAL_URL, OFFICIAL_KEY).is_err());
    registry.pin_source(OFFICIAL_ID, OFFICIAL_URL, OFFICIAL_KEY)?;
    assert_eq!(registry.sources()?[0].public_key, OFFICIAL_KEY);
    Ok(())
}

#[test]
fn pins_cannot_claim_reserved_or_installed_identities() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    let key = SigningKey::from_bytes(&[1; 32]).verifying_key().to_bytes();
    registry.install(&package("1.0.0"), "taken")?;
    for id in ["taken", "local", "bundled", "official", "honeyamp.official", "../invalid"] {
        assert!(registry.pin_source(id, URL, key).is_err());
    }
    for url in [
        "https://raw.githubusercontent.com/archhaze24/honeyamp-plugins/main/catalog/plugins.json",
        "http://example.org/a.json",
        "https://example.org/a",
        "https://user@example.org/a.json",
    ] {
        assert!(registry.pin_source("example", url, key).is_err());
    }
    assert!(registry.pin_source("example", URL, [0; 32]).is_err());
    assert!(registry.sources()?.is_empty());
    Ok(())
}

#[test]
fn failed_connection_leaves_no_new_pin_or_reactivation() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    let signer = SigningKey::from_bytes(&[3; 32]);
    let key = signer.verifying_key().to_bytes();
    let data = br#"{"schema":1,"source":"example","revision":2,"expires":100,"releases":[],"revoked":[]}"#;
    let sig = signer.sign(data).to_bytes();
    assert!(registry.connect_source(URL, key, data, &[0; 64], 50).is_err());
    assert!(registry.sources()?.is_empty());
    registry.connect_source(URL, key, data, &sig, 50)?;
    assert_eq!(registry.sources()?[0].revision, 2);
    registry.remove_source("example")?;
    assert!(registry.connect_source(URL, key, data, &sig, 100).is_err());
    assert!(registry.sources()?.is_empty());
    Ok(())
}

#[test]
fn reviewed_catalog_update_keeps_access_only_for_the_same_grant() -> Result<(), Error> {
    check_catalog_grant(Runtime::Wasm)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn native_catalog_update_keeps_access_only_for_the_same_grant() -> Result<(), Error> {
    check_catalog_grant(Runtime::Native)
}

fn check_catalog_grant(runtime: Runtime) -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut db = Registry::open(&path)?;
    let signer = SigningKey::from_bytes(&[2; 32]);
    db.pin_source("example", URL, signer.verifying_key().to_bytes())?;
    let music = |version: &str, scope: &str, extra: bool| {
        let mut m = json!({
            "id":"music", "api":1, "name":"Music", "version":version, "runtime":"wasm",
            "permissions":[{"network":"auth.example.org"},{"network":"music.example.org"}],
            "provides":{"catalog":"1.0.0","honeyamp.music-source":"1.0.0","honeyamp.playback":"1.0.0"},
            "account":{
                "authorization":"https://auth.example.org/authorize",
                "token_url":"https://auth.example.org/token", "api_host":"music.example.org", "scope":scope
            },
            "actions":{
                "connect":{"label":"Sign in","description":"Connect account","mode":"login"},
                "disconnect":{"label":"Sign out","description":"Disconnect account","mode":"logout"}
            }
        });
        if extra {
            m["permissions"].as_array_mut().unwrap().push(json!("player_read"));
        }
        let mut manifest = Manifest::parse(&serde_json::to_vec(&m).unwrap()).unwrap();
        match runtime {
            Runtime::Wasm => Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap(),
            Runtime::Native => {
                manifest.runtime = runtime;
                manifest.permissions.insert(Permission::NativeCode);
                Package::build(&manifest, b"#!/bin/sh\nexit 0\n").unwrap()
            }
        }
    };
    let old = music("1.0.0", "read", false);
    refresh(&mut db, &signer, 1, &old, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    db.install_reviewed(&old, "example", Some((&release, 50)), true)?;
    db.select("catalog", Some("music"))?;
    for (revision, candidate) in [(2, music("1.1.0", "write", false)), (3, music("1.2.0", "read", true))] {
        refresh(&mut db, &signer, revision, &candidate, &[])?;
        let release = db.sources()?.remove(0).releases.remove(0);
        assert!(db.review_catalog_update(&candidate, "example", &release, 50)?.is_none());
    }
    let new = music("1.4.0", "read", false);
    if runtime == Runtime::Wasm {
        let mut m = new.manifest().clone();
        m.permissions.insert(Permission::AudioRedirect("cdn.example.org".into()));
        let expanded = Package::build(&m, new.payload()).unwrap();
        refresh(&mut db, &signer, 4, &expanded, &[])?;
        let release = db.sources()?.remove(0).releases.remove(0);
        let review = db.review_catalog_update(&expanded, "example", &release, 50)?.unwrap();
        assert!(!review.keep_by_default());
    }
    if runtime == Runtime::Native {
        let mut local = Registry::open(":memory:".as_ref())?;
        local.install_reviewed(&old, "local", None, true)?;
        assert!(local.review_account_update(&new, old.digest())?.is_none());
        let mut m = serde_json::to_value(new.manifest()).unwrap();
        m["actions"]["watch"] = json!({
            "label":"Watch", "description":"Watch playback", "mode":"service", "start_when":"auto"
        });
        m["settings"] = json!({"auto":{
            "label":"Run at startup", "description":"Start watching", "kind":{"type":"bool"}, "default":true
        }});
        let startup = Package::build(&serde_json::from_value(m).unwrap(), new.payload()).unwrap();
        refresh(&mut db, &signer, 4, &startup, &[])?;
        let release = db.sources()?.remove(0).releases.remove(0);
        assert!(db.review_catalog_update(&startup, "example", &release, 50)?.is_none());
    }
    refresh(&mut db, &signer, 5, &new, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    let review = db.review_catalog_update(&new, "example", &release, 50)?.unwrap();
    assert!(review.keep_by_default());
    assert!(db.install_catalog_update(&new, "example", &release, 100, review.clone()).is_err());
    db.revoke("music")?;
    assert!(db.review_catalog_update(&new, "example", &release, 50)?.is_none());
    db.approve("music", old.digest())?;
    assert!(matches!(db.install_catalog_update(&new, "example", &release, 50, review), Err(Error::Changed)));
    let key = db.account_key("music", old.digest())?;
    let review = db.review_catalog_update(&new, "example", &release, 50)?.unwrap();
    db.install_catalog_update(&new, "example", &release, 50, review)?;
    drop(db);
    let db = Registry::open(&path)?;
    assert_eq!(db.get("music")?.queue_predecessors, [old.digest()]);
    assert!(db.get("music")?.enabled);
    assert!(db.account_key("music", new.digest())? == key);
    assert!(db.account_key("music", old.digest()).is_err());
    assert_eq!(db.selections()?["catalog"], "music");
    drop(db);
    // Reopen the same approved package pair with the pre-history schema.
    rusqlite::Connection::open(&path)?.execute_batch(
        "DROP TRIGGER clear_queue_predecessors; DROP TRIGGER remove_queue_predecessors;
         DROP TABLE queue_predecessors; PRAGMA user_version=1;",
    )?;
    let mut db = Registry::open(&path)?;
    // Migration only recovers Wasm queues.
    let predecessors = db.get("music")?.queue_predecessors;
    match runtime {
        Runtime::Wasm => assert_eq!(predecessors, [old.digest()]),
        Runtime::Native => assert!(predecessors.is_empty()),
    }
    db.revoke("music")?;
    db.approve("music", new.digest())?;
    assert!(db.get("music")?.queue_predecessors.is_empty());
    Ok(())
}

#[test]
fn adding_raw_access_or_changing_a_form_cannot_inherit_a_web_session() -> Result<(), Error> {
    let signer = SigningKey::from_bytes(&[3; 32]);
    let mut db = Registry::open(":memory:".as_ref())?;
    db.pin_source("example", URL, signer.verifying_key().to_bytes())?;
    let web = |version: &str, label: &str, read: bool| {
        let mut m = json!({
            "api": 1, "id": "music", "name": "Music", "version": version, "runtime": "wasm",
            "permissions":[{"network":"auth.example.org"}, {"web_request":"auth.example.org"},
                {"session":[{"key":"session","host":"auth.example.org","label":label}]}],
            "actions":{
                "login":{"mode":"login","label":"Connect","description":"Save a session."},
                "logout":{"mode":"logout","label":"Disconnect","description":"Remove a session."}
            }
        });
        if read {
            m["permissions"].as_array_mut().unwrap().push(json!("read_session"));
        }
        let manifest = Manifest::parse(&serde_json::to_vec(&m).unwrap()).unwrap();
        Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap()
    };
    let old = web("1.0.0", "Cookie", false);
    refresh(&mut db, &signer, 1, &old, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    db.install_reviewed(&old, "example", Some((&release, 50)), true)?;
    let key = db.account_key("music", old.digest())?;
    for (revision, candidate) in [(2, web("1.1.0", "Cookie", true)), (3, web("1.2.0", "New field", false))] {
        refresh(&mut db, &signer, revision, &candidate, &[])?;
        let release = db.sources()?.remove(0).releases.remove(0);
        assert!(db.review_catalog_update(&candidate, "example", &release, 50)?.is_none());
    }
    let same_form = web("1.3.0", "Cookie", false);
    refresh(&mut db, &signer, 4, &same_form, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    let review = db.review_catalog_update(&same_form, "example", &release, 50)?.unwrap();
    assert!(review.keep_by_default());
    db.install_catalog_update(&same_form, "example", &release, 50, review)?;
    assert_eq!(db.account_key("music", same_form.digest())?, key);

    let mut local = Registry::open(":memory:".as_ref())?;
    local.install_reviewed(&old, "local", None, true)?;
    assert!(local.review_account_update(&same_form, old.digest())?.is_none());
    Ok(())
}

#[test]
fn new_event_subscriptions_need_review_even_with_existing_permissions() -> Result<(), Error> {
    let mut db = Registry::open(":memory:".as_ref())?;
    let signer = SigningKey::from_bytes(&[3; 32]);
    db.pin_source("example", URL, signer.verifying_key().to_bytes())?;
    let mut manifest = package("1.0.0").manifest().clone();
    manifest.permissions.extend([Permission::PlayerEvents, Permission::LibraryRead]);
    let old = Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap();
    refresh(&mut db, &signer, 1, &old, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    db.install_reviewed(&old, "example", Some((&release, 50)), true)?;
    manifest.version.patch += 1;
    manifest.subscriptions.insert(honeyamp_plugins::manifest::EventTopic::Library);
    let new = Package::build(&manifest, old.payload()).unwrap();
    refresh(&mut db, &signer, 2, &new, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    assert!(db.review_catalog_update(&new, "example", &release, 50)?.is_none());
    Ok(())
}

#[test]
fn signed_updates_preserve_enabled_state_without_an_account() -> Result<(), Error> {
    let mut db = Registry::open(":memory:".as_ref())?;
    let signer = SigningKey::from_bytes(&[3; 32]);
    db.pin_source("example", URL, signer.verifying_key().to_bytes())?;
    let old = package("1.0.0");
    refresh(&mut db, &signer, 1, &old, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    db.install_reviewed(&old, "example", Some((&release, 50)), true)?;
    let new = package("1.1.0");
    refresh(&mut db, &signer, 2, &new, &[])?;
    let release = db.sources()?.remove(0).releases.remove(0);
    let review = db.review_catalog_update(&new, "example", &release, 50)?.unwrap();
    db.install_catalog_update(&new, "example", &release, 50, review)?;
    assert!(db.get("one")?.enabled);
    Ok(())
}

#[test]
fn checks_current_signed_metadata_at_install_even_after_restart() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    let signer = SigningKey::from_bytes(&[1; 32]);
    let key = signer.verifying_key().to_bytes();
    registry.pin_source("example", URL, key)?;
    assert_eq!(registry.sources()?[0].revision, 0);
    let old = package("1.0.0");
    let new = package("2.0.0");
    assert!(registry.install(&old, "example").is_err());
    refresh(&mut registry, &signer, 1, &old, &[])?;
    let selected = registry.sources()?.remove(0).releases.remove(0);
    drop(registry);

    let mut registry = Registry::open(&path)?;
    assert!(refresh(&mut registry, &SigningKey::from_bytes(&[2; 32]), 2, &new, &[]).is_err());
    let source = registry.sources()?.remove(0);
    assert_eq!(source.public_key, key);
    assert_eq!(source.url, URL);
    assert_eq!((source.revision, source.expires), (1, 100));
    assert_eq!(source.releases.as_slice(), std::slice::from_ref(&selected));
    assert!(registry.install_release("example", &selected, &old, 100).is_err());
    assert!(registry.install_release("example", &selected, &new, 50).is_err());
    refresh(&mut registry, &signer, 2, &new, &[])?;
    assert!(registry.install_release("example", &selected, &old, 50).is_err());
    assert!(registry.list()?.is_empty());
    let current = &registry.sources()?[0].releases[0];
    assert!(registry.install_reviewed(&old, "example", Some((&selected, 50)), true).is_err());
    registry.install_reviewed(&new, "example", Some((current, 50)), true)?;
    assert!(registry.get("one")?.enabled);
    assert!(registry.package_available("one", new.digest())?);
    registry.uninstall("one")?;
    assert!(!registry.package_available("one", new.digest())?);
    registry.install_release("example", current, &new, 50)?;
    assert!(registry.package_available("one", new.digest())?);
    assert!(!registry.get("one")?.enabled);
    registry.approve("one", new.digest())?;
    registry.remove_source("example")?;
    assert!(!registry.get("one")?.enabled);
    assert!(!registry.package_available("one", new.digest())?);
    assert!(registry.approve("one", new.digest()).is_err());
    assert!(registry.install_release("example", &selected, &old, 50).is_err());
    Ok(())
}

#[test]
fn revocation_disables_dependents_and_survives_removal_and_omission() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    let signer = SigningKey::from_bytes(&[1; 32]);
    let key = signer.verifying_key().to_bytes();
    registry.pin_source("example", URL, key)?;
    let old = package("1.0.0");
    refresh(&mut registry, &signer, 1, &old, &[])?;
    registry.install_release("example", &registry.sources()?[0].releases[0], &old, 50)?;
    registry.approve("one", old.digest())?;
    let caller = Manifest::parse(
        br#"{"api":1,"id":"viewer","name":"Viewer","version":"1.0.0","runtime":"wasm",
        "requires":{"lyrics":{"version":"^1"}},"permissions":[{"interface":"lyrics"}]}"#,
    )
    .unwrap();
    let caller = Package::build(&caller, b"\0asm\x01\0\0\0").unwrap();
    registry.install(&caller, "local")?;
    registry.approve("viewer", caller.digest())?;
    refresh(&mut registry, &signer, 2, &old, &[old.digest(), caller.digest()])?;
    assert!(registry.resolution()?.activation_order().is_empty());
    assert!(!registry.package_available("one", old.digest())?);
    assert!(registry.package_available("viewer", caller.digest())?);
    assert!(registry.approve("one", old.digest()).is_err());
    registry.remove_source("example")?;
    assert!(registry.sources()?.is_empty());
    drop(registry);

    let mut registry = Registry::open(&path)?;
    let new = package("2.0.0");
    assert!(registry.install(&new, "example").is_err());
    assert!(refresh(&mut registry, &signer, 3, &new, &[]).is_err());
    assert!(registry.pin_source("example", URL, SigningKey::from_bytes(&[2; 32]).verifying_key().to_bytes()).is_err());
    assert!(registry.pin_source("example", "https://other.org/a.json", key).is_err());
    registry.pin_source("example", URL, key)?;
    assert!(refresh(&mut registry, &signer, 1, &old, &[]).is_err());
    refresh(&mut registry, &signer, 3, &old, &[])?;
    assert!(registry.sources()?[0].releases.is_empty());
    assert!(!registry.package_available("one", old.digest())?);
    assert!(registry.approve("one", old.digest()).is_err());
    refresh(&mut registry, &signer, 4, &new, &[])?;
    registry.install_release("example", &registry.sources()?[0].releases[0], &new, 50)?;
    assert!(registry.get("one")?.rollback.is_none());
    assert!(registry.rollback("one", old.digest()).is_err());
    registry.approve("one", new.digest())?;
    assert!(!registry.get("viewer")?.enabled);
    registry.approve("viewer", caller.digest())
}

#[test]
fn disconnect_and_revocation_hide_rollback_targets() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    let signer = SigningKey::from_bytes(&[1; 32]);
    let key = signer.verifying_key().to_bytes();
    registry.pin_source("example", URL, key)?;
    let old = package("1.0.0");
    let new = package("2.0.0");
    for (revision, package) in [(1, &old), (2, &new)] {
        refresh(&mut registry, &signer, revision, package, &[])?;
        registry.install_release("example", &registry.sources()?[0].releases[0], package, 50)?;
    }
    let reviewed = registry.get("one")?.rollback.unwrap();
    assert!(!registry.package_available("one", old.digest())?);
    registry.remove_source("example")?;
    assert!(registry.list()?[0].rollback.is_none());
    registry.pin_source("example", URL, key)?;
    assert!(registry.package_available("one", new.digest())?);
    assert!(registry.get("one")?.rollback.is_some());
    refresh(&mut registry, &signer, 3, &new, &[old.digest()])?;
    assert!(registry.get("one")?.rollback.is_none());
    assert!(matches!(registry.rollback("one", reviewed.digest), Err(Error::Disabled)));
    Ok(())
}

#[test]
fn rechecks_cached_signature_and_commits_revocations_with_checkpoint() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    let signer = SigningKey::from_bytes(&[1; 32]);
    registry.pin_source("example", URL, signer.verifying_key().to_bytes())?;
    let one = package("1.0.0");
    refresh(&mut registry, &signer, 1, &one, &[])?;
    let selected = &registry.sources()?[0].releases[0];
    let db = rusqlite::Connection::open(&path)?;
    db.execute("UPDATE sources SET signature=zeroblob(64)", [])?;
    assert!(registry.install_release("example", selected, &one, 50).is_err());
    refresh(&mut registry, &signer, 1, &one, &[])?;
    registry.install_release("example", selected, &one, 50)?;
    registry.approve("one", one.digest())?;
    db.execute_batch(
        "CREATE TRIGGER fail_update BEFORE UPDATE OF approved ON packages
        BEGIN SELECT RAISE(ABORT, 'update failed'); END;",
    )?;
    assert!(refresh(&mut registry, &signer, 2, &one, &[one.digest()]).is_err());
    assert_eq!(registry.sources()?[0].revision, 1);
    assert!(registry.get("one")?.enabled);
    Ok(())
}
