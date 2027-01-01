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
    matching_reply(expected, otherwise, json!(true))
}

// This tiny guest compares bytes. Build expected fields in wire order so
// the fixture also works when a workspace dependency enables preserve_order.
fn matching_reply(expected: Option<Value>, otherwise: Value, result: Value) -> Vec<u8> {
    let reply = otherwise.to_string();
    let expected = expected.map(|v| v.to_string()).unwrap_or_default();
    let done = json!({"result":result}).to_string();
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
fn host_errors_resume_only_by_request_and_never_bypass_permissions() {
    struct Stale;
    const MESSAGE: &str = "the playlist has changed since it was opened";
    impl Host for Stale {
        fn call(&mut self, method: &str, _: Value) -> Result<Value, String> {
            assert_eq!(method, "playlists.replace");
            Err(MESSAGE.into())
        }
    }

    let run = |on_error: bool, permissions: Value| {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let effect = json!({"method":"playlists.replace","params":{},"state":7,"on_error":on_error});
        let response = json!({"state":7,"error":{"code":"stale_revision","message":MESSAGE}});
        let expected = json!({"api":1,"method":"resume","params":response});
        let module = matching(Some(expected), json!({"result":{"$call":effect}}));
        install(&mut registry, json!({"id":"editor","permissions":permissions}), &module);
        registry.invoke("editor", "start", json!({}), &mut Stale)
    };
    assert_eq!(run(true, json!(["playlist_write"])), Ok(json!(true)));
    assert_eq!(run(false, json!(["playlist_write"])).unwrap_err(), MESSAGE);
    assert_eq!(run(true, json!([])).unwrap_err(), "plugin permission denied");
}

#[test]
fn storage_conflicts_can_resume_with_the_saved_state() {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let params = json!({"area":"data","key":"rules","value":[],"if_revision":1});
    let effect = json!({"method":"storage.set","params":params,"state":{"id":7},"on_error":true});
    let error = json!({"code":"stale_revision","message":"invalid plugin: storage revision changed"});
    let resume = json!({"api":1,"method":"resume","params":{"state":{"id":7},"error":error}});
    let module = matching(Some(resume), json!({"result":{"$call":effect}}));
    install(&mut registry, json!({"id":"editor"}), &module);
    assert_eq!(registry.invoke("editor", "start", json!({}), &mut Player::default()), Ok(json!(true)));
}

#[test]
fn radio_pages_use_the_original_approved_source_without_a_selection() {
    let params = json!({"interface":"honeyamp.radio","method":"next","params":{
        "cursor":"one","cache_reads":true,"stream_details":true,"buffered_audio":true,"item_actions":true}});
    let request = json!({"api":1,"method":"interface.call","params":params});
    let stream = json!({"title":"Sun","artist":"Sky","album":"Light","duration_ms":1000,"extension":"flac",
        "buffered":true});
    let reply = json!({"items":[{"id":"song","stream":stream}],"next_cursor":"two"});
    let module = matching_reply(Some(request), json!({"error":"unexpected request"}), reply);
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let manifest = json!({
        "id":"station","permissions":[{"network":"audio.example.org"}],
        "provides":{"honeyamp.music-source":"1.0.0","honeyamp.playback":"1.2.0","honeyamp.radio":"1.1.0"}
    });
    install(&mut registry, manifest.clone(), &module);
    let mut host = Player::default();
    let (digest, session) = approved_session(&registry, "station");
    let page = registry.radio_next("station", digest, session, "one", &mut host).unwrap();
    assert_eq!(page.items[0].id, "song");
    assert!(page.items[0].stream.buffered);
    assert_eq!(page.next_cursor.as_deref(), Some("two"));
    assert!(registry.radio_next("station", [0; 32], session, "one", &mut host).is_err());
    assert!(registry.radio_next("station", digest, session, "", &mut host).is_err());
    registry.revoke("station").unwrap();
    assert!(registry.radio_next("station", digest, session, "one", &mut host).is_err());
    registry.approve("station", digest).unwrap();
    assert_eq!(
        registry.radio_next("station", digest, session, "one", &mut host).unwrap_err(),
        "account approval changed"
    );
    for field in ["honeyamp.music-source", "honeyamp.playback", "honeyamp.radio", "permissions"] {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let mut invalid = manifest.clone();
        if field == "permissions" {
            invalid["permissions"] = json!([]);
        } else {
            invalid["provides"][field] = json!("2.0.0");
        }
        install(&mut registry, invalid, &module);
        let (digest, session) = approved_session(&registry, "station");
        assert!(registry.radio_next("station", digest, session, "one", &mut host).is_err(), "{field}");
    }
}

#[test]
fn track_radio_requires_explicit_support_and_keeps_regular_playback_separate() {
    use honeyamp_plugins::source::{Reply, Request, SOURCE};
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let mut host = Player::default();
    let supported = json!({
        "id":"tracks","permissions":[{"network":"audio.example.org"}],
        "provides":{"honeyamp.music-source":"1.3.0","honeyamp.playback":"1.2.0","honeyamp.radio":"1.1.0"}
    });
    let flags = json!({"item_actions":true,"external_service":true,"search_actions":true,"links":true,
        "playlist_add_for_recent":true,"collection_query":true,"collection_tracks":true,
        "roles":true,"release_separator":true,"track_radio":true});
    let describe =
        json!({"api":1,"method":"interface.call","params":{"interface":SOURCE,"method":"describe","params":flags}});
    let descriptor = json!({"name":"Tracks","tabs":[{"id":"songs","title":"Songs"}],"search":true,"track_radio":true});
    let module = matching_reply(Some(describe), json!({"error":"wrong flags"}), descriptor.clone());
    install(&mut registry, supported.clone(), &module);
    registry.select(SOURCE, Some("tracks")).unwrap();
    let (digest, epoch) = approved_session(&registry, "tracks");
    let reply = registry.invoke_source_at("tracks", digest, epoch, &Request::Describe, &mut host).unwrap();
    let Reply::Descriptor(service) = reply else { panic!() };
    assert!(service.track_radio);
    assert!(serde_json::to_value(service).unwrap().get("track_radio").is_none());
    for (id, interface) in [("older", SOURCE), ("legacy", "honeyamp.radio")] {
        let mut older = supported.clone();
        older["id"] = json!(id);
        older["provides"][interface] = json!("1.0.0");
        install(&mut registry, older, &matching(None, json!({"result":descriptor})));
        registry.select(SOURCE, Some(id)).unwrap();
        let (digest, epoch) = approved_session(&registry, id);
        let reply = registry.invoke_source_at(id, digest, epoch, &Request::Describe, &mut host).unwrap();
        assert!(matches!(reply, Reply::Descriptor(d) if !d.track_radio));
        assert!(registry.start_track_radio(id, digest, epoch, "track:42", false, &mut host).is_err());
    }
}

#[test]
fn starting_a_station_passes_the_chosen_edition_to_the_selected_service_only() {
    use honeyamp_plugins::source::SOURCE;
    let params = json!({"interface":"honeyamp.radio","method":"start","params":{
        "track_id":"track:42:album:9","skip_seed":true,"cache_reads":true,"stream_details":true,
        "buffered_audio":true,"item_actions":true}});
    let request = json!({"api":1,"method":"interface.call","params":params});
    let stream = json!({"title":"Sun","artist":"Sky","album":"Light","duration_ms":1000,"extension":"flac"});
    let page = json!({"items":[{"id":"song","stream":stream,"event_context":"new_song"}],"next_cursor":"more"});
    let module = matching_reply(Some(request), json!({"error":"wrong track"}), page);
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let manifest = json!({"id":"station","permissions":[{"network":"audio.example.org"}],
        "provides":{"honeyamp.music-source":"1.3.0","honeyamp.playback":"1.2.0","honeyamp.radio":"1.1.0"}});
    install(&mut registry, manifest, &module);
    let (digest, session) = approved_session(&registry, "station");
    let run = |db: &Registry, track: &str| {
        db.start_track_radio("station", digest, session, track, true, &mut Player::default())
    };
    let id = "track:42:album:9";
    assert!(run(&registry, id).is_err());
    registry.select(SOURCE, Some("station")).unwrap();
    let reply = run(&registry, id).unwrap();
    assert_eq!(reply.items[0].event_context.as_deref(), Some("new_song"));
    assert_eq!(reply.next_cursor.as_deref(), Some("more"));
    assert!(run(&registry, "").is_err());
    assert!(run(&registry, "track:1").is_err());
    registry.revoke("station").unwrap();
    registry.approve("station", digest).unwrap();
    registry.select(SOURCE, Some("station")).unwrap();
    assert!(run(&registry, id).is_err());
}

#[test]
fn offline_access_needs_the_selected_source_playback_and_current_approval() {
    use honeyamp_plugins::source::{OFFLINE, SOURCE};
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let request =
        json!({"api":1,"method":"interface.call","params":{"interface":OFFLINE,"method":"access","params":{}}});
    let access = json!({"account":"listener","expires":1999999999,"pin":true,"cache":false});
    let module = matching_reply(Some(request), json!({"error":"wrong request"}), access);
    let mut host = Player::default();
    for (id, version) in [("music", "1.3.0"), ("older", "1.2.0")] {
        install(
            &mut registry,
            json!({"id":id,"provides":{"honeyamp.music-source":version,
            "honeyamp.playback":"1.0.0","honeyamp.offline":"1.0.0"}}),
            &module,
        );
    }
    let (digest, epoch) = approved_session(&registry, "music");
    let (old, prior) = approved_session(&registry, "older");
    registry.select(SOURCE, Some("older")).unwrap();
    assert!(registry.offline_access_at("older", old, prior, &mut host).is_err());
    assert!(registry.offline_access_at("music", digest, epoch, &mut host).is_err());
    registry.select(SOURCE, Some("music")).unwrap();
    assert!(registry.invoke_selected(OFFLINE, "access", json!({}), &mut host).is_err());
    assert!(registry.offline_access_at("music", [0; 32], epoch, &mut host).is_err());
    let rights = registry.offline_access_at("music", digest, epoch, &mut host).unwrap();
    assert!(rights.pin && !rights.cache && !rights.retain_on_logout);
    registry.revoke("music").unwrap();
    registry.approve("music", digest).unwrap();
    registry.select(SOURCE, Some("music")).unwrap();
    assert!(registry.offline_access_at("music", digest, epoch, &mut host).is_err());
}

#[test]
fn service_playlist_edits_are_bound_to_the_source_build_and_sign_in() {
    use honeyamp_plugins::source::{
        Item, SOURCE,
        playlist::{Reply, Request},
    };
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let item: Item = serde_json::from_value(json!({"id":"t","kind":"track","title":"Rain","play":true,
        "playlist_edit":{"remove":{"playlist":"list","title":"Mix","entry":"6:8"}}}))
    .unwrap();
    let request = json!({"api":1,"method":"interface.call","params":{"interface":SOURCE,"method":"playlist_edit",
        "params":{"selection":item,"op":"remove","playlist":"list","entry":"6:8"}}});
    let module = matching_reply(Some(request), json!({"error":"wrong request"}), json!({"ok":true}));
    let mut host = Player::default();
    for (id, version) in [("station", "1.3.0"), ("older", "1.2.0")] {
        install(&mut registry, json!({"id":id,"provides":{"honeyamp.music-source":version}}), &module);
    }
    let (digest, session) = approved_session(&registry, "station");
    let (old, prior) = approved_session(&registry, "older");
    registry.select(SOURCE, Some("older")).unwrap();
    assert!(registry.invoke_playlist_at("older", old, prior, &item, &Request::Remove, &mut host).is_err());
    assert!(registry.invoke_playlist_at("station", digest, session, &item, &Request::Remove, &mut host).is_err());
    registry.select(SOURCE, Some("station")).unwrap();
    assert!(registry.invoke_selected(SOURCE, "playlist_edit", json!({}), &mut host).is_err());
    assert!(registry.invoke_playlist_at("station", [0; 32], session, &item, &Request::Remove, &mut host).is_err());
    assert_eq!(
        registry.invoke_playlist_at("station", digest, session, &item, &Request::Remove, &mut host),
        Ok(Reply::Edited(Ok(())))
    );
    registry.revoke("station").unwrap();
    registry.approve("station", digest).unwrap();
    registry.select(SOURCE, Some("station")).unwrap();
    assert!(registry.invoke_playlist_at("station", digest, session, &item, &Request::Remove, &mut host).is_err());
    assert_eq!(host.calls, 0);
}

#[test]
fn only_the_selected_source_receives_its_own_item() {
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let row: honeyamp_plugins::source::Item =
        serde_json::from_value(json!({"kind":"album","title":"Rain","id":"a","open":true})).unwrap();
    let request = json!({"api":1,"method":"action.run","params":{"action":"bookmark","context":{"selection":row}}});
    let module = matching(Some(request), json!({"error":"wrong request"}));
    let action = json!({"label":"Bookmark","description":"Save this item","targets":["item"]});
    install(
        &mut registry,
        json!({"id":"example","actions":{"bookmark":action},"provides":{"honeyamp.music-source":"1.0.0"}}),
        &module,
    );
    let digest = registry.get("example").unwrap().digest;
    let mut host = Player::default();
    assert!(registry.invoke_action("example", "bookmark", &mut host).is_err());
    assert!(registry.invoke_item_action("example", digest, "bookmark", &row, &mut host).is_err());
    registry.select("honeyamp.music-source", Some("example")).unwrap();
    assert_eq!(registry.invoke_item_action("example", digest, "bookmark", &row, &mut host), Ok(json!(true)));
    let mut filtered = row.clone();
    for actions in [vec![], vec!["unknown".to_owned()]] {
        filtered.actions = Some(actions);
        for id in ["bookmark", "unknown"] {
            assert_eq!(
                registry.invoke_item_action("example", digest, id, &filtered, &mut host),
                Err("unavailable item action".into())
            );
        }
    }
    assert!(registry.invoke_item_action("example", [0; 32], "bookmark", &row, &mut host).is_err());
    registry.revoke("example").unwrap();
    assert!(registry.invoke_item_action("example", digest, "bookmark", &row, &mut host).is_err());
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
fn event_delivery_rechecks_the_subscription_and_rejects_spoofed_calls() {
    use honeyamp_plugins::manifest::EventTopic;
    for (topic, method, read) in [
        (EventTopic::Library, "library.changed", "library_read"),
        (EventTopic::Playlists, "playlists.changed", "playlist_read"),
    ] {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let mut host = Player::default();
        let event = json!({"event":method,"seq":12});
        let request = json!({"api":1,"method":method,"params":event});
        let module = matching(Some(request), json!({"error":"unexpected request"}));
        install(&mut registry, json!({"id":"legacy","permissions":["player_events",read]}), &module);
        let (legacy, _) = approved_session(&registry, "legacy");
        assert!(registry.notify_event("legacy", legacy, topic, event.clone(), &mut host).is_err());
        assert!(registry.notify_player("legacy", legacy, event.clone(), &mut host).is_err());
        let manifest = json!({"id":"listener","permissions":["player_events",read],"subscriptions":[topic]});
        install(&mut registry, manifest, &module);
        let (digest, _) = approved_session(&registry, "listener");
        assert!(registry.invoke("listener", method, event.clone(), &mut host).is_err());
        assert!(registry.notify_event("listener", legacy, topic, event.clone(), &mut host).is_err());
        registry.notify_event("listener", digest, topic, event.clone(), &mut host).unwrap();
        registry.revoke("listener").unwrap();
        assert!(registry.notify_event("listener", digest, topic, event, &mut host).is_err());
        assert_eq!(host.calls, 0);
    }
}

#[test]
fn event_history_read_access_cannot_be_borrowed_from_a_provider() {
    struct Reader;
    impl Host for Reader {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            assert_eq!(method, "events.read");
            assert_eq!(params["after"], 7);
            Ok(json!(true))
        }
    }
    for (topic, read) in [("library", "library_read"), ("playlists", "playlist_read")] {
        let query = guest(json!({"method":"events.read","params":{"topic":topic,"after":7},"state":7}), false);
        let caller = guest(json!({"interface":"updates","method":"read","params":{},"state":7}), false);
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let provider = json!({"id":"provider","provides":{"updates":"1.0.0"},"permissions":[read]});
        install(&mut registry, provider, &query);
        assert_eq!(registry.invoke("provider", "start", json!({}), &mut Reader), Ok(json!(true)));
        let manifest = json!({"id":"caller","requires":{"updates":{"version":"^1"}},
            "permissions":[{"interface":"updates"},"player_read","player_events"]});
        install(&mut registry, manifest, &caller);
        let result = registry.invoke("caller", "start", json!({}), &mut Reader);
        assert_eq!(result.unwrap_err(), "plugin permission denied");
    }
}

#[test]
fn playback_delivery_checks_grants_and_package_identity() {
    use honeyamp_plugins::source::{PLAYBACK, PLAYBACK_EVENTS, SOURCE};
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let mut host = Player::default();
    let module = matching(None, json!({"result":null}));
    for (id, permissions) in [("music", json!(["player_events"])), ("silent", json!([]))] {
        install(
            &mut registry,
            json!({"id":id,"permissions":permissions,
            "provides":{(SOURCE):"1.0.0",(PLAYBACK):"1.0.0",(PLAYBACK_EVENTS):"1.0.0"}}),
            &module,
        );
        let (digest, session) = approved_session(&registry, id);
        let event = json!({"kind":"started","entry":1});
        assert_eq!(registry.notify_stream(id, digest, session, event.clone(), &mut host).is_ok(), id == "music");
        assert!(registry.notify_stream(id, [0; 32], session, event.clone(), &mut host).is_err());
        registry.revoke(id).unwrap();
        assert!(registry.notify_stream(id, digest, session, event, &mut host).is_err());
    }
}

#[test]
fn reapproval_during_an_event_stops_the_continuation_even_without_an_account() {
    use honeyamp_plugins::manifest::EventTopic;
    use honeyamp_plugins::source::{PLAYBACK, PLAYBACK_EVENTS, SOURCE};

    struct Reapprove(Registry);
    impl Host for Reapprove {
        fn call(&mut self, method: &str, _: Value) -> Result<Value, String> {
            assert_eq!(method, "player.state");
            let digest = self.0.get("music").unwrap().digest;
            self.0.revoke("music").unwrap();
            self.0.approve("music", digest).unwrap();
            Ok(json!(true))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path).unwrap();
    let manifest = json!({"id":"music","permissions":["player_events","player_read","library_read"],
        "subscriptions":["library"],
        "provides":{(SOURCE):"1.0.0",(PLAYBACK):"1.0.0",(PLAYBACK_EVENTS):"1.0.0"}});
    let module = guest(json!({"method":"player.state","params":{},"state":7}), false);
    install(&mut registry, manifest, &module);
    let (digest, session) = approved_session(&registry, "music");
    let mut host = Reapprove(Registry::open(&path).unwrap());
    let event = json!({"kind":"started","entry":1});
    let result = registry.notify_stream("music", digest, session, event, &mut host);
    assert_eq!(result.unwrap_err(), "account approval changed");
    assert_ne!(approved_session(&registry, "music").1, session);
    let event = json!({"event":"library.changed","seq":1});
    let result = registry.notify_event("music", digest, EventTopic::Library, event, &mut host);
    assert_eq!(result.unwrap_err(), "account approval changed");
}

#[test]
fn metadata_keeps_the_like_hint_in_its_original_session() {
    use honeyamp_plugins::source::{PLAYBACK, SOURCE};
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let input = json!({"ids":["song"],"cache_reads":true,"stream_details":true,"buffered_audio":true,
        "release_metadata":true,"download_metadata":true,"known_liked":true,"item_actions":true});
    let params = json!({"interface":PLAYBACK,"method":"metadata","params":input});
    let request = json!({"api":1,"method":"interface.call","params":params});
    let module = matching_reply(Some(request), json!({"error":"unexpected request"}), json!([null]));
    let manifest = json!({"id":"music","provides":{(SOURCE):"1.0.0",(PLAYBACK):"1.2.0"}});
    install(&mut registry, manifest, &module);
    let (digest, session) = approved_session(&registry, "music");
    let ids = ["song".into()];
    let mut host = Player::default();
    assert_eq!(registry.batch_metadata_at("music", digest, session, &ids, true, &mut host).unwrap(), [None]);
    registry.revoke("music").unwrap();
    registry.approve("music", digest).unwrap();
    assert_eq!(
        registry.batch_metadata_at("music", digest, session, &ids, true, &mut host).unwrap_err(),
        "account approval changed"
    );
    assert_eq!(registry.batch_metadata("music", digest, &ids, true, &mut host).unwrap(), [None]);
}

#[test]
fn legacy_radio_and_metadata_receive_only_the_cursor_or_ids() {
    use honeyamp_plugins::source::{PLAYBACK, RADIO, SOURCE};
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    for (id, interface, method, input, reply) in [
        ("station", RADIO, "next", json!({"cursor":"one"}), json!({"items":[]})),
        ("music", PLAYBACK, "metadata", json!({"ids":["song"]}), json!([null])),
    ] {
        let params = json!({"interface":interface,"method":method,"params":input});
        let request = json!({"api":1,"method":"interface.call","params":params});
        let module = matching_reply(Some(request), json!({"error":"unexpected request"}), reply);
        let manifest = json!({"id":id,"permissions":[{"network":"audio.example.org"}],
            "provides":{(SOURCE):"1.3.0",(PLAYBACK):"1.1.0",(RADIO):"1.0.0"}});
        install(&mut registry, manifest, &module);
    }
    let mut host = Player::default();
    let (digest, session) = approved_session(&registry, "station");
    assert!(registry.radio_next("station", digest, session, "one", &mut host).unwrap().items.is_empty());
    let (digest, _) = approved_session(&registry, "music");
    assert_eq!(registry.batch_metadata("music", digest, &["song".into()], true, &mut host).unwrap(), [None]);
}

#[test]
fn catalog_and_radio_offer_buffering_only_when_resolve_can_use_it() {
    use honeyamp_plugins::source::{PLAYBACK, RADIO, Request, SOURCE};
    for (version, offered) in [("1.1.0", false), ("1.2.0", true)] {
        for radio in [false, true] {
            let mut registry = Registry::open(":memory:".as_ref()).unwrap();
            let (interface, method, mut fields) = if radio {
                (RADIO, "next", json!({"cursor":"one","cache_reads":true,"stream_details":true}))
            } else {
                (
                    SOURCE,
                    "browse",
                    json!({"tab":"tracks","item_actions":true,"external_service":true,"components":true,"track_columns":true,
                    "rank":true,"explicit":true,"cache_reads":true,"queue_metadata":true,"queue_ids":true,
                    "playlist_add_for_queue_ids":true,"release_metadata":true,"download_metadata":true,
                    "action_labels":true,"playlist_edits":true,"liked_collection":true,"liked_sections":true,"links":true}),
                )
            };
            if offered {
                fields["buffered_audio"] = json!(true);
            }
            if radio {
                fields["item_actions"] = json!(true);
            }
            let request = json!({"api":1,"method":"interface.call","params":{
                "interface":interface,"method":method,"params":fields
            }});
            let module = matching_reply(Some(request), json!({"error":"unexpected request"}), json!({"items":[]}));
            install(
                &mut registry,
                json!({"id":"music","permissions":[{"network":"audio.example.org"}],
                "provides":{(SOURCE):"1.3.0",(PLAYBACK):version,(RADIO):"1.1.0"}}),
                &module,
            );
            let (digest, session) = approved_session(&registry, "music");
            let mut host = Player::default();
            if radio {
                registry.radio_next("music", digest, session, "one", &mut host).unwrap();
            } else {
                registry.select(SOURCE, Some("music")).unwrap();
                let browse = Request::Browse { tab: "tracks".into(), cursor: None };
                registry.invoke_source("music", digest, &browse, &mut host).unwrap();
            }
        }
    }
}

#[test]
fn service_layout_and_search_actions_need_a_current_interface_and_item_declarations() {
    use honeyamp_plugins::source::{Kind, Reply, Request, SOURCE, search_actions::Action};
    for (version, offered) in [("1.2.0", false), ("1.3.0", true)] {
        let descriptor = json!({"name":"Example","tabs":[{"title":"Home","id":"home"}],"search":true,
            "search_actions":[{"kind":"artist","primary":"open","secondary":{"item":"other"}},
                {"kind":"track","secondary":{"item":"wave"}}]});
        let empty = json!({"items":[],"components":[{"id":"none","type":"notice","state":"empty","text":"Empty"}]});
        for (request, response) in
            [(Request::Describe, descriptor), (Request::Browse { tab: "home".into(), cursor: None }, empty)]
        {
            let mut registry = Registry::open(":memory:".as_ref()).unwrap();
            let module = matching(None, json!({"result":response}));
            install(
                &mut registry,
                json!({"id":"music","provides":{(SOURCE):version},
                "actions":{"wave":{"label":"Wave","description":"Play similar songs","targets":["item"]}}}),
                &module,
            );
            let (digest, _) = approved_session(&registry, "music");
            registry.select(SOURCE, Some("music")).unwrap();
            match registry.invoke_source("music", digest, &request, &mut Player::default()).unwrap() {
                Reply::Descriptor(d) if offered => {
                    let artist = d.search_actions.get(Kind::Artist).unwrap();
                    assert_eq!(artist.primary, Some(Action::Open));
                    assert_eq!(artist.secondary, None);
                    assert_eq!(d.search_actions.get(Kind::Track).unwrap().secondary, Some(Action::Item("wave".into())));
                }
                Reply::Descriptor(d) => assert!(d.search_actions.is_empty()),
                Reply::Page(page) => assert_eq!(page.components.is_some(), offered),
                _ => panic!(),
            }
        }
    }
}

#[test]
fn resolve_negotiates_details_with_playback_independently_of_the_catalog() {
    use honeyamp_plugins::source::{PLAYBACK, SOURCE};
    for (catalog, playback, details) in [("1.3.0", "1.1.0", false), ("1.0.0", "1.2.0", true)] {
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let mut input = json!({"id":"song"});
        if details {
            input["stream_details"] = json!(true);
            input["buffered_audio"] = json!(true);
            input["release_metadata"] = json!(true);
            input["download_metadata"] = json!(true);
            input["item_actions"] = json!(true);
        }
        let request = json!({"api":1,"method":"interface.call","params":{
            "interface":PLAYBACK,"method":"resolve","params":input
        }});
        let reply = json!({"stream":{"title":"Sun","artist":"Sky","album":"Light","duration_ms":1000,
            "extension":"flac","url":"https://audio.example.org/song"}});
        let module = matching_reply(Some(request), json!({"error":"unexpected request"}), reply);
        install(
            &mut registry,
            json!({"id":"music","permissions":[{"network":"audio.example.org"}],
            "provides":{(SOURCE):catalog,(PLAYBACK):playback}}),
            &module,
        );
        let digest = registry.get("music").unwrap().digest;
        registry.resolve_queued("music", digest, "song", &mut Player::default()).unwrap();
    }
}

#[test]
fn queued_streams_require_the_original_approval_and_exact_host_even_after_switching_sources() {
    check_queued_stream_permissions("1.0.0", false);
    check_queued_stream_permissions("1.2.0", true);
}

fn check_queued_stream_permissions(version: &str, buffered: bool) {
    use honeyamp_plugins::source::{PLAYBACK, Playback, Request, SOURCE};

    let mut stream = json!({
        "url":"https://audio.example.org/song", "title":"Rain", "artist":"Cloud",
        "album":"Sky", "duration_ms":1234, "extension":"mp3"
    });
    if buffered {
        stream["buffered"] = json!(true);
    }
    let module = matching(None, json!({"result":{"stream":stream}}));
    let mut registry = Registry::open(":memory:".as_ref()).unwrap();
    let mut host = Player::default();
    let request = Request::Resolve { id: "t".into() };
    for (id, domain) in [("music", "audio.example.org"), ("other", "example.org")] {
        let manifest = json!({
            "id":id, "provides":{(SOURCE):"1.0.0",(PLAYBACK):version},
            "permissions":[{"network":domain},{"audio_redirect":"example.org"}]
        });
        install(&mut registry, manifest, &module);
        registry.select(SOURCE, Some(id)).unwrap();
        let digest = registry.get(id).unwrap().digest;
        assert_eq!(registry.invoke_source(id, digest, &request, &mut host).is_ok(), id == "music");
        assert_eq!(registry.resolve_queued(id, digest, "t", &mut host).is_ok(), id == "music");
    }
    let digest = registry.get("music").unwrap().digest;
    let raw = json!({"interface":PLAYBACK,"method":"resolve","params":{"id":"t"}});
    assert!(registry.invoke("music", "interface.call", raw, &mut host).is_err());
    registry.select(PLAYBACK, Some("music")).unwrap();
    assert!(registry.invoke_selected(PLAYBACK, "resolve", json!({"id":"t"}), &mut host).is_err());
    let viewer = json!({"id":"viewer","permissions":[{"interface":PLAYBACK}],
        "requires":{(PLAYBACK):{"version":"^1"}}});
    let caller = guest(json!({"interface":PLAYBACK,"method":"resolve","params":{"id":"t"},"state":7}), false);
    install(&mut registry, viewer, &caller);
    assert_eq!(registry.invoke("viewer", "start", json!({}), &mut host).unwrap_err(), "reserved music interface");
    assert!(registry.invoke_source("music", digest, &request, &mut host).is_err());
    let playback = registry.resolve_queued("music", digest, "t", &mut host).unwrap();
    let Playback::Remote { stream } = playback else { panic!("expected a stream") };
    assert_eq!(stream.buffered, buffered);
    let domain = stream.host().unwrap();
    assert!(registry.stream_allowed("music", digest, domain));
    assert!(!registry.stream_allowed("music", [0; 32], domain));
    assert!(registry.resolve_queued("music", [0; 32], "t", &mut host).is_err());
    registry.revoke("music").unwrap();
    assert!(!registry.stream_allowed("music", digest, domain));
    assert!(registry.resolve_queued("music", digest, "t", &mut host).is_err());
}

#[test]
fn live_stream_checks_pin_the_host_and_manifest_but_allow_display_changes() {
    use honeyamp_plugins::{
        registry::Error,
        source::{PLAYBACK, SOURCE},
    };

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path).unwrap();
    let manifest = json!({
        "id":"music", "provides":{(SOURCE):"1.0.0",(PLAYBACK):"1.0.0"},
        "permissions":[{"network":"audio.example.org"}],
        "settings":{"compact":{"label":"Compact","description":"Use a shorter format","kind":{"type":"bool"},"default":false}}
    });
    install(&mut registry, manifest, &matching(None, json!(true)));
    let (digest, session) = approved_session(&registry, "music");
    let check = |domain: &str| {
        Registry::open(&path).unwrap().into_stream_check("music".into(), digest, session, None, domain.into())
    };
    assert!(check("other.example.org")().is_err());
    let mut read = check("audio.example.org");
    read().unwrap();
    registry.set_setting("music", "compact", Some(json!(true))).unwrap();
    read().unwrap();

    // A changed manifest must not inherit the cached permission, even if a
    // damaged database still claims to have the original package digest.
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE packages SET manifest=cast(replace(cast(manifest AS TEXT),?1,?2) AS BLOB)",
        ["audio.example.org", "other.example.org"],
    )
    .unwrap();
    assert!(matches!(read(), Err(Error::Changed)));
}

#[test]
fn reapproval_between_two_reads_does_not_restore_access_to_the_old_stream() {
    use honeyamp_plugins::{
        registry::Error,
        source::{PLAYBACK, SOURCE},
    };

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.db");
    let mut registry = Registry::open(&path).unwrap();
    let manifest = json!({
        "id":"music","provides":{(SOURCE):"1.0.0",(PLAYBACK):"1.0.0"},
        "permissions":[{"network":"audio.example.org"}]
    });
    install(&mut registry, manifest, &matching(None, json!(true)));
    let (digest, session) = approved_session(&registry, "music");
    let check = |epoch| {
        Registry::open(&path).unwrap().into_stream_check(
            "music".into(),
            digest,
            epoch,
            None,
            "audio.example.org".into(),
        )
    };
    let mut read = check(session);
    read().unwrap();
    registry.revoke("music").unwrap();
    registry.approve("music", digest).unwrap();
    assert!(matches!(read(), Err(Error::Disabled)));
    check(registry.session_epoch("music", digest).unwrap())().unwrap();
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
    let session = approved_session(&registry, "provider");
    registry.set_setting("provider", "compact", Some(json!(true))).unwrap();
    assert_eq!(approved_session(&registry, "provider"), session);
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

#[test]
fn shared_modules_still_follow_the_approved_package_between_calls() {
    let cache = honeyamp_plugins::wasm::ModuleCache::default();
    let mut registry = Registry::open(":memory:".as_ref()).unwrap().with_module_cache(&cache);
    let mut host = Player::default();
    let manifest = json!({"id":"catalog"});
    for label in ["first", "replacement"] {
        let module = matching(None, json!({"result":label}));
        install(&mut registry, manifest.clone(), &module);
        for _ in 0..2 {
            assert_eq!(registry.invoke("catalog", "page", json!({}), &mut host).unwrap(), label);
        }
        registry.revoke("catalog").unwrap();
        assert!(registry.invoke("catalog", "page", json!({}), &mut host).is_err());
        registry.uninstall("catalog").unwrap();
    }
}

fn approved_session(registry: &Registry, id: &str) -> ([u8; 32], u64) {
    let plugin = registry.get(id).unwrap();
    (plugin.digest, plugin.session.unwrap())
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
