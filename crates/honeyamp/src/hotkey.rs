//! Global hotkeys: the keys of the config's `[hotkeys]` table, which work while other
//! applications have the focus. Option+Space opens the search popup by default on macOS.
//! On Linux and Windows the default is Ctrl+Alt+Space.
//!
//! - X11: register only the configured key combinations on the root window.
//!   The listener sleeps until the X server sends an event.
//! - macOS and Windows: the `global-hotkey` crate (Carbon hotkeys on macOS,
//!   `RegisterHotKey` on Windows). On Windows the media keys (Play/Pause,
//!   Next, Previous, Stop) are registered the same way, as honeyamp does not offer
//!   itself to the system's media controls there.
//! - Wayland: the GlobalShortcuts interface of the desktop portal, where the desktop
//!   offers it; it may ask the user to confirm the keys. The search popup keeps its
//!   existing shortcut id (`toggle-search-popup`) for compositor bindings such as
//!   Hyprland's `<app id>:<id>`. Where the portal is missing, the user
//!   binds `honeyamp search-popup` or `honeyamp cmd <command>` to keys in the
//!   compositor instead.
//!
//! Registration is best effort: a hotkey that cannot be registered is logged and the
//! app runs without it. A changed `[hotkeys]` table takes effect at the next start.

use gpui::App;
use honeyamp_core::command::Command;
use honeyamp_core::config::Hotkeys;
use honeyamp_core::keys::{Key, KeyStroke};

use crate::app::AppEvent;
#[cfg(not(target_os = "linux"))]
use crate::dispatch::{Action, Origin};
use crate::log;

#[cfg(target_os = "linux")]
mod x11;

/// Keeps the hotkeys registered; dropping it unregisters them.
pub(crate) struct HotkeyGuard {
    #[cfg(target_os = "linux")]
    _listener: gpui::Task<()>,
    #[cfg(not(target_os = "linux"))]
    _manager: global_hotkey::GlobalHotKeyManager,
}

/// The media keys, which honeyamp registers like hotkeys where the system's media
/// controls do not reach it (Windows), and the commands they run.
#[cfg(target_os = "windows")]
const MEDIA_KEYS: [(&str, Command); 4] = [
    ("MediaPlayPause", Command::PlayPause),
    ("MediaTrackNext", Command::Next),
    ("MediaTrackPrevious", Command::Previous),
    ("MediaStop", Command::Stop),
];
#[cfg(all(not(target_os = "windows"), any(test, not(target_os = "linux"))))]
const MEDIA_KEYS: [(&str, Command); 0] = [];

/// Registers the hotkeys. Runs on the main thread: the macOS backend installs its
/// handler there.
pub(crate) fn register(
    hotkeys: &Hotkeys,
    events: async_channel::Sender<AppEvent>,
    cx: &mut App,
) -> Option<HotkeyGuard> {
    let bindings: Vec<(KeyStroke, Command)> =
        hotkeys.bindings().map(|(key, command)| (*key, command.clone())).collect();
    // Windows registers the media keys even without hotkeys.
    if bindings.is_empty() && !cfg!(target_os = "windows") {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        use gpui::AppContext as _;
        if cx.compositor_name() == "Wayland" {
            let executor = cx.background_executor().clone();
            cx.background_spawn(portal::run(bindings, events, executor)).detach();
            return None;
        }
        let listener = cx.background_spawn(async move {
            if let Err(error) = x11::listen(bindings, events).await {
                log::warn(format_args!("no global hotkeys: {error}"));
            }
        });
        Some(HotkeyGuard { _listener: listener })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        match native(&bindings, events) {
            Ok(manager) => Some(HotkeyGuard { _manager: manager }),
            Err(error) => {
                log::warn(format_args!("no global hotkeys: {error}"));
                None
            }
        }
    }
}

/// A key in the notation of the `global-hotkey` crate, such as `alt+space`, or `None`
/// for a key it has no name for.
#[cfg(any(test, not(target_os = "linux")))]
fn native_name(stroke: &KeyStroke) -> Option<String> {
    let key = match stroke.key {
        Key::Char(c) if c.is_ascii_alphanumeric() || "`\\[],=-.';/".contains(c) => c.to_ascii_uppercase().to_string(),
        Key::Char(_) => return None,
        Key::Space => "Space".into(),
        Key::Enter => "Enter".into(),
        Key::Escape => "Escape".into(),
        Key::Tab => "Tab".into(),
        Key::Backspace => "Backspace".into(),
        Key::Delete => "Delete".into(),
        Key::Insert => "Insert".into(),
        Key::Up => "ArrowUp".into(),
        Key::Down => "ArrowDown".into(),
        Key::Left => "ArrowLeft".into(),
        Key::Right => "ArrowRight".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::F(n) => format!("F{n}"),
    };
    let held = stroke.modifiers;
    let mut parts: Vec<String> =
        [(held.ctrl, "control"), (held.alt, "alt"), (held.shift, "shift"), (held.cmd, "super")]
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, name)| name.to_string())
            .collect();
    parts.push(key);
    Some(parts.join("+"))
}

#[cfg(not(target_os = "linux"))]
fn native(
    bindings: &[(KeyStroke, Command)],
    events: async_channel::Sender<AppEvent>,
) -> Result<global_hotkey::GlobalHotKeyManager, String> {
    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    let manager = GlobalHotKeyManager::new().map_err(|error| format!("cannot set up hotkeys: {error}"))?;
    let mut registered: Vec<(u32, Command)> = Vec::new();
    // A media key the system or another player has taken stays theirs.
    let mut media: Vec<(u32, Command)> = Vec::new();
    for (name, command) in MEDIA_KEYS {
        let Ok(hotkey) = name.parse::<HotKey>() else { continue };
        match manager.register(hotkey) {
            Ok(()) => media.push((hotkey.id(), command)),
            Err(error) => log::info(format_args!("the media key {name} is not available: {error}")),
        }
    }
    for (stroke, command) in bindings {
        let Some(name) = native_name(stroke) else {
            log::warn(format_args!("the hotkey {stroke} cannot be registered: no such key for the system"));
            continue;
        };
        let hotkey: HotKey = match name.parse() {
            Ok(hotkey) => hotkey,
            Err(error) => {
                log::warn(format_args!("the hotkey {stroke} cannot be registered: {error}"));
                continue;
            }
        };
        match manager.register(hotkey) {
            Ok(()) => {
                log::info(format_args!("global hotkey {stroke}: `{command}`"));
                registered.push((hotkey.id(), command.clone()));
            }
            Err(error) => log::warn(format_args!("the hotkey {stroke} cannot be registered: {error}")),
        }
    }
    // The channel wakes the app's event task on the main thread.
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state != HotKeyState::Pressed {
            return;
        }
        if let Some((_, command)) = registered.iter().find(|(id, _)| *id == event.id) {
            let _ = events.try_send(AppEvent::Hotkey { command: command.clone(), activation_token: None });
        } else if let Some((_, command)) = media.iter().find(|(id, _)| *id == event.id) {
            let action = Action::Command(command.clone());
            let _ = events.try_send(AppEvent::Dispatch { action, origin: Origin::System });
        }
    }));
    Ok(manager)
}

/// A key in the trigger syntax of the XDG shortcuts specification (`ALT+space`):
/// modifiers in capitals, then the name of the key.
#[cfg(any(target_os = "linux", test))]
fn xdg_trigger(stroke: &KeyStroke) -> String {
    let held = stroke.modifiers;
    let mut parts: Vec<String> = [(held.ctrl, "CTRL"), (held.alt, "ALT"), (held.shift, "SHIFT"), (held.cmd, "LOGO")]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_string())
        .collect();
    parts.push(match stroke.key {
        Key::Char(c) => c.to_string(),
        Key::Space => "space".into(),
        Key::Enter => "Return".into(),
        Key::Escape => "Escape".into(),
        Key::Tab => "Tab".into(),
        Key::Backspace => "BackSpace".into(),
        Key::Delete => "Delete".into(),
        Key::Insert => "Insert".into(),
        Key::Up => "Up".into(),
        Key::Down => "Down".into(),
        Key::Left => "Left".into(),
        Key::Right => "Right".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "Page_Up".into(),
        Key::PageDown => "Page_Down".into(),
        Key::F(n) => format!("F{n}"),
    });
    parts.join("+")
}

/// Compose portal ids from command names, keeping the search popup id stable for
/// existing system and compositor bindings.
#[cfg(any(target_os = "linux", test))]
fn command_shortcut_ids<'a>(commands: impl IntoIterator<Item = &'a Command>) -> Vec<String> {
    shortcut_ids(commands.into_iter().map(|command| match command {
        Command::ToggleSearchPopup => "toggle-search-popup".to_owned(),
        command => command.to_string(),
    }))
}

/// Reduce ids to the characters `A-Z a-z 0-9 . _ -` that are safe in a compositor's
/// config (`volume +5` is `volume-5`). Shortcuts with the same id get `-2`, `-3`, ... in
/// list order, so an id does not change when `[hotkeys]` is reordered, unless it repeats.
#[cfg(any(target_os = "linux", test))]
fn shortcut_ids(commands: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for command in commands {
        let mut base = String::new();
        for c in command.as_ref().chars() {
            let c = if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' };
            if c != '-' || !base.ends_with('-') {
                base.push(c);
            }
        }
        let base = base.trim_matches('-');
        let base = if base.is_empty() { "shortcut" } else { base };
        let mut id = base.to_string();
        let mut n = 1;
        while ids.contains(&id) {
            n += 1;
            id = format!("{base}-{n}");
        }
        ids.push(id);
    }
    ids
}

#[cfg(target_os = "linux")]
mod portal {
    use std::collections::HashMap;
    use std::time::Duration;

    use ashpd::desktop::CreateSessionOptions;
    use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
    use futures_util::StreamExt as _;
    use futures_util::future::{Either, select};
    use gpui::BackgroundExecutor;
    use honeyamp_core::command::Command;
    use honeyamp_core::keys::KeyStroke;

    use super::{command_shortcut_ids, xdg_trigger};
    use crate::app::{APP_ID, AppEvent};
    use crate::log;

    /// How long the portal may take to answer before the hotkeys are given up.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

    /// Binds the shortcuts and posts their activations until the app ends.
    pub(super) async fn run(
        bindings: Vec<(KeyStroke, Command)>,
        events: async_channel::Sender<AppEvent>,
        executor: BackgroundExecutor,
    ) {
        let connect = Box::pin(async {
            // Host registration goes through the same portal as session creation
            // and must finish within the same connection timeout.
            if let Ok(app_id) = APP_ID.parse()
                && let Err(error) = ashpd::register_host_app(app_id).await
            {
                log::info(format_args!("the desktop portal does not know the app id {APP_ID}: {error}"));
            }
            let portal = GlobalShortcuts::new().await?;
            let session = portal.create_session(CreateSessionOptions::default()).await?;
            Ok::<_, ashpd::Error>((portal, session))
        });
        let (portal, session) = match select(connect, executor.timer(CONNECT_TIMEOUT)).await {
            Either::Left((Ok(connected), _)) => connected,
            Either::Left((Err(error), _)) => {
                log::warn(format_args!(
                    "no global hotkeys: the desktop portal has no global shortcuts ({error}); \
                     bind `honeyamp search-popup` to a key in the desktop settings instead"
                ));
                return;
            }
            Either::Right(_) => {
                log::warn(format_args!(
                    "no global hotkeys: the desktop portal did not answer in {} s",
                    CONNECT_TIMEOUT.as_secs()
                ));
                return;
            }
        };

        let ids = command_shortcut_ids(bindings.iter().map(|(_, command)| command));
        let triggers: Vec<String> = bindings.iter().map(|(stroke, _)| xdg_trigger(stroke)).collect();
        let shortcuts: Vec<NewShortcut> = bindings
            .iter()
            .enumerate()
            .map(|(index, (_, command))| {
                NewShortcut::new(ids[index].as_str(), command.to_string()).preferred_trigger(triggers[index].as_str())
            })
            .collect();
        let commands: HashMap<&str, &Command> =
            ids.iter().map(String::as_str).zip(bindings.iter().map(|(_, command)| command)).collect();
        let bound = async {
            portal.bind_shortcuts(&session, &shortcuts, None, BindShortcutsOptions::default()).await?.response()
        }
        .await;
        match bound {
            Ok(bound) => {
                let got: Vec<String> = bound
                    .shortcuts()
                    .iter()
                    .map(|shortcut| format!("{}: {}", shortcut.description(), shortcut.trigger_description()))
                    .collect();
                log::info(format_args!("global hotkeys bound through the desktop portal: {}", got.join(", ")));
            }
            Err(error) => {
                log::warn(format_args!("no global hotkeys: the desktop portal refused them: {error}"));
                return;
            }
        }

        let mut activations = match portal.receive_activated().await {
            Ok(stream) => Box::pin(stream),
            Err(error) => {
                log::warn(format_args!("no global hotkeys: cannot listen to the desktop portal: {error}"));
                return;
            }
        };
        while let Some(activation) = activations.next().await {
            let Some(command) = commands.get(activation.shortcut_id()) else { continue };
            let activation_token = activation
                .options()
                .get("activation_token")
                .and_then(|value| value.downcast_ref::<&str>().ok())
                .map(str::to_owned);
            if events.send(AppEvent::Hotkey { command: (*command).clone(), activation_token }).await.is_err() {
                break;
            }
        }
        // Closing the session unbinds the shortcuts, so it lives as long as the loop.
        drop(session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(text: &str) -> KeyStroke {
        text.parse().expect("valid key")
    }

    #[test]
    fn the_media_keys_have_names() {
        for (name, _) in MEDIA_KEYS {
            name.parse::<global_hotkey::hotkey::HotKey>().unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }

    #[test]
    fn keys_in_the_notation_of_the_system() {
        assert_eq!(native_name(&stroke("<A-Space>")).as_deref(), Some("alt+Space"));
        assert_eq!(native_name(&stroke("<C-A-Space>")).as_deref(), Some("control+alt+Space"));
        assert_eq!(native_name(&stroke("<C-A-p>")).as_deref(), Some("control+alt+P"));
        assert_eq!(native_name(&stroke("<C-A-Right>")).as_deref(), Some("control+alt+ArrowRight"));
        assert_eq!(native_name(&stroke("<D-S-F8>")).as_deref(), Some("shift+super+F8"));
        assert_eq!(native_name(&stroke("<C-%>")), None, "no system name for %");
        for name in ["alt+Space", "control+alt+Space", "control+alt+P", "control+alt+ArrowRight", "shift+super+F8"] {
            name.parse::<global_hotkey::hotkey::HotKey>().unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }

    #[test]
    fn triggers_follow_the_xdg_syntax() {
        assert_eq!(xdg_trigger(&stroke("<A-Space>")), "ALT+space");
        assert_eq!(xdg_trigger(&stroke("<C-A-Space>")), "CTRL+ALT+space");
        assert_eq!(xdg_trigger(&stroke("<C-S-k>")), "CTRL+SHIFT+k");
        assert_eq!(xdg_trigger(&stroke("<D-Enter>")), "LOGO+Return");
        assert_eq!(xdg_trigger(&stroke("<C-A-PageDown>")), "CTRL+ALT+Page_Down");
    }

    #[test]
    fn a_shortcut_id_is_its_command() {
        assert_eq!(
            shortcut_ids(["toggle-search-popup", "play-pause", "next"]),
            ["toggle-search-popup", "play-pause", "next"]
        );
    }

    #[test]
    fn a_shortcut_id_keeps_the_arguments_safe() {
        assert_eq!(shortcut_ids(["volume +5", "seek 10"]), ["volume-5", "seek-10"]);
        assert_eq!(shortcut_ids(["  search  my   song! ", "a.b_c-d"]), ["search-my-song", "a.b_c-d"]);
        assert_eq!(shortcut_ids(["play \"x:y\"/z", "дом"]), ["play-x-y-z", "shortcut"]);
        assert_eq!(shortcut_ids([""]), ["shortcut"]);
    }

    #[test]
    fn repeated_shortcut_ids_are_numbered_in_list_order() {
        assert_eq!(
            shortcut_ids(["volume +5", "volume -5", "volume 5", "next"]),
            ["volume-5", "volume-5-2", "volume-5-3", "next"]
        );
        // A number that is taken is skipped.
        assert_eq!(shortcut_ids(["a", "a-2", "a"]), ["a", "a-2", "a-3"]);
    }

    #[test]
    fn the_popup_keeps_its_portal_id_across_command_names() {
        use honeyamp_core::command::parse;

        let canonical = parse("search-popup").expect("valid");
        let old_name = parse("toggle-search-popup").expect("valid");
        let old_alias = parse("toggle-popup").expect("valid");
        assert_eq!(canonical.to_string(), "search-popup");
        assert_eq!(command_shortcut_ids([&old_alias, &Command::Next]), ["toggle-search-popup", "next"]);
        assert_eq!(command_shortcut_ids([&canonical, &old_name]), ["toggle-search-popup", "toggle-search-popup-2"]);
    }
}
