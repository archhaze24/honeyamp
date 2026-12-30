//! Input devices describe their bindings, never the text or markup of a hint.
use gpui::{App, Global, SharedString};
use honeyamp_core::{keymap::Context, keys::KeyStroke};
use honeyamp_plugins::native::ActionStop;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

type Bindings = BTreeMap<String, SharedString>;

#[derive(Default, PartialEq, Eq)]
pub(crate) struct Buttons {
    general: Bindings,
    editing: Option<Bindings>,
}

impl Buttons {
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let map = value.as_object().filter(|map| map.len() <= 80)?;
        let ps = match map.get("layout")?.as_str()? {
            "ps" => true,
            "xbox" => false,
            _ => return None,
        };
        let bindings = |map: &serde_json::Map<String, Value>| {
            let mut buttons = Bindings::new();
            for (binding, code) in map {
                if matches!(binding.as_str(), "layout" | "editing") || binding.len() > 128 {
                    continue;
                }
                if let Some(label) = code.as_str().and_then(|code| button(code, ps)) {
                    buttons.insert(binding.clone(), label);
                }
            }
            buttons
        };
        let general = bindings(map);
        let editing = match map.get("editing") {
            Some(fields) => Some(bindings(fields.as_object().filter(|map| map.len() <= 80)?)),
            None => None,
        };
        (!general.is_empty() || editing.as_ref().is_some_and(|map| !map.is_empty()))
            .then_some(Self { general, editing })
    }

    // The key that opened a field can also supply its first set of hints.
    // An empty field map explicitly hides every general shortcut.
    fn bindings(&self, editing: bool) -> &Bindings {
        if editing { self.editing.as_ref().unwrap_or(&self.general) } else { &self.general }
    }

    fn lookup(&self, context: Context, strokes: &[KeyStroke]) -> Option<SharedString> {
        let buttons = self.bindings(context.is_text_input());
        let mut binding = String::new();
        for stroke in strokes {
            if !binding.is_empty() {
                binding.push(' ');
            }
            let m = stroke.modifiers;
            for (held, name) in [(m.cmd, "cmd+"), (m.ctrl, "ctrl+"), (m.alt, "alt+"), (m.shift, "shift+")] {
                if held {
                    binding.push_str(name);
                }
            }
            binding.push_str(&stroke.key_name());
        }
        buttons
            .get(&binding)
            .or_else(|| {
                let modifier = if cfg!(target_os = "macos") { "cmd+" } else { "alt+" };
                buttons.get(&binding.replace(modifier, "app+"))
            })
            .cloned()
    }
}

fn button(code: &str, ps: bool) -> Option<SharedString> {
    let choose = |sony, xbox| if ps { sony } else { xbox };
    let (prefix, key) = if let Some(key) = code.strip_prefix("with-") {
        (choose("Share + ", "View + "), key)
    } else if let Some(key) = code.strip_prefix("hold-") {
        ("◷ ", key)
    } else {
        ("", code)
    };
    let cap = match key {
        "a" => choose("✕", "Ⓐ"),
        "b" => choose("○", "Ⓑ"),
        "x" => choose("□", "Ⓧ"),
        "y" => choose("△", "Ⓨ"),
        "start" => choose("Options", "☰"),
        "back" => choose("Share", "View"),
        "lb" => choose("L1", "LB"),
        "rb" => choose("R1", "RB"),
        "lt" => choose("L2", "LT"),
        "rt" => choose("R2", "RT"),
        "ls" => choose("L3", "LS"),
        "rs" => choose("R3", "RS"),
        "up" => "▲",
        "down" => "▼",
        "left" => "◀",
        "right" => "▶",
        "l-up" => "L↑",
        "l-down" => "L↓",
        "l-left" => "L←",
        "l-right" => "L→",
        "r-up" => "R↑",
        "r-down" => "R↓",
        "r-left" => "R←",
        "r-right" => "R→",
        _ => return None,
    };
    Some(format!("{prefix}{cap}").into())
}

#[derive(Default)]
struct State {
    current: Option<(Arc<ActionStop>, Buttons)>,
    dispatching: Option<Arc<ActionStop>>,
}
impl Global for State {}

pub(crate) fn active(cx: &App) -> bool {
    cx.try_global::<State>().is_some_and(|s| s.current.is_some())
}

pub(crate) fn hint(cx: &App, context: Context, strokes: &[KeyStroke]) -> Option<SharedString> {
    cx.try_global::<State>()?.current.as_ref()?.1.lookup(context, strokes)
}

pub(crate) fn binding(cx: &App, editing: bool, name: &str) -> Option<SharedString> {
    cx.try_global::<State>()?.current.as_ref()?.1.bindings(editing).get(name).cloned()
}

fn refresh(cx: &mut App) {
    cx.defer(|cx| {
        if let Some(main) = crate::app::main_window(cx) {
            let _ = main.update(cx, |view, _, cx| view.refresh_input_hints(cx));
        }
        if let Some(popup) = crate::app::popup_handle(cx) {
            let _ = popup.update(cx, |view, _, cx| view.refresh_shortcuts(cx));
        }
        cx.refresh_windows();
    });
}

pub(crate) fn use_buttons(owner: &Arc<ActionStop>, buttons: Buttons, cx: &mut App) {
    let state = cx.default_global::<State>();
    if !state.current.as_ref().is_some_and(|(old, map)| Arc::ptr_eq(old, owner) && *map == buttons) {
        state.current = Some((owner.clone(), buttons));
        refresh(cx);
    }
}

pub(crate) fn finish(owner: &Arc<ActionStop>, cx: &mut App) {
    if cx.try_global::<State>().and_then(|s| s.current.as_ref()).is_some_and(|(old, _)| Arc::ptr_eq(old, owner)) {
        keyboard(cx);
    }
}

fn keyboard(cx: &mut App) {
    if active(cx) && sender(cx).is_none() {
        cx.global_mut::<State>().current = None;
        refresh(cx);
    }
}

pub(crate) fn install(cx: &mut App) {
    cx.intercept_keystrokes(|_, _, cx| keyboard(cx)).detach();
}

// Hints outlive the press and are optional. Only dispatch identifies a key's sender.
pub(crate) fn sender(cx: &App) -> Option<&Arc<ActionStop>> {
    cx.try_global::<State>()?.dispatching.as_ref()
}

pub(crate) fn dispatch(owner: &Arc<ActionStop>, cx: &mut App, send: impl FnOnce(&mut App) -> bool) -> bool {
    let previous = cx.default_global::<State>().dispatching.replace(owner.clone());
    let accepted = send(cx);
    cx.global_mut::<State>().dispatching = previous;
    accepted
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::keys::{Key, Modifiers};
    use serde_json::json;

    #[test]
    fn fields_only_offer_bindings_that_work_while_typing() {
        let map = Buttons::parse(&json!({
            "layout":"ps", "shift+enter":"start", "f2":"y",
            "editing":{"shift+enter":"lb", "f2":"fake", "enter":"a"}
        }))
        .unwrap();
        let play = [KeyStroke::new(Modifiers { shift: true, ..Modifiers::NONE }, Key::Enter)];
        let rename = [KeyStroke::plain(Key::F(2))];
        for field in [Context::Search, Context::CommandLine, Context::Filter] {
            assert_eq!(map.lookup(field, &play).as_deref(), Some("L1"));
            assert_eq!(map.lookup(field, &[KeyStroke::plain(Key::Enter)]).as_deref(), Some("✕"));
            assert!(map.lookup(field, &rename).is_none());
        }
        assert_eq!(map.lookup(Context::Album, &play).as_deref(), Some("Options"));
        assert_eq!(map.lookup(Context::Queue, &rename).as_deref(), Some("△"));
    }

    #[test]
    fn only_a_missing_field_map_inherits_the_general_bindings() {
        let enter = [KeyStroke::plain(Key::Enter)];
        let mut spec = json!({"layout":"xbox", "enter":"a"});
        assert_eq!(Buttons::parse(&spec).unwrap().lookup(Context::Search, &enter).as_deref(), Some("Ⓐ"));
        spec["editing"] = json!({});
        assert!(Buttons::parse(&spec).unwrap().lookup(Context::Search, &enter).is_none());
        spec["editing"] = json!("anything");
        assert!(Buttons::parse(&spec).is_none());
        spec["editing"] = json!({});
        for i in 0..81 {
            spec["editing"][format!("k{i}")] = json!("a");
        }
        assert!(Buttons::parse(&spec).is_none());
    }

    #[test]
    fn hints_follow_remaps_and_reject_arbitrary_labels() {
        let map = Buttons::parse(&json!({"layout":"ps","enter":"y","g t":"rb","escape":"fake"})).unwrap();
        assert_eq!(map.lookup(Context::Grid, &[KeyStroke::plain(Key::Enter)]).as_deref(), Some("△"));
        assert_eq!(
            map.lookup(Context::Grid, &['g', 't'].map(|c| KeyStroke::plain(Key::Char(c)))).as_deref(),
            Some("R1")
        );
        assert!(map.lookup(Context::Grid, &[KeyStroke::plain(Key::Escape)]).is_none());
        assert!(Buttons::parse(&json!({"layout":"unknown","enter":"a"})).is_none());
    }
}
