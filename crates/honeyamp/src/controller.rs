//! Input devices describe their bindings, never the text or markup of a hint.
use gpui::{App, Global, SharedString};
use honeyamp_core::keys::KeyStroke;
use honeyamp_plugins::native::ActionStop;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default, PartialEq, Eq)]
pub(crate) struct Buttons(BTreeMap<String, SharedString>);

impl Buttons {
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let map = value.as_object().filter(|map| map.len() <= 80)?;
        let ps = match map.get("layout")?.as_str()? {
            "ps" => true,
            "xbox" => false,
            _ => return None,
        };
        let mut buttons = BTreeMap::new();
        for (binding, code) in map {
            if binding == "layout" || binding.len() > 128 {
                continue;
            }
            if let Some(label) = code.as_str().and_then(|code| button(code, ps)) {
                buttons.insert(binding.clone(), label);
            }
        }
        (!buttons.is_empty()).then_some(Self(buttons))
    }

    fn lookup(&self, strokes: &[KeyStroke]) -> Option<SharedString> {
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
        self.0
            .get(&binding)
            .or_else(|| {
                let modifier = if cfg!(target_os = "macos") { "cmd+" } else { "alt+" };
                self.0.get(&binding.replace(modifier, "app+"))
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
    dispatching: bool,
}
impl Global for State {}

pub(crate) fn active(cx: &App) -> bool {
    cx.try_global::<State>().is_some_and(|s| s.current.is_some())
}

pub(crate) fn hint(cx: &App, strokes: &[KeyStroke]) -> Option<SharedString> {
    cx.try_global::<State>()?.current.as_ref()?.1.lookup(strokes)
}

pub(crate) fn binding(cx: &App, name: &str) -> Option<SharedString> {
    cx.try_global::<State>()?.current.as_ref()?.1.0.get(name).cloned()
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
    if active(cx) && !cx.global::<State>().dispatching {
        cx.global_mut::<State>().current = None;
        refresh(cx);
    }
}

pub(crate) fn install(cx: &mut App) {
    cx.intercept_keystrokes(|_, _, cx| keyboard(cx)).detach();
}

pub(crate) fn dispatch(cx: &mut App, send: impl FnOnce(&mut App) -> bool) -> bool {
    cx.default_global::<State>().dispatching = true;
    let accepted = send(cx);
    cx.global_mut::<State>().dispatching = false;
    accepted
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::keys::Key;
    use serde_json::json;

    #[test]
    fn hints_follow_remaps_and_reject_arbitrary_labels() {
        let map = Buttons::parse(&json!({"layout":"ps","enter":"y","g t":"rb","escape":"fake"})).unwrap();
        assert_eq!(map.lookup(&[KeyStroke::plain(Key::Enter)]).as_deref(), Some("△"));
        assert_eq!(map.lookup(&['g', 't'].map(|c| KeyStroke::plain(Key::Char(c)))).as_deref(), Some("R1"));
        assert!(map.lookup(&[KeyStroke::plain(Key::Escape)]).is_none());
        assert!(Buttons::parse(&json!({"layout":"unknown","enter":"a"})).is_none());
    }
}
