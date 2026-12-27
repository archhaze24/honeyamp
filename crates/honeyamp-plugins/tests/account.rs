use honeyamp_plugins::broker::{WebAccess, WebOperation};
use honeyamp_plugins::{Host, MAX_MESSAGE, Manifest, Package, Registry, manifest::Account};
use serde_json::{Value, json};

fn manifest() -> Value {
    json!({
        "id":"music", "api":1, "name":"Music", "version":"1.0.0", "runtime":"wasm",
        "permissions":[{"network":"auth.example.org"},{"network":"music.example.org"}],
        "provides":{"catalog":"1.0.0"},
        "account":{
            "authorization":"https://auth.example.org/authorize",
            "token_url":"https://auth.example.org/token",
            "client_id":"player", "api_host":"music.example.org", "scope":"read music"
        },
        "actions":{
            "connect":{"label":"Sign in","description":"Connect account","mode":"login"},
            "disconnect":{"label":"Sign out","description":"Disconnect account","mode":"logout"}
        }
    })
}

fn parse(value: &Value) -> Result<Manifest, String> {
    Manifest::parse(&serde_json::to_vec(value).unwrap())
}

#[test]
fn personal_clients_use_registered_permissions_and_never_package_secrets() {
    let mut m = manifest();
    m["account"]["scope"] = json!("");
    assert!(parse(&m).is_err());
    m["account"].as_object_mut().unwrap().remove("client_id");
    let package = music(m.clone());
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    install(&mut db, &package);
    let account = db.get("music").unwrap().manifest.account.unwrap();
    assert!(account.client_id.is_none());
    assert!(account.scope.is_empty());
    assert!(serde_json::to_value(account).unwrap().get("client_id").is_none());
    m["account"]["client_secret"] = json!("invalid");
    assert!(parse(&m).is_err());
}

#[test]
fn api_auth_is_part_of_the_approved_package() {
    use honeyamp_plugins::manifest::ApiAuth;

    let mut m = manifest();
    let original = music(m.clone());
    let account = original.manifest().account.as_ref().unwrap();
    assert_eq!(account.api_auth, ApiAuth::Bearer);
    assert!(serde_json::to_value(account).unwrap().get("api_auth").is_none());
    m["account"]["api_auth"] = json!("oauth");
    let updated = music(m.clone());
    assert_ne!(original.digest(), updated.digest());
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    install(&mut db, &updated);
    let installed = db.get("music").unwrap();
    assert_eq!(installed.manifest.account.unwrap().api_auth, ApiAuth::OAuth);
    assert!(db.account_key("music", original.digest()).is_err());
    assert!(db.account_key("music", updated.digest()).is_ok());
    for scheme in [json!("Basic"), json!("oauth\r\n"), json!(null), json!({"oauth":true})] {
        m["account"]["api_auth"] = scheme;
        assert!(parse(&m).is_err());
    }
}

#[test]
fn requires_both_actions_and_exact_https_grants() {
    assert_eq!(parse(&manifest()).unwrap().account.unwrap().port, 0);
    for (field, invalid) in [
        ("authorization", json!("http://auth.example.org/authorize")),
        ("authorization", json!("https://auth.example.org/authorize?next=a")),
        ("token_url", json!("https://other.example.org/token")),
        ("token_url", json!("https://auth.example.org/token#fragment")),
        ("api_host", json!("other.example.org")),
        ("port", json!(443)),
        ("client_id", json!("")),
        ("scope", json!("read\nmusic")),
        ("unknown", json!(true)),
    ] {
        let mut m = manifest();
        m["account"][field] = invalid;
        assert!(parse(&m).is_err(), "{field}");
    }
    for action in ["connect", "disconnect"] {
        let mut m = manifest();
        m["actions"].as_object_mut().unwrap().remove(action);
        assert!(parse(&m).is_err());
    }
    let mut m = manifest();
    m.as_object_mut().unwrap().remove("account");
    assert!(parse(&m).is_err());
}

// Return the effect on the first request. Echo the complete resume envelope
// so the test can check exactly which fields the guest receives.
fn package(m: Value, effect: Value) -> Package {
    let reply = json!({"result":{"$call":effect}}).to_string();
    let prefix = r#"{"result":"#;
    let resume_offset = r#"{"api":1,"method":""#.len();
    let wasm = wat::parse_str(format!(
        r#"(module
            (memory (export "memory") 17)
            (data (i32.const 0) {prefix:?})
            (data (i32.const 4096) {reply:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const {size})
            (func (export "honeyamp_call") (param i32 i32) (result i64)
                local.get 0 i32.load8_u offset={resume_offset} i32.const 114 i32.eq
                if
                    local.get 0 local.get 1 i32.add i32.const 125 i32.store8
                    local.get 0 local.get 1 i32.add i32.const 1 i32.add i64.extend_i32_u return
                end
                i64.const {effect_ptr}))"#,
        size = prefix.len(),
        effect_ptr = (4096_u64 << 32) | reply.len() as u64,
    ))
    .unwrap();
    Package::build(&parse(&m).unwrap(), &wasm).unwrap()
}

fn web() -> Value {
    let mut m = manifest();
    m.as_object_mut().unwrap().remove("account");
    m["permissions"].as_array_mut().unwrap().extend([
        json!({"web_request":"auth.example.org"}),
        json!({"web_request":"music.example.org"}),
        json!({"session":[
            {"key":"session","host":"auth.example.org","label":"Session cookie"},
            {"key":"device","host":"auth.example.org","label":"Device ID","optional":true}
        ]}),
    ]);
    m
}

#[test]
fn web_grants_are_tied_to_wasm_and_exact_hosts() {
    let valid = web();
    let m = parse(&valid).unwrap();
    assert!(m.has_account());
    assert_eq!(m.session_fields().unwrap().len(), 2);
    assert!(m.account.is_none());
    for bad in [
        json!({"web_request":"*.example.org"}),
        json!({"web_request":"third.example.org"}),
        json!({"session":[]}),
        json!({"session":[{"key":"slot","label":"Token","host":"auth.example.org"}]}),
    ] {
        let mut m = valid.clone();
        m["permissions"].as_array_mut().unwrap().push(bad);
        assert!(parse(&m).is_err());
    }
    for (field, bad) in [
        ("key", ""),
        ("key", "device"),
        ("host", "other.example.org"),
        ("label", "fake\nbutton"),
        ("label", "  "),
        ("label", "spoof\u{202e}"),
        ("key", "/etc/data"),
    ] {
        let mut m = valid.clone();
        m["permissions"][4]["session"][0][field] = json!(bad);
        assert!(parse(&m).is_err(), "{field}");
    }
    let mut m = valid.clone();
    m["permissions"][4]["session"][0]["optional"] = json!(true);
    assert!(parse(&m).is_err());
    let mut m = valid.clone();
    m["permissions"].as_array_mut().unwrap().remove(2);
    assert!(parse(&m).is_err());
    let mut m = valid.clone();
    m["account"] = manifest()["account"].take();
    assert!(parse(&m).is_err());
    let mut m = valid.clone();
    m["actions"].as_object_mut().unwrap().remove("disconnect");
    assert!(parse(&m).is_err());
    let mut m = valid.clone();
    m["runtime"] = json!("native");
    m["permissions"].as_array_mut().unwrap().push(json!("native_code"));
    assert!(parse(&m).is_err());
    let mut m = manifest();
    m["permissions"].as_array_mut().unwrap().push(json!("read_session"));
    assert!(parse(&m).is_err());
}

struct Web<F>(F);

impl<F: FnMut(&WebAccess<'_>, WebOperation) -> Result<Value, String>> Host for Web<F> {
    fn web_request(&mut self, access: &WebAccess<'_>, operation: WebOperation) -> Result<Value, String> {
        assert!(access.current());
        (self.0)(access, operation)
    }

    fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
        panic!("no general web fallback")
    }
}

#[test]
fn unapproved_hosts_and_raw_values_are_rejected_before_the_handler() {
    let mut oauth = manifest();
    oauth["permissions"].as_array_mut().unwrap().push(json!({"web_request":"music.example.org"}));
    for (manifest, method, params) in [
        (web(), "http.request", json!({"host":"other.example.org","path":"/"})),
        (web(), "http.probe_audio", json!({"url":"https://music.example.org/track"})),
        (web(), "secrets.get", json!({"key":"session"})),
        (web(), "secrets.set", json!({"key":"session","value":"sample","host":"auth.example.org"})),
        (web(), "secrets.remove", json!({"key":"device"})),
        (web(), "secrets.set", json!({"key":"token","value":"sample","host":"other.example.org"})),
        (web(), "account.request", json!({"path":"/"})),
        (manifest(), "http.request", json!({"host":"music.example.org","path":"/"})),
        (oauth, "secrets.status", json!({})),
    ] {
        let plugin = package(manifest, json!({"method":method,"params":params,"on_error":true}));
        let mut db = Registry::open(":memory:".as_ref()).unwrap();
        install(&mut db, &plugin);
        let mut host = Web(|_: &WebAccess<'_>, _: WebOperation| panic!("permission bypass"));
        assert!(db.invoke("music", "start", json!({}), &mut host).is_err(), "{method}");
    }
}

#[test]
fn saved_form_fields_require_an_extra_grant_to_read() {
    let mut m = web();
    m["permissions"].as_array_mut().unwrap().push(json!("read_session"));
    let plugin = package(m, json!({"method":"secrets.get","params":{"key":"session"}}));
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    install(&mut db, &plugin);
    let mut host = Web(|access: &WebAccess<'_>, op: WebOperation| {
        assert!(matches!(op,WebOperation::Read{key} if key=="session"));
        assert!(access.session_key().is_some());
        Ok(json!({"value":"mock"}))
    });
    let reply = db.invoke("music", "start", json!({}), &mut host).unwrap();
    assert_eq!(reply["params"]["result"], json!({"value":"mock"}));
    assert!(!reply.to_string().contains(&db.account_key("music", plugin.digest()).unwrap()));
}

#[test]
fn web_request_discards_a_late_reply_after_sign_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let plugin = package(
        web(),
        json!({"method":"http.request","params":{"host":"auth.example.org","path":"/exchange",
        "method":"POST","cookies":{"sid":{"secret":"session"}}},"on_error":true}),
    );
    install(&mut settings, &plugin);
    let db = Registry::open(&path).unwrap();
    let mut host = Web(|access: &WebAccess<'_>, op: WebOperation| {
        let WebOperation::Request { host, params } = op else { panic!() };
        assert_eq!(host, "auth.example.org");
        assert_eq!(params["cookies"]["sid"]["secret"], "session");
        assert_eq!(access.session_key().unwrap(), settings.sign_out("music", plugin.digest()).unwrap());
        assert!(!access.current());
        Ok(json!({"status":200,"text":"late"}))
    });
    assert_eq!(db.invoke("music", "start", json!({}), &mut host).unwrap_err(), "account approval changed");
}

fn music(m: Value) -> Package {
    package(m, json!({"method":"account.request","params":{"path":"/tracks"},"state":7}))
}

fn install(db: &mut Registry, package: &Package) {
    let id = &package.manifest().id;
    db.install(package, "local").unwrap();
    assert!(db.account_key(id, package.digest()).is_err());
    db.approve(id, package.digest()).unwrap();
}

struct Mock<F>(F);

impl<F: FnMut(&str, &dyn Fn() -> bool) -> Result<Value, String>> Host for Mock<F> {
    fn account_request(
        &mut self,
        account: &Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        assert_eq!(account.api_host, "music.example.org");
        assert_eq!(params, json!({"path":"/tracks"}));
        assert!(current());
        (self.0)(key, current)
    }

    fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
        panic!("account calls must use the dedicated host method")
    }
}

#[test]
fn passes_only_the_host_reply_and_rejects_failed_or_oversized_responses() {
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    let package = music(manifest());
    install(&mut db, &package);
    let key = db.account_key("music", package.digest()).unwrap();
    let mut signed_in = true;
    let request = |host: &mut dyn Host| db.invoke("music", "start", json!({}), host);
    let mut host = Mock(|address: &str, _: &dyn Fn() -> bool| {
        assert!(address == key);
        if !signed_in {
            return Err("signed out".into());
        }
        signed_in = false;
        Ok(json!({"status":429,"retry_after_seconds":12}))
    });
    let expected =
        json!({"api":1,"method":"resume","params":{"state":7,"result":{"status":429,"retry_after_seconds":12}}});
    assert!(request(&mut host).unwrap() == expected);
    assert_eq!(request(&mut host).unwrap_err(), "signed out");
    let mut large = Mock(|_: &str, _: &dyn Fn() -> bool| Ok(json!({"text":"x".repeat(MAX_MESSAGE)})));
    assert_eq!(request(&mut large).unwrap_err(), "plugin input too large");
    for action in ["connect", "disconnect"] {
        assert!(db.invoke_action("music", action, &mut host).is_err());
        assert!(db.resident("music", package.digest(), action).is_err());
    }
}

#[test]
fn oversized_responses_reach_only_guests_that_requested_error_handling() {
    let message = honeyamp_plugins::broker::RESPONSE_TOO_LARGE;
    for on_error in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Registry::open(&dir.path().join("plugins.db")).unwrap();
        let effect = json!({"method":"account.request","params":{"path":"/tracks"},"state":7,"on_error":on_error});
        install(&mut db, &package(manifest(), effect));
        let mut host = Mock(|_: &str, _: &dyn Fn() -> bool| Err(message.into()));
        let reply = db.invoke("music", "start", json!({}), &mut host);
        if on_error {
            assert_eq!(
                reply.unwrap()["params"],
                json!({"state":7,"error":{"code":"response_too_large","message":message}})
            );
        } else {
            assert_eq!(reply.unwrap_err(), message);
        }
    }
}

#[test]
fn sign_in_required_can_resume_but_logout_during_the_operation_cannot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let effect = json!({"method":"account.request","params":{"path":"/tracks"},"state":7,"on_error":true});
    let guest = package(manifest(), effect);
    install(&mut settings, &guest);
    let db = Registry::open(&path).unwrap();
    let message = "Sign in to this music service.";
    let mut host = Mock(|_: &str, _: &dyn Fn() -> bool| Err(message.into()));
    let reply = db.invoke("music", "start", json!({}), &mut host).unwrap();
    assert_eq!(reply["params"], json!({"state":7,"error":{"code":"sign_in_required","message":message}}));
    let mut host = Mock(|_: &str, _: &dyn Fn() -> bool| {
        settings.sign_out("music", guest.digest()).unwrap();
        Err(message.into())
    });
    assert_eq!(db.invoke("music", "start", json!({}), &mut host).unwrap_err(), "account approval changed");
}

#[test]
fn replacing_a_session_at_the_same_address_discards_successes_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let effect = json!({"method":"account.request","params":{"path":"/tracks"},"on_error":true});
    let guest = package(manifest(), effect);
    install(&mut settings, &guest);
    let db = Registry::open(&path).unwrap();
    let request = |host: &mut dyn Host| db.invoke("music", "start", json!({}), host);
    for reply in [Ok(json!({"status":200})), Err("signed out".to_string())] {
        let mut host = Mock(|address: &str, current: &dyn Fn() -> bool| {
            settings
                .replace_session("music", guest.digest(), address, || {
                    // Login still needs the grant to save credentials, but guest calls must stop.
                    assert!(db.account_key("music", guest.digest()).unwrap() == address);
                    assert!(!current());
                })
                .unwrap();
            assert!(db.account_key("music", guest.digest()).unwrap() == address);
            assert!(!current());
            reply.clone()
        });
        assert_eq!(request(&mut host).unwrap_err(), "account approval changed");
    }
    let mut fresh = Mock(|_: &str, _: &dyn Fn() -> bool| Ok(json!({"status":200})));
    assert_eq!(request(&mut fresh).unwrap()["params"]["result"]["status"], 200);
}

#[test]
fn stale_queue_requests_stop_before_the_guest_runs() {
    use honeyamp_plugins::source::{PLAYBACK, PLAYBACK_EVENTS, SOURCE};

    let mut m = manifest();
    m["provides"] = json!({
        (SOURCE):"1.0.0",(PLAYBACK):"1.2.0",(PLAYBACK_EVENTS):"1.0.0","honeyamp.radio":"1.0.0"
    });
    m["permissions"].as_array_mut().unwrap().push(json!("player_events"));
    // This module fails before the broker can check a reply, so a late check cannot pass the test.
    let guest = Package::build(&parse(&m).unwrap(), b"\0asm\x01\0\0\0").unwrap();
    let digest = guest.digest();
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    install(&mut db, &guest);
    let dispatch = |db: &Registry, session| {
        let mut host = Mock(|_: &str, _: &dyn Fn() -> bool| unreachable!());
        let event = json!({"kind":"started","entry":1});
        [
            db.radio_next("music", digest, session, "cursor", &mut host).unwrap_err(),
            db.notify_stream("music", digest, session, event, &mut host).unwrap_err(),
            db.batch_metadata_at("music", digest, session, &["song".into()], true, &mut host).unwrap_err(),
            db.resolve_queued_at("music", digest, session, "song", &mut host).unwrap_err(),
        ]
    };
    let first = db.session_epoch("music", digest).unwrap();
    assert_eq!(dispatch(&db, first), ["Missing plugin memory"; 4]);
    db.sign_out("music", digest).unwrap();
    let signed_out = db.session_epoch("music", digest).unwrap();
    let key = db.account_key("music", digest).unwrap();
    db.replace_session("music", digest, &key, || {
        assert_eq!(dispatch(&db, signed_out), ["account approval changed"; 4]);
    })
    .unwrap();
    assert_eq!(dispatch(&db, first), ["account approval changed"; 4]);
    assert_eq!(dispatch(&db, signed_out), ["account approval changed"; 4]);
    assert_eq!(dispatch(&db, db.session_epoch("music", digest).unwrap()), ["Missing plugin memory"; 4]);
}

#[test]
fn a_session_change_before_dispatch_or_during_a_host_effect_ends_the_invocation() {
    use honeyamp_plugins::source::{Request, SOURCE};

    struct Change<'a> {
        settings: &'a Registry,
        digest: [u8; 32],
        calls: usize,
    }

    impl Host for Change<'_> {
        fn account_active(&self, key: &str) -> bool {
            self.settings.replace_session("music", self.digest, key, || ()).unwrap();
            true
        }

        fn call(&mut self, method: &str, _: Value) -> Result<Value, String> {
            assert_eq!(method, "player.state");
            self.calls += 1;
            let key = self.settings.account_key("music", self.digest).unwrap();
            self.settings.replace_session("music", self.digest, &key, || ()).unwrap();
            Ok(json!(true))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let mut m = manifest();
    m["provides"][SOURCE] = json!("1.3.0");
    m["permissions"].as_array_mut().unwrap().push(json!("player_read"));
    let guest = package(m, json!({"method":"player.state","params":{}}));
    install(&mut settings, &guest);
    settings.select(SOURCE, Some("music")).unwrap();
    settings.select("catalog", Some("music")).unwrap();
    let db = Registry::open(&path).unwrap();
    let mut host = Change { settings: &settings, digest: guest.digest(), calls: 0 };
    let request = Request::Browse { tab: "home".into(), cursor: None };
    let result = db.invoke_source("music", guest.digest(), &request, &mut host);
    assert_eq!(result.unwrap_err(), "account approval changed");
    assert_eq!(host.calls, 0, "the guest must never receive the old account hint");

    let result = db.invoke_selected_matching("catalog", "lookup", json!({}), &mut host, |_, digest| {
        let key = db.account_key("music", digest).unwrap();
        db.replace_session("music", digest, &key, || ()).unwrap();
        true
    });
    assert_eq!(result.unwrap_err(), "account approval changed");
    assert_eq!(host.calls, 0);

    assert_eq!(db.invoke("music", "start", json!({}), &mut host).unwrap_err(), "account approval changed");
    assert_eq!(host.calls, 1);
}

#[cfg(unix)]
#[test]
fn a_resident_cannot_reuse_its_process_across_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let mut m = manifest();
    m["runtime"] = json!("native");
    m["permissions"].as_array_mut().unwrap().push(json!("native_code"));
    m["actions"]["watch"] = json!({"mode":"service","label":"Watch","description":"Watch for changes"});
    let executable = br#"#!/bin/sh
while IFS= read -r request; do
    printf '%s\n' '{"result":true}'
done
"#;
    let guest = Package::build(&parse(&m).unwrap(), executable).unwrap();
    let digest = guest.digest();
    install(&mut settings, &guest);
    let db = Registry::open(&path).unwrap();
    let original = db.session_epoch("music", digest).unwrap();
    let start = || db.resident("music", digest, "watch").unwrap();
    let mut action = start();
    let mut host = Mock(|_: &str, _: &dyn Fn() -> bool| unreachable!());
    assert_eq!(action.step(json!({}), &mut host), Ok(json!(true)));
    assert!(!action.session_changed());
    let key = db.account_key("music", digest).unwrap();
    settings.replace_session("music", digest, &key, || assert!(action.session_changed())).unwrap();
    assert!(action.session_changed());
    assert!(db.resident_at("music", digest, original, "watch").is_err());
    assert_eq!(action.step(json!({}), &mut host).unwrap_err(), "account approval changed");
    let mut fresh = start();
    assert_eq!(fresh.step(json!({}), &mut host), Ok(json!(true)));
    settings.revoke("music").unwrap();
    assert!(!fresh.session_changed());
    assert_eq!(fresh.step(json!({}), &mut host).unwrap_err(), "plugin permission denied");
}

#[test]
fn fresh_install_grants_account_access_only_if_activation_succeeds() {
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    let mut m = manifest();
    m["requires"] = json!({"missing":{"version":"^1"}});
    m["permissions"].as_array_mut().unwrap().push(json!({"interface":"missing"}));
    let broken = music(m);
    assert!(db.install_reviewed(&broken, "local", None, true).is_err());
    assert!(db.list().unwrap().is_empty());
    assert!(db.retired_accounts().unwrap().is_empty());
    let package = music(manifest());
    db.install_reviewed(&package, "local", None, true).unwrap();
    assert!(db.account_key("music", package.digest()).is_ok());
}

#[test]
fn only_the_reviewed_build_can_keep_the_current_grant() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut db = Registry::open(&path).unwrap();
    let old = music(manifest());
    install(&mut db, &old);
    let original = db.account_key("music", old.digest()).unwrap();
    let session = db.session_epoch("music", old.digest()).unwrap();
    let mut m = manifest();
    m["version"] = json!("1.1.0");
    m["provides"]["honeyamp.radio"] = json!("1.0.0");
    m["account"]["radio_post"] = json!(["/station/session/new"]);
    m["permissions"].as_array_mut().unwrap().push(json!({"network":"audio.example.org"}));
    let new = music(m.clone());
    let review = db.review_account_update(&new, old.digest()).unwrap().unwrap();
    m["name"] = json!("Different build");
    assert!(db.install_with_account(&music(m), review.clone()).is_err());
    assert!(db.account_key("music", old.digest()).unwrap() == original);
    db.install_with_account(&new, review.clone()).unwrap();
    drop(db);

    let mut db = Registry::open(&path).unwrap();
    assert!(db.account_key("music", old.digest()).is_err());
    assert!(db.account_key("music", new.digest()).unwrap() == original);
    assert_eq!(db.get("music").unwrap().session, Some(session));
    assert!(db.retired_accounts().unwrap().is_empty());
    assert!(db.install_with_account(&new, review).is_err());
    db.rollback("music", old.digest()).unwrap();
    drop(db);

    let mut db = Registry::open(&path).unwrap();
    assert!(!db.get("music").unwrap().enabled);
    assert_eq!(db.get("music").unwrap().session, None);
    assert!(db.account_key("music", old.digest()).is_err());
    assert!(db.account_key("music", new.digest()).is_err());
    assert!(db.retired_accounts().unwrap().contains(&original));
    db.approve("music", old.digest()).unwrap();
    assert!(db.account_key("music", old.digest()).unwrap() != original);
}

#[test]
fn account_update_rechecks_the_grant_and_rolls_back_on_dependency_failure() {
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    let old = music(manifest());
    install(&mut db, &old);
    let mut m = manifest();
    m["version"] = json!("1.1.0");
    let new = music(m.clone());
    let review = |db: &Registry| db.review_account_update(&new, old.digest()).unwrap().unwrap();
    let before_logout = review(&db);
    db.sign_out("music", old.digest()).unwrap();
    assert!(db.install_with_account(&new, before_logout).is_err());
    let before_revoke = review(&db);
    db.revoke("music").unwrap();
    assert!(db.review_account_update(&new, old.digest()).unwrap().is_none());
    db.approve("music", old.digest()).unwrap();
    assert!(db.install_with_account(&new, before_revoke).is_err());
    let current = db.account_key("music", old.digest()).unwrap();
    m["requires"] = json!({"missing":{"version":"^1"}});
    m["permissions"].as_array_mut().unwrap().push(json!({"interface":"missing"}));
    let broken = music(m);
    let consent = db.review_account_update(&broken, old.digest()).unwrap().unwrap();
    assert!(db.install_with_account(&broken, consent).is_err());
    assert!(db.account_key("music", old.digest()).unwrap() == current);
    assert!(db.get("music").unwrap().rollback.is_none());
}

#[test]
fn changing_the_oauth_registration_requires_fresh_sign_in() {
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    let old = music(manifest());
    install(&mut db, &old);
    for (field, value) in [
        ("client_id", "other"),
        ("scope", "write"),
        ("token_url", "https://auth.example.org/new"),
        ("api_host", "auth.example.org"),
        ("api_auth", "oauth"),
    ] {
        let mut m = manifest();
        m["version"] = json!("1.1.0");
        m["account"][field] = json!(value);
        assert!(db.review_account_update(&music(m), old.digest()).unwrap().is_none(), "{field}");
    }
}

#[test]
fn expanded_access_does_not_inherit_the_previous_account() {
    for radio in [false, true] {
        let mut db = Registry::open(":memory:".as_ref()).unwrap();
        let old = music(manifest());
        install(&mut db, &old);
        let original = db.account_key("music", old.digest()).unwrap();
        let mut m = manifest();
        m["version"] = json!("1.1.0");
        if radio {
            m["provides"]["honeyamp.radio"] = json!("1.0.0");
            m["account"]["radio_post"] = json!(["/station/session/new"]);
        } else {
            m["permissions"].as_array_mut().unwrap().push(json!({"network":"audio.example.org"}));
        }
        let new = music(m);
        install(&mut db, &new);
        assert!(db.account_key("music", new.digest()).unwrap() != original);
        assert!(db.retired_accounts().unwrap().contains(&original));
    }
}

#[test]
fn grants_are_unique_per_profile_and_approval() {
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    let mut other = Registry::open(":memory:".as_ref()).unwrap();
    let old = music(manifest());
    let key = |db: &Registry| db.account_key("music", old.digest()).unwrap();
    install(&mut db, &old);
    install(&mut other, &old);
    let first = key(&db);
    assert!(key(&other) != first);
    db.approve("music", old.digest()).unwrap();
    assert!(key(&db) == first);
    db.revoke("music").unwrap();
    assert!(db.account_key("music", old.digest()).is_err());
    db.approve("music", old.digest()).unwrap();
    let second = key(&db);
    assert!(second != first);
    let mut updated = manifest();
    updated["version"] = json!("1.1.0");
    let new = music(updated);
    install(&mut db, &new);
    assert!(db.account_key("music", old.digest()).is_err());
    let third = db.account_key("music", new.digest()).unwrap();
    assert!(third != second);
    db.rollback("music", old.digest()).unwrap();
    assert!(db.account_key("music", new.digest()).is_err());
    db.approve("music", old.digest()).unwrap();
    let fourth = key(&db);
    assert!(fourth != second && fourth != third);
    db.uninstall("music").unwrap();
    install(&mut db, &old);
    assert!(key(&db) != fourth);
    let retired = db.retired_accounts().unwrap();
    assert!([first, second, third, fourth].iter().all(|key| retired.contains(key)));
    assert!(other.retired_accounts().unwrap().is_empty());
}

#[test]
fn cache_scope_changes_even_if_the_keychain_address_stays_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut db = Registry::open(&path).unwrap();
    let mut other = Registry::open(&path).unwrap();
    let pkg = music(manifest());
    install(&mut db, &pkg);
    let digest = pkg.digest();
    let address = db.account_key("music", digest).unwrap();
    let epoch = || db.cache_epoch("music", digest).unwrap();
    let session = || {
        let current = db.session_epoch("music", digest).ok();
        assert_eq!(db.get("music").unwrap().session, current);
        assert_eq!(db.list().unwrap()[0].session, current);
        current
    };
    let first = epoch();
    let playing = session().unwrap();
    assert!(db.cache_epoch("music", [0; 32]).is_err());
    assert!(db.replace_session("music", digest, "stale", || panic!()).is_err());
    assert_eq!(epoch(), first);
    db.replace_session("music", digest, &address, || {
        assert!(other.cache_epoch("music", digest).is_err());
        assert!(other.session_epoch("music", digest).is_err());
        assert_eq!(session(), None);
    })
    .unwrap();
    let second = epoch();
    assert_ne!(second, first);
    assert_ne!(session().unwrap(), playing);
    assert_eq!(Registry::open(&path).unwrap().cache_epoch("music", digest).unwrap(), second);
    assert!(db.account_key("music", digest).unwrap() == address);
    let superseded = db.replace_session("music", digest, &address, || {
        other.replace_session("music", digest, &address, || ()).unwrap();
    });
    assert!(matches!(superseded, Err(honeyamp_plugins::registry::Error::Changed)));
    let before_logout = epoch();
    let signed_in = session().unwrap();
    other.sign_out("music", digest).unwrap();
    assert_ne!(epoch(), before_logout);
    assert_ne!(session().unwrap(), signed_in);
    other.revoke("music").unwrap();
    assert!(db.cache_epoch("music", digest).is_err());
    assert_eq!(session(), None);
}

#[test]
fn session_changes_clear_only_the_affected_plugins_cache() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let effect = json!({"method":"storage.set","params":{"area":"cache","key":"page","value":1,"if_revision":0}});
    let guest = package(manifest(), effect.clone());
    install(&mut settings, &guest);
    let mut other = manifest();
    other["id"] = json!("other");
    install(&mut settings, &package(other, effect));
    let db = Registry::open(&path).unwrap();
    let write = |id| db.invoke(id, "start", json!({}), &mut Mock(|_: &str, _: &dyn Fn() -> bool| unreachable!()));
    let conflict = "invalid plugin: storage revision changed";
    let digest = guest.digest();
    let key = db.account_key("music", digest).unwrap();
    write("music").unwrap();
    write("other").unwrap();
    assert!(settings.rotate_account("music", digest, &key, |_| false).is_err());
    assert!(settings.replace_session("music", digest, "stale", || panic!()).is_err());
    assert_eq!(write("music").unwrap_err(), conflict);
    settings
        .replace_session("music", digest, &key, || {
            assert!(write("music").is_err());
            assert_eq!(write("other").unwrap_err(), conflict);
        })
        .unwrap();
    write("music").unwrap();
    settings.sign_out("music", digest).unwrap();
    write("music").unwrap();
    settings.revoke("music").unwrap();
    settings.approve("music", digest).unwrap();
    write("music").unwrap();
    assert_eq!(write("other").unwrap_err(), conflict);
}

#[test]
fn migration_discards_unscoped_account_cache_once_even_for_disabled_plugins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let guest = music(manifest());
    install(&mut settings, &guest);
    let mut disabled = manifest();
    disabled["id"] = json!("disabled");
    settings.install(&music(disabled), "local").unwrap();
    let plain = json!({"id":"plain","api":1,"name":"Plain","version":"1.0.0","runtime":"wasm"});
    install(&mut settings, &package(plain, json!({})));
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch(
        "PRAGMA user_version=2;
         INSERT INTO plugin_storage(id,area,key,value) SELECT id,'cache','page',CAST('1' AS BLOB) FROM packages;
         INSERT INTO plugin_storage(id,area,key,value) VALUES('music','data','page',CAST('1' AS BLOB));",
    )
    .unwrap();
    let entries = || {
        let mut query = sql.prepare("SELECT id || '.' || area FROM plugin_storage ORDER BY id,area").unwrap();
        query.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
    };
    let mut db = Registry::open(&path).unwrap();
    assert_eq!(entries(), ["music.data", "plain.cache"]);
    sql.execute("INSERT INTO plugin_storage(id,area,key,value) VALUES('music','cache','page',CAST('2' AS BLOB))", [])
        .unwrap();
    drop(Registry::open(&path).unwrap());
    assert_eq!(entries(), ["music.cache", "music.data", "plain.cache"]);
    db.sign_out("music", guest.digest()).unwrap();
    assert_eq!(entries(), ["music.data", "plain.cache"]);
    db.uninstall("music").unwrap();
    assert_eq!(entries(), ["plain.cache"]);
}

#[test]
fn logout_invalidates_pending_requests_and_queues_credential_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    let package = music(manifest());
    install(&mut settings, &package);
    let db = Registry::open(&path).unwrap();
    let old = db.account_key("music", package.digest()).unwrap();
    assert!(settings.sign_out("music", [0; 32]).is_err());
    let mut host = Mock(|address: &str, current: &dyn Fn() -> bool| {
        assert!(address == old);
        assert!(settings.sign_out("music", package.digest()).unwrap() == old);
        assert!(!current());
        Err("signed out".into())
    });
    assert!(db.invoke("music", "start", json!({}), &mut host).is_err());
    assert!(db.account_key("music", package.digest()).unwrap() != old);
    let reopened = Registry::open(&path).unwrap();
    assert!(reopened.retired_accounts().unwrap().contains(&old));
    reopened.account_removed(&old).unwrap();
    assert!(db.retired_accounts().unwrap().is_empty());
}

#[test]
fn discards_a_reply_if_approval_was_revoked_during_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut settings = Registry::open(&path).unwrap();
    install(&mut settings, &music(manifest()));
    let db = Registry::open(&path).unwrap();
    let mut host = Mock(|_: &str, current: &dyn Fn() -> bool| {
        settings.revoke("music").unwrap();
        assert!(!current());
        Ok(json!({"status":200}))
    });
    assert!(db.invoke("music", "start", json!({}), &mut host).is_err());
    assert!(!db.get("music").unwrap().enabled);
}

#[test]
fn account_requests_cannot_be_delegated_to_another_plugin() {
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    install(&mut db, &music(manifest()));
    let caller = json!({
        "id":"caller","name":"Caller","api":1,"version":"1.0.0","runtime":"wasm",
        "requires":{"catalog":{"version":"^1"}},
        "permissions":[{"interface":"catalog"},{"network":"music.example.org"}]
    });
    let effect = json!({"interface":"catalog","method":"lookup","params":{}});
    install(&mut db, &package(caller, effect));
    let mut host = Mock(|_: &str, _: &dyn Fn() -> bool| unreachable!());
    let error = db.invoke("caller", "start", json!({}), &mut host).unwrap_err();
    assert_eq!(error, "account access cannot be delegated");
}
