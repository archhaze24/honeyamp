use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// User-visible preferences stored in plaintext. Never use these for secrets.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub label: String,
    pub description: String,
    pub default: Value,
    pub kind: SettingKind,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum SettingKind {
    Bool,
    Integer {
        min: i64,
        max: i64,
    },
    String {
        max_length: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picker: Option<PathPicker>,
    },
    Choice {
        options: Vec<String>,
    },
}

/// A shortcut for entering text. Picking a path grants no filesystem access.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PathPicker {
    File,
    Directory,
}

fn single_line(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit && !text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

pub(crate) fn valid_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && single_line(text, limit)
}

impl Setting {
    pub(crate) fn valid(&self) -> bool {
        valid_text(&self.label, 128)
            && valid_text(&self.description, 512)
            && self.accepts(&self.default)
            && match &self.kind {
                SettingKind::String { max_length, .. } => (1..=256).contains(max_length),
                SettingKind::Choice { options } => {
                    (2..=64).contains(&options.len())
                        && options.iter().all(|s| valid_text(s, 128))
                        && options.iter().collect::<BTreeSet<_>>().len() == options.len()
                }
                SettingKind::Bool | SettingKind::Integer { .. } => true,
            }
    }

    pub fn accepts(&self, value: &Value) -> bool {
        match &self.kind {
            SettingKind::Bool => value.is_boolean(),
            SettingKind::Integer { min, max } => value.as_i64().is_some_and(|n| (*min..=*max).contains(&n)),
            SettingKind::String { max_length, .. } => value.as_str().is_some_and(|s| single_line(s, *max_length)),
            SettingKind::Choice { options } => value.as_str().is_some_and(|s| options.iter().any(|o| o == s)),
        }
    }
}
