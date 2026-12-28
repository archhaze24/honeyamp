//! Service playlists belong to the selected provider. Only a choice in the
//! player's UI can issue an edit. These methods are absent from Request::parse.
use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Item, Kind, MAX_ITEMS, valid_text};

/// Offered per track. Removal belongs to one occurrence on a detail page.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edits {
    #[serde(default)]
    pub add: bool,
    pub remove: Option<Occurrence>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Occurrence {
    pub playlist: String,
    pub title: String,
    pub entry: String,
}

fn valid_id(id: &str) -> bool {
    valid_text(id, 256) && !id.contains("://")
}

impl Occurrence {
    fn valid(&self) -> bool {
        valid_id(&self.playlist) && valid_text(&self.title, 512) && valid_id(&self.entry)
    }
}

pub(super) fn valid_shape(item: &Value) -> bool {
    item.get("playlist_edit").is_none_or(|edits| edits.is_object() && edits.get("remove").is_none_or(Value::is_object))
}

impl Edits {
    pub(super) fn valid(&self, item: &Item, request: &super::Request) -> bool {
        item.kind == Kind::Track
            && matches!(
                request,
                super::Request::Browse { .. } | super::Request::Search { .. } | super::Request::Detail { .. }
            )
            && (self.add || self.remove.is_some())
            && self.remove.as_ref().is_none_or(|row| {
                matches!(request, super::Request::Detail { id, .. } if id == &row.playlist) && row.valid()
            })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
}

#[derive(Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    pub items: Vec<Destination>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Changed,
    NotAllowed,
    Unavailable,
    Uncertain,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Request {
    Choices { cursor: Option<String> },
    Add { playlist: String },
    Remove,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Reply {
    Choices(Choices),
    Edited(Result<(), Failure>),
}

impl Request {
    pub(crate) fn params(&self, item: &Item, locale: Option<&str>) -> Result<(&'static str, Value), String> {
        let denied = "unavailable playlist action";
        let edits = item.playlist_edit.as_deref().filter(|_| item.kind == Kind::Track).ok_or(denied)?;
        let mut params = json!({"selection":item});
        if let Some(locale) = locale {
            params["locale"] = json!(locale);
        }
        let method = match self {
            Self::Choices { cursor } if edits.add => {
                if let Some(cursor) = cursor {
                    if !valid_text(cursor, 1024) {
                        return Err(denied.into());
                    }
                    params["cursor"] = json!(cursor);
                }
                "playlist_choices"
            }
            Self::Add { playlist } if edits.add && valid_id(playlist) => {
                params["op"] = json!("add");
                params["playlist"] = json!(playlist);
                "playlist_edit"
            }
            Self::Remove => {
                let row = edits.remove.as_ref().filter(|row| row.valid()).ok_or(denied)?;
                params["op"] = json!("remove");
                params["playlist"] = json!(row.playlist);
                params["entry"] = json!(row.entry);
                "playlist_edit"
            }
            _ => return Err(denied.into()),
        };
        Ok((method, params))
    }

    pub(crate) fn reply(&self, value: Value) -> Result<Reply, String> {
        let invalid = "invalid playlist reply";
        if let Self::Choices { cursor } = self {
            if value["items"]
                .as_array()
                .is_none_or(|items| items.len() > MAX_ITEMS || items.iter().any(|i| !i.is_object()))
            {
                return Err(invalid.into());
            }
            let choices: Choices = serde_json::from_value(value).map_err(|_| invalid)?;
            let mut ids = BTreeSet::new();
            if choices.items.iter().any(|item| {
                !valid_id(&item.id)
                    || !ids.insert(&item.id)
                    || !valid_text(&item.title, 512)
                    || item.subtitle.as_deref().is_some_and(|s| !valid_text(s, 128))
            }) || choices.next_cursor.as_ref().is_some_and(|s| !valid_text(s, 1024) || Some(s) == cursor.as_ref())
            {
                return Err(invalid.into());
            }
            return Ok(Reply::Choices(choices));
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Report {
            ok: bool,
            error: Option<Failure>,
        }
        if !value.is_object() {
            return Err(invalid.into());
        }
        match serde_json::from_value(value).map_err(|_| invalid)? {
            Report { ok: true, error: None } => Ok(Reply::Edited(Ok(()))),
            Report { ok: false, error: Some(reason) } => Ok(Reply::Edited(Err(reason))),
            _ => Err(invalid.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Reply as PageReply, Request as PageRequest, SOURCE};
    use super::*;

    fn track() -> Value {
        json!({"id":"t","kind":"track","title":"Rain","play":true,
            "event_context":"private","playlist_edit":{"add":true,"remove":{"playlist":"list","title":"Songs","entry":"5:0"}}})
    }

    #[test]
    fn only_a_specific_detail_page_can_offer_removal() {
        let detail = PageRequest::Detail { id: "list".into(), cursor: Some("two".into()) };
        let track = track();
        let other = PageRequest::Detail { id: "other".into(), cursor: None };
        let add = json!({"id":"t","kind":"track","title":"Sun","playlist_edit":{"add":true}});
        for req in [
            other,
            PageRequest::Browse { tab: "songs".into(), cursor: None },
            PageRequest::Search { query: "song".into(), cursor: Some("next".into()) },
        ] {
            assert!(req.reply(json!({"items":[track]})).is_err());
            assert!(req.reply(json!({"items":[add]})).is_ok());
            assert!(req.localized_params(2, None).unwrap().get("playlist_edits").is_none());
            assert_eq!(req.localized_params(3, None).unwrap()["playlist_edits"], true);
        }
        let mut second = track.clone();
        second["playlist_edit"]["remove"]["entry"] = json!("5:1");
        let PageReply::Page(page) = detail.reply(json!({"items":[track,second]})).unwrap() else { panic!() };
        for (i, item) in page.items.iter().enumerate() {
            let (method, params) = Request::Remove.params(item, Some("ru")).unwrap();
            assert_eq!(method, "playlist_edit");
            assert_eq!(params["playlist"], "list");
            assert_eq!(params["entry"], format!("5:{i}"));
            assert_eq!(params["locale"], "ru");
            assert_eq!(params["op"], "remove");
            assert!(params["selection"].get("playlist_edit").is_none());
            assert!(params["selection"].get("event_context").is_none());
            let (method, add) = Request::Add { playlist: "target".into() }.params(item, None).unwrap();
            assert_eq!(method, "playlist_edit");
            assert_eq!(add["playlist"], "target");
            assert!(add.get("entry").is_none());
        }
        for edits in [
            json!({"add":false}),
            json!({"remove":{}}),
            json!({"other":true}),
            json!([true, null]),
            json!({"remove":["list","Songs","5:1"]}),
            json!({"remove":{"playlist":"list","title":"Songs","entry":"https://invalid.test"}}),
        ] {
            let mut item = track.clone();
            item["playlist_edit"] = edits;
            assert!(detail.reply(json!({"items":[item]})).is_err());
        }
        let mut album = add;
        album["kind"] = json!("album");
        assert!(detail.reply(json!({"items":[album]})).is_err());
    }

    #[test]
    fn picker_is_bounded_and_only_confirmation_can_send_an_edit() {
        let mut item: Item = serde_json::from_value(track()).unwrap();
        let request = Request::Choices { cursor: Some("p2".into()) };
        let (method, params) = request.params(&item, None).unwrap();
        assert_eq!(method, "playlist_choices");
        assert_eq!(params["cursor"], "p2");
        assert!(params.get("op").is_none() && params.get("entry").is_none());
        for method in ["playlist_choices", "playlist_edit"] {
            assert!(PageRequest::parse(SOURCE, method, params.clone()).is_err());
        }
        let row = json!({"id":"abc","title":"Mix","subtitle":"2 tracks"});
        for value in [
            json!({"items":[row,row]}),
            json!({"items":[["list","abc",null]]}),
            json!({"items":[row],"next_cursor":"p2"}),
            json!({"items":[],"next_cursor":" "}),
            json!({"items":[{"id":"abc","title":"  "}]}),
            json!({"items":[{"id":"a\nb","title":"mix"}]}),
            json!({"items":[row],"op":"add"}),
            json!({"items":[{"id":"https://example.test","title":"mix"}]}),
        ] {
            assert!(request.reply(value).is_err());
        }
        let items: Vec<_> = (0..=MAX_ITEMS).map(|id| json!({"id":format!("list:{id}"),"title":"One"})).collect();
        assert!(request.reply(json!({"items":items})).is_err());
        assert!(request.reply(json!({"items":&items[..MAX_ITEMS],"next_cursor":"p3"})).is_ok());
        assert!(request.reply(json!({"items":[]})).is_ok());
        item.playlist_edit.as_mut().unwrap().add = false;
        assert!(request.params(&item, None).is_err());
        assert!(Request::Add { playlist: "id".into() }.params(&item, None).is_err());
        item.playlist_edit = None;
        assert!(Request::Remove.params(&item, None).is_err());
    }

    #[test]
    fn never_guess_success_from_an_ambiguous_reply() {
        for value in [
            json!({"ok":false}),
            json!({"ok":true,"error":"changed"}),
            json!({"ok":true,"extra":42}),
            json!({"ok":false,"error":"unknown"}),
            json!([true, null]),
            json!({}),
        ] {
            assert!(Request::Remove.reply(value).is_err());
        }
        assert_eq!(
            Request::Remove.reply(json!({"ok":false,"error":"uncertain"})).unwrap(),
            Reply::Edited(Err(Failure::Uncertain))
        );
        assert_eq!(Request::Remove.reply(json!({"ok":true})).unwrap(), Reply::Edited(Ok(())));
    }
}
