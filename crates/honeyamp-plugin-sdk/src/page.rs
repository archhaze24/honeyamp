//! Optional components for a service home or artist profile.
//!
//! Build the usual [source page](crate::source::Page) first. Its items own all
//! playback, artwork and action data. Components refer to those occurrences in
//! order. The player handles focus, shortcuts, zoom, contrast and Reduce Motion.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const MAX_SECTIONS: usize = 12;
const MAX_ITEMS: usize = 100;
const INVALID: &str = "invalid source page components";

/// The item kinds in a music source reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Album,
    Artist,
    Track,
    Playlist,
    Collection,
    Station,
}

/// Each reference consumes one source item. Repeat the reference for each
/// occurrence of the same track, including any unavailable copies.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemRef {
    pub kind: Kind,
    pub id: String,
}

impl ItemRef {
    /// Copy the identity of a source item without copying permissions or metadata.
    pub fn from_item(item: &Value) -> Result<Self, &'static str> {
        let (kind, id) = identity(item)?;
        Ok(Self { kind, id: id.into() })
    }
}

fn identity(item: &Value) -> Result<(Kind, &str), &'static str> {
    if !item["kind"].is_string() {
        return Err(INVALID);
    }
    let kind = Kind::deserialize(&item["kind"]).map_err(|_| INVALID)?;
    let id = item["id"].as_str().filter(|id| valid_line(id)).ok_or(INVALID)?;
    Ok((kind, id))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    Compact,
    #[default]
    Regular,
    Large,
}

/// The player can suppress the entrance animation at any time.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    None,
    #[default]
    Fade,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    /// An RGB accent. Omit it to follow the player's theme.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<[u8; 3]>,
    pub size: Size,
    pub motion: Motion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// The service returned no items.
    Empty,
    /// Some sections could not load. The available items still work.
    Partial,
}

/// Use stable IDs across refreshes and translations. Each ID must be unique
/// on the page and contain 1 to 64 ASCII letters, digits, underscores or hyphens.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Component {
    /// Style the source heading and keep its existing subject and controls.
    Heading {
        id: String,
        #[serde(default)]
        style: Style,
    },
    /// A single line of plain text, up to 256 characters. Notices take no focus.
    Notice { id: String, state: State, text: String },
    Rows {
        id: String,
        items: Vec<ItemRef>,
        #[serde(default)]
        style: Style,
    },
    Grid {
        id: String,
        items: Vec<ItemRef>,
        /// Preferred column count, 1 to 12. The player adapts it to the window.
        #[serde(skip_serializing_if = "Option::is_none")]
        columns: Option<usize>,
        #[serde(default)]
        style: Style,
    },
}

impl Component {
    pub fn id(&self) -> &str {
        match self {
            Self::Heading { id, .. } | Self::Notice { id, .. } | Self::Rows { id, .. } | Self::Grid { id, .. } => id,
        }
    }

    pub fn style(&self) -> Style {
        match self {
            Self::Heading { style, .. } | Self::Rows { style, .. } | Self::Grid { style, .. } => *style,
            Self::Notice { .. } => Style::default(),
        }
    }

    pub fn columns(&self) -> Option<usize> {
        match self {
            Self::Grid { columns, .. } => *columns,
            _ => None,
        }
    }
}

/// An optional heading, an optional notice and one component per source section.
/// Match each section's layout and item order. The page can contain up to 12
/// sections and 100 items in total. For an empty page, include an empty notice
/// and omit all sections.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct Composition(pub Vec<Component>);

impl TryFrom<Value> for Composition {
    type Error = &'static str;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        // Serde also accepts positional arrays for structs and objects for unit
        // variants. Require named fields and bound the lists before decoding them.
        let components = value.as_array().ok_or(INVALID)?;
        let mut remaining = MAX_ITEMS;
        if !(1..=MAX_SECTIONS + 2).contains(&components.len()) {
            return Err(INVALID);
        }
        for component in components {
            if !component["type"].is_string()
                || component.get("state").is_some_and(|s| !s.is_string())
                || component.get("style").is_some_and(|style| {
                    !style.is_object()
                        || style.get("size").is_some_and(|s| !s.is_string())
                        || style.get("motion").is_some_and(|s| !s.is_string())
                })
            {
                return Err(INVALID);
            }
            if let Some(items) = component.get("items") {
                let items = items.as_array().ok_or(INVALID)?;
                remaining = remaining.checked_sub(items.len()).ok_or(INVALID)?;
                if items.iter().any(|item| !item["kind"].is_string()) {
                    return Err(INVALID);
                }
            }
        }
        Vec::deserialize(value).map(Self).map_err(|_| INVALID)
    }
}

impl Composition {
    pub fn heading(&self) -> Option<Style> {
        match self.0.first()? {
            Component::Heading { style, .. } => Some(*style),
            _ => None,
        }
    }

    pub fn notice(&self) -> Option<(State, &str)> {
        match self.0.get(usize::from(self.heading().is_some()))? {
            Component::Notice { state, text, .. } => Some((*state, text)),
            _ => None,
        }
    }

    /// Look up the component for a zero-based source section before the player
    /// inserts its own listening history or appends a continuation.
    pub fn section(&self, index: usize) -> Option<&Component> {
        let offset = usize::from(self.heading().is_some()) + usize::from(self.notice().is_some());
        self.0.get(index.checked_add(offset)?)
    }

    /// Check against the original source sections as `(start, is_grid)` pairs
    /// and items as `(kind, id)` pairs. The host still checks the request,
    /// subject, permissions and every item before presenting the page.
    pub fn valid<'a>(
        &self,
        has_heading: bool,
        sections: impl IntoIterator<Item = (usize, bool)>,
        items: impl IntoIterator<Item = (Kind, &'a str)>,
    ) -> bool {
        let mut sections = sections.into_iter();
        let mut items = items.into_iter().peekable();
        let empty = items.peek().is_none();
        let mut ids = BTreeSet::new();
        let mut start = 0;
        let mut count = 0;
        for (index, component) in self.0.iter().enumerate() {
            let id = component.id();
            if !(1..=64).contains(&id.len())
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || !ids.insert(id)
            {
                return false;
            }
            match component {
                Component::Heading { .. } => {
                    if index != 0 || !has_heading {
                        return false;
                    }
                }
                Component::Notice { state, text, .. } => {
                    if index != usize::from(self.heading().is_some())
                        || empty != (*state == State::Empty)
                        || !valid_line(text)
                    {
                        return false;
                    }
                }
                Component::Rows { items: refs, .. } | Component::Grid { items: refs, .. } => {
                    count += 1;
                    let grid = matches!(component, Component::Grid { .. });
                    if count > MAX_SECTIONS
                        || refs.is_empty()
                        || refs.len() > MAX_ITEMS - start
                        || component.columns().is_some_and(|n| !(1..=12).contains(&n))
                        || sections.next() != Some((start, grid))
                        || refs.iter().any(|r| !valid_line(&r.id) || items.next() != Some((r.kind, r.id.as_str())))
                    {
                        return false;
                    }
                    start += refs.len();
                }
            }
        }
        (!empty || self.notice().is_some()) && sections.next().is_none() && items.next().is_none()
    }

    /// Call after [finishing the source page](crate::source::Page::finish).
    /// Older players and continuations keep the ordinary page.
    pub fn apply(&self, params: &Value, reply: &mut Value) -> Result<(), &'static str> {
        let page = reply.as_object_mut().ok_or(INVALID)?;
        page.remove("components");
        if params["components"] != true || params.get("cursor").is_some() {
            return Ok(());
        }
        // Only artist detail pages can carry components. A browse request has no id.
        if let Some(id) = params.get("id") {
            let subject = page.get("subject").ok_or(INVALID)?;
            if params["subject"] != true
                || identity(subject)? != (Kind::Artist, id.as_str().ok_or(INVALID)?)
                || !page.get("heading").is_some_and(Value::is_object)
                || subject["play"] == true
            {
                return Err(INVALID);
            }
        }
        let items = page.get("items").and_then(Value::as_array).ok_or(INVALID)?;
        if items.len() > MAX_ITEMS || page.contains_key("form") {
            return Err(INVALID);
        }
        let items = items.iter().map(identity).collect::<Result<Vec<_>, _>>()?;
        let sections = match page.get("sections") {
            Some(value) => value.as_array().ok_or(INVALID)?.as_slice(),
            None => &[],
        };
        if sections.len() > MAX_SECTIONS {
            return Err(INVALID);
        }
        let mut ranges = Vec::with_capacity(sections.len());
        for section in sections {
            let start = section["start"].as_u64().and_then(|n| usize::try_from(n).ok()).ok_or(INVALID)?;
            let grid = match section["layout"].as_str() {
                Some("grid") => true,
                Some("rows") => false,
                _ => return Err(INVALID),
            };
            ranges.push((start, grid));
        }
        if !self.valid(page.get("heading").is_some_and(Value::is_object), ranges, items) {
            return Err(INVALID);
        }
        page.insert("components".into(), json!(self));
        Ok(())
    }
}

fn valid_line(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= 256
        && !value.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

#[cfg(test)]
mod tests;
