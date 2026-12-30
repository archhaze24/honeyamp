#![cfg(unix)]

use honeyamp_plugins::{Host, Manifest, Package, Registry};
use serde_json::{Value, json};

struct NoEffects;

impl Host for NoEffects {
    fn call(&mut self, method: &str, _: Value) -> Result<Value, String> {
        panic!("unexpected host call: {method}");
    }
}

// Echo the actual envelopes so the tests can inspect them without parsing JSON in the guest.
const GUEST: &[u8] = br#"#!/bin/sh
turn=0
while IFS= read -r request || [ -n "$request" ]; do
    case "$request" in
        *'"action":"once"'*)
            printf '{"result":%s}' "$request"
            exit 0 ;;
        *'"action":"skip"'*)
            printf '%s\n' '{"result":{"$call":{"method":"playback.next","params":{}}}}' ;;
        *)
            turn=$((turn + 1))
            printf '%s\n' '{"result":{"$call":{"method":"settings.get","params":{},"state":7}}}'
            IFS= read -r resume || exit 1
            printf '{"result":{"file":"%s","turn":%s,"request":%s,"resume":%s}}\n' \
                "${0##*/}" "$turn" "$request" "$resume" ;;
    esac
done
"#;

fn package(version: &str) -> Package {
    let manifest = json!({
        "id":"example","version":version,"api":1,"name":"Example","runtime":"native",
        "permissions":["native_code"],
        "actions":{
            "watch":{"mode":"service","label":"Watch","description":"Watch for changes"},
            "skip":{"mode":"job","label":"Skip","description":"Skip one track"},
            "once":{"label":"Read","description":"Read once"}
        },
        "settings":{
            "compact":{"label":"Compact","description":"Short format","kind":{"type":"bool"},"default":false}
        }
    });
    let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    Package::build(&manifest, GUEST).unwrap()
}

fn install(registry: &mut Registry, version: &str) -> [u8; 32] {
    let package = package(version);
    registry.install(&package, "local").unwrap();
    assert!(registry.resident("example", package.digest(), "watch").is_err());
    registry.approve("example", package.digest()).unwrap();
    package.digest()
}

#[test]
fn service_keeps_state_across_settings_continuations_and_removes_its_executable() {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let digest = install(&mut registry, "1.0.0");
    registry.set_setting("example", "compact", Some(json!(true))).unwrap();
    let mut service = registry.resident("example", digest, "watch").unwrap();
    let first = service.step(json!({"focused":true}), &mut NoEffects).unwrap();
    let path = std::env::temp_dir().join(first["file"].as_str().unwrap());
    assert!(path.is_file());
    let second = service.step(json!({"focused":false}), &mut NoEffects).unwrap();
    for (reply, turn, method, focused) in [(first, 1, "action.run", true), (second, 2, "action.tick", false)] {
        assert_eq!(reply["turn"], turn);
        assert_eq!(
            reply["request"],
            json!({"api":1,"method":method,"params":{"action":"watch","context":{"focused":focused}}})
        );
        assert_eq!(reply["resume"], json!({"api":1,"method":"resume","params":{"state":7,"result":{"compact":true}}}));
    }
    drop(service);
    assert!(!path.exists());
}

#[test]
fn a_resident_reads_live_settings_and_rechecks_the_exact_registered_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let digest = install(&mut settings, "1.0.0");
    let db = rusqlite::Connection::open(&path).unwrap();
    // A previous player may have serialized the same manifest differently.
    db.execute("UPDATE packages SET manifest=cast(' ' || manifest AS BLOB)", []).unwrap();
    let registry = Registry::open(&path).unwrap();
    let mut service = registry.resident("example", digest, "watch").unwrap();
    for compact in [false, true, false] {
        settings.set_setting("example", "compact", compact.then(|| json!(true))).unwrap();
        let reply = service.step(json!({}), &mut NoEffects).unwrap();
        assert_eq!(reply["resume"]["params"]["result"]["compact"], compact);
    }

    // The package digest and approval are untouched. Even a valid replacement
    // must not inherit the permission check for the original bytes.
    db.execute("UPDATE packages SET manifest=cast(replace(cast(manifest AS TEXT),'Example','Revised') AS BLOB)", [])
        .unwrap();
    assert!(service.step(json!({}), &mut NoEffects).is_err());
    assert!(registry.resident("example", digest, "watch").is_err());
}

#[test]
fn reapproval_between_ticks_does_not_revive_a_background_service() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let digest = install(&mut settings, "1.0.0");
    let registry = Registry::open(&path).unwrap();
    let mut service = registry.resident("example", digest, "watch").unwrap();
    service.step(json!({}), &mut NoEffects).unwrap();
    settings.revoke("example").unwrap();
    settings.approve("example", digest).unwrap();
    assert_eq!(service.step(json!({}), &mut NoEffects).unwrap_err(), "account approval changed");
    let mut fresh = registry.resident("example", digest, "watch").unwrap();
    assert_eq!(fresh.step(json!({}), &mut NoEffects).unwrap()["turn"], 1);
}

#[test]
fn only_declared_resident_actions_can_start_and_effects_still_require_permission() {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let digest = install(&mut registry, "1.0.0");
    for action in ["once", "missing"] {
        assert!(registry.resident("example", digest, action).is_err());
    }
    for method in ["resume", "action.tick", "action.cancel"] {
        assert_eq!(
            registry.invoke("example", method, json!({}), &mut NoEffects).unwrap_err(),
            "reserved plugin continuation"
        );
    }
    assert!(registry.invoke_action("example", "watch", &mut NoEffects).is_err());
    assert_eq!(
        registry.invoke_action("example", "once", &mut NoEffects).unwrap(),
        json!({"api":1,"method":"action.run","params":{"action":"once"}})
    );
    let mut job = registry.resident("example", digest, "skip").unwrap();
    assert_eq!(job.step(json!({}), &mut NoEffects).unwrap_err(), "plugin permission denied");
}

#[test]
fn running_services_recheck_grants_and_package_identity_between_turns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let registry = Registry::open(&path).unwrap();
    let old = install(&mut settings, "1.0.0");
    let start = |digest| {
        let mut service = registry.resident("example", digest, "watch").unwrap();
        assert_eq!(service.step(json!({}), &mut NoEffects).unwrap()["turn"], 1);
        service
    };
    let mut service = start(old);
    settings.revoke("example").unwrap();
    assert_eq!(service.step(json!({}), &mut NoEffects).unwrap_err(), "plugin permission denied");
    drop(service);

    settings.approve("example", old).unwrap();
    let mut service = start(old);
    let new = install(&mut settings, "1.1.0");
    assert!(registry.resident("example", old, "watch").is_err());
    assert_eq!(service.step(json!({}), &mut NoEffects).unwrap_err(), "plugin permission denied");
    drop(service);

    let mut service = start(new);
    settings.rollback("example", old).unwrap();
    assert!(registry.resident("example", old, "watch").is_err());
    settings.approve("example", old).unwrap();
    assert_eq!(service.step(json!({}), &mut NoEffects).unwrap_err(), "plugin permission denied");
    drop(service);
    let mut service = start(old);
    settings.uninstall("example").unwrap();
    assert_eq!(service.step(json!({}), &mut NoEffects).unwrap_err(), "plugin is not installed");
}
