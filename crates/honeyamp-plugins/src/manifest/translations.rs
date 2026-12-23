use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Manifest, valid_text};
use crate::SettingKind;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Translation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub actions: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, LocalizedSetting>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocalizedSetting {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

impl Manifest {
    pub fn validate_translations(&self) -> Result<(), String> {
        for (locale, translation) in &self.translations {
            if locale.eq_ignore_ascii_case("system")
                || locale.len() > 64
                || !locale.split('-').all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric()))
            {
                return Err("invalid plugin translation locale".into());
            }
            if translation.name.as_ref().is_some_and(|s| s.len() > 128 || !valid_text(s, 128)) {
                return Err(format!("invalid translated plugin name for {locale}"));
            }
            for (key, label) in &translation.actions {
                if !self.actions.contains_key(key) || !valid_text(label, 128) {
                    return Err(format!("invalid action translation for {locale}"));
                }
            }
            for (key, text) in &translation.settings {
                let Some(setting) = self.settings.get(key) else {
                    return Err(format!("unknown setting in {locale} translation"));
                };
                if text.label.as_ref().is_some_and(|s| !valid_text(s, 128))
                    || text.description.as_ref().is_some_and(|s| !valid_text(s, 512))
                    || text.options.iter().any(|(value, label)| {
                        !matches!(&setting.kind, SettingKind::Choice { options } if options.contains(value))
                            || !valid_text(label, 128)
                    })
                {
                    return Err(format!("invalid translation of {key} for {locale}"));
                }
            }
        }
        Ok(())
    }

    pub fn translated_name(&self, locale: &str) -> &str {
        self.translations.get(locale).and_then(|t| t.name.as_deref()).unwrap_or(&self.name)
    }

    pub fn translated_action<'a>(&'a self, locale: &str, action: &str, fallback: &'a str) -> &'a str {
        self.translations.get(locale).and_then(|t| t.actions.get(action)).map_or(fallback, String::as_str)
    }

    pub fn translated_setting(&self, locale: &str, key: &str) -> Option<&LocalizedSetting> {
        self.translations.get(locale)?.settings.get(key)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn parse(translations: Value) -> Result<Manifest, String> {
        let manifest = json!({
            "api":1, "id":"example", "version":"1.0.0", "runtime":"wasm", "name":"Test",
            "actions":{"play":{"label":"Play","description":"Play a song"}},
            "settings":{
                "repeat":{"label":"Repeat","description":"Repeat a song","default":false,"kind":{"type":"bool"}},
                "sort":{"label":"Sort","description":"Choose order","default":"date",
                    "kind":{"type":"choice","options":["date","name"]}}
            },
            "translations": translations
        });
        Manifest::parse(&serde_json::to_vec(&manifest).unwrap())
    }

    #[test]
    fn partial_translations_fall_back_per_field() {
        let m = parse(json!({"fr":{"actions":{"play":"Lire"}}})).unwrap();
        assert_eq!(m.translated_name("fr"), "Test");
        assert_eq!(m.translated_action("fr", "play", "Play"), "Lire");
        assert_eq!(m.translated_action("de", "play", "Play"), "Play");
        assert_eq!(serde_json::to_value(m.translations).unwrap(), json!({"fr":{"actions":{"play":"Lire"}}}));
    }

    #[test]
    fn rejects_invalid_text_and_unknown_references() {
        for invalid in [
            json!({"bad locale":{}}),
            json!({"SYSTEM":{}}),
            json!({"fr":{"name":" "}}),
            json!({"fr":{"typo":true}}),
            json!({"fr":{"actions":{"play":"A\nB"}}}),
            json!({"fr":{"actions":{"stop":"Stop"}}}),
            json!({"fr":{"settings":{"unknown":{"label":"Unknown"}}}}),
            json!({"fr":{"settings":{"repeat":{"description":"x".repeat(513)}}}}),
            json!({"fr":{"settings":{"repeat":{"options":{"true":"Yes"}}}}}),
            json!({"fr":{"settings":{"sort":{"options":{"artist":"Artist"}}}}}),
        ] {
            assert!(parse(invalid).is_err());
        }
    }
}
