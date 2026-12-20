use honeyamp_plugins::{Manifest, Package, Registry, registry::Error};
use serde_json::{Value, json};

fn manifest() -> Value {
    json!({
        "id":"example","version":"1.0.0","name":"Example","runtime":"wasm","api":1,
        "settings":{
            "compact":{"label":"Compact","description":"Short format","kind":{"type":"bool"},"default":false},
            "limit":{"label":"Limit","description":"Results per page",
                "kind":{"type":"integer","min":1,"max":10},"default":5},
            "prefix":{"label":"Prefix","description":"Start each line with this text",
                "kind":{"type":"string","max_length":2},"default":""},
            "sort":{"label":"Sort","description":"Choose the first column",
                "kind":{"type":"choice","options":["Album","Artist"]},"default":"Album"}
        }
    })
}

fn parse(value: &Value) -> Result<Manifest, String> {
    Manifest::parse(&serde_json::to_vec(value).unwrap())
}

fn package(value: &Value) -> Package {
    Package::build(&parse(value).unwrap(), b"\0asm\x01\0\0\0").unwrap()
}

#[test]
fn rejects_malformed_schemas_and_defaults() {
    for (field, invalid) in [
        ("/settings/limit/default", json!(0)),
        ("/settings/limit/kind/min", json!(11)),
        ("/settings/prefix/kind/max_length", json!(257)),
        ("/settings/prefix/kind", json!({"type":"string","max_length":256,"picker":"anything"})),
        ("/settings/limit/kind", json!({"type":"integer","min":1,"max":10,"picker":"file"})),
        ("/settings/prefix/default", json!("\n")),
        ("/settings/sort/kind/options", json!(["Album", "Album"])),
        ("/settings/sort/kind/options", json!(["Album", "  "])),
        ("/settings/sort/default", json!("Date")),
        ("/settings/compact/label", json!("")),
        ("/settings/compact/description", json!("  ")),
        ("/settings/compact/default", json!("false")),
        ("/settings/compact/kind/type", json!("secret")),
    ] {
        let mut m = manifest();
        *m.pointer_mut(field).unwrap() = invalid;
        assert!(parse(&m).is_err(), "{field}");
    }
    let mut m = manifest();
    m["settings"]["bad key"] = m["settings"]["compact"].clone();
    assert!(parse(&m).is_err());
}

#[test]
fn path_pickers_keep_string_overrides_and_validation() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    let mut m = manifest();
    m["settings"]["prefix"]["kind"]["max_length"] = json!(256);
    let original = package(&m);
    assert_eq!(
        serde_json::to_value(&original.manifest().settings["prefix"].kind).unwrap(),
        m["settings"]["prefix"]["kind"]
    );
    registry.install(&original, "local")?;
    let path = json!("~/音楽/Мои альбомы ");
    registry.set_setting("example", "prefix", Some(path.clone()))?;
    for (version, picker) in [("1.1.0", "directory"), ("1.2.0", "file")] {
        m["version"] = json!(version);
        m["settings"]["prefix"]["kind"]["picker"] = json!(picker);
        registry.install(&package(&m), "local")?;
        for invalid in [json!("a\nb"), json!("x".repeat(257)), json!(42)] {
            assert!(registry.set_setting("example", "prefix", Some(invalid)).is_err());
        }
        assert_eq!(registry.get("example")?.settings["prefix"], path);
    }
    registry.set_setting("example", "prefix", None)?;
    assert_eq!(registry.get("example")?.settings["prefix"], "");
    Ok(())
}

#[test]
fn validates_before_writing_and_resets_to_defaults() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    registry.install(&package(&manifest()), "local")?;
    let defaults = registry.get("example")?.settings;
    for (key, valid, invalid) in [
        ("compact", json!(true), json!(1)),
        ("prefix", json!("字ñ"), json!("abc")),
        ("limit", json!(10), json!(11)),
        ("limit", json!(1), json!(1.5)),
        ("sort", json!("Artist"), json!("Unknown")),
    ] {
        registry.set_setting("example", key, Some(valid.clone()))?;
        assert!(registry.set_setting("example", key, Some(invalid)).is_err());
        assert_eq!(registry.get("example")?.settings[key], valid);
        registry.set_setting("example", key, None)?;
        assert_eq!(registry.get("example")?.settings, defaults);
    }
    assert!(registry.set_setting("example", "unknown", None).is_err());
    assert!(matches!(registry.set_setting("missing", "compact", None), Err(Error::Missing)));
    Ok(())
}

#[test]
fn settings_invalidate_cached_pages_only_after_a_successful_edit() -> Result<(), Error> {
    let mut registry = Registry::open(":memory:".as_ref())?;
    let pkg = package(&manifest());
    registry.install(&pkg, "local")?;
    registry.approve("example", pkg.digest())?;
    let before = registry.cache_epoch("example", pkg.digest())?;
    let playing = registry.session_epoch("example", pkg.digest())?;
    assert!(registry.set_setting("example", "limit", Some(json!(0))).is_err());
    assert_eq!(registry.cache_epoch("example", pkg.digest())?, before);
    registry.set_setting("example", "limit", Some(json!(2)))?;
    assert_ne!(registry.cache_epoch("example", pkg.digest())?, before);
    assert_eq!(registry.session_epoch("example", pkg.digest())?, playing);
    Ok(())
}

#[test]
fn corrupt_values_never_reach_guests() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    registry.install(&package(&manifest()), "local")?;
    let db = rusqlite::Connection::open(path)?;
    let bytes = br#"{"compact":true,"prefix":"too long","limit":-1,"unknown":42}"#;
    db.execute("INSERT INTO settings VALUES ('example',?1)", [bytes.as_slice()])?;
    let mut expected = json!({"compact":true,"prefix":"","limit":5,"sort":"Album"});
    assert_eq!(json!(registry.get("example")?.settings), expected);
    db.execute("UPDATE settings SET overrides=?1", [b"{".as_slice()])?;
    expected["compact"] = json!(false);
    assert_eq!(json!(registry.get("example")?.settings), expected);
    Ok(())
}

#[test]
fn only_compatible_overrides_survive_replacement() -> Result<(), Error> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path)?;
    let original = package(&manifest());
    registry.install(&original, "local")?;
    registry.set_setting("example", "compact", Some(json!(true)))?;
    registry.set_setting("example", "prefix", Some(json!("!")))?;
    registry.set_setting("example", "limit", Some(json!(10)))?;
    drop(registry);
    let mut registry = Registry::open(&path)?;
    assert_eq!(registry.get("example")?.settings["limit"], 10);
    let mut newer = manifest();
    newer["version"] = json!("2.0.0");
    newer["settings"].as_object_mut().unwrap().remove("prefix");
    newer["settings"]["limit"]["kind"]["max"] = json!(6);
    newer["settings"]["sort"]["default"] = json!("Artist");
    registry.install(&package(&newer), "local")?;
    assert!(matches!(
        registry.set_reviewed_setting("example", original.digest(), "compact", None),
        Err(Error::Changed)
    ));
    assert_eq!(json!(registry.get("example")?.settings), json!({"compact":true, "limit":5, "sort":"Artist"}));
    registry.rollback("example", original.digest())?;
    assert_eq!(json!(registry.get("example")?.settings), json!({"compact":true,"prefix":"","limit":5,"sort":"Album"}));
    registry.uninstall("example")?;
    registry.install(&original, "other")?;
    assert_eq!(registry.get("example")?.settings["compact"], false);
    Ok(())
}
