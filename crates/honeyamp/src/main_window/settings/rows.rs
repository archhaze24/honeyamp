//! A single list drives the sidebar, search, modified settings and keyboard order.

use std::{cell::Cell, collections::BTreeMap, path::PathBuf, rc::Rc};

use gpui::{Bounds, Pixels, SharedString};
use honeyamp_core::config::{Config, Preference, PreferenceKind, SettingValue};
use honeyamp_core::net::account::SavedStatus;
use honeyamp_i18n::{Language, locale, lookup, tr};
use honeyamp_plugins::{Manifest, PathPicker, SettingKind, registry::Installed};
use serde_json::Value;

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
const PLAYLIST_RULES: &str = "honeyamp.playlist-rules";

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
    SoundPreset,
    Extra(usize),
    PluginSetting(usize, usize),
    PluginClient(usize),
    Provider(usize),
    Folders,
    Permission(usize),
    Setup,
    AddPlugin,
    AddSource,
    Official,
    RefreshSource(usize),
    RemoveSource(usize),
    Release(usize, usize),
    Plugin(usize),
    Bundled(usize),
    BundledDetails(usize),
    Step(super::page::Step),
    ClearCache(honeyamp_core::media_cache::CacheKind),
    ResetAll,
}

// Item indices belong to one snapshot of the config and registry.
pub(super) enum RowKey {
    Fixed(Item),
    Field(String),
    Plugin(String),
    RefreshSource(String),
    RemoveSource(String),
    Release { source: String, id: String },
}

impl Item {
    pub(super) fn label(self, raw: &str) -> String {
        match self {
            Self::PluginClient(_) => return tr("settings-edit").to_owned(),
            Self::Provider(_) | Self::SoundPreset => return raw.to_owned(),
            Self::PluginSetting(..) if !raw.is_empty() && !matches!(raw, "false" | "true") => return raw.to_owned(),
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
    pub category: String,
    pub name: SharedString,
    pub info: SharedString,
    pub kind: PreferenceKind,
    pub value: SettingValue,
    pub default: SettingValue,
    unavailable_pin: bool,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    option_labels: BTreeMap<String, String>,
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
            category: category.into(),
            name: "".into(),
            info: "".into(),
            kind,
            value,
            default,
            search: String::new(),
            unavailable_pin: false,
            option_labels: BTreeMap::new(),
            bounds: Rc::default(),
        };
        field.translate();
        field
    }

    fn translate(&mut self) {
        if matches!(self.item, Item::PluginSetting(..) | Item::PluginClient(_) | Item::Provider(_)) {
            return;
        }
        let path = match self.item {
            Item::SoundPreset => format!("sound preset eq equalizer {}", tr("sound-equalizer")),
            Item::Scalar(pref) => format!("{}.{}", pref.section(), pref.key()),
            Item::Folders => "library.roots".into(),
            Item::Permission(i) => format!(
                "plugins.{}.enabled {}",
                PLUGINS[i],
                honeyamp_core::net::bundled_provider(i == 1).author.as_deref().unwrap_or_default()
            ),
            _ => self.key.clone(),
        };
        if self.item == Item::SoundPreset {
            self.name = tr("sound-preset").into();
            self.info = tr("sound-title").into();
        } else {
            let id = self.key.split(':').next().unwrap_or_default().replace(['.', '_'], "-");
            self.name = lookup(&format!("settings-{id}")).unwrap_or_default().into();
            self.info = lookup(&format!("settings-{id}-info")).unwrap_or_default().into();
        }
        self.search = format!(
            "{} {} {path} {} {}",
            self.name,
            self.info,
            lookup(&format!("settings-section-{}", self.category)).unwrap_or_default(),
            self.category
        )
        .to_lowercase();
    }

    pub fn change(&self, value: Option<String>) -> Result<Action, String> {
        match self.item {
            // An absent key means setup has not asked yet. Reset is an explicit choice.
            Item::Scalar(pref @ (Preference::BuildCachesAutomatically | Preference::CheckForUpdates))
                if value.is_none() =>
            {
                pref.edit(SettingValue::Bool(false)).map(Action::Edit)
            }
            Item::Scalar(pref) => value.map_or_else(|| Ok(pref.reset()), |text| pref.parse(&text)).map(Action::Edit),
            Item::Extra(_) => Ok(Action::Extra(self.key.clone(), value)),
            _ => unreachable!("only scalar and extra fields accept direct edits"),
        }
    }

    pub fn resettable(&self) -> bool {
        // Resetting this field would silently restore the file default (online).
        self.modified() && self.category != "links" && self.item != Item::Scalar(Preference::Network)
    }

    pub fn modified(&self) -> bool {
        self.unavailable_pin
            || self.value != self.default && !self.key.starts_with("link-remove:") && self.key != "link-add"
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
        self.option_label(&text)
    }

    fn option_label(&self, raw: &str) -> String {
        self.option_labels.get(raw).cloned().unwrap_or_else(|| self.item.label(raw))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PluginTab {
    Installed,
    Catalog,
    Sources,
}

impl PluginTab {
    pub const ALL: [Self; 3] = [Self::Installed, Self::Catalog, Self::Sources];

    pub fn step(self, forward: bool) -> Self {
        let tabs = Self::ALL;
        let index = tabs.iter().position(|tab| *tab == self).unwrap();
        let step = if forward { 1 } else { tabs.len() - 1 };
        tabs[(index + step) % tabs.len()]
    }

    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Installed => "settings-installed",
            Self::Catalog => "settings-catalog",
            Self::Sources => "settings-sources",
        })
    }
}

pub(super) enum AccountState {
    // Only the layout may use the previous answer while the keyring is being read.
    Checking(Option<SavedStatus>),
    Checked(Result<SavedStatus, String>),
}

pub(super) struct Rows {
    has_profile: bool,
    pub plugin_tab: PluginTab,
    pub fields: Vec<Field>,
    pub accounts: BTreeMap<String, AccountState>,
    pub unavailable: std::collections::BTreeSet<String>,
    pub sources: Vec<honeyamp_plugins::registry::Source>,
    pub installed: Vec<honeyamp_plugins::registry::Installed>,
    pub sections: Vec<String>,
    pub selections: std::collections::BTreeMap<String, String>,
    routes: Vec<(String, Vec<String>)>,
    pub folders: Vec<PathBuf>,
    language: Language,
}

pub(super) fn provider_labels(interface: &str) -> Option<(&'static str, &'static str)> {
    match interface {
        "honeyamp.transport" => Some((tr("plugins-transport"), tr("plugins-transport-info"))),
        PLAYLIST_RULES => Some((tr("plugins-playlist-rules"), tr("plugins-playlist-rules-info"))),
        "honeyamp.music-source" => Some((tr("plugins-music-source"), tr("plugins-music-source-info"))),
        "honeyamp.lyrics" => Some((tr("app-lyrics"), tr("plugins-provider-info"))),
        "honeyamp.artist-picture" => Some((tr("settings-artist-pictures"), tr("plugins-provider-info"))),
        _ => None,
    }
}

// Only evaluate roles offered by the player. Other plugins can consume
// their own interfaces and choose which versions to support.
fn provider_issue(manifest: &Manifest, interface: &str) -> Option<&'static str> {
    use honeyamp_core::net::{LookupIssue, lookup_issue};
    let issue = match interface {
        "honeyamp.lyrics" | "honeyamp.artist-picture" => lookup_issue(interface, manifest)?,
        "honeyamp.music-source" | "honeyamp.transport" | PLAYLIST_RULES => {
            let version = manifest.provides.get(interface)?;
            if version.major == 1 && version.pre.is_empty() {
                return None;
            }
            LookupIssue::InterfaceVersion
        }
        _ => return None,
    };
    Some(match issue {
        LookupIssue::InterfaceVersion => tr("plugins-provider-version"),
        LookupIssue::PackageVersion => tr("plugins-provider-older"),
        LookupIssue::RuntimeOrDependency => tr("plugins-provider-runtime"),
        LookupIssue::Permissions => tr("plugins-provider-permissions"),
    })
}

pub(super) fn provider_warnings(manifest: &Manifest) -> impl Iterator<Item = String> {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for interface in manifest.provides.keys() {
        let Some(issue) = provider_issue(manifest, interface) else { continue };
        let Some((label, _)) = provider_labels(interface) else { continue };
        if let Some((_, roles)) = groups.iter_mut().find(|(reason, _)| *reason == issue) {
            roles.push(label);
        } else {
            groups.push((issue, vec![label]));
        }
    }
    groups.into_iter().map(|(issue, roles)| format!("{} · {issue}", roles.join(", ")))
}

fn provider_fallback(interface: &str) -> Option<&'static str> {
    match interface {
        "honeyamp.transport" | "honeyamp.lyrics" | "honeyamp.artist-picture" => Some(tr("plugins-provider-builtin")),
        "honeyamp.music-source" => Some(tr("source-local")),
        _ => None,
    }
}

fn provider_default(interface: &str) -> &'static str {
    if interface == PLAYLIST_RULES {
        return tr("settings-option-off");
    }
    provider_fallback(interface).unwrap_or_else(|| tr("plugins-provider-default"))
}

impl Rows {
    pub fn new(config: &Config, grants: Option<[bool; 2]>, extras: Vec<Extra>) -> Self {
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
        // The current preset belongs to the live sound chain. It has no config default to reset.
        fields.push(Field::new(
            Item::SoundPreset,
            "audio",
            "sound-preset".into(),
            PreferenceKind::Choice(&[]),
            SettingValue::Text(String::new()),
            SettingValue::Text(String::new()),
        ));
        for (index, enabled) in grants.into_iter().flatten().enumerate() {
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
                    || (!PLUGINS.contains(section) && fields.iter().any(|field| field.category == *section))
            })
            .map(str::to_owned)
            .collect();
        Self {
            has_profile: grants.is_some(),
            plugin_tab: PluginTab::Installed,
            accounts: Default::default(),
            unavailable: Default::default(),
            sources: Vec::new(),
            installed: Vec::new(),
            selections: Default::default(),
            routes: Vec::new(),
            fields,
            sections,
            folders,
            language: honeyamp_i18n::selected(),
        }
    }

    pub fn title(&self, section: &str) -> String {
        if let Some(id) = section.strip_prefix("plugin:")
            && let Some(p) = self.installed.iter().find(|p| p.manifest.id == id)
        {
            return p.manifest.translated_name(locale()).to_owned();
        }
        lookup(&format!("settings-section-{section}")).unwrap_or(section).to_owned()
    }

    pub fn cursor(&self, visible: &[Item], index: usize) -> Option<RowKey> {
        let item = *visible.get(index)?;
        Some(match item {
            Item::Plugin(i) => RowKey::Plugin(self.installed.get(i)?.manifest.id.clone()),
            Item::Extra(_) | Item::PluginSetting(..) | Item::PluginClient(_) | Item::Provider(_) => {
                RowKey::Field(self.get(item)?.key.clone())
            }
            Item::RefreshSource(i) => RowKey::RefreshSource(self.sources.get(i)?.id.clone()),
            Item::RemoveSource(i) => RowKey::RemoveSource(self.sources.get(i)?.id.clone()),
            Item::Release(i, j) => {
                let source = self.sources.get(i)?;
                RowKey::Release { source: source.id.clone(), id: source.releases.get(j)?.id.clone() }
            }
            Item::Scalar(_)
            | Item::SoundPreset
            | Item::Folders
            | Item::Permission(_)
            | Item::Bundled(_)
            | Item::BundledDetails(_)
            | Item::Step(_)
            | Item::Setup
            | Item::AddPlugin
            | Item::AddSource
            | Item::Official
            | Item::ClearCache(_)
            | Item::ResetAll => RowKey::Fixed(item),
        })
    }

    pub fn position(&self, visible: &[Item], key: Option<RowKey>) -> Option<usize> {
        let source_index = |id: &str| self.sources.iter().position(|s| s.id == id);
        let item = match key? {
            RowKey::Fixed(item) => item,
            RowKey::Field(key) => self.fields.iter().find(|field| field.key == key)?.item,
            RowKey::Plugin(id) => Item::Plugin(self.installed.iter().position(|p| p.manifest.id == id)?),
            RowKey::RefreshSource(id) => Item::RefreshSource(source_index(&id)?),
            RowKey::RemoveSource(id) => Item::RemoveSource(source_index(&id)?),
            RowKey::Release { source, id } => {
                // A source can retain several versions. Only the latest available one is visible.
                let n = source_index(&source)?;
                return visible.iter().position(
                    |&item| matches!(item, Item::Release(i, j) if i == n && self.sources[i].releases[j].id == id),
                );
            }
        };
        visible.iter().position(|&row| row == item)
    }

    pub(super) fn set_account(&mut self, id: String, status: Result<SavedStatus, String>) {
        self.accounts.insert(id, AccountState::Checked(status));
    }

    pub(super) fn recheck_account(&mut self, id: &str) {
        if let Some(state) = self.accounts.get_mut(id)
            && let AccountState::Checked(result) = state
        {
            *state = AccountState::Checking(result.as_ref().ok().copied());
        }
    }

    pub(super) fn fail_account_checks(&mut self, error: &str) {
        for state in self.accounts.values_mut() {
            if matches!(state, AccountState::Checking(_)) {
                *state = AccountState::Checked(Err(error.to_owned()));
            }
        }
    }

    pub(super) fn account(&self, id: &str) -> Option<&Result<SavedStatus, String>> {
        match self.accounts.get(id)? {
            AccountState::Checking(_) => None,
            AccountState::Checked(status) => Some(status),
        }
    }

    pub(super) fn displayed_account(&self, id: &str) -> Option<SavedStatus> {
        match self.accounts.get(id)? {
            AccountState::Checking(status) => *status,
            AccountState::Checked(status) => status.as_ref().ok().copied(),
        }
    }

    pub fn set_plugins(&mut self, installed: Vec<Installed>) {
        self.accounts.retain(|id, state| {
            let previous = self.installed.iter().find(|p| p.manifest.id == *id);
            installed.iter().any(|p| {
                p.manifest.id == *id
                    && p.enabled
                    && previous.is_some_and(|old| {
                        old.digest == p.digest
                            && (old.session == p.session || matches!(state, AccountState::Checking(_)))
                    })
            })
        });
        self.installed = installed;
        self.rebuild_plugin_fields();
    }

    fn rebuild_plugin_fields(&mut self) {
        let installed = &self.installed;
        self.fields.retain(|f| !matches!(f.item, Item::PluginSetting(..) | Item::PluginClient(_) | Item::Provider(_)));
        self.routes.clear();
        let mut routes = std::collections::BTreeMap::<String, Vec<String>>::new();
        for p in installed.iter().filter(|p| p.enabled) {
            for interface in p.manifest.provides.keys() {
                if provider_issue(&p.manifest, interface).is_none() {
                    routes.entry(interface.clone()).or_default().push(p.manifest.id.clone());
                }
            }
        }
        for interface in self.selections.keys() {
            routes.entry(interface.clone()).or_default();
        }
        for (interface, providers) in routes {
            // Older profiles may still have a saved choice for a stream-only interface.
            if honeyamp_plugins::source::follows_stream(&interface) {
                continue;
            }
            let default = provider_default(&interface);
            let pin = self.selections.get(&interface);
            let unavailable = pin.filter(|id| !providers.contains(id));
            let current = if unavailable.is_some() {
                provider_fallback(&interface).unwrap_or_else(|| tr("app-unavailable"))
            } else {
                pin.map(String::as_str).unwrap_or(default)
            };
            let (name, info) = provider_labels(&interface).map_or_else(
                || (format!("{} · {interface}", tr("plugins-provider")), tr("plugins-provider-info")),
                |(name, info)| (name.to_owned(), info),
            );
            let info = unavailable.map_or_else(
                || info.to_owned(),
                |id| {
                    let status = if installed.iter().any(|p| &p.manifest.id == id && !p.enabled) {
                        tr("settings-plugin-disabled")
                    } else {
                        tr("app-unavailable")
                    };
                    format!("{id} · {status}")
                },
            );
            self.fields.push(Field {
                item: Item::Provider(self.routes.len()),
                unavailable_pin: unavailable.is_some(),
                category: "plugins".into(),
                search: format!("{interface} {name} {info} {}", providers.join(" ")).to_lowercase(),
                key: format!("route:{interface}"),
                name: name.into(),
                info: info.into(),
                kind: PreferenceKind::Choice(&[]),
                value: SettingValue::Text(current.to_owned()),
                default: SettingValue::Text(default.to_owned()),
                option_labels: BTreeMap::new(),
                bounds: Rc::default(),
            });
            self.routes.push((interface, providers));
        }
        for (i, p) in installed.iter().enumerate() {
            let personal = p.enabled && p.manifest.account.as_ref().is_some_and(|a| a.client_id.is_none());
            if !personal && p.manifest.settings.is_empty() {
                continue;
            }
            let category = format!("plugin:{}", p.manifest.id);
            let plugin_name = p.manifest.translated_name(locale());
            if personal {
                self.fields.push(Field {
                    item: Item::PluginClient(i),
                    unavailable_pin: false,
                    category: category.clone(),
                    search: format!("{plugin_name} {category} OAuth client_id client_secret {}", tr("plugins-client"))
                        .to_lowercase(),
                    key: format!("{category}:oauth:client"),
                    name: tr("plugins-client").into(),
                    info: format!("{}, {}", tr("plugins-client-id"), tr("plugins-client-secret")).into(),
                    kind: PreferenceKind::Text,
                    value: SettingValue::Text(String::new()),
                    default: SettingValue::Text(String::new()),
                    option_labels: BTreeMap::new(),
                    bounds: Rc::default(),
                });
            }
            for (j, (key, setting)) in p.manifest.settings.iter().enumerate() {
                let kind = match &setting.kind {
                    SettingKind::Bool => PreferenceKind::Toggle,
                    SettingKind::Integer { min, max } => {
                        PreferenceKind::Number { min: *min as f64, max: *max as f64, step: 1.0 }
                    }
                    SettingKind::String { .. } => PreferenceKind::Text,
                    SettingKind::Choice { .. } => PreferenceKind::Choice(&[]),
                };
                let convert = |v: &Value| match v {
                    Value::Bool(b) => SettingValue::Bool(*b),
                    Value::Number(n) => SettingValue::Integer(n.as_i64().unwrap_or_default()),
                    _ => SettingValue::Text(v.as_str().unwrap_or_default().to_owned()),
                };
                let path = format!("{category}:{key}");
                let text = p.manifest.translated_setting(locale(), key);
                let name = text.and_then(|t| t.label.as_deref()).unwrap_or(&setting.label);
                let info = text.and_then(|t| t.description.as_deref()).unwrap_or(&setting.description);
                let option_labels = text.map(|t| t.options.clone()).unwrap_or_default();
                let mut search = format!("{plugin_name} {path} {name} {info}");
                for label in option_labels.values() {
                    search.push(' ');
                    search.push_str(label);
                }
                self.fields.push(Field {
                    item: Item::PluginSetting(i, j),
                    unavailable_pin: false,
                    category: category.clone(),
                    search: search.to_lowercase(),
                    key: path,
                    name: name.to_owned().into(),
                    info: info.to_owned().into(),
                    kind,
                    value: convert(p.settings.get(key).unwrap_or(&setting.default)),
                    default: convert(&setting.default),
                    option_labels,
                    bounds: Rc::default(),
                });
            }
        }
    }

    pub fn path_picker(&self, item: Item) -> Option<(PathPicker, [u8; 32])> {
        let Item::PluginSetting(i, j) = item else { return None };
        let plugin = self.installed.get(i)?;
        let setting = plugin.manifest.settings.values().nth(j)?;
        let SettingKind::String { picker, .. } = setting.kind else { return None };
        Some((picker?, plugin.digest))
    }

    pub fn provider_name(&self, id: &str) -> String {
        let Some(p) = self.installed.iter().find(|p| p.manifest.id == id) else { return id.into() };
        let name = p.manifest.translated_name(locale());
        if self
            .installed
            .iter()
            .any(|other| other.manifest.id != id && other.manifest.translated_name(locale()) == name)
        {
            format!("{name} ({id})")
        } else {
            name.to_owned()
        }
    }

    pub fn option_label(&self, item: Item, raw: &str) -> String {
        self.get(item).map_or_else(|| item.label(raw), |field| field.option_label(raw))
    }

    pub fn choices(&self, item: Item, default: &[&str]) -> Vec<String> {
        if let Item::Provider(index) = item {
            let (interface, providers) = &self.routes[index];
            let default = provider_default(interface);
            return std::iter::once(default.to_owned()).chain(providers.iter().cloned()).collect();
        }
        if let Item::PluginSetting(i, j) = item
            && let Some(setting) = self.installed[i].manifest.settings.values().nth(j)
            && let SettingKind::Choice { options } = &setting.kind
        {
            return options.clone();
        }
        let mut choices: Vec<_> = default.iter().map(|s| s.to_string()).collect();
        // The command and config accept any whole percentage in the allowed range.
        if item == Item::Scalar(Preference::UiScale)
            && let Some(field) = self.get(item)
            && let SettingValue::Integer(value) = field.value
            && let Err(i) = choices.binary_search_by_key(&value, |choice| choice.parse().unwrap_or_default())
        {
            choices.insert(i, value.to_string());
        }
        choices
    }

    pub fn change(&self, field: &Field, value: Option<String>) -> Result<Action, String> {
        if let Item::Provider(index) = field.item {
            let (interface, providers) = &self.routes[index];
            let provider = value.filter(|id| providers.contains(id));
            return Ok(Action::Route(interface.clone(), provider));
        }
        let Item::PluginSetting(i, j) = field.item else { return field.change(value) };
        let p = &self.installed[i];
        let (key, setting) = p.manifest.settings.iter().nth(j).ok_or("missing setting")?;
        let parsed = value
            .map(|s| -> Result<Value, String> {
                let v = match setting.kind {
                    SettingKind::Bool => Value::Bool(s.parse().map_err(|_| "invalid switch")?),
                    SettingKind::Integer { .. } => Value::from(s.parse::<i64>().map_err(|_| "invalid integer")?),
                    _ => Value::String(s),
                };
                setting.accepts(&v).then_some(v).ok_or_else(|| "invalid value".into())
            })
            .transpose()?;
        Ok(Action::PluginSetting(super::plugins::SettingEdit::Value {
            id: p.manifest.id.clone(),
            digest: p.digest,
            key: key.clone(),
            value: parsed,
        }))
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
        self.rebuild_plugin_fields();
        true
    }

    pub fn get(&self, item: Item) -> Option<&Field> {
        self.fields.iter().find(|field| field.item == item)
    }

    pub(super) fn set_network(&mut self, on: bool) {
        if let Some(field) = self.fields.iter_mut().find(|f| f.item == Item::Scalar(Preference::Network)) {
            field.value = SettingValue::Bool(on);
        }
    }

    pub(super) fn update_target(&self, id: &str, catalog: &str) -> (PluginTab, Item) {
        let Some((n, source)) = self.sources.iter().enumerate().find(|(_, s)| s.id == catalog) else {
            return if catalog == honeyamp_plugins::registry::OFFICIAL_ID {
                (PluginTab::Catalog, Item::Official)
            } else {
                (PluginTab::Sources, Item::AddSource)
            };
        };
        if source.expires > super::catalog::now()
            && let Some(j) =
                super::catalog::available(source, &self.installed).into_iter().find(|&j| source.releases[j].id == id)
        {
            return (PluginTab::Catalog, Item::Release(n, j));
        }
        (PluginTab::Sources, Item::RefreshSource(n))
    }

    pub fn visible(&self, section: &str, query: &str) -> Vec<Item> {
        let query = query.trim().to_lowercase();
        let mut items = Vec::new();
        use honeyamp_plugins::registry::OFFICIAL_ID;
        let official_available = !self.sources.iter().any(|s| s.id == OFFICIAL_ID);
        if section == "plugins" && query.is_empty() && self.plugin_tab != PluginTab::Installed {
            if self.plugin_tab == PluginTab::Catalog {
                if official_available {
                    items.push(Item::Official);
                }
                for (n, source) in self.sources.iter().enumerate() {
                    items.extend(
                        super::catalog::available(source, &self.installed).into_iter().map(|j| Item::Release(n, j)),
                    );
                }
            } else {
                items.push(Item::AddSource);
                for n in 0..self.sources.len() {
                    items.extend([Item::RefreshSource(n), Item::RemoveSource(n)]);
                }
            }
            return items;
        }
        if query.is_empty()
            && let Some(entry) = self.page_entry(section)
        {
            return self.page_items(entry);
        }
        if query.is_empty()
            && let Some(index) = PLUGINS.iter().position(|name| *name == section)
        {
            items.extend([Item::Permission(index), Item::BundledDetails(index)]);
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
                        field.category == section && !matches!(field.item, Item::Permission(_))
                    }
                })
                .map(|field| field.item),
        );
        if (section == "plugins" && query.is_empty()) || !query.is_empty() {
            for (index, entry) in self.installed.iter().enumerate() {
                if !query.is_empty()
                    && !entry.manifest.name.to_lowercase().contains(&query)
                    && !entry.manifest.translated_name(locale()).to_lowercase().contains(&query)
                    && !entry.manifest.id.contains(&query)
                    && !entry.manifest.author.as_ref().is_some_and(|name| name.to_lowercase().contains(&query))
                {
                    continue;
                }
                items.push(Item::Plugin(index));
            }
        }
        if !query.is_empty() {
            if official_available && tr("plugins-official").to_lowercase().contains(&query) {
                items.push(Item::Official);
            }
            for (n, source) in self.sources.iter().enumerate() {
                let matches = source.id.contains(&query)
                    || source.url.to_lowercase().contains(&query)
                    || (source.id == OFFICIAL_ID && tr("plugins-official-name").to_lowercase().contains(&query));
                if matches {
                    items.push(Item::RefreshSource(n));
                }
                items.extend(
                    super::catalog::available(source, &self.installed)
                        .into_iter()
                        .filter(|&j| {
                            let release = &source.releases[j];
                            matches
                                || release.id.contains(&query)
                                || super::catalog::release_name(&release.id, source.names.get(release), &self.installed)
                                    .0
                                    .to_lowercase()
                                    .contains(&query)
                        })
                        .map(|j| Item::Release(n, j)),
                );
            }
        }
        if query.is_empty() {
            match section {
                "plugins" if self.has_profile => {
                    items.extend((0..PLUGINS.len()).map(Item::Bundled));
                    items.push(Item::AddPlugin);
                }
                "general" if self.has_profile => items.push(Item::Setup),
                "network" => {
                    use honeyamp_core::media_cache::CacheKind;
                    items.extend([Item::ClearCache(CacheKind::Audio), Item::ClearCache(CacheKind::Metadata)]);
                }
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
    fn scale_choices_include_the_current_percentage_once_in_numeric_order() {
        for percent in 75..=150 {
            let mut config = Config::default();
            config.appearance.ui_scale = percent;
            let rows = Rows::new(&config, Some([false; 2]), vec![]);
            let item = Item::Scalar(Preference::UiScale);
            let field = rows.get(item).unwrap();
            let PreferenceKind::Choice(presets) = field.kind else { panic!("scale presets") };
            let choices = rows.choices(item, presets);
            let values: Vec<u16> = choices.iter().map(|s| s.parse().unwrap()).collect();
            assert!(values.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(values.contains(&percent));
            assert!(presets.iter().all(|p| choices.iter().any(|choice| choice == p)));
        }
    }

    #[test]
    fn resetting_a_background_task_does_not_repeat_the_upgrade_prompt() {
        let mut config = Config::default();
        config.network.check_for_updates = Some(true);
        config.library.build_caches_automatically = Some(true);
        let rows = Rows::new(&config, Some([false; 2]), vec![]);
        for pref in [Preference::BuildCachesAutomatically, Preference::CheckForUpdates] {
            let field = rows.get(Item::Scalar(pref)).unwrap();
            assert!(field.checked() && field.resettable());
            let Action::Edit(edit) = field.change(None).unwrap() else { panic!("expected an edit") };
            assert_eq!(edit.value, Some(SettingValue::Bool(false)));
        }
    }

    #[test]
    fn resetting_a_field_cannot_enable_network_access() {
        let mut config = Config::default();
        config.network.enabled = false;
        let rows = Rows::new(&config, Some([false; 2]), vec![]);
        let item = Item::Scalar(Preference::Network);
        assert!(rows.visible("modified", "").contains(&item));
        let network = rows.get(item).unwrap();
        assert!(!network.checked());
        assert!(!network.resettable());
    }

    #[test]
    fn live_network_changes_update_modified_and_the_open_plugin_page() {
        use super::super::page::{Step, web_music};
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let service = web_music();
        let section = format!("plugin:{}", service.manifest.id);
        rows.set_plugins(vec![service]);
        let network = Item::Scalar(Preference::Network);
        for enabled in [false, true] {
            rows.set_network(enabled);
            assert_eq!(rows.get(network).unwrap().checked(), enabled);
            assert_eq!(rows.visible("modified", "").contains(&network), !enabled);
            let steps = rows.visible(&section, "");
            assert!(steps.contains(&Item::Step(Step::Open)));
            assert_eq!(steps.contains(&Item::Step(Step::Network)), !enabled);
        }
    }

    #[test]
    fn demo_does_not_offer_actions_that_require_a_profile() {
        let demo = Rows::new(&Config::default(), None, Vec::new());
        assert!(!demo.visible("general", "").contains(&Item::Setup));
        assert!(demo.fields.iter().all(|field| !matches!(field.item, Item::Permission(_))));
        let profile = Rows::new(&Config::default(), Some([false; 2]), Vec::new());
        assert!(profile.visible("general", "").contains(&Item::Setup));
    }

    #[test]
    fn plugin_translations_keep_provider_values_and_support_search() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), Vec::new());
        let manifest = serde_json::json!({
            "id":"example","version":"1.0.0","name":"Example","runtime":"wasm","api":1,
            "settings":{"order":{"label":"Order","description":"Choose order","default":"date",
                "kind":{"type":"choice","options":["date","name","artist"]}}},
            "translations":{(locale()):{"name":"Music box","settings":{"order":{
                "label":"Sort by","description":"Choose the sorting field",
                "options":{"date":"Recently added","name":"Title"}
            }}}}
        });
        rows.set_plugins(vec![Installed {
            manifest: honeyamp_plugins::Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).unwrap(),
            digest: [2; 32],
            enabled: true,
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
            settings: Default::default(),
        }]);
        let item = Item::PluginSetting(0, 0);
        let field = rows.get(item).unwrap();
        assert_eq!(field.name.as_ref(), "Sort by");
        assert_eq!(field.info.as_ref(), "Choose the sorting field");
        assert_eq!(field.display(&field.default), "Recently added");
        assert_eq!(rows.option_label(item, "name"), "Title");
        assert_eq!(rows.choices(item, &[]), ["date", "name", "artist"]);
        assert_eq!(rows.option_label(item, "artist"), "artist");
        assert_eq!(rows.title("plugin:example"), "Music box");
        assert_eq!(rows.provider_name("example"), "Music box");
        for query in ["Music box", "Sort by", "sorting field", "Recently added"] {
            assert!(rows.visible("plugins", query).contains(&item));
        }
    }

    #[test]
    fn picker_tracks_the_installed_package_and_uses_the_same_edit_as_typed_text() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), Vec::new());
        let mut plugin = Installed {
            manifest: honeyamp_plugins::Manifest::parse(
                br#"{
                    "id":"example","version":"1.0.0","name":"Example","runtime":"wasm","api":1,
                    "settings":{
                        "path":{"label":"Path","description":"Music folder","default":"",
                            "kind":{"type":"string","max_length":16,"picker":"directory"}},
                        "text":{"label":"Note","description":"Plain text","default":"",
                            "kind":{"type":"string","max_length":16}}
                    }
                }"#,
            )
            .unwrap(),
            digest: [1; 32],
            enabled: true,
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
            settings: Default::default(),
        };
        rows.set_plugins(vec![plugin.clone()]);
        let item = Item::PluginSetting(0, 0);
        let target = rows.path_picker(item);
        assert_eq!(target, Some((PathPicker::Directory, plugin.digest)));
        assert!(rows.path_picker(Item::PluginSetting(0, 1)).is_none());
        let field = rows.get(item).unwrap();
        assert!(rows.change(field, Some("x".repeat(17))).is_err());
        let Ok(Action::PluginSetting(edit)) = rows.change(field, Some("/Моя музыка".into())) else {
            panic!("expected a plugin setting edit");
        };
        let super::super::plugins::SettingEdit::Value { key, value, digest, .. } = edit else { panic!() };
        assert_eq!(digest, plugin.digest);
        assert_eq!(key, "path");
        assert_eq!(value, Some(Value::from("/Моя музыка")));
        plugin.digest = [2; 32];
        rows.set_plugins(vec![plugin]);
        assert_ne!(rows.path_picker(item), target);
    }

    #[test]
    fn a_missing_or_disabled_provider_shows_the_fallback_but_keeps_the_pin_resettable() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), Vec::new());
        let interface = "honeyamp.transport";
        rows.selections.insert(interface.into(), "example.echo".into());
        let mut plugin = Installed {
            manifest: honeyamp_plugins::Manifest::parse(include_bytes!(
                "../../../../honeyamp-plugin-sdk/examples/echo.json"
            ))
            .unwrap(),
            digest: [1; 32],
            enabled: false,
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
            settings: Default::default(),
        };
        for installed in [vec![plugin.clone()], vec![]] {
            rows.set_plugins(installed);
            let field = rows.get(Item::Provider(0)).unwrap();
            assert_eq!(raw(&field.value), provider_default(interface));
            assert!(field.info.contains("example.echo"));
            assert!(field.resettable());
            assert!(matches!(rows.change(field, None), Ok(Action::Route(_, None))));
        }
        plugin.enabled = true;
        rows.set_plugins(vec![plugin]);
        assert_eq!(raw(&rows.get(Item::Provider(0)).unwrap().value), "example.echo");
    }

    fn rules_provider(id: &str, version: &str) -> Installed {
        let mut manifest =
            honeyamp_plugins::Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/rules.json"))
                .unwrap();
        manifest.id = id.into();
        manifest.provides.insert(PLAYLIST_RULES.into(), version.parse().unwrap());
        Installed {
            manifest,
            digest: [1; 32],
            enabled: true,
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
            settings: Default::default(),
        }
    }

    #[test]
    fn only_unavailable_roles_show_a_warning_and_stay_out_of_the_picker() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let mut entry = rules_provider("example.bundle", "1.1.0");
        let manifest = &mut entry.manifest;
        for id in ["honeyamp.lyrics", "honeyamp.transport", "honeyamp.music-source", "example.future"] {
            let version = if id == "honeyamp.lyrics" { "1.0.0" } else { "2.0.0" };
            manifest.provides.insert(id.into(), version.parse().unwrap());
        }
        manifest.permissions.clear();
        let warnings: Vec<_> = provider_warnings(manifest).collect();
        assert_eq!(warnings.len(), 2);
        assert!(warnings.iter().any(|w| w.contains(tr("plugins-provider-permissions"))));
        assert!(warnings.iter().any(|w| {
            w.contains(tr("plugins-provider-version"))
                && w.contains(tr("plugins-transport"))
                && w.contains(tr("plugins-music-source"))
        }));
        rows.set_plugins(vec![entry]);
        let roles: Vec<_> = rows.routes.iter().map(|(role, _)| role.as_str()).collect();
        assert_eq!(roles, ["example.future", PLAYLIST_RULES]);
    }

    #[test]
    fn playlist_rules_only_offer_stable_v1_providers() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let mut installed = vec![rules_provider("next", "2.0.0"), rules_provider("preview", "1.3.0-beta.1")];
        let item = Item::Provider(0);
        rows.set_plugins(installed.clone());
        assert!(rows.get(item).is_none());

        installed.extend([rules_provider("classic", "1.0.0"), rules_provider("current", "1.2.0")]);
        rows.set_plugins(installed);
        let field = rows.get(item).unwrap();
        assert_eq!(raw(&field.value), tr("settings-option-off"));
        assert_eq!(rows.choices(item, &[]), [tr("settings-option-off"), "classic", "current"]);
        assert!(matches!(
            rows.change(field, Some("current".into())),
            Ok(Action::Route(interface, Some(id))) if interface == PLAYLIST_RULES && id == "current"
        ));
    }

    #[test]
    fn translating_settings_keeps_account_results_and_pending_checks() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let mut entry = super::super::page::web_music();
        let id = entry.manifest.id.clone();
        let page = format!("plugin:{id}");
        rows.set_plugins(vec![entry.clone()]);
        let translate = |rows: &mut Rows| {
            let steps = rows.visible(&page, "");
            rows.language = Language::choices().find(|lang| *lang != honeyamp_i18n::selected()).unwrap();
            assert!(rows.language_changed());
            assert_eq!(rows.visible(&page, ""), steps);
            assert!(!rows.language_changed());
        };
        for result in [Ok(SavedStatus::SignedIn), Ok(SavedStatus::SignedOut), Err("locked".into())] {
            rows.set_account(id.clone(), result.clone());
            translate(&mut rows);
            assert_eq!(rows.account(&id), Some(&result));
            rows.recheck_account(&id);
            translate(&mut rows);
            assert!(rows.account(&id).is_none());
            assert_eq!(rows.displayed_account(&id), result.ok());
        }
        rows.set_account(id.clone(), Ok(SavedStatus::SignedIn));
        entry.session = entry.session.map(|s| s + 1);
        rows.set_plugins(vec![entry]);
        assert!(rows.account(&id).is_none());
    }

    #[test]
    fn an_incompatible_rules_provider_stays_unavailable_until_reset() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        rows.selections.insert(PLAYLIST_RULES.into(), "saved".into());
        rows.set_plugins(vec![rules_provider("saved", "2.0.0"), rules_provider("other", "1.2.0")]);
        let item = Item::Provider(0);
        let field = rows.get(item).unwrap();
        assert_eq!(raw(&field.value), tr("app-unavailable"));
        assert!(field.info.contains("saved"));
        assert!(field.resettable());
        assert!(rows.visible("modified", "").contains(&item));
        assert_eq!(rows.choices(item, &[]), [tr("settings-option-off"), "other"]);
        assert!(matches!(rows.change(field, None), Ok(Action::Route(key, None)) if key == PLAYLIST_RULES));
    }

    #[test]
    fn installing_an_earlier_plugin_keeps_the_same_plugin_and_field_selected() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), Vec::new());
        let echo = Installed {
            manifest: honeyamp_plugins::Manifest::parse(include_bytes!(
                "../../../../honeyamp-plugin-sdk/examples/echo.json"
            ))
            .unwrap(),
            digest: [1; 32],
            enabled: true,
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
            settings: Default::default(),
        };
        let mut first = echo.clone();
        first.manifest.id = "example.alpha".into();
        rows.set_plugins(vec![echo.clone()]);
        let installed = rows.visible("plugins", "");
        let plugin = rows.cursor(&installed, installed.iter().position(|&i| i == Item::Plugin(0)).unwrap());
        rows.set_plugins(vec![first, echo.clone()]);
        let installed = rows.visible("plugins", "");
        assert_eq!(installed[rows.position(&installed, plugin).unwrap()], Item::Plugin(1));
        let field = rows.cursor(&rows.visible("plugin:example.echo", ""), 0);
        rows.set_plugins(vec![echo]);
        let settings = rows.visible("general", "letter case");
        assert_eq!(settings[rows.position(&settings, field).unwrap()], Item::PluginSetting(0, 0));
        let installed = rows.visible("plugins", "");
        let plugin = rows.cursor(&installed, installed.iter().position(|&i| i == Item::Plugin(0)).unwrap());
        rows.set_plugins(vec![]);
        assert_eq!(rows.position(&rows.visible("plugins", ""), plugin), None);
    }

    #[test]
    fn plugin_fields_share_search_and_reset_without_using_config_keys() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), Vec::new());
        let manifest =
            honeyamp_plugins::Manifest::parse(include_bytes!("../../../../honeyamp-plugin-sdk/examples/echo.json"))
                .unwrap();
        rows.set_plugins(vec![Installed {
            manifest,
            digest: [1; 32],
            enabled: false,
            source: "local".into(),
            rollback: None,
            session: Some(1),
            queue_predecessors: vec![],
            settings: [("case".into(), Value::from("Uppercase"))].into(),
        }]);
        assert!(rows.visible("general", "archhaze24").contains(&Item::Plugin(0)));
        let installed = rows.visible("plugins", "");
        assert!(installed.ends_with(&[Item::Plugin(0), Item::Bundled(0), Item::Bundled(1), Item::AddPlugin]));
        let item = Item::PluginSetting(0, 0);
        assert!(rows.visible("plugin:example.echo", "").contains(&item));
        assert!(!rows.sections.iter().any(|s| s.starts_with("plugin:")));
        assert_eq!(rows.visible("general", "letter case"), [item]);
        assert_eq!(rows.visible("modified", ""), [item]);
        let field = rows.get(item).unwrap();
        assert!(rows.change(field, Some("unknown".into())).is_err());
        let Action::PluginSetting(reset) = rows.change(field, None).unwrap() else { panic!("wrong action") };
        let super::super::plugins::SettingEdit::Value { key, value, .. } = reset else { panic!() };
        assert_eq!(key, "case");
        assert!(value.is_none());
        rows.set_plugins(vec![]);
        assert!(rows.visible("modified", "").is_empty());
        assert!(!rows.sections.iter().any(|id| id.starts_with("plugin:")));
    }

    fn source(id: &str) -> honeyamp_plugins::registry::Source {
        honeyamp_plugins::registry::Source {
            id: id.into(),
            url: "https://example.org/plugins.json".into(),
            revision: 1,
            expires: u64::MAX,
            public_key: [0; 32],
            names: Default::default(),
            releases: vec![honeyamp_plugins::catalog::Release {
                id: "example.cloud".into(),
                version: "1.0.0".parse().unwrap(),
                url: "https://example.org/cloud.hamp".into(),
                size: 123,
                sha256: [0; 32],
            }],
        }
    }

    #[test]
    fn a_revoked_package_points_to_its_own_catalog_and_latest_usable_release() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let target = |rows: &Rows| rows.update_target("example.cloud", "test.catalog");
        assert_eq!(target(&rows), (PluginTab::Sources, Item::AddSource));
        assert_eq!(
            rows.update_target("example.cloud", honeyamp_plugins::registry::OFFICIAL_ID),
            (PluginTab::Catalog, Item::Official)
        );
        rows.sources = vec![source("other"), source("test.catalog")];
        let mut newer = rows.sources[1].releases[0].clone();
        newer.version.patch += 1;
        rows.sources[1].releases.push(newer);
        assert_eq!(target(&rows), (PluginTab::Catalog, Item::Release(1, 1)));
        rows.sources[1].expires = 0;
        assert_eq!(target(&rows), (PluginTab::Sources, Item::RefreshSource(1)));
        rows.sources[1].expires = u64::MAX;
        rows.sources[1].releases.clear();
        assert_eq!(target(&rows), (PluginTab::Sources, Item::RefreshSource(1)));
    }

    #[test]
    fn refresh_tracks_the_source_action_and_latest_visible_release_by_id() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        rows.sources = vec![source("test.catalog")];
        rows.plugin_tab = PluginTab::Sources;
        let actions = rows.visible("plugins", "");
        let refresh = rows.cursor(&actions, 1);
        let remove = rows.cursor(&actions, 2);
        let release = rows.cursor(&rows.visible("general", "example.cloud"), 0);

        let mut updated = source("test.catalog");
        let mut latest = updated.releases[0].clone();
        latest.version.patch += 1;
        updated.releases.push(latest);
        rows.sources = vec![source("other.catalog"), updated];
        let actions = rows.visible("plugins", "");
        assert_eq!(actions[rows.position(&actions, refresh).unwrap()], Item::RefreshSource(1));
        assert_eq!(actions[rows.position(&actions, remove).unwrap()], Item::RemoveSource(1));
        rows.plugin_tab = PluginTab::Catalog;
        let catalog = rows.visible("plugins", "");
        let index = rows.position(&catalog, release).unwrap();
        assert_eq!(catalog[index], Item::Release(1, 1));
        let release = rows.cursor(&catalog, index);
        rows.sources.pop();
        assert_eq!(rows.position(&rows.visible("plugins", ""), release), None);
    }

    #[test]
    fn search_includes_cached_catalog_packages() {
        let mut rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        rows.sources.push(source("test.catalog"));
        assert_eq!(rows.visible("general", "EXAMPLE.CLOUD"), [Item::Release(0, 0)]);
        assert_eq!(rows.visible("general", "test.catalog"), [Item::RefreshSource(0), Item::Release(0, 0)]);
        rows.plugin_tab = PluginTab::Sources;
        assert_eq!(rows.visible("plugins", ""), [Item::AddSource, Item::RefreshSource(0), Item::RemoveSource(0)]);
        rows.plugin_tab = PluginTab::Catalog;
        assert_eq!(rows.visible("plugins", ""), [Item::Official, Item::Release(0, 0)]);
        rows.sources[0].id = honeyamp_plugins::registry::OFFICIAL_ID.into();
        for pictures in [true, false] {
            let bundled = honeyamp_core::net::bundled_provider(pictures);
            let release = &mut rows.sources[0].releases[0];
            release.id = bundled.id.clone();
            release.version = bundled.version.clone();
            assert!(rows.visible("plugins", "").is_empty());
            assert!(!rows.visible("plugins", &bundled.id).contains(&Item::Release(0, 0)));
            rows.sources[0].releases[0].version.patch += 1;
            assert_eq!(rows.visible("plugins", ""), [Item::Release(0, 0)]);
            assert!(rows.visible("plugins", &bundled.name).contains(&Item::Release(0, 0)));
        }
    }
    #[test]
    fn network_lists_both_caches_and_edits_the_music_limit_as_an_integer() {
        use honeyamp_core::media_cache::CacheKind;
        let rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        assert!(
            rows.visible("network", "")
                .ends_with(&[Item::ClearCache(CacheKind::Audio), Item::ClearCache(CacheKind::Metadata)])
        );
        let item = Item::Scalar(Preference::AudioCache);
        assert_eq!(rows.visible("general", "network.audio_cache_gib"), [item]);
        let field = rows.get(item).unwrap();
        assert_eq!(field.value, SettingValue::Integer(5));
        let Action::Edit(edit) = field.change(Some("0".into())).unwrap() else { panic!() };
        assert_eq!(edit.value, Some(SettingValue::Integer(0)));
        assert!(field.change(Some("0.5".into())).is_err());
    }

    #[test]
    fn search_includes_config_paths_and_omits_actions() {
        let rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        assert_eq!(rows.visible("general", " PLAYBACK.PREAMP_DB "), [Item::Scalar(Preference::PreampDb)]);
        assert!(rows.visible("general", "missing.key").is_empty());
        assert_eq!(rows.visible("general", "").last(), Some(&Item::Setup));
        assert!(rows.visible("modified", "").is_empty());
    }

    #[test]
    fn sound_preset_is_a_searchable_audio_choice_outside_config_resets() {
        let rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let item = Item::SoundPreset;
        let audio = rows.visible("audio", "");
        assert!(audio.contains(&item));
        for query in ["EQ", "sound preset", tr("sound-equalizer")] {
            assert!(rows.visible("general", query).contains(&item));
        }
        let field = rows.get(item).unwrap();
        assert!(matches!(field.kind, PreferenceKind::Choice(_)));
        assert!(!field.resettable());
        assert!(!rows.visible("modified", "").contains(&item));
    }

    #[test]
    fn each_permission_has_one_modified_row_and_its_own_page() {
        let rows = Rows::new(&Config::default(), Some([true, false]), vec![]);
        assert_eq!(rows.visible("modified", ""), [Item::Permission(0)]);
        assert_eq!(rows.visible("lrclib", ""), [Item::Permission(0), Item::BundledDetails(0)]);
        assert_eq!(rows.visible("pictures", ""), [Item::Permission(1), Item::BundledDetails(1)]);
        assert!(rows.sections.iter().all(|s| !PLUGINS.contains(&s.as_str())));
        let expected = vec![Item::Bundled(0), Item::Bundled(1), Item::AddPlugin];
        assert_eq!(rows.visible("plugins", ""), expected);
    }

    #[test]
    fn reset_preferences_only_appears_for_changes_it_can_revert() {
        let mut config = Config::default();
        config.appearance.waveform = !config.appearance.waveform;
        let rows = Rows::new(&config, Some([false; 2]), vec![]);
        assert_eq!(rows.visible("modified", ""), [Item::ResetAll, Item::Scalar(Preference::Waveform)]);
        assert!(rows.fields.iter().all(|field| !field.name.is_empty() && !field.info.is_empty()));
    }
}
