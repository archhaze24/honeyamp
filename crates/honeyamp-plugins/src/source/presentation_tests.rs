use super::*;
use honeyamp_plugin_sdk::page::{Motion, Size, Style};
use search_actions::Action;

fn home() -> Request {
    Request::Browse { tab: "home".into(), cursor: None }
}

fn artist() -> Request {
    Request::Detail { id: "artist".into(), cursor: None }
}

fn releases() -> Value {
    json!({
        "items":[{"kind":"album","id":"a","title":"A","open":true}],
        "heading":{"title":"First release"},
        "sections":[{"title":"Albums","layout":"grid","start":0}],
        "components":[
            {"type":"heading","id":"hero","style":{"motion":"none"}},
            {"type":"grid","id":"albums","columns":4,"style":{"accent":[11,22,33],"size":"large"},
             "items":[{"kind":"album","id":"a"}]}
        ]
    })
}

#[test]
fn presentation_is_opt_in_for_each_request() {
    for req in [home(), artist()] {
        assert_eq!(req.localized_params(3, None).unwrap()["components"], true);
        assert!(req.localized_params(2, None).unwrap().get("components").is_none());
        assert!(req.localized_params(3, None).unwrap().get("search_actions").is_none());
    }
    for req in [
        Request::Search { query: "x".into(), cursor: None },
        Request::Describe,
        Request::Browse { tab: "home".into(), cursor: Some("two".into()) },
        Request::Detail { id: "artist".into(), cursor: Some("two".into()) },
    ] {
        assert!(req.localized_params(3, None).unwrap().get("components").is_none());
    }
    assert_eq!(Request::Describe.localized_params(3, None).unwrap()["search_actions"], true);
    assert!(Request::Describe.localized_params(2, None).unwrap().get("search_actions").is_none());
    let legacy = home().reply(json!({"items":[]})).unwrap().into_value();
    assert!(legacy.get("components").is_none());
}

#[test]
fn grid_styles_cannot_change_focus_order_or_add_items() {
    let Reply::Page(page) = home().reply(releases()).unwrap() else { panic!() };
    let layout = page.components.unwrap();
    assert_eq!(layout.heading().unwrap().motion, Motion::None);
    let grid = layout.section(0).unwrap();
    assert_eq!(grid.columns(), Some(4));
    assert_eq!(grid.style(), Style { accent: Some([11, 22, 33]), size: Size::Large, motion: Motion::Fade });
    for path in ["/items/0/id", "/components/1/items/0/id", "/components/1/items/0/kind", "/sections/0/layout"] {
        let mut bad = releases();
        *bad.pointer_mut(path).unwrap() = json!(if path.contains("layout") { "rows" } else { "track" });
        assert!(home().reply(bad).is_err());
    }
    let mut invalid = releases();
    invalid["components"][1]["items"][0]["play"] = true.into();
    assert!(home().reply(invalid).is_err());
}

#[test]
fn a_detail_composition_needs_the_requested_artist_as_its_subject() {
    let mut reply = releases();
    assert!(artist().reply(reply.clone()).is_err());
    reply["subject"] = json!({"id":"artist","kind":"artist","title":"An artist"});
    assert!(artist().reply(reply.clone()).is_ok());
    reply["subject"]["kind"] = "album".into();
    assert!(artist().reply(reply).is_err());
    let empty =
        json!({"items":[],"components":[{"type":"notice","state":"empty","id":"no-results","text":"No releases"}]});
    assert!(home().reply(empty.clone()).is_ok());
    let mut form = empty.clone();
    form["form"] = json!({"id":"find","fields":[{"id":"q","label":"Title"}],"submit":"Go","title":"Find"});
    assert!(home().reply(form).is_err());
    for req in [
        Request::Search { query: "x".into(), cursor: None },
        Request::Browse { tab: "home".into(), cursor: Some("two".into()) },
        Request::Submit { id: "find".into(), fields: [("q".into(), "song".into())].into(), cursor: None },
    ] {
        assert!(req.reply(empty.clone()).is_err());
    }
}

#[test]
fn removing_an_item_action_restores_just_its_own_search_shortcut() {
    let rules = json!([
        {"kind":"track","secondary":{"item":"wave"}},
        {"kind":"album","primary":"open","secondary":{"item":"pin"}},
        {"kind":"artist","primary":"open","secondary":"play"}
    ]);
    let mut reply =
        json!({"name":"Service","search":true,"tabs":[{"title":"Home","id":"start"}],"search_actions":rules});
    let Reply::Descriptor(mut descriptor) = Request::Describe.reply(reply.clone()).unwrap() else { panic!() };
    descriptor.retain_item_actions(|id| id == "wave");
    let actions = &descriptor.search_actions;
    assert_eq!(actions.get(Kind::Track).unwrap().secondary, Some(Action::Item("wave".into())));
    assert_eq!(actions.get(Kind::Album).unwrap().primary, Some(Action::Open));
    assert_eq!(actions.get(Kind::Album).unwrap().secondary, None);
    assert_eq!(actions.get(Kind::Artist).unwrap().secondary, Some(Action::Play));
    descriptor.retain_item_actions(|_| false);
    assert!(descriptor.search_actions.get(Kind::Track).is_none());
    reply["search"] = false.into();
    assert!(Request::Describe.reply(reply).is_err());
}
