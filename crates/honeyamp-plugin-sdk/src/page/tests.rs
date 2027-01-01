use super::*;
use crate::source::{Layout, Page, station};

#[test]
fn home_keeps_the_station_and_album_grid_on_older_players() {
    let mix = station("mix", "Daily mix", "start");
    let album = json!({"kind":"album","id":"album:1","title":"Rain","open":true});
    let mut page = Page::default();
    page.section("Radio", Layout::Rows, [mix.clone()]);
    page.section("Releases", Layout::Grid, [album.clone()]);
    let original = page.finish(None);
    let layout = Composition(vec![
        Component::Rows { id: "radio".into(), items: vec![ItemRef::from_item(&mix).unwrap()], style: Style::default() },
        Component::Grid {
            id: "new_albums".into(),
            items: vec![ItemRef::from_item(&album).unwrap()],
            columns: Some(4),
            style: Style { accent: Some([10, 128, 255]), size: Size::Large, motion: Motion::None },
        },
    ]);
    let mut reply = original.clone();
    layout.apply(&json!({"components":true}), &mut reply).unwrap();
    assert_eq!(reply["components"][0]["items"], json!([{"kind":"station","id":"mix"}]));
    let decoded: Composition = serde_json::from_value(reply["components"].clone()).unwrap();
    assert_eq!(decoded, layout);
    let grid = decoded.section(1).unwrap();
    assert_eq!(grid.id(), "new_albums");
    assert_eq!(grid.columns(), Some(4));
    assert_eq!(grid.style().accent, Some([10, 128, 255]));
    for params in [json!({}), json!({"components":"true"}), json!({"components":true,"cursor":"more"})] {
        let mut cached = reply.clone();
        layout.apply(&params, &mut cached).unwrap();
        assert_eq!(cached, original);
    }
    let mut stale = reply;
    stale["items"].as_array_mut().unwrap().reverse();
    assert!(layout.apply(&json!({"components":true}), &mut stale).is_err());
    assert!(stale.get("components").is_none());
    assert_eq!(stale["items"], json!([album, mix]));
}

#[test]
fn partial_artist_profile_keeps_duplicate_tracks_and_host_actions() {
    let mut profile = json!({
        "heading":{"title":"Sky"},
        "subject":{"kind":"artist","id":"artist:7","title":"Sky","actions":["follow"]},
        "sections":[{"title":"Top tracks","layout":"rows","start":0}],
        "items":[
            {"kind":"track","id":"t","title":"Dawn","play":true,"event_context":"first"},
            {"kind":"track","id":"t","title":"Dawn","play":true,"event_context":"second"}
        ]
    });
    let layout: Composition = serde_json::from_value(json!([
        {"type":"heading","id":"artist","style":{"size":"compact"}},
        {"type":"notice","id":"status","state":"partial","text":"Albums unavailable"},
        {"type":"rows","id":"popular","items":[{"kind":"track","id":"t"},{"kind":"track","id":"t"}]}
    ]))
    .unwrap();
    let original = profile.clone();
    let params = json!({"id":"artist:7","components":true,"subject":true});
    layout.apply(&params, &mut profile).unwrap();
    for (field, value) in [
        ("subject", json!({"kind":"album","id":"artist:7","title":"Sky"})),
        ("subject", json!({"kind":"artist","id":"artist:8","title":"Sky"})),
        ("subject", Value::Null),
        ("heading", Value::Null),
    ] {
        let mut invalid = profile.clone();
        invalid[field] = value;
        assert!(layout.apply(&params, &mut invalid).is_err());
        assert!(invalid.get("components").is_none());
    }
    let mut unsupported = profile.clone();
    assert!(layout.apply(&json!({"id":"artist:7","components":true}), &mut unsupported).is_err());
    assert!(unsupported.get("components").is_none());
    assert_eq!(profile["items"], original["items"]);
    assert_eq!(profile["subject"], original["subject"]);
    assert_eq!(layout.heading().unwrap().size, Size::Compact);
    assert_eq!(layout.notice(), Some((State::Partial, "Albums unavailable")));
    assert_eq!(layout.section(0).unwrap().id(), "popular");
    assert_eq!(layout.section(usize::MAX), None);
    let track = (Kind::Track, "t");
    assert!(!layout.valid(false, [(0, false)], [track; 2]));
    assert!(!layout.valid(true, [(0, false)], [track]));
    assert!(!layout.valid(true, [(0, false)], [track; 3]));
    assert!(!layout.valid(true, [(0, false)], [track, (Kind::Album, "t")]));
    assert!(!layout.valid(true, [(0, false)], [track, (Kind::Track, "other")]));
    assert!(!layout.valid(true, [(0, true)], [track; 2]));
    assert!(!layout.valid(true, [(0, false), (1, false)], [track; 2]));
}

#[test]
fn empty_notice_requires_no_items_and_takes_no_section_slot() {
    let mut layout = Composition(vec![Component::Notice {
        id: "empty".into(),
        state: State::Empty,
        text: "No releases yet".into(),
    }]);
    let mut page = json!({"items":[]});
    layout.apply(&json!({"components":true}), &mut page).unwrap();
    assert_eq!(layout.section(0), None);
    assert_eq!(layout.notice(), Some((State::Empty, "No releases yet")));
    assert!(!layout.valid(false, [], [(Kind::Track, "t")]));
    for invalid in [" ", "line\ntwo", "line\u{2028}two", &"x".repeat(257)] {
        layout.0[0] = Component::Notice { id: "msg".into(), state: State::Empty, text: invalid.into() };
        assert!(!layout.valid(false, [], []));
    }
    layout.0[0] = Component::Notice { id: "msg".into(), state: State::Partial, text: "Try again".into() };
    assert!(!layout.valid(false, [], []));
}

#[test]
fn components_cannot_add_controls_or_untyped_values() {
    let item = json!({"kind":"track","id":"one"});
    for invalid in [
        json!({"action":"play"}),
        json!({"shortcut":"p"}),
        json!({"style":{"zoom":2}}),
        json!({"style":{"accent":[0,0,256]}}),
        json!({"style":{"motion":"loop"}}),
        json!({"style":{"size":{"large":null}}}),
        json!({"style":[]}),
        json!({"items":[["track","one"]]}),
        json!({"items":[{"kind":"track","id":"one","play":true}]}),
        json!({"items":[{"kind":"unknown","id":"one"}]}),
        json!({"items":vec![item.clone(); 101]}),
    ] {
        let mut grid = json!({"type":"grid","id":"songs","items":[item]});
        grid.as_object_mut().unwrap().extend(invalid.as_object().unwrap().clone());
        assert!(serde_json::from_value::<Composition>(json!([grid])).is_err());
    }
}

#[test]
fn applying_the_layout_checks_the_source_values_before_serializing() {
    let mut page = json!({
        "sections":[{"title":"Top","layout":"rows","start":0}],
        "items":[{"kind":"artist","id":"a","title":"Sky"}]
    });
    let layout = Composition(vec![Component::Rows {
        id: "top".into(),
        items: vec![ItemRef::from_item(&page["items"][0]).unwrap()],
        style: Style::default(),
    }]);
    let params = json!({"components":true});
    page["sections"][0]["layout"] = json!("unknown");
    assert!(layout.apply(&params, &mut page).is_err());
    page["sections"][0]["layout"] = json!("rows");
    page["items"][0]["kind"] = json!({"artist":null});
    assert!(layout.apply(&params, &mut page).is_err());
    assert!(ItemRef::from_item(&page["items"][0]).is_err());
    page["items"][0]["kind"] = json!("artist");
    page["form"] = json!({});
    assert!(layout.apply(&params, &mut page).is_err());
}

#[test]
fn ids_counts_and_columns_are_bounded_on_both_sides() {
    let grid = |id: &str, columns| Component::Grid {
        id: id.into(),
        items: vec![ItemRef { kind: Kind::Artist, id: "artist".into() }],
        columns: Some(columns),
        style: Style::default(),
    };
    let valid = |layout: Vec<Component>| {
        let len = layout.len();
        Composition(layout).valid(false, (0..len).map(|i| (i, true)), vec![(Kind::Artist, "artist"); len])
    };
    assert!(valid(vec![grid(&"x".repeat(64), 1), grid("more-2", 12)]));
    assert!(!valid(vec![grid("same", 1), grid("same", 1)]));
    for invalid in [grid("", 1), grid("a b", 1), grid(&"x".repeat(65), 1), grid("ok", 0), grid("ok", 13)] {
        assert!(!valid(vec![invalid]));
    }
    assert!(valid((0..12).map(|i| grid(&i.to_string(), 3)).collect()));
    assert!(!valid((0..13).map(|i| grid(&i.to_string(), 3)).collect()));
}

#[test]
fn all_sections_share_the_item_budget() {
    let rows = |id: &str, count| Component::Rows {
        id: id.into(),
        items: vec![ItemRef { kind: Kind::Track, id: "song".into() }; count],
        style: Style::default(),
    };
    for total in [100, 101] {
        let layout = Composition(vec![rows("first", 50), rows("next", total - 50)]);
        let sections = [(0, false), (50, false)];
        assert_eq!(layout.valid(false, sections, vec![(Kind::Track, "song"); total]), total == 100);
        assert_eq!(serde_json::from_value::<Composition>(json!(layout)).is_ok(), total == 100);
    }
}
