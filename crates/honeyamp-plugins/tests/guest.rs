//! Build Echo for the host and all SDK and bundled examples for wasm32 before running these tests.

use std::{path::PathBuf, time::Duration};

fn target_dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()))
}

#[test]
#[ignore = "requires native and Wasm Echo builds"]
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

#[test]
#[ignore = "requires the release Web Music Wasm build"]
fn web_music_resumes_a_full_page_of_short_tracks() {
    use serde_json::{Value, json};

    let wasm = std::fs::read(target_dir().join("wasm32-unknown-unknown/release/examples/web_music.wasm")).unwrap();
    let ids = (1..=100).map(|i| i.to_string()).collect::<Vec<_>>();
    let rows = ids
        .iter()
        .rev()
        .map(|id| {
            json!({
                "id":id,"title":id,"artist":"A","album":"B","duration_ms":90000,"seekable":false
            })
        })
        .collect::<Vec<_>>();
    let invoke = |method: &str, params: Value| {
        let request = json!({"api":1,"method":method,"params":params});
        let reply = honeyamp_plugins::wasm::invoke(&wasm, &serde_json::to_vec(&request).unwrap()).unwrap();
        serde_json::from_slice::<Value>(&reply).unwrap()
    };
    for buffered in [false, true] {
        let mut params = json!({"ids":ids});
        if buffered {
            params["buffered_audio"] = json!(true);
        }
        let status = invoke(
            "interface.call",
            json!({
                "interface":"honeyamp.playback","method":"metadata","params":params
            }),
        );
        let tracks = invoke(
            "resume",
            json!({
                "state":status["result"]["$call"]["state"],"result":{"signed_in":true,"keys":["session","access"]}
            }),
        );
        let value = invoke(
            "resume",
            json!({
                "state":tracks["result"]["$call"]["state"],"result":{"status":200,"text":json!({"tracks":rows}).to_string()}
            }),
        );
        let items = value["result"].as_array().unwrap();
        assert_eq!(items.len(), ids.len());
        for (row, id) in items.iter().zip(&ids) {
            assert_eq!(row["stream"]["title"], *id);
            assert_eq!(row["stream"]["sequential"] == true, !buffered);
            assert_eq!(row["stream"]["buffered"] == true, buffered);
        }
    }
}

struct NoHost;
impl honeyamp_plugins::Host for NoHost {
    fn call(&mut self, _: &str, _: serde_json::Value) -> Result<serde_json::Value, String> {
        panic!("unexpected call")
    }
}

#[test]
#[ignore = "requires native and Wasm Echo builds"]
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
        let package = Package::build(&m, &std::fs::read(&file).unwrap()).unwrap();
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
        let event = serde_json::json!({"seq":1});
        assert!(registry.notify_player(&m.id, package.digest(), event.clone(), &mut NoHost).is_err());
        let mut subscriber = m.clone();
        subscriber.version.patch += 1;
        subscriber.permissions.insert(Permission::PlayerEvents);
        let update = Package::build(&subscriber, &std::fs::read(file).unwrap()).unwrap();
        registry.install(&update, "local").unwrap();
        assert!(registry.notify_player(&m.id, update.digest(), event.clone(), &mut NoHost).is_err());
        registry.approve(&m.id, update.digest()).unwrap();
        assert!(registry.invoke(&m.id, "player.changed", event.clone(), &mut NoHost).is_err());
        assert!(registry.notify_player(&m.id, package.digest(), event.clone(), &mut NoHost).is_err());
        registry.notify_player(&m.id, update.digest(), event.clone(), &mut NoHost).unwrap();
        registry.revoke(&m.id).unwrap();
        assert!(registry.notify_player(&m.id, update.digest(), event, &mut NoHost).is_err());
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
#[ignore = "requires the Wasm Shelf example"]
fn shelf_tracks_resolve_only_on_the_selected_approved_build() {
    use honeyamp_plugins::source::{Reply, Request, SOURCE};
    use honeyamp_plugins::{Host, Manifest, Package, Registry};
    use serde_json::{Value, json};

    const KEY: &str = "h:0123456789abcdef0123456789abcdef";
    struct Library(Option<&'static str>);
    impl Host for Library {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            assert_eq!(method, "library.tracks");
            assert_eq!(params, json!({"limit":30,"offset":0,"query":self.0}));
            let track = json!({"id":KEY,"title":"Rain","artist":"Sky","duration_ms":9000});
            Ok(json!({"offset":0,"total":31,"items":vec![track;30]}))
        }
    }

    let manifest = Manifest::parse(include_bytes!("../../honeyamp-plugin-sdk/examples/shelf.json")).unwrap();
    let file = target_dir().join("wasm32-unknown-unknown/release/examples/shelf.wasm");
    let package = Package::build(&manifest, &std::fs::read(file).unwrap()).unwrap();
    let id = manifest.id.as_str();
    let digest = package.digest();
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    registry.install(&package, "local").unwrap();
    registry.approve(id, digest).unwrap();
    registry.select(SOURCE, Some(id)).unwrap();

    let Reply::Descriptor(source) = registry.invoke_source(id, digest, &Request::Describe, &mut NoHost).unwrap() else {
        panic!("expected source descriptor");
    };
    assert!(source.search);
    let browse = Request::Browse { tab: source.tabs[0].id.clone(), cursor: None };
    let Reply::Page(page) = registry.invoke_source(id, digest, &browse, &mut Library(None)).unwrap() else {
        panic!("expected track page");
    };
    assert_eq!(page.items.len(), 30);
    assert_eq!(page.next_cursor.as_deref(), Some("30"));
    let track = &page.items[0];
    assert_eq!(track.id, KEY);
    assert!(track.play && !track.open);
    let detail = Request::Detail { id: track.id.clone(), cursor: None };
    assert!(registry.invoke_source(id, digest, &detail, &mut NoHost).is_err());
    let resolve = Request::Resolve { id: track.id.clone() };
    let search = Request::Search { query: "Rain".into(), cursor: None };
    let found = registry.invoke_source(id, digest, &search, &mut Library(Some("Rain"))).unwrap();
    assert_eq!(found, Reply::Page(page));

    let playback = registry.invoke_source(id, digest, &resolve, &mut NoHost).unwrap();
    assert_eq!(playback.into_value(), json!({"track_key":KEY}));
    assert!(registry.invoke_source(id, [0; 32], &resolve, &mut NoHost).is_err());
    registry.select(SOURCE, None).unwrap();
    assert!(registry.invoke_source(id, digest, &resolve, &mut NoHost).is_err());
    // A saved playlist stays with the original provider after leaving its tab.
    let mut keys = vec![KEY.to_owned(); 100];
    keys[3] = "unknown".into();
    let rows = registry.playlist_metadata(id, digest, &keys, &mut NoHost).unwrap();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[3], None);
    assert!(
        matches!(&rows[99], Some(honeyamp_plugins::source::TrackMetadata::Local { track_key }) if track_key == KEY)
    );
    assert!(registry.playlist_metadata(id, [0; 32], &keys, &mut NoHost).is_err());
    keys.push(KEY.into());
    assert!(registry.playlist_metadata(id, digest, &keys, &mut NoHost).is_err());
    registry.select(SOURCE, Some(id)).unwrap();
    registry.revoke(id).unwrap();
    assert!(registry.playlist_metadata(id, digest, &keys[..1], &mut NoHost).is_err());
    assert!(registry.invoke_source(id, digest, &resolve, &mut NoHost).is_err());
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
        let (manifest, override_path) = match name {
            "lrclib" => (honeyamp_lrclib::MANIFEST, "HONEYAMP_TEST_LYRICS_PACKAGE"),
            "pictures" => (honeyamp_artist_pictures::MANIFEST, "HONEYAMP_TEST_PHOTO_PACKAGE"),
            _ => unreachable!(),
        };
        let package = if let Some(path) = std::env::var_os(override_path) {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
            let candidate = Package::parse(std::fs::read(root.join(path)).unwrap()).unwrap();
            assert_eq!(candidate.manifest().runtime, honeyamp_plugins::Runtime::Wasm);
            candidate
        } else {
            let base = Manifest::parse(manifest).unwrap();
            let file = target_dir().join(format!("wasm32-unknown-unknown/debug/examples/{name}.wasm"));
            Package::build(&base, &std::fs::read(file).unwrap()).unwrap()
        };
        let m = package.manifest();
        registry.install(&package, "local").unwrap();
        registry.approve(&m.id, package.digest()).unwrap();
        registry.select(interface, Some(&m.id)).unwrap();
        assert_eq!(registry.invoke_selected(interface, "lookup", params.clone(), &mut host).unwrap(), Some(expected));
        registry.revoke(&m.id).unwrap();
        assert_eq!(registry.invoke_selected(interface, "lookup", params, &mut host).unwrap(), None);
    }
    assert!(host.0.is_empty());
}
