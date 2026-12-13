use honeyamp_plugins::{Host, Manifest, Package, Registry};
use serde_json::{Value, json};

#[derive(Default)]
struct Player {
    calls: usize,
}

impl Host for Player {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        assert_eq!(method, "player.state");
        assert_eq!(params, json!({}));
        self.calls += 1;
        assert!(self.calls <= 16, "broker did not stop repeated effects");
        Ok(json!(true))
    }
}

// Each guest returns an effect until it receives the expected continuation.
fn guest(effect: Value, repeat: bool) -> Vec<u8> {
    expecting(effect, repeat, json!(true))
}

fn expecting(effect: Value, repeat: bool, result: Value) -> Vec<u8> {
    let reply = json!({"result":{"$call":effect}}).to_string();
    let resume = json!({"api":1,"method":"resume","params":{"state":7,"result":result}}).to_string();
    let done = json!({"result":true}).to_string();
    wat::parse_str(format!(
        r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) {reply:?})
            (data (i32.const 512) {resume:?})
            (data (i32.const 1024) {done:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const 2048)
            (func (export "honeyamp_call") (param $ptr i32) (param $len i32) (result i64)
                (block $effect
                    (br_if $effect (i32.ne (local.get $len) (i32.const {expected_len})))
                    (loop $compare
                        (local.set $len (i32.sub (local.get $len) (i32.const 1)))
                        (br_if $effect (i32.ne
                            (i32.load8_u (i32.add (local.get $ptr) (local.get $len)))
                            (i32.load8_u offset=512 (local.get $len))))
                        (br_if $compare (local.get $len)))
                    (return (i64.const {success})))
                (i64.const {size})))"#,
        expected_len = if repeat { 0 } else { resume.len() },
        success = (1024_u64 << 32) | done.len() as u64,
        size = reply.len(),
    ))
    .unwrap()
}

#[test]
fn settings_are_scoped_to_the_current_guest_even_in_nested_calls() {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let settings = json!({"compact":{
        "label":"Compact", "description":"Use a shorter format", "kind":{"type":"bool"}, "default":false
    }});
    let effect = json!({"method":"settings.get","params":{},"state":7});
    let provider = expecting(effect, false, json!({"compact":true}));
    install(&mut registry, json!({"id":"provider","provides":{"status":"1.0.0"},"settings":settings}), &provider);
    registry.set_setting("provider", "compact", Some(json!(true))).unwrap();
    let caller = guest(json!({"interface":"status","method":"read","params":{},"state":7}), false);
    install(
        &mut registry,
        json!({"id":"caller","settings":settings,"requires":{"status":{"version":"^1"}},
            "permissions":[{"interface":"status"}]}),
        &caller,
    );
    let mut host = Player::default();
    assert_eq!(registry.invoke("caller", "start", json!({}), &mut host), Ok(json!(true)));
    let other = guest(json!({"method":"settings.get","params":{"id":"provider"},"state":7}), false);
    install(&mut registry, json!({"id":"other"}), &other);
    assert_eq!(
        registry.invoke("other", "start", json!({}), &mut host).unwrap_err(),
        "settings.get takes no parameters"
    );
    assert_eq!(host.calls, 0);
}

fn install(registry: &mut Registry, mut manifest: Value, module: &[u8]) {
    manifest["api"] = json!(1);
    manifest["version"] = json!("1.0.0");
    manifest["name"] = manifest["id"].clone();
    manifest["runtime"] = json!("wasm");
    let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    let package = Package::build(&manifest, module).unwrap();
    registry.install(&package, "local").unwrap();
    registry.approve(&manifest.id, package.digest()).unwrap();
}

fn reader(method: &str, permissions: Value, repeat: bool) -> Registry {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let module = guest(json!({"method":method,"params":{},"state":7}), repeat);
    install(&mut registry, json!({"id":"reader","permissions":permissions}), &module);
    registry
}

#[test]
fn denied_and_unknown_effects_never_reach_the_host() {
    for (method, permissions, error) in [
        ("player.state", json!([]), "plugin permission denied"),
        ("command.run", json!(["player_read", "playback_control"]), "unknown host method"),
    ] {
        let registry = reader(method, permissions, false);
        let mut host = Player::default();
        assert_eq!(registry.invoke("reader", "start", json!({}), &mut host).unwrap_err(), error);
        assert_eq!(host.calls, 0);
    }
}

#[test]
fn resumes_with_guest_state_and_host_result() {
    let registry = reader("player.state", json!(["player_read"]), false);
    let mut host = Player::default();
    assert_eq!(registry.invoke("reader", "start", json!({}), &mut host), Ok(json!(true)));
    assert_eq!(host.calls, 1);
}

#[test]
fn repeated_effects_exhaust_the_call_budget() {
    let registry = reader("player.state", json!(["player_read"]), true);
    let mut host = Player::default();
    let result = registry.invoke("reader", "start", json!({}), &mut host);
    assert_eq!(result.unwrap_err(), "plugin call budget exceeded");
    assert_eq!(host.calls, 15);
}

#[test]
fn caller_and_provider_both_need_player_read() {
    let provider = guest(json!({"method":"player.state","params":{},"state":7}), false);
    let caller = guest(json!({"interface":"status","method":"read","params":{},"state":7}), false);
    for (caller_read, provider_read) in [(false, true), (true, false), (true, true)] {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let mut permissions = vec![json!({"interface":"status"})];
        if caller_read {
            permissions.push(json!("player_read"));
        }
        let grants = if provider_read { json!(["player_read"]) } else { json!([]) };
        install(&mut registry, json!({"id":"provider","provides":{"status":"1.0.0"},"permissions":grants}), &provider);
        install(
            &mut registry,
            json!({"id":"caller","requires":{"status":{"version":"^1"}},"permissions":permissions}),
            &caller,
        );
        let mut host = Player::default();
        let result = registry.invoke("caller", "start", json!({}), &mut host);
        if caller_read && provider_read {
            assert_eq!(result, Ok(json!(true)));
            assert_eq!(host.calls, 1);
        } else {
            assert_eq!(result.unwrap_err(), "plugin permission denied");
            assert_eq!(host.calls, 0);
        }
    }
}
