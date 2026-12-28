use honeyamp_core::net::account::{self, Binding, Client, Credential, web};
use honeyamp_plugins::{
    Host, Manifest, Package, Registry,
    broker::{WebAccess, WebOperation},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

struct Secrets;

impl Host for Secrets {
    fn web_request(&mut self, access: &WebAccess<'_>, op: WebOperation) -> Result<Value, String> {
        assert!(!matches!(op, WebOperation::Request { .. } | WebOperation::ProbeAudio { .. }));
        web::call(access, op, Instant::now() + Duration::from_secs(5), || true, None)
    }

    fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
        unreachable!()
    }
}

fn install(db: &mut Registry, id: &str) -> [u8; 32] {
    let manifest = json!({
        "id":id, "api":1, "name":"Music", "version":"1.0.0", "runtime":"wasm",
        "permissions":[{"network":"music.example.org"},{"web_request":"music.example.org"},"read_session",
            {"session":[
                {"key":"session","host":"music.example.org","label":"Session cookie"},
                {"key":"device","host":"music.example.org","label":"Device ID","optional":true}
            ]}],
        "actions":{
            "connect":{"label":"Sign in","description":"Connect account","mode":"login"},
            "disconnect":{"label":"Sign out","description":"Disconnect account","mode":"logout"}
        }
    });
    let manifest = Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    // Echo params as the result on both start and resume. Tokens enter at runtime,
    // so the package stored in SQLite contains no test credentials.
    let prefix = r#"{"result":"#;
    let wasm = wat::parse_str(format!(
        r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) {prefix:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const {size})
            (func (export "honeyamp_call") (param $ptr i32) (param $len i32) (result i64)
                (local $skip i32)
                local.get $ptr i32.load8_u offset={method} i32.const 114 i32.eq
                if (result i32) i32.const {resume} else i32.const {start} end local.set $skip
                local.get $len local.get $skip i32.sub local.set $len
                local.get $ptr local.get $ptr local.get $skip i32.add local.get $len memory.copy
                local.get $ptr local.get $len i32.add i64.extend_i32_u))"#,
        size = prefix.len(),
        method = r#"{"api":1,"method":""#.len(),
        start = r#"{"api":1,"method":"start","params":"#.len(),
        resume = r#"{"api":1,"method":"resume","params":"#.len(),
    ))
    .unwrap();
    let package = Package::build(&manifest, &wasm).unwrap();
    db.install_reviewed(&package, "local", None, true).unwrap();
    package.digest()
}

fn call(db: &Registry, id: &str, method: &str, params: Value) -> Result<Value, String> {
    let effect = json!({"$call":{"method":method,"params":params}});
    let mut reply = db.invoke(id, "start", effect, &mut Secrets)?;
    let result = reply.get_mut("result").unwrap().take();
    assert_eq!(reply, json!({"state":null,"result":null}));
    Ok(result)
}

#[test]
fn a_web_grant_cannot_register_or_open_an_oauth_client() {
    let mut db = Registry::open(":memory:".as_ref()).unwrap();
    let digest = install(&mut db, "music");
    let binding = Binding::new(&db, "music", digest).unwrap();
    let client = Client::new("test".into(), String::new()).unwrap();
    assert_eq!(binding.configure(client).unwrap_err(), "Account access cancelled.");
    let oauth = serde_json::from_value(json!({
        "authorization":"https://music.example.org/login", "token_url":"https://music.example.org/token",
        "scope":"", "api_host":"music.example.org"
    }))
    .unwrap();
    let result = account::login(&oauth, &binding, |_| unreachable!(), |_, _| unreachable!(), || unreachable!());
    assert_eq!(result.unwrap_err(), "Account access cancelled.");
}

fn check_profile(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            check_profile(&path);
        } else {
            let bytes = fs::read(&path).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("fake-web-"), "credential in {path:?}");
        }
    }
}

#[test]
fn web_sessions_are_private_to_one_plugin_and_profile() {
    let dir = honeyamp_core::paths::demo_profile().unwrap();
    let rows = Mutex::new(HashMap::new());
    let locked = Arc::new(AtomicBool::new(false));
    let unavailable = locked.clone();
    account::install(move |address, op| {
        if unavailable.load(Ordering::Relaxed) {
            return Err("Keychain locked.".into());
        }
        let mut rows = rows.lock().unwrap();
        match op {
            Credential::Read | Credential::ReadForRequest(_) => return Ok(rows.get(&address).cloned()),
            Credential::Write(bytes) => rows.insert(address, bytes),
            Credential::Delete => rows.remove(&address),
        };
        Ok(None)
    });
    let mut db = Registry::open(&dir.path().join("plugins.db")).unwrap();
    let digest = install(&mut db, "music");
    install(&mut db, "other");
    let mut profile = Registry::open(":memory:".as_ref()).unwrap();
    assert_eq!(install(&mut profile, "music"), digest);
    let key = db.account_key("music", digest).unwrap();
    let binding = Binding::new(&db, "music", digest).unwrap();
    let save = |values| binding.save_web(serde_json::from_value(values).unwrap());
    let status = |db: &Registry, id| call(db, id, "secrets.status", json!({})).unwrap();
    let read = |key: &str| call(&db, "music", "secrets.get", json!({"key":key})).unwrap();
    let token = json!({"host":"music.example.org","key":"access","value":"fake-web-token"});
    let set = || call(&db, "music", "secrets.set", token.clone());
    let signed_out = json!({"signed_in":false,"keys":[]});

    for invalid in [
        json!({"device":"fake-web-device"}),
        json!({"session":" "}),
        json!({"session":"fake-web-cookie\n"}),
        json!({"session":"fake-web-cookie","unknown":""}),
        json!({"session":"fake-web-cookie","unknown":"fake-web-extra"}),
    ] {
        assert_eq!(save(invalid).unwrap_err(), "Invalid sign-in details.");
    }
    assert!(!web::saved(&key).unwrap());
    assert_eq!(status(&db, "music"), signed_out);
    assert_eq!(set().unwrap_err(), account::SIGN_IN);
    save(json!({"session":"fake-web-cookie","device":""})).unwrap();
    assert!(web::saved(&key).unwrap() && account::has_session(&key));
    assert_eq!(status(&db, "music"), json!({"signed_in":true,"keys":["session"]}));
    assert_eq!(read("device"), json!({"value":null}));
    assert_eq!(set().unwrap(), Value::Null);
    assert_eq!(status(&db, "music"), json!({"signed_in":true,"keys":["access","session"]}));
    for (registry, id) in [(&db, "other"), (&profile, "music")] {
        assert_eq!(status(registry, id), signed_out);
        assert_eq!(call(registry, id, "secrets.get", json!({"key":"access"})).unwrap_err(), account::SIGN_IN);
    }
    check_profile(dir.path());

    locked.store(true, Ordering::Relaxed);
    assert_eq!(web::saved(&key).unwrap_err(), "Keychain locked.");
    assert_eq!(save(json!({"session":"fake-web-next"})).unwrap_err(), "Keychain locked.");
    assert!(account::has_session(&key));
    locked.store(false, Ordering::Relaxed);
    let mut oversized = token.clone();
    oversized["value"] = json!("fake-web-".repeat(300));
    let error = call(&db, "music", "secrets.set", oversized).unwrap_err();
    assert_eq!(error, "The session is too large for the credential store.");
    assert_eq!(read("session"), json!({"value":"fake-web-cookie"}));
    assert_eq!(read("access"), json!({"value":"fake-web-token"}));
    assert_eq!(call(&db, "music", "secrets.remove", json!({"key":"access"})).unwrap(), Value::Null);
    assert_eq!(read("access"), json!({"value":null}));

    set().unwrap();
    save(json!({"session":"fake-web-next"})).unwrap();
    assert_eq!(read("session"), json!({"value":"fake-web-next"}));
    assert_eq!(read("access"), json!({"value":null}));
    set().unwrap();
    account::sign_out(&mut db, "music", digest).unwrap();
    assert_ne!(db.account_key("music", digest).unwrap(), key);
    assert!(!account::has_session(&key) && !web::saved(&key).unwrap());
    assert_eq!(status(&db, "music"), signed_out);
    check_profile(dir.path());
}
