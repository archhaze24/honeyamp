//! The user documentation in `docs/` names every command and every setting, so that a
//! command or a config key added later cannot be left undocumented unnoticed.

use std::path::PathBuf;

use honeyamp_core::command::commands;
use honeyamp_core::config::default_config_text;
use honeyamp_core::keymap::Context;

fn doc(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// Whether `text` holds `name` as inline code, alone or at the start of a usage
/// (`` `seek` `` or `` `seek <+SECS>` ``).
fn mentions(text: &str, name: &str) -> bool {
    text.contains(&format!("`{name}`")) || text.contains(&format!("`{name} "))
}

#[test]
fn every_command_and_alias_is_in_commands_md() {
    let text = doc("commands.md");
    let missing: Vec<&str> = commands()
        .iter()
        .flat_map(|spec| std::iter::once(spec.name).chain(spec.aliases.iter().copied()))
        .filter(|name| !mentions(&text, name))
        .collect();
    assert!(missing.is_empty(), "docs/commands.md does not mention {missing:?}");
}

#[test]
fn every_setting_of_the_default_config_is_in_configuration_md() {
    let text = doc("configuration.md");
    let config: toml::Table = default_config_text().parse().expect("the default config is valid TOML");
    let mut missing = Vec::new();
    for (section, value) in &config {
        let heading = match value {
            toml::Value::Array(_) => format!("`[[{section}]]`"),
            _ => format!("`[{section}]`"),
        };
        if !text.contains(&heading) {
            missing.push(heading);
        }
        // `[hotkeys]` holds bindings, not settings: its keys are keys of the keyboard.
        if section == "hotkeys" {
            continue;
        }
        let tables: Vec<&toml::Table> = match value {
            toml::Value::Table(table) => vec![table],
            toml::Value::Array(items) => items.iter().filter_map(toml::Value::as_table).collect(),
            _ => Vec::new(),
        };
        for key in tables.iter().flat_map(|table| table.keys()) {
            if !mentions(&text, key) {
                missing.push(format!("{section}.{key}"));
            }
        }
    }
    missing.dedup();
    assert!(missing.is_empty(), "docs/configuration.md does not mention {missing:?}");
}

#[test]
fn every_keymap_context_is_in_configuration_md() {
    let text = doc("configuration.md");
    let missing: Vec<String> = Context::ALL
        .iter()
        .map(|context| format!("`[keymap.{}]`", context.name()))
        .filter(|table| !text.contains(table))
        .collect();
    assert!(missing.is_empty(), "docs/configuration.md does not mention {missing:?}");
}
