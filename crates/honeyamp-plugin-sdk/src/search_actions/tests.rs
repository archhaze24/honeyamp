use super::*;

#[test]
fn each_kind_can_keep_either_default() {
    let actions = Overrides(vec![
        Rule { kind: Kind::Artist, primary: Some(Action::Open), secondary: Some(Action::Play) },
        Rule { kind: Kind::Album, primary: Some(Action::Open), secondary: None },
        Rule { kind: Kind::Track, primary: None, secondary: Some(Action::Item("radio.play-track".into())) },
    ]);
    let mut descriptor = json!({"search":true,"collection_query":"saved"});
    actions.apply(&json!({"search_actions":true}), &mut descriptor).unwrap();
    assert_eq!(
        descriptor,
        json!({"search":true,"collection_query":"saved","search_actions":[
            {"kind":"artist","primary":"open","secondary":"play"},
            {"kind":"album","primary":"open"},
            {"kind":"track","secondary":{"item":"radio.play-track"}}
        ]})
    );
    let decoded: Overrides = serde_json::from_value(descriptor["search_actions"].clone()).unwrap();
    assert_eq!(decoded, actions);
    assert_eq!(decoded.get(Kind::Track).unwrap().primary, None);
    assert_eq!(decoded.get(Kind::Album).unwrap().secondary, None);
    assert_eq!(decoded.get(Kind::Playlist), None);
}

#[test]
fn cached_rules_require_both_search_and_host_support() {
    let actions = Overrides(vec![Rule { kind: Kind::Artist, primary: Some(Action::Open), secondary: None }]);
    let supported = json!({"search_actions":true});
    for params in [json!({}), json!({"search_actions":false}), json!({"search_actions":"true"})] {
        let mut descriptor = json!({"search":true,"search_actions":actions});
        actions.apply(&params, &mut descriptor).unwrap();
        assert_eq!(descriptor, json!({"search":true}));
    }
    let mut disabled = json!({"search":false,"search_actions":actions});
    actions.apply(&supported, &mut disabled).unwrap();
    assert_eq!(disabled, json!({"search":false}));
    let mut descriptor = json!({"search":true,"search_actions":actions});
    Overrides::default().apply(&supported, &mut descriptor).unwrap();
    assert_eq!(descriptor, json!({"search":true}));
}

#[test]
fn malformed_overrides_cannot_supply_commands_keys_or_another_target() {
    for value in [
        json!({"kind":"artist","primary":"open"}),
        json!([["artist", "open", "play"]]),
        json!([{"kind":{"artist":null},"primary":"open"}]),
        json!([{"kind":"artist","primary":{"open":null}}]),
        json!([{"kind":"artist","primary":"open","secondary":null}]),
        json!([{"kind":"artist","primary":"open","key":"Enter"}]),
        json!([{"kind":"artist","primary":"open","id":"other"}]),
        json!([{"kind":"artist","primary":"queue-clear"}]),
        json!([{"kind":"track","secondary":{"item":"radio","source":"other"}}]),
        json!([{"kind":"track","secondary":{"item":":quit"}}]),
        json!([{"kind":"track","secondary":{"item":"play now"}}]),
        json!([{"kind":"track","secondary":{"item":"a".repeat(97)}}]),
        json!([{"kind":"artist"}]),
        json!([{"kind":"artist","primary":"play","secondary":"play"}]),
        json!([{"kind":"artist","primary":"open"},{"kind":"artist","secondary":"play"}]),
    ] {
        assert!(serde_json::from_value::<Overrides>(value.clone()).is_err(), "{value}");
    }
}

#[test]
fn invalid_rules_clear_a_cached_choice() {
    let mut descriptor = json!({"search":true,"search_actions":[{"kind":"artist","primary":"open"}]});
    let actions = Overrides(vec![Rule { kind: Kind::Track, primary: Some(Action::Item("".into())), secondary: None }]);
    assert!(actions.apply(&json!({"search_actions":true}), &mut descriptor).is_err());
    assert_eq!(descriptor, json!({"search":true}));
}
