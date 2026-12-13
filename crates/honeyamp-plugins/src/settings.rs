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
    Integer { min: i64, max: i64 },
    String { max_length: usize },
    Choice { options: Vec<String> },
}

fn single_line(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit && !text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

impl Setting {
    pub(crate) fn valid(&self) -> bool {
        let label = |s: &str| !s.trim().is_empty() && single_line(s, 128);
        label(&self.label)
            && !self.description.trim().is_empty()
            && single_line(&self.description, 512)
            && self.accepts(&self.default)
            && match &self.kind {
                SettingKind::String { max_length } => (1..=256).contains(max_length),
                SettingKind::Choice { options } => {
                    (2..=32).contains(&options.len())
                        && options.iter().all(|s| label(s))
                        && options.iter().collect::<BTreeSet<_>>().len() == options.len()
                }
                SettingKind::Bool | SettingKind::Integer { .. } => true,
            }
    }

    pub fn accepts(&self, value: &Value) -> bool {
        match &self.kind {
            SettingKind::Bool => value.is_boolean(),
            SettingKind::Integer { min, max } => value.as_i64().is_some_and(|n| (*min..=*max).contains(&n)),
            SettingKind::String { max_length } => value.as_str().is_some_and(|s| single_line(s, *max_length)),
            SettingKind::Choice { options } => value.as_str().is_some_and(|s| options.iter().any(|o| o == s)),
        }
    }
}
