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
