//! Music source pages. The player supplies the controls, focus and key bindings.

pub mod playlist;

use serde::Serialize;
use serde_json::{Value, json};

/// Offer the selected track as a radio seed when the player supports `honeyamp.radio.start`.
pub fn track_radio(params: &Value, descriptor: &mut Value) {
    if params["track_radio"] == true && descriptor["external_service"].is_null() {
        descriptor["track_radio"] = true.into();
    } else if let Some(fields) = descriptor.as_object_mut() {
        fields.remove("track_radio");
    }
}

/// Route explicit selections to a manual playback service after user consent.
pub fn external_service(params: &Value, descriptor: &mut Value, action: &str) {
    if params["external_service"] == true {
        descriptor["external_service"] = action.into();
        if let Some(fields) = descriptor.as_object_mut() {
            fields.remove("track_radio");
        }
    } else if let Some(fields) = descriptor.as_object_mut() {
        fields.remove("external_service");
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Grid,
    Rows,
}

#[derive(Default)]
pub struct Navigation<'a> {
    pub home: Option<&'a str>,
    pub albums: Option<&'a str>,
    pub artists: Option<&'a str>,
    pub playlists: Option<&'a str>,
    pub favorites: Option<&'a str>,
    pub discover: Option<&'a str>,
    pub playlists_detail: Option<&'a str>,
    pub saved_playlists_link: Option<&'a str>,
    pub collection_query: Option<&'a str>,
    pub release_separator: Option<&'a str>,
}

impl Navigation<'_> {
    /// Use a separate saved tracks tab when supported. Older players get the complete collection query.
    pub fn apply_with_tracks(&self, params: &Value, descriptor: &mut Value, tab: &str, other_items_query: &str) {
        self.apply(params, descriptor);
        if params["roles"] == true && params["collection_tracks"] == true && descriptor["collection_query"].is_string()
        {
            descriptor["roles"]["collection_tracks"] = json!(tab);
            descriptor["collection_query"] = json!(other_items_query);
        }
    }

    /// Add supported navigation fields to a music source's describe reply.
    pub fn apply(&self, params: &Value, descriptor: &mut Value) {
        // A plugin can reuse the previous describe reply after a change of player.
        let query = params["collection_query"] == true && descriptor["search"] == true;
        if let Some(fields) = descriptor.as_object_mut() {
            if params["roles"] != true {
                fields.remove("roles");
            } else if (!query || params["collection_tracks"] != true)
                && let Some(roles) = fields.get_mut("roles").and_then(Value::as_object_mut)
            {
                roles.remove("collection_tracks");
            }
            if params["roles"] != true || params["links"] != true || self.playlists.is_none() {
                fields.remove("playlists_detail");
                fields.remove("saved_playlists_link");
            }
            if !query {
                fields.remove("collection_query");
            }
            if params["release_separator"] != true {
                fields.remove("release_separator");
            }
        }
        if params["roles"] == true {
            for (role, id) in [
                ("home", self.home),
                ("albums", self.albums),
                ("artists", self.artists),
                ("playlists", self.playlists),
                ("favorites", self.favorites),
                ("discover", self.discover),
            ] {
                if let Some(id) = id {
                    descriptor["roles"][role] = json!(id);
                }
            }
            if self.playlists.is_some() && params["links"] == true {
                if let Some(id) = self.playlists_detail {
                    descriptor["playlists_detail"] = json!(id);
                }
                if let Some(id) = self.saved_playlists_link {
                    descriptor["saved_playlists_link"] = json!(id);
                }
            }
        }
        if query && let Some(q) = self.collection_query {
            descriptor["collection_query"] = json!(q);
        }
        if params["release_separator"] == true
            && let Some(separator) = self.release_separator
        {
            descriptor["release_separator"] = json!(separator);
        }
    }
}

#[derive(Default)]
pub struct Page {
    items: Vec<Value>,
    sections: Vec<Value>,
    links: Vec<Value>,
    heading: Option<Value>,
    subject: Option<Value>,
    action_labels: serde_json::Map<String, Value>,
    liked_collection: bool,
    track_columns: bool,
    categories: Vec<Value>,
    selected_category: Option<String>,
}

impl Page {
    /// Build a list without sections. Keep repeated items in playback order.
    pub fn rows(items: impl IntoIterator<Item = Value>) -> Self {
        Self { items: items.into_iter().collect(), ..Self::default() }
    }

    /// Suggest compact columns on the first page of a standalone track list.
    /// Pass the browse, detail or search method parameters. Older hosts get ordinary rows.
    pub fn track_columns(&mut self, params: &Value) {
        self.track_columns = params["track_columns"] == true;
    }

    /// Build an unsectioned playlist grid. Pass the saved playlists link on the first page.
    pub fn playlist_grid(
        items: impl IntoIterator<Item = Value>,
        saved: Option<(&str, &str)>,
        next_cursor: Option<&str>,
    ) -> Value {
        let mut page = Self::rows(items);
        if let Some((id, title)) = saved {
            page.link(id, title);
        }
        let mut reply = page.finish(next_cursor);
        reply["layout"] = json!("grid");
        reply
    }

    /// Mark a browse or detail page of favorites when the host sends `liked_collection`.
    pub fn liked_collection(&mut self) {
        self.liked_collection = true;
    }

    /// Localize a declared action when the host sends `action_labels`.
    pub fn action_label(&mut self, id: &str, label: &str) {
        self.action_labels.insert(id.into(), label.into());
    }

    /// The non-playable detail item whose actions belong in this page's heading.
    pub fn subject(&mut self, item: Value) {
        self.subject = Some(item);
    }

    /// Add a page title and optional thumbnail when the host sends `links`.
    pub fn heading(&mut self, title: &str, subtitle: Option<&str>, artwork: Option<&str>) {
        self.heading = Some(json!({"title":title,"subtitle":subtitle,"artwork":artwork}));
    }

    /// Add a detail shortcut above the content when the host sends `links`.
    pub fn link(&mut self, id: &str, title: &str) {
        self.links.push(json!({"id":id,"title":title}));
    }

    /// The selected prefix must match one of the (prefix, title) pairs.
    pub fn categories(&mut self, selected: &str, choices: &[(&str, &str)]) {
        self.selected_category = Some(selected.into());
        self.categories = choices.iter().map(|(prefix, title)| json!({"prefix":prefix,"title":title})).collect();
    }

    /// Add one section. Empty sections have no heading.
    pub fn section(&mut self, title: &str, layout: Layout, items: impl IntoIterator<Item = Value>) {
        self.add_section(title, layout, items, false);
    }

    /// Add a section of favorites when the host sends `liked_sections`.
    pub fn liked_section(&mut self, title: &str, layout: Layout, items: impl IntoIterator<Item = Value>) {
        self.add_section(title, layout, items, true);
    }

    fn add_section(&mut self, title: &str, layout: Layout, items: impl IntoIterator<Item = Value>, liked: bool) {
        let start = self.items.len();
        self.items.extend(items);
        if self.items.len() > start {
            let mut section = json!({"title":title,"layout":layout,"start":start});
            if liked {
                section["liked_collection"] = json!(true);
            }
            self.sections.push(section);
        }
    }

    /// The cursor belongs to the provider. Omit it on the last page.
    pub fn finish(self, next_cursor: Option<&str>) -> Value {
        let mut page = json!({"sections":self.sections,"items":self.items,"next_cursor":next_cursor});
        if self.liked_collection {
            page["liked_collection"] = json!(true);
        }
        if self.track_columns {
            page["track_columns"] = json!(true);
        }
        if let Some(heading) = self.heading {
            page["heading"] = heading;
        }
        if let Some(subject) = self.subject {
            page["subject"] = subject;
        }
        if !self.action_labels.is_empty() {
            page["action_labels"] = Value::Object(self.action_labels);
        }
        if !self.links.is_empty() {
            page["links"] = Value::Array(self.links);
        }
        if let Some(selected) = self.selected_category {
            page["categories"] = Value::Array(self.categories);
            page["selected_category"] = Value::String(selected);
        }
        page
    }
}

/// A station starts only when the listener plays it.
pub fn station(id: &str, title: &str, cursor: &str) -> Value {
    json!({"kind":"station","id":id,"title":title,"radio_cursor":cursor,"play":true})
}

/// A page of single-line text fields. Use account sign-in for credentials.
pub fn form(id: &str, title: &str, fields: &[(&str, &str)], submit: &str) -> Value {
    let fields: Vec<_> = fields.iter().map(|(id, label)| json!({"id":id,"label":label})).collect();
    json!({"items":[],"form":{"id":id,"title":title,"fields":fields,"submit":submit}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_playback_flags_follow_each_describe_request() {
        let local = json!({"track_radio":true});
        let external = json!({"track_radio":true,"external_service":true});
        let mut reply = json!({"name":"Shelf"});
        track_radio(&local, &mut reply);
        assert_eq!(reply["track_radio"], true);
        track_radio(&json!({}), &mut reply);
        assert_eq!(reply, json!({"name":"Shelf"}));

        track_radio(&local, &mut reply);
        external_service(&external, &mut reply, "send");
        assert_eq!(reply, json!({"name":"Shelf","external_service":"send"}));
        track_radio(&external, &mut reply);
        assert!(reply.get("track_radio").is_none());
        external_service(&local, &mut reply, "send");
        track_radio(&local, &mut reply);
        assert_eq!(reply, json!({"name":"Shelf","track_radio":true}));
    }

    #[test]
    fn track_radio_requires_host_support_and_local_playback() {
        let support = json!({"track_radio":true});
        let mut reply = json!({});
        track_radio(&json!({}), &mut reply);
        assert_eq!(reply, json!({}));
        track_radio(&support, &mut reply);
        assert_eq!(reply, support);
        let mut device = json!({"external_service":"desk"});
        track_radio(&support, &mut device);
        assert_eq!(device, json!({"external_service":"desk"}));
    }

    #[test]
    fn track_columns_keep_the_list_intact_and_require_host_support() {
        let track = json!({"kind":"track","id":"one","title":"One"});
        let items = [track.clone(), json!({"kind":"track","id":"two","title":"Two"}), track];
        let mut expected = json!({"items":items,"sections":[],"next_cursor":"next"});
        assert_eq!(Page::rows(items.clone()).finish(Some("next")), expected);
        for params in [json!({}), json!({"track_columns":false}), json!({"track_columns":"true"})] {
            let mut page = Page::rows(items.clone());
            page.track_columns(&params);
            assert_eq!(page.finish(Some("next")), expected);
        }
        let mut page = Page::rows(items);
        page.track_columns(&json!({"track_columns":true}));
        expected["track_columns"] = json!(true);
        assert_eq!(page.finish(Some("next")), expected);
    }

    #[test]
    fn playlist_grid_keeps_the_saved_link_outside_the_items() {
        let playlist = json!({"id":"one","kind":"playlist","title":"One","open":true});
        let page = Page::playlist_grid([playlist.clone()], Some(("stars", "Saved")), Some("next"));
        assert_eq!(page["items"], json!([playlist]));
        assert_eq!(page["layout"], "grid");
        assert_eq!(page["sections"], json!([]));
        assert_eq!(page["links"][0]["id"], "stars");
        assert_eq!(page["next_cursor"], "next");
    }

    #[test]
    fn navigation_respects_host_flags() {
        let nav =
            super::Navigation { favorites: Some("starred"), collection_query: Some("saved"), ..Default::default() };
        let mut d = json!({"search":true});
        nav.apply(&json!({}), &mut d);
        assert_eq!(d, json!({"search":true}));
        nav.apply_with_tracks(&json!({"roles":true,"collection_query":true}), &mut d, "starred", "other");
        assert_eq!(d, json!({"search":true,"roles":{"favorites":"starred"},"collection_query":"saved"}));
        nav.apply_with_tracks(
            &json!({"roles":true,"collection_query":true,"collection_tracks":true}),
            &mut d,
            "starred",
            "other",
        );
        assert_eq!(d["roles"]["collection_tracks"], "starred");
        assert_eq!(d["collection_query"], "other");
        let mut disabled = d.clone();
        disabled["search"] = json!(false);
        nav.apply_with_tracks(
            &json!({"roles":true,"collection_query":true,"collection_tracks":true}),
            &mut disabled,
            "starred",
            "other",
        );
        assert_eq!(disabled, json!({"search":false,"roles":{"favorites":"starred"}}));
        nav.apply_with_tracks(&json!({"roles":true,"collection_query":true}), &mut d, "starred", "other");
        assert_eq!(d, json!({"search":true,"roles":{"favorites":"starred"},"collection_query":"saved"}));
        nav.apply(&json!({}), &mut d);
        assert_eq!(d, json!({"search":true}));
    }

    #[test]
    fn navigation_never_occupies_a_result_slot() {
        let mut search = Page::default();
        search.categories("track:", &[("track:", "Tracks"), ("album:", "Albums")]);
        let output = search.finish(None);
        assert_eq!(output["selected_category"], "track:");
        assert_eq!(output["categories"][1]["prefix"], "album:");
        assert_eq!(output["items"], json!([]));
        assert!(output.get("links").is_none());
        assert!(output.get("liked_collection").is_none());
        let mut detail = Page::default();
        detail.liked_collection();
        detail.heading("Sky", None, None);
        detail.link("all", "All tracks");
        let output = detail.finish(None);
        assert_eq!(output["links"][0]["id"], "all");
        assert_eq!(output["heading"]["title"], "Sky");
        assert_eq!(output["liked_collection"], true);
        assert!(output.get("categories").is_none());
    }

    #[test]
    fn liked_section_marks_only_nonempty_favorites() {
        let mut page = Page::default();
        page.section("Mixes", Layout::Rows, [station("wave", "Mix", "start")]);
        page.liked_section("Empty", Layout::Grid, []);
        page.liked_section("Albums", Layout::Grid, [json!({"id":"a","kind":"album","title":"A","liked":true})]);
        let result = page.finish(None);
        assert!(result.get("liked_collection").is_none());
        assert!(result["sections"][0].get("liked_collection").is_none());
        assert_eq!(result["sections"][1], json!({"title":"Albums","layout":"grid","start":1,"liked_collection":true}));
        assert_eq!(result["items"][1]["liked"], true);
    }

    #[test]
    fn sections_preserve_occurrences_and_skip_empty_groups() {
        let mut page = Page::default();
        let radio = station("wave", "Mix", "start");
        page.section("Mixes", Layout::Grid, [radio.clone(), radio]);
        page.section("Nothing", Layout::Grid, []);
        page.section("Tracks", Layout::Rows, [json!({"kind":"track","id":"a","title":"A"})]);
        let result = page.finish(None);
        assert_eq!(
            result["sections"],
            json!([{"title":"Mixes","layout":"grid","start":0},{"title":"Tracks","layout":"rows","start":2}])
        );
    }
}
