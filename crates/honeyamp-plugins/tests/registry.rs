use honeyamp_plugins::{Manifest, Package, Registry, interfaces::ResolveError, registry::Error};
use serde_json::json;

fn package(id: &str, version: &str, provides: &str, requires: Option<&str>) -> Package {
    let mut manifest = json!({
        "api": 1, "id": id, "name": id, "version": version, "runtime": "wasm",
        "provides": { (provides): "1.0.0" }
    });
    if let Some(interface) = requires {
        manifest["requires"] = json!({ (interface): { "version": "^1" } });
        manifest["permissions"] = json!([{ "interface": interface }]);
    }
    let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    Package::build(&manifest, b"\0asm\x01\0\0\0").unwrap()
}

#[test]
fn update_and_rollback_each_require_fresh_approval() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    let old = package("one", "1.0.0", "lyrics", None);
    let new = package("one", "1.1.0", "lyrics", None);
    registry.install(&old, "catalog")?;
    assert!(!registry.get("one")?.enabled);
    registry.approve("one", old.digest())?;
    registry.install(&new, "catalog")?;
    assert!(matches!(registry.approve("one", old.digest()), Err(Error::Changed)));
    assert!(!registry.get("one")?.enabled);
    registry.approve("one", new.digest())?;
    drop(registry);

    let mut registry = Registry::open(&path)?;
    assert!(matches!(registry.rollback("one", new.digest()), Err(Error::Changed)));
    let current = registry.get("one")?;
    assert!(current.enabled);
    let target = current.rollback.unwrap();
    assert_eq!(target.digest, old.digest());
    assert_eq!(target.version, old.manifest().version);
    assert_eq!(current.digest, new.digest());
    assert_eq!(registry.previous("one")?.bytes(), old.bytes());
    registry.rollback("one", old.digest())?;
    let restored = registry.get("one")?;
    assert!(!restored.enabled && restored.rollback.is_none());
    assert_eq!(restored.digest, old.digest());
    assert_eq!(restored.manifest.version, old.manifest().version);
    assert!(matches!(registry.previous("one"), Err(Error::Missing)));
    registry.approve("one", old.digest())
}

#[test]
fn conflicting_installs_preserve_approval_and_history() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    let original = package("one", "1.0.0", "lyrics", None);
    registry.install(&original, "catalog")?;
    registry.approve("one", original.digest())?;
    for (version, source) in
        [("0.9.0", "catalog"), ("1.0.0", "catalog"), ("1.0.0+build", "catalog"), ("2.0.0", "other")]
    {
        let candidate = package("one", version, "lyrics", None);
        assert!(matches!(registry.install(&candidate, source), Err(Error::Conflict)));
    }
    let current = registry.get("one")?;
    assert!(current.enabled && current.rollback.is_none());
    assert_eq!(current.source, "catalog");
    assert_eq!(current.digest, original.digest());
    Ok(())
}

#[test]
fn get_only_reads_the_requested_package() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    for id in ["one", "two"] {
        registry.install(&package(id, "1.0.0", "lyrics", None), "local")?;
    }
    let db = rusqlite::Connection::open(&path)?;
    db.execute("UPDATE packages SET manifest=zeroblob(1) WHERE id='two'", [])?;
    assert!(registry.list().is_err());
    assert_eq!(registry.get("one")?.manifest.id, "one");
    assert!(matches!(registry.get("missing"), Err(Error::Missing)));
    Ok(())
}

#[test]
fn upgrades_old_history_and_rejects_a_swapped_target() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let old = package("one", "1.0.0", "lyrics", None);
    let new = package("one", "2.0.0", "lyrics", None);
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch(
        "CREATE TABLE packages(id TEXT PRIMARY KEY, source TEXT, binary BLOB,
         digest BLOB, manifest BLOB, approved BLOB, previous BLOB);",
    )?;
    db.execute(
        "INSERT INTO packages VALUES('one','local',?1,?2,?3,NULL,?4)",
        rusqlite::params![new.bytes(), new.digest(), serde_json::to_vec(new.manifest()).unwrap(), old.bytes()],
    )?;
    let mut registry = Registry::open(&path)?;
    let target = registry.get("one")?.rollback.unwrap();
    assert_eq!(target.version, old.manifest().version);
    assert_eq!(target.digest, old.digest());
    // The old schema has no media epoch row. Session zero is a valid approval.
    assert_eq!(registry.get("one")?.session, None);
    registry.approve("one", new.digest())?;
    assert_eq!(registry.session_epoch("one", new.digest())?, 0);
    assert_eq!(registry.get("one")?.session, Some(0));
    assert_eq!(registry.list()?[0].session, Some(0));
    db.execute("UPDATE packages SET previous=binary", [])?;
    assert!(matches!(registry.rollback("one", target.digest), Err(Error::Changed)));
    assert_eq!(registry.get("one")?.digest, new.digest());
    Ok(())
}

#[test]
fn revocation_disables_transitive_callers_until_reapproved() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    let provider = package("one", "1.0.0", "lyrics", None);
    for plugin in [
        &provider,
        &package("translator", "1.0.0", "translation", Some("lyrics")),
        &package("viewer", "1.0.0", "view", Some("translation")),
        &package("other", "1.0.0", "art", None),
    ] {
        registry.install(plugin, "local")?;
        registry.approve(&plugin.manifest().id, plugin.digest())?;
    }
    registry.revoke("one")?;
    assert_eq!(registry.resolution()?.activation_order(), ["other"]);
    registry.approve("one", provider.digest())?;
    assert!(!registry.get("translator")?.enabled);
    assert!(!registry.get("viewer")?.enabled);
    Ok(())
}

#[test]
fn selected_provider_survives_restart_and_removal_prevents_fallback() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    for id in ["one", "two"] {
        let provider = package(id, "1.0.0", "lyrics", None);
        registry.install(&provider, "local")?;
        registry.approve(id, provider.digest())?;
    }
    let caller = package("viewer", "1.0.0", "view", Some("lyrics"));
    registry.install(&caller, "local")?;
    assert!(matches!(
        registry.approve("viewer", caller.digest()),
        Err(Error::Dependency(ResolveError::Ambiguous { .. }))
    ));
    assert!(!registry.get("viewer")?.enabled);
    registry.select("lyrics", Some("two"))?;
    registry.approve("viewer", caller.digest())?;
    drop(registry);

    let mut registry = Registry::open(&path)?;
    assert!(matches!(registry.select("lyrics", None), Err(Error::Dependency(ResolveError::Ambiguous { .. }))));
    assert_eq!(registry.resolution()?.provider("viewer", "lyrics"), Some("two"));
    registry.uninstall("two")?;
    assert!(!registry.get("viewer")?.enabled);
    assert!(matches!(
        registry.approve("viewer", caller.digest()),
        Err(Error::Dependency(ResolveError::Missing { .. }))
    ));
    registry.select("lyrics", None)?;
    registry.approve("viewer", caller.digest())?;
    assert_eq!(registry.resolution()?.provider("viewer", "lyrics"), Some("one"));
    Ok(())
}
