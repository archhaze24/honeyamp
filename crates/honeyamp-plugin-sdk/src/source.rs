//! Music source pages. The player supplies the controls, focus and key bindings.

use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Grid,
    Rows,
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
    categories: Vec<Value>,
    selected_category: Option<String>,
}

impl Page {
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
