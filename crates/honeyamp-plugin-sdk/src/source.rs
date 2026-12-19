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
}

impl Page {
    /// Add one section. Empty sections have no heading.
    pub fn section(&mut self, title: &str, layout: Layout, items: impl IntoIterator<Item = Value>) {
        let start = self.items.len();
        self.items.extend(items);
        if self.items.len() > start {
            self.sections.push(json!({"title":title,"layout":layout,"start":start}));
        }
    }

    /// The cursor belongs to the provider. Omit it on the last page.
    pub fn finish(self, next_cursor: Option<&str>) -> Value {
        json!({"sections":self.sections,"items":self.items,"next_cursor":next_cursor})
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
