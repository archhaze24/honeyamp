//! Optional actions for this service's results in both search popups.
//! Return them in `describe`. The player checks each result's capabilities
//! and permissions and keeps the listener's bindings.
//!
//! ```
//! use honeyamp_plugin_sdk::search_actions::{Action, Kind, Overrides, Rule};
//! # let params = serde_json::json!({"search_actions":true});
//! # let mut descriptor = serde_json::json!({"search":true});
//! let actions = Overrides(vec![Rule {
//!     kind: Kind::Artist,
//!     primary: Some(Action::Open),
//!     secondary: Some(Action::Play),
//! }]);
//! actions.apply(&params, &mut descriptor)?;
//! # Ok::<(), &'static str>(())
//! ```

pub use crate::page::Kind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const INVALID: &str = "invalid source search actions";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Open the result in the main window.
    Open,
    /// Start playback with the current service.
    Play,
    /// Run this service's declared item action on the selected result.
    Item(String),
}

/// Set one slot or give both slots distinct actions. An omitted slot keeps its default.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<Action>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<Action>,
}

/// Supply at most one rule per kind. Rules apply to saved and catalog results.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct Overrides(pub Vec<Rule>);

impl TryFrom<Value> for Overrides {
    type Error = &'static str;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        let rules = value.as_array().ok_or(INVALID)?;
        // Serde also accepts positional structs and objects for unit variants.
        if rules.len() > 6
            || rules.iter().any(|rule| {
                !rule["kind"].is_string()
                    || ["primary", "secondary"].iter().any(|slot| {
                        rule.get(slot).is_some_and(|action| !action.is_string() && !action["item"].is_string())
                    })
            })
        {
            return Err(INVALID);
        }
        let actions = Self(Vec::deserialize(value).map_err(|_| INVALID)?);
        actions.validate()?;
        Ok(actions)
    }
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, kind: Kind) -> Option<&Rule> {
        self.0.iter().find(|rule| rule.kind == kind)
    }

    fn validate(&self) -> Result<(), &'static str> {
        for (index, rule) in self.0.iter().enumerate() {
            if rule.primary == rule.secondary || self.0[..index].iter().any(|previous| previous.kind == rule.kind) {
                return Err(INVALID);
            }
            for action in rule.primary.iter().chain(&rule.secondary) {
                if let Action::Item(id) = action
                    && !valid_id(id)
                {
                    return Err(INVALID);
                }
            }
        }
        Ok(())
    }

    /// Add the rules to a search service's `describe` reply when the player sends
    /// `search_actions: true`. Otherwise remove any cached rules.
    pub fn apply(&self, params: &Value, descriptor: &mut Value) -> Result<(), &'static str> {
        let supported = params["search_actions"] == true && descriptor["search"] == true;
        let fields = descriptor.as_object_mut().ok_or(INVALID)?;
        fields.remove("search_actions");
        if supported && !self.is_empty() {
            self.validate()?;
            fields.insert("search_actions".into(), json!(self));
        }
        Ok(())
    }
}

// Match manifest action IDs. The host checks ownership and the item's action filter.
fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id.split('.').all(|segment| {
            segment.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && segment.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}

#[cfg(test)]
mod tests;
