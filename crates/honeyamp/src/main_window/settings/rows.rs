//! A single list drives the sidebar, search, modified settings and keyboard order.

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{Bounds, Pixels};
use honeyamp_core::config::{Config, Preference, PreferenceKind, SettingValue};
use honeyamp_i18n::{Language, lookup, tr};

use super::{Action, Extra};

pub(super) const SECTIONS: &[&str] = &[
    "general",
    "library",
    "appearance",
    "playback",
    "audio",
    "queue",
    "network",
    "keyboard",
    "links",
    "plugins",
    "advanced",
    "modified",
    "lrclib",
    "pictures",
];
pub(super) const PLUGINS: [&str; 2] = ["lrclib", "pictures"];

pub(super) fn section_title(section: &'static str) -> &'static str {
    lookup(&format!("settings-section-{section}")).unwrap_or(section)
}

pub(super) fn raw(value: &SettingValue) -> String {
    match value {
        SettingValue::Bool(on) => on.to_string(),
        SettingValue::Integer(n) => n.to_string(),
        SettingValue::Float(n) => n.to_string(),
        SettingValue::Text(s) => s.clone(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Scalar(Preference),
    Extra(usize),
    Folders,
    Permission(usize),
    Setup,
    AddPlugin,
    AddSource,
    RefreshSource(usize),
    RemoveSource(usize),
    Release(usize, usize),
    Plugin(usize),
    RemovePlugin(usize),
    RollbackPlugin(usize),
    ResetAll,
}

impl Item {
    pub(super) fn label(self, raw: &str) -> String {
        match self {
            Self::Scalar(Preference::Language) => {
                if let Some(language) = Language::parse(raw) {
                    return language.name().to_owned();
                }
            }
            Self::Scalar(Preference::UiScale) => return format!("{raw}%"),
            _ => {}
        }
        let option = match raw {
            "true" => "on",
            "false" => "off",
            "" => return tr("settings-empty-value").to_owned(),
            value => value,
        };
        lookup(&format!("settings-option-{option}")).unwrap_or(raw).to_owned()
    }
}

pub(super) struct Field {
    pub item: Item,
    pub key: String,
    pub category: &'static str,
    pub name: &'static str,
    pub info: &'static str,
    pub kind: PreferenceKind,
    pub value: SettingValue,
    pub default: SettingValue,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    search: String,
}

impl Field {
    fn new(
        item: Item,
        category: &'static str,
        key: String,
        kind: PreferenceKind,
        value: SettingValue,
        default: SettingValue,
    ) -> Self {
        let mut field = Self {
            item,
            key,
            category,
            name: "",
            info: "",
            kind,
            value,
            default,
            search: String::new(),
            bounds: Rc::default(),
        };
        field.translate();
        field
    }

    fn translate(&mut self) {
        let id = self.key.split(':').next().unwrap_or_default().replace(['.', '_'], "-");
        self.name = lookup(&format!("settings-{id}")).unwrap_or_default();
        self.info = lookup(&format!("settings-{id}-info")).unwrap_or_default();
        let path = match self.item {
            Item::Scalar(pref) => format!("{}.{}", pref.section(), pref.key()),
            Item::Folders => "library.roots".into(),
            Item::Permission(i) => format!("plugins.{}.enabled", PLUGINS[i]),
            _ => self.key.clone(),
        };
        self.search = format!("{} {} {path} {} {}", self.name, self.info, section_title(self.category), self.category)
            .to_lowercase();
    }

    pub fn change(&self, value: Option<String>) -> Result<Action, String> {
        match self.item {
            Item::Scalar(pref) => value.map_or_else(|| Ok(pref.reset()), |text| pref.parse(&text)).map(Action::Edit),
            Item::Extra(_) => Ok(Action::Extra(self.key.clone(), value)),
            _ => unreachable!("only scalar and extra fields accept direct edits"),
        }
    }

    pub fn resettable(&self) -> bool {
        self.modified() && self.category != "links"
    }

    pub fn modified(&self) -> bool {
        self.value != self.default && !self.key.starts_with("link-remove:") && self.key != "link-add"
    }

    pub fn checked(&self) -> bool {
        self.value == SettingValue::Bool(true)
    }

    pub fn display(&self, value: &SettingValue) -> String {
        let text = raw(value);
        if self.item == Item::Folders && text.is_empty() {
            return tr("settings-no-folders").into();
        }
        if matches!(self.kind, PreferenceKind::Text) && !text.is_empty() {
            return text;
        }
        self.item.label(&text)
    }
}

pub(super) struct Rows {
    pub fields: Vec<Field>,
    pub sources: Vec<honeyamp_plugins::registry::Source>,
    pub installed: Vec<honeyamp_plugins::registry::Installed>,
    pub sections: Vec<&'static str>,
    pub folders: Vec<PathBuf>,
    language: Language,
}

impl Rows {
    pub fn new(config: &Config, grants: [bool; 2], extras: Vec<Extra>) -> Self {
        let defaults = Config::default();
        let folders = config.library.resolved_roots();
        let paths = folders.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(" · ");
        let mut fields = vec![Field::new(
            Item::Folders,
            "library",
            "roots".into(),
            PreferenceKind::Text,
            SettingValue::Text(paths),
            SettingValue::Text(String::new()),
        )];
        fields.extend(Preference::ALL.iter().map(|&pref| {
            Field::new(
                Item::Scalar(pref),
                pref.category(),
                pref.key().into(),
                pref.kind(),
                pref.value(config),
                pref.value(&defaults),
            )
        }));
        for (index, enabled) in grants.into_iter().enumerate() {
            fields.push(Field::new(
                Item::Permission(index),
                "plugins",
                PLUGINS[index].into(),
                PreferenceKind::Toggle,
                SettingValue::Bool(enabled),
                SettingValue::Bool(false),
            ));
        }
        fields.extend(extras.into_iter().enumerate().map(|(index, extra)| {
            Field::new(Item::Extra(index), extra.category, extra.key, extra.kind, extra.value, extra.default)
        }));
        fields.sort_by_key(|field| SECTIONS.iter().position(|name| *name == field.category));
        let sections = SECTIONS
            .iter()
            .copied()
            .filter(|section| {
                *section == "modified"
                    || PLUGINS.contains(section)
                    || fields.iter().any(|field| field.category == *section)
            })
            .collect();
        Self {
            sources: Vec::new(),
            installed: Vec::new(),
            fields,
            sections,
            folders,
            language: honeyamp_i18n::selected(),
        }
    }

    pub fn language_changed(&mut self) -> bool {
        let language = honeyamp_i18n::selected();
        if self.language == language {
            return false;
        }
        self.language = language;
        for field in &mut self.fields {
            field.translate();
        }
        true
    }

    pub fn get(&self, item: Item) -> Option<&Field> {
        self.fields.iter().find(|field| field.item == item)
    }

    pub fn visible(&self, section: &str, query: &str) -> Vec<Item> {
        let query = query.trim().to_lowercase();
        let mut items = Vec::new();
        if query.is_empty()
            && let Some(index) = PLUGINS.iter().position(|name| *name == section)
        {
            items.push(Item::Permission(index));
        }
        items.extend(
            self.fields
                .iter()
                .filter(|field| {
                    if !query.is_empty() {
                        field.search.contains(&query)
                    } else if section == "modified" {
                        field.modified()
                    } else {
                        field.category == section
                    }
                })
                .map(|field| field.item),
        );
        if (section == "plugins" && query.is_empty()) || !query.is_empty() {
            for (index, entry) in self.installed.iter().enumerate() {
                if !query.is_empty()
                    && !entry.manifest.name.to_lowercase().contains(&query)
                    && !entry.manifest.id.contains(&query)
                {
                    continue;
                }
                items.push(Item::Plugin(index));
                if entry.rollback {
                    items.push(Item::RollbackPlugin(index));
                }
                items.push(Item::RemovePlugin(index));
            }
        }
        if query.is_empty() {
            match section {
                "plugins" => {
                    items.extend([Item::AddPlugin, Item::AddSource]);
                    for (n, source) in self.sources.iter().enumerate() {
                        items.push(Item::RefreshSource(n));
                        items.extend(
                            super::catalog::available(source, &self.installed).into_iter().map(|j| Item::Release(n, j)),
                        );
                        items.push(Item::RemoveSource(n));
                    }
                }
                "general" => items.push(Item::Setup),
                "modified"
                    if items.iter().any(|item| matches!(item, Item::Scalar(pref) if *pref != Preference::Network)) =>
                {
                    items.insert(0, Item::ResetAll)
                }
                _ => {}
            }
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_includes_config_paths_and_omits_actions() {
        let rows = Rows::new(&Config::default(), [false; 2], vec![]);
        assert_eq!(rows.visible("general", " PLAYBACK.PREAMP_DB "), [Item::Scalar(Preference::PreampDb)]);
        assert!(rows.visible("general", "missing.key").is_empty());
        assert_eq!(rows.visible("general", "").last(), Some(&Item::Setup));
        assert!(rows.visible("modified", "").is_empty());
    }

    #[test]
    fn each_permission_has_one_modified_row_and_its_own_page() {
        let rows = Rows::new(&Config::default(), [true, false], vec![]);
        assert_eq!(rows.visible("modified", ""), [Item::Permission(0)]);
        assert_eq!(rows.visible("lrclib", ""), [Item::Permission(0)]);
        assert_eq!(rows.visible("pictures", ""), [Item::Permission(1)]);
        assert_eq!(
            rows.visible("plugins", ""),
            [Item::Permission(0), Item::Permission(1), Item::AddPlugin, Item::AddSource]
        );
    }

    #[test]
    fn reset_preferences_only_appears_for_changes_it_can_revert() {
        let mut config = Config::default();
        config.appearance.waveform = !config.appearance.waveform;
        let rows = Rows::new(&config, [false; 2], vec![]);
        assert_eq!(rows.visible("modified", ""), [Item::ResetAll, Item::Scalar(Preference::Waveform)]);
        assert!(rows.fields.iter().all(|field| !field.name.is_empty() && !field.info.is_empty()));
    }
}
