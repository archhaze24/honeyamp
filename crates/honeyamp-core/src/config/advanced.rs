//! Keyboard shortcuts and link templates edited from Settings.

use std::path::Path;

use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use super::{
    Config, ConfigError, ConfigProblem, LoadedConfig, PreferenceKind, SettingValue, default_popup_hotkey, edit,
};
use crate::command::Command;
use crate::keymap::{Context, DEFAULT_LEADER};
use crate::keys::{KeySequence, KeyStroke};

/// A shortcut, link field or link action in display order.
#[derive(Clone, Debug, PartialEq)]
pub struct AdvancedSetting {
    pub key: String,
    pub category: &'static str,
    pub kind: PreferenceKind,
    pub value: SettingValue,
    pub default: SettingValue,
}

fn field(category: &'static str, key: &str, value: &str, default: &str) -> AdvancedSetting {
    AdvancedSetting {
        key: key.into(),
        category,
        kind: PreferenceKind::Text,
        value: SettingValue::Text(value.into()),
        default: SettingValue::Text(default.into()),
    }
}

fn shortcuts() -> [(&'static str, Command, &'static str); 3] {
    [
        ("global-search", Command::ToggleSearchPopup, default_popup_hotkey().0),
        ("command", Command::CommandLine, ":"),
        ("help", Command::Help(None), "?"),
    ]
}

fn primary(config: &Config, command: &Command, default: &str) -> String {
    if *command == Command::ToggleSearchPopup {
        return config
            .hotkeys
            .bindings()
            .find(|(_, cmd)| *cmd == command)
            .map(|(key, _)| key.to_string())
            .unwrap_or_default();
    }
    // The portable app shortcut for the palette is independent of its ":" binding.
    let alternate = config.keymap.resolve("<D-S-p>").ok();
    config
        .keymap
        .bindings(Context::Global)
        .filter(|(keys, cmd)| {
            *cmd == command && !(*command == Command::CommandLine && Some(*keys) == alternate.as_ref())
        })
        .map(|(keys, _)| keys.to_string())
        .min_by_key(|keys| keys != default)
        .unwrap_or_default()
}

/// Shortcut rows followed by the fields of each link in file order.
pub fn advanced_settings(config: &Config) -> Vec<AdvancedSetting> {
    let mut rows = Vec::new();
    for (key, command, default) in shortcuts() {
        rows.push(field("keyboard", key, &primary(config, &command, default), default));
    }
    rows.push(field("keyboard", "leader", &config.keymap.leader().to_string(), DEFAULT_LEADER));
    if let Some(modifier) = config.keymap.command_modifier() {
        rows.push(AdvancedSetting {
            kind: PreferenceKind::Choice(&["alt", "ctrl", "super"]),
            ..field("keyboard", "modifier", modifier, "alt")
        });
    }
    for (i, link) in config.links.iter().enumerate() {
        rows.push(field("links", &format!("link-label:{i}"), &link.label, ""));
        rows.push(field("links", &format!("link-url:{i}"), link.url.as_str(), ""));
        rows.push(field("links", &format!("link-remove:{i}"), &link.label, ""));
    }
    rows.push(field("links", "link-add", "", ""));
    rows
}

fn invalid(message: impl ToString) -> ConfigError {
    ConfigError::Invalid { location: None, problem: ConfigProblem::Value(message.to_string()) }
}

fn put(table: &mut dyn TableLike, key: &str, text: &str) {
    let mut value = Value::from(text);
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        *value.decor_mut() = old.decor().clone();
        *old = value;
    } else {
        table.insert(key, Item::Value(value));
    }
}

fn global_bindings(doc: &mut DocumentMut) -> Result<&mut dyn TableLike, ConfigError> {
    let map = doc.entry("keymap").or_insert_with(toml_edit::table);
    let inline = map.is_inline_table();
    let table = map.as_table_like_mut().ok_or_else(|| invalid("Expected keymap"))?;
    if !table.contains_key("global") {
        let global = if inline { Item::Value(Value::InlineTable(InlineTable::new())) } else { toml_edit::table() };
        table.insert("global", global);
    }
    table.get_mut("global").and_then(Item::as_table_like_mut).ok_or_else(|| invalid("Expected global bindings"))
}

fn binding(config: &Config, hotkey: bool, text: &str) -> Result<KeySequence, ConfigError> {
    if hotkey {
        Ok(KeySequence(vec![text.parse::<KeyStroke>().map_err(invalid)?]))
    } else {
        config.keymap.resolve(text).map_err(invalid)
    }
}

fn check_free(config: &Config, hotkey: bool, keys: &KeySequence) -> Result<(), ConfigError> {
    let conflict = if hotkey {
        config.hotkeys.get(&keys.0[0])
    } else {
        Context::ALL.into_iter().filter(|context| !context.is_text_input()).find_map(|context| {
            config
                .keymap
                .bindings(context)
                .find(|(other, _)| other.0.starts_with(&keys.0) || keys.0.starts_with(&other.0))
                .map(|(_, command)| command)
        })
    };
    if let Some(command) = conflict {
        return Err(invalid(format!("{keys} conflicts with {}", command.name())));
    }
    Ok(())
}

fn rebind(
    doc: &mut DocumentMut,
    config: &Config,
    command: &Command,
    default: &str,
    text: &str,
) -> Result<(), ConfigError> {
    let hotkey = *command == Command::ToggleSearchPopup;
    let previous = primary(config, command, default);
    let resolve = |text: &str| binding(config, hotkey, text);
    let next = resolve(text)?;
    if !previous.is_empty() && resolve(&previous)? == next {
        return Ok(());
    }
    check_free(config, hotkey, &next)?;
    let table = if hotkey {
        doc.entry("hotkeys")
            .or_insert_with(toml_edit::table)
            .as_table_like_mut()
            .ok_or_else(|| invalid("Expected hotkeys"))?
    } else {
        global_bindings(doc)?
    };
    // Match the source spelling even when the displayed key resolves a leader or modifier.
    let source_key = |name: &str| -> Result<String, ConfigError> {
        let target = resolve(name)?;
        let mut matches = table.iter().filter(|(key, _)| resolve(key).as_ref().ok() == Some(&target));
        let found = matches.next().map(|(key, _)| key.to_owned());
        if matches.next().is_some() {
            return Err(invalid(format!("Multiple bindings resolve to {target}")));
        }
        Ok(found.unwrap_or_else(|| name.into()))
    };
    let target = source_key(text)?;
    let old = (!previous.is_empty()).then(|| source_key(&previous)).transpose()?;
    if let Some(old) = old {
        put(table, &old, "");
    }
    put(table, &target, command.name());
    let updated = Config::from_toml(&doc.to_string())?.config;
    if primary(&updated, command, default) != next.to_string() {
        return Err(invalid("Multiple shortcuts for this command. Edit the bindings in config.toml."));
    }
    Ok(())
}

fn keyboard(doc: &mut DocumentMut, key: &str, value: Option<&str>) -> Result<(), ConfigError> {
    let config = Config::from_toml(&doc.to_string())?.config;
    if let Some((_, command, default)) = shortcuts().into_iter().find(|(name, _, _)| *name == key) {
        return rebind(doc, &config, &command, default, value.unwrap_or(default));
    }
    let (name, default) = match key {
        "leader" => ("leader", DEFAULT_LEADER),
        "modifier" if config.keymap.command_modifier().is_some() => ("command-modifier", "alt"),
        _ => return Err(invalid("Unknown keyboard setting")),
    };
    let table = doc
        .entry("keymap")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| invalid("Expected keymap"))?;
    put(table, name, value.unwrap_or(default));
    let updated = Config::from_toml(&doc.to_string())?.config;
    if updated.keymap.leader() != config.keymap.leader() {
        let leader = updated.keymap.leader();
        for context in Context::ALL.into_iter().filter(|context| !context.is_text_input()) {
            if config.keymap.bindings(context).any(|(keys, _)| keys.0.first() == Some(&leader)) {
                return Err(invalid(format!("{leader} is already in use")));
            }
        }
    }
    // A changed modifier may collapse two separately written shortcuts into one.
    for context in Context::ALL {
        let Some(bindings) = doc["keymap"].get(context.name()).and_then(Item::as_table_like) else { continue };
        let mut seen = std::collections::BTreeMap::new();
        for (text, _) in bindings.iter() {
            let keys = updated.keymap.resolve(text).map_err(invalid)?;
            let previous = config.keymap.resolve(text).map_err(invalid)?;
            if seen.insert(keys.clone(), previous.clone()).is_some_and(|old| old != previous) {
                return Err(invalid(format!("Multiple bindings resolve to {keys}")));
            }
        }
    }
    Ok(())
}

fn required(value: Option<&str>) -> Result<&str, ConfigError> {
    value.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| invalid("A link needs a label and a URL"))
}

fn link(doc: &mut DocumentMut, key: &str, value: Option<&str>) -> Result<(), ConfigError> {
    if key == "link-add" {
        let (label, url) =
            required(value)?.split_once('\n').ok_or_else(|| invalid("A link needs a label and a URL"))?;
        let label = required(Some(label))?;
        let url = required(Some(url))?;
        let links = doc.entry("links").or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()));
        if let Some(array) = links.as_array_mut() {
            let mut item = InlineTable::new();
            item.insert("label", Value::from(label));
            item.insert("url", Value::from(url));
            array.push(item);
        } else {
            let mut item = Table::new();
            put(&mut item, "label", label);
            put(&mut item, "url", url);
            links.as_array_of_tables_mut().ok_or_else(|| invalid("Expected a list of links"))?.push(item);
        }
        return Ok(());
    }

    let (operation, index) = key.split_once(':').ok_or_else(|| invalid("Missing link index"))?;
    let index = index.parse::<usize>().map_err(invalid)?;
    let missing = || invalid("Link no longer exists");
    let links = doc.get_mut("links").ok_or_else(missing)?;
    let remove = operation == "link-remove" && value.is_none();
    let table: &mut dyn TableLike = if let Some(array) = links.as_array_of_tables_mut() {
        let item = array.get_mut(index).ok_or_else(missing)?;
        if remove {
            array.remove(index);
            return Ok(());
        }
        item
    } else {
        let array = links.as_array_mut().ok_or_else(missing)?;
        let item = array.get_mut(index).and_then(Value::as_inline_table_mut).ok_or_else(missing)?;
        if remove {
            array.remove(index);
            return Ok(());
        }
        item
    };
    let field = match operation {
        "link-label" => "label",
        "link-url" => "url",
        _ => return Err(invalid("Unknown link setting")),
    };
    put(table, field, required(value)?);
    Ok(())
}

/// Edit a shortcut or one zero-based link field. A missing value resets a
/// shortcut or removes a link via "link-remove:N". "link-add" takes a label
/// and URL separated by a newline. Validation precedes file replacement.
pub fn edit_advanced(path: &Path, key: &str, value: Option<&str>) -> Result<LoadedConfig, ConfigError> {
    edit_advanced_checked(path, &Config::load(path)?.config, key, value)
}

/// Check the displayed list before editing a link by index or rebinding a key.
pub fn edit_advanced_checked(
    path: &Path,
    original: &Config,
    key: &str,
    value: Option<&str>,
) -> Result<LoadedConfig, ConfigError> {
    let (loaded, _) = edit::edit_file(path, |doc| {
        let current = Config::from_toml(&doc.to_string())?.config;
        if (key.starts_with("link-") && current.links != original.links)
            || (!key.starts_with("link-") && (current.keymap != original.keymap || current.hotkeys != original.hotkeys))
        {
            return Err(invalid("The config changed. Reopen Settings and try again."));
        }
        if key.starts_with("link-") {
            link(doc, key, value)?;
        } else {
            keyboard(doc, key, value.map(str::trim))?;
        }
        Ok(true)
    })?;
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn value(config: &Config, key: &str) -> String {
        let row = advanced_settings(config).into_iter().find(|row| row.key == key).unwrap();
        let SettingValue::Text(text) = row.value else { panic!("expected text") };
        text
    }

    #[test]
    fn stale_link_indices_never_target_a_different_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let old = edit_advanced(&path, "link-add", Some("Search\nhttps://example.org")).unwrap().config;
        edit_advanced(&path, "link-label:0", Some("Changed")).unwrap();
        assert!(edit_advanced_checked(&path, &old, "link-remove:0", None).is_err());
        assert_eq!(Config::load(&path).unwrap().config.links[0].label, "Changed");
    }

    #[test]
    fn fresh_settings_create_valid_tables_and_reset_respects_an_occupied_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        edit_advanced(&path, "command", Some("<F16>")).unwrap();
        let config = edit_advanced(&path, "link-add", Some("One\nhttps://one/{artist}")).unwrap().config;
        assert_eq!(value(&config, "link-label:0"), "One");
        assert_eq!(value(&config, "command"), "<F16>");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("[keymap.global]") && text.contains("[[links]]"));

        let custom = "[keymap.global]\n\":\" = \"stop\"\n\"<F16>\" = \"command-palette\"\n";
        fs::write(&path, custom).unwrap();
        assert!(edit_advanced(&path, "command", None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), custom);
    }

    #[test]
    fn shortcut_changes_keep_other_bindings_and_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let original = r#"# Shortcuts
[hotkeys]
"<F14>" = "play-pause"
[keymap.global]
"?" = "help" # help
"<F18>" = "next"
"#;
        fs::write(&path, original).unwrap();
        for (key, conflict) in [("global-search", "<F14>"), ("command", "j"), ("help", "<F18>"), ("leader", "g")] {
            assert!(edit_advanced(&path, key, Some(conflict)).is_err(), "{key}");
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        for (key, shortcut) in
            [("global-search", "<F15>"), ("command", "<F16>"), ("help", "<F17>"), ("leader", "<F19>")]
        {
            let config = edit_advanced(&path, key, Some(shortcut)).unwrap().config;
            assert_eq!(value(&config, key), shortcut);
        }
        let config = Config::load(&path).unwrap().config;
        assert_eq!(config.hotkeys.get(&"<F14>".parse().unwrap()), Some(&Command::PlayPause));
        assert_eq!(config.hotkeys.get(&default_popup_hotkey().0.parse().unwrap()), None);
        let alternate = config.keymap.resolve("<D-S-p>").unwrap();
        assert!(
            config
                .keymap
                .bindings(Context::Global)
                .any(|(keys, cmd)| *keys == alternate && *cmd == Command::CommandLine)
        );
        for key in ["global-search", "command", "help", "leader"] {
            let config = edit_advanced(&path, key, None).unwrap().config;
            assert_eq!(value(&config, key), value(&Config::default(), key));
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Shortcuts") && text.contains("# help") && text.contains("\"<F18>\" = \"next\""));
    }

    #[test]
    fn modifier_and_leader_follow_the_real_keymap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        if cfg!(target_os = "macos") {
            assert!(advanced_settings(&Config::default()).iter().all(|row| row.key != "modifier"));
            assert!(edit_advanced(&path, "modifier", Some("alt")).is_err());
            return;
        }
        for modifier in ["super", "ctrl", "alt"] {
            let config = edit_advanced(&path, "modifier", Some(modifier)).unwrap().config;
            assert_eq!(value(&config, "modifier"), modifier);
        }
        let original = "[keymap.global]\n\"<D-F13>\" = \"stop\"\n\"<C-F13>\" = \"next\"\n";
        fs::write(&path, original).unwrap();
        assert!(edit_advanced(&path, "modifier", Some("ctrl")).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn links_can_be_added_changed_and_removed_in_both_table_styles() {
        for original in [
            "[[links]]\nlabel = 'One' # keep\nurl = 'https://one/{title}'\n",
            "links = [{label = 'One', url = 'https://one/{title}'}] # keep\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, original).unwrap();
            edit_advanced(&path, "link-add", Some("Two\nhttps://two/{artist}")).unwrap();
            edit_advanced(&path, "link-label:0", Some("Edited")).unwrap();
            let config = edit_advanced(&path, "link-url:1", Some("https://two/{album}")).unwrap().config;
            assert_eq!(value(&config, "link-label:0"), "Edited");
            assert_eq!(value(&config, "link-url:1"), "https://two/{album}");
            let unchanged = fs::read_to_string(&path).unwrap();
            assert!(unchanged.contains("# keep"));
            assert!(edit_advanced(&path, "link-url:0", Some("https://one/{typo}")).is_err());
            assert!(edit_advanced(&path, "link-remove:9", None).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), unchanged);
            let config = edit_advanced(&path, "link-remove:0", None).unwrap().config;
            assert_eq!(config.links.len(), 1);
            assert_eq!(value(&config, "link-label:0"), "Two");
            assert!(edit_advanced(&path, "link-remove:0", None).unwrap().config.links.is_empty());
        }
    }
}
