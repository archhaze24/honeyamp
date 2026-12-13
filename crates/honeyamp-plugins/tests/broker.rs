use honeyamp_plugins::{Host, MAX_MESSAGE, Manifest, Package, Registry, invoke_linked};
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
    let resume = json!({"api":1,"method":"resume","params":{"state":7,"result":result}});
    matching((!repeat).then_some(resume), json!({"result":{"$call":effect}}))
}

fn matching(expected: Option<Value>, otherwise: Value) -> Vec<u8> {
    let reply = otherwise.to_string();
    let expected = expected.map(|v| v.to_string()).unwrap_or_default();
    let done = json!({"result":true}).to_string();
    wat::parse_str(format!(
        r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) {reply:?})
            (data (i32.const 512) {expected:?})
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
        expected_len = expected.len(),
        success = (1024_u64 << 32) | done.len() as u64,
        size = reply.len(),
    ))
    .unwrap()
}

#[test]
fn actions_require_a_declaration_and_approval() {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let request = json!({"api":1,"method":"action.run","params":{"action":"refresh"}});
    let guest = matching(Some(request), json!({"error":"wrong request"}));
    let actions = json!({"refresh":{"label":"Refresh","description":"Refresh the list"}});
    install(&mut registry, json!({"id":"example","actions":actions}), &guest);
    let mut host = Player::default();
    assert_eq!(registry.invoke_action("example", "refresh", &mut host), Ok(json!(true)));
    assert!(registry.invoke("example", "action.run", json!({"action":"refresh"}), &mut host).is_err());
    assert_eq!(registry.invoke_action("example", "other", &mut host).unwrap_err(), "unknown plugin action");
    registry.revoke("example").unwrap();
    assert!(registry.invoke_action("example", "refresh", &mut host).is_err());
}

#[test]
fn host_only_calls_explicitly_selected_compatible_providers() {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let request = json!({"api":1,"method":"interface.call",
        "params":{"interface":"lyrics","method":"find","params":{"title":"Rain"}}});
    let module = matching(Some(request), json!({"error":"wrong request"}));
    let invoke = |registry: &Registry| {
        registry.invoke_selected("lyrics", "find", json!({"title":"Rain"}), &mut Player::default())
    };
    install(&mut registry, json!({"id":"first","provides":{"lyrics":"1.2.0"}}), &module);
    assert_eq!(invoke(&registry), Ok(None));
    for (id, version) in [("next", "2.0.0"), ("preview", "1.1.0-beta.1")] {
        install(&mut registry, json!({"id":id,"provides":{"lyrics":version}}), &module);
        registry.select("lyrics", Some(id)).unwrap();
        assert_eq!(invoke(&registry), Ok(None));
    }
    let error = matching(None, json!({"error":"failed"}));
    install(&mut registry, json!({"id":"broken","provides":{"lyrics":"1.0.0"}}), &error);
    registry.select("lyrics", Some("broken")).unwrap();
    assert_eq!(invoke(&registry), Err("failed".into()));
    registry.revoke("broken").unwrap();
    assert_eq!(invoke(&registry), Ok(None));
    registry.select("lyrics", Some("first")).unwrap();
    assert!(registry.select("lyrics", Some("broken")).is_err());
    assert_eq!(registry.selections().unwrap()["lyrics"], "first");
    assert_eq!(invoke(&registry), Ok(Some(json!(true))));
    registry.select("lyrics", None).unwrap();
    assert_eq!(invoke(&registry), Ok(None));
}

#[test]
fn queued_streams_require_the_original_approval_and_exact_host_even_after_switching_sources() {
    use honeyamp_plugins::source::{PLAYBACK, Playback, Request, SOURCE};

    let module = matching(
        None,
        json!({"result":{"stream":{
            "url":"https://audio.example.org/song", "title":"Rain", "artist":"Cloud",
            "album":"Sky", "duration_ms":1234, "extension":"mp3"
        }}}),
    );
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let mut host = Player::default();
    let request = Request::Resolve { id: "t".into() };
    for (id, domain) in [("music", "audio.example.org"), ("other", "example.org")] {
        let manifest = json!({
            "id":id, "provides":{(SOURCE):"1.0.0",(PLAYBACK):"1.0.0"}, "permissions":[{"network":domain}]
        });
        install(&mut registry, manifest, &module);
        registry.select(SOURCE, Some(id)).unwrap();
        let digest = registry.get(id).unwrap().digest;
        assert_eq!(registry.invoke_source(id, digest, &request, &mut host).is_ok(), id == "music");
        assert_eq!(registry.resolve_queued(id, digest, "t", &mut host).is_ok(), id == "music");
    }
    let digest = registry.get("music").unwrap().digest;
    assert!(registry.invoke_source("music", digest, &request, &mut host).is_err());
    let playback = registry.resolve_queued("music", digest, "t", &mut host).unwrap();
    let Playback::Remote { stream } = playback else { panic!("expected a stream") };
    let domain = stream.host().unwrap();
    assert!(registry.stream_allowed("music", digest, domain));
    assert!(!registry.stream_allowed("music", [0; 32], domain));
    assert!(registry.resolve_queued("music", [0; 32], "t", &mut host).is_err());
    registry.revoke("music").unwrap();
    assert!(!registry.stream_allowed("music", digest, domain));
    assert!(registry.resolve_queued("music", digest, "t", &mut host).is_err());
}

#[test]
fn changing_selection_stops_the_pending_continuation() {
    struct ChangeSelection(Registry, &'static str, Option<&'static str>);
    impl Host for ChangeSelection {
        fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
            self.0.select(self.1, self.2).unwrap();
            Ok(json!(true))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path).unwrap();
    let module = guest(json!({"method":"player.state","params":{},"state":7}), false);
    let manifest = json!({"id":"reader","permissions":["player_read"],"provides":{"lyrics":"1.0.0"}});
    install(&mut registry, manifest, &module);
    registry.select("lyrics", Some("reader")).unwrap();
    let mut host = ChangeSelection(Registry::open(&path).unwrap(), "lyrics", None);
    let result = registry.invoke_selected("lyrics", "find", json!({}), &mut host);
    assert_eq!(result.unwrap_err(), "plugin selection changed");

    let alternate = json!({"id":"other","permissions":["player_read"],"provides":{"lyrics":"1.0.0"}});
    install(&mut registry, alternate, &module);
    registry.select("lyrics", Some("reader")).unwrap();
    let viewer = json!({"id":"viewer","permissions":["player_read",{"interface":"lyrics"}],
        "requires":{"lyrics":{"version":"^1"}},"provides":{"view":"1.0.0"}});
    let caller = guest(json!({"interface":"lyrics","method":"find","params":{},"state":7}), false);
    install(&mut registry, viewer, &caller);
    registry.select("view", Some("viewer")).unwrap();
    host.2 = Some("other");
    let result = registry.invoke_selected("view", "show", json!({}), &mut host);
    assert_eq!(result.unwrap_err(), "plugin dependency changed");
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

fn linked_manifest() -> Value {
    json!({"api":1,"id":"example","name":"Example","version":"1.0.0","runtime":"wasm",
        "permissions":[{"network":"api.example.org"}],"provides":{"lyrics":"1.2.0"}})
}

#[test]
fn linked_provider_checks_scope_and_call_before_dispatch() {
    let reject = |manifest: Value, method: &str, params: Value| {
        let manifest = serde_json::from_value(manifest).unwrap();
        let result = invoke_linked(&manifest, |_| unreachable!(), "lyrics", method, params, &mut Player::default());
        assert!(result.is_err());
    };
    for fields in [
        json!({"api":2}),
        json!({"provides":{}}),
        json!({"provides":{"lyrics":"2.0.0"}}),
        json!({"provides":{"lyrics":"1.1.0-beta.1"}}),
        json!({"runtime":"native","permissions":["native_code"]}),
        json!({"requires":{"other":{"version":"^1"}},"permissions":[{"interface":"other"}]}),
        json!({"settings":{"compact":{"label":"Compact","description":"Short","kind":{"type":"bool"},"default":false}}}),
    ] {
        let mut manifest = linked_manifest();
        manifest.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        reject(manifest, "find", json!({}));
    }
    reject(linked_manifest(), "", json!({}));
    reject(linked_manifest(), "find", json!([]));
    reject(linked_manifest(), "find", json!({"large":"x".repeat(MAX_MESSAGE)}));
    let manifest = serde_json::from_value(linked_manifest()).unwrap();
    let oversized =
        invoke_linked(&manifest, |_| vec![b' '; MAX_MESSAGE + 1], "lyrics", "find", json!({}), &mut Player::default());
    assert_eq!(oversized.unwrap_err(), "plugin output too large");
}

#[test]
fn linked_and_installed_providers_need_the_exact_network_host() {
    struct Network;
    impl Host for Network {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            assert!(matches!(method, "http.get" | "http.blob"));
            assert_eq!(params, json!({"host":"api.example.org"}));
            Ok(json!(true))
        }
    }

    fn linked(bytes: &[u8]) -> Vec<u8> {
        let request: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(request["api"], 1);
        let params = &request["params"];
        let value = match request["method"].as_str().unwrap() {
            "interface.call" => {
                assert_eq!(params["interface"], "lyrics");
                assert_eq!(params["method"], "find");
                json!({"$call":params["params"]})
            }
            "resume" => {
                assert_eq!(params, &json!({"state":7,"result":true}));
                json!(true)
            }
            _ => unreachable!(),
        };
        json!({"result":value}).to_string().into_bytes()
    }

    let manifest = serde_json::from_value(linked_manifest()).unwrap();
    for method in ["http.get", "http.blob"] {
        for domain in ["api.example.org", "other.api.example.org"] {
            let effect = json!({"method":method,"params":{"host":domain},"state":7});
            let mut registry = Registry::open(":memory:".as_ref()).unwrap();
            install(&mut registry, linked_manifest(), &guest(effect.clone(), false));
            let expected =
                if domain == "api.example.org" { Ok(json!(true)) } else { Err("plugin permission denied".into()) };
            assert_eq!(invoke_linked(&manifest, linked, "lyrics", "find", effect, &mut Network), expected);
            assert_eq!(registry.invoke("example", "start", json!({}), &mut Network), expected);
        }
    }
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

    let mut manifest = linked_manifest();
    manifest["permissions"] = json!(["player_read"]);
    let manifest = serde_json::from_value(manifest).unwrap();
    let mut host = Player::default();
    let repeat = |_: &[u8]| br#"{"result":{"$call":{"method":"player.state","params":{}}}}"#.to_vec();
    let result = invoke_linked(&manifest, repeat, "lyrics", "find", json!({}), &mut host);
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
