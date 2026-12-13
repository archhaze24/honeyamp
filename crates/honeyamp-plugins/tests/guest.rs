//! Build the SDK echo example for the host and wasm32 before running this test.

use std::{path::PathBuf, time::Duration};

fn target_dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()))
}

#[test]
#[ignore = "requires both SDK examples"]
fn rust_guest_has_identical_native_and_wasm_results() {
    let target = target_dir();
    let native = target.join("debug/examples").join(format!("echo{}", std::env::consts::EXE_SUFFIX));
    let wasm = std::fs::read(target.join("wasm32-unknown-unknown/debug/examples/echo.wasm")).unwrap();
    let request = br#"{"api":1,"method":"echo","params":{"id":7}}"#;
    let expected = serde_json::json!({"result":{"id":7}});
    for result in [
        honeyamp_plugins::wasm::invoke(&wasm, request),
        honeyamp_plugins::native::invoke(&native, request, Duration::from_secs(3)),
    ] {
        let reply: serde_json::Value = serde_json::from_slice(&result.unwrap()).unwrap();
        assert_eq!(reply, expected);
    }
}
struct NoHost;
impl honeyamp_plugins::Host for NoHost {
    fn call(&mut self, _: &str, _: serde_json::Value) -> Result<serde_json::Value, String> {
        panic!("unexpected call")
    }
}

#[test]
#[ignore = "requires both SDK examples"]
fn approved_packages_are_invoked_through_the_broker() {
    use honeyamp_plugins::{Manifest, Package, Permission, Registry, Runtime};
    let root = target_dir();
    for (runtime, file) in [
        (Runtime::Wasm, root.join("wasm32-unknown-unknown/debug/examples/echo.wasm")),
        (Runtime::Native, root.join("debug/examples").join(format!("echo{}", std::env::consts::EXE_SUFFIX))),
    ] {
        let mut m = Manifest::parse(include_bytes!("../../honeyamp-plugin-sdk/examples/echo.json")).unwrap();
        m.runtime = runtime;
        if runtime == Runtime::Native {
            m.permissions.insert(Permission::NativeCode);
        }
        let package = Package::build(&m, &std::fs::read(file).unwrap()).unwrap();
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        registry.install(&package, "local").unwrap();
        let params = serde_json::json!({"song":1});
        assert!(registry.invoke(&m.id, "echo", params.clone(), &mut NoHost).is_err());
        registry.approve(&m.id, package.digest()).unwrap();
        assert_eq!(registry.invoke(&m.id, "echo", params.clone(), &mut NoHost).unwrap(), params);
        registry.set_setting(&m.id, "case", Some("Uppercase".into())).unwrap();
        let reply = registry.invoke(&m.id, "format", serde_json::json!({"text":"Rain"}), &mut NoHost).unwrap();
        assert_eq!(reply, "RAIN");
        assert_eq!(registry.invoke_action(&m.id, "hello", &mut NoHost).unwrap()["message"], "Hello!");
        registry.select("honeyamp.transport", Some(&m.id)).unwrap();
        let reply = registry
            .invoke_selected("honeyamp.transport", "resolve", serde_json::json!({"command":"next"}), &mut NoHost)
            .unwrap()
            .unwrap();
        assert_eq!(reply["command"], "next-album");
        registry.revoke(&m.id).unwrap();
        assert!(
            registry
                .invoke_selected("honeyamp.transport", "resolve", serde_json::json!({"command":"next"}), &mut NoHost)
                .unwrap()
                .is_none()
        );
        assert!(registry.invoke(&m.id, "echo", params, &mut NoHost).is_err());
    }
}

#[test]
#[ignore = "requires bundled wasm examples"]
fn portable_metadata_providers_use_the_public_protocol() {
    use honeyamp_plugins::{Host, Manifest, Package, Registry};
    use serde_json::{Value, json};
    const ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    struct Fixture(Vec<(&'static str, &'static str, Value)>);
    impl Host for Fixture {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            let (expected, host, response) = self.0.remove(0);
            assert_eq!(method, expected);
            assert_eq!(params["host"], host);
            Ok(response)
        }
    }
    let mut host = Fixture(vec![
        ("http.get", "lrclib.net", json!({"status":200,"text":json!({"syncedLyrics":"[00:01.00]Rain"}).to_string()})),
        (
            "http.get",
            "www.wikidata.org",
            json!({"status":200,"text":json!({"query":{"search":[{"title":"Q42"}]}}).to_string()}),
        ),
        (
            "http.get",
            "www.wikidata.org",
            json!({"status":200,"text":json!({"claims":{"P18":[{"mainsnak":{"datavalue":{"value":"Rain.jpg"}},"rank":"normal"}]}}).to_string()}),
        ),
        ("http.blob", "commons.wikimedia.org", json!({"status":200,"blob":"photo"})),
    ]);
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    for (name, interface, params, expected) in [
        (
            "lrclib",
            "honeyamp.lyrics",
            json!({"title":"Rain","artist":"Sky","album":"Air","duration_s":100}),
            json!({"kind":"synced","text":"[00:01.00]Rain"}),
        ),
        (
            "pictures",
            "honeyamp.artist-picture",
            json!({"name":"Sky","mbid":ID}),
            json!({"kind":"picture","mbid":ID,"blob":"photo"}),
        ),
    ] {
        let manifest = match name {
            "lrclib" => honeyamp_lrclib::MANIFEST,
            "pictures" => honeyamp_artist_pictures::MANIFEST,
            _ => unreachable!(),
        };
        let m = Manifest::parse(manifest).unwrap();
        let file = target_dir().join(format!("wasm32-unknown-unknown/debug/examples/{name}.wasm"));
        let package = Package::build(&m, &std::fs::read(file).unwrap()).unwrap();
        registry.install(&package, "local").unwrap();
        registry.approve(&m.id, package.digest()).unwrap();
        registry.select(interface, Some(&m.id)).unwrap();
        assert_eq!(registry.invoke_selected(interface, "lookup", params.clone(), &mut host).unwrap(), Some(expected));
        registry.revoke(&m.id).unwrap();
        assert_eq!(registry.invoke_selected(interface, "lookup", params, &mut host).unwrap(), None);
    }
    assert!(host.0.is_empty());
}
