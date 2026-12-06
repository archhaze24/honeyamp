//! The application menu of macOS and its standard shortcuts.
//!
//! The menus (honeyamp, File, Edit, View, Controls, Window, Help) are GPUI actions.
//! The items that run a core command go through the dispatcher, like the keys of the
//! keymap. The shortcuts of the app and window items come from the keymap's global
//! bindings (by default `Cmd-Q` quit, `Cmd-W` close-window, `Cmd-M` minimize,
//! `Cmd-H` hide, `Cmd-,` open-config, `Cmd-Ctrl-F` toggle-fullscreen), plus
//! `Cmd-Option-H` for hiding the other applications, and become key bindings of the
//! menu actions, so the menu shows each shortcut next to its item. The Edit menu runs
//! the editing actions of the text fields.
//!
//! GPUI shows no application menu elsewhere; the actions are registered everywhere,
//! the key bindings only on macOS. They are read once at start.

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};
use honeyamp_core::command::Command;
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_ui::text_input;

use crate::dispatch::{self, Action, Origin, Outcome};
use crate::platform::window_actions;
use crate::{app, log};

actions!(
    honeyamp,
    [
        /// Bring the main window to the front.
        ShowMainWindow,
        /// Show or hide the search popup.
        ToggleSearch,
        /// Read the config file again.
        ReloadConfig,
        /// Open the config file in a text editor.
        OpenConfig,
        /// Close the window that has the keyboard.
        CloseWindow,
        /// Minimize the main window.
        MinimizeWindow,
        /// Zoom the main window.
        ZoomWindow,
        /// Put the main window in full screen, or take it out.
        ToggleFullScreen,
        /// Hide honeyamp.
        HideApp,
        /// Hide the other applications.
        HideOtherApps,
        /// Show all applications.
        ShowAllApps,
        /// Play or pause.
        PlayPause,
        /// The next track.
        NextTrack,
        /// The previous track.
        PreviousTrack,
        /// Show the sheet of keys in the main window.
        ShowKeys,
        /// Open the project's page.
        OpenWebsite,
        /// Quit honeyamp.
        QuitApp,
    ]
);

/// The project's page, for the Help menu.
const WEBSITE: &str = "https://github.com/archhaze24/honeyamp";

/// Installs the menus, their actions and, on macOS, their shortcuts from `keymap`.
pub(crate) fn install(keymap: &Keymap, cx: &mut App) {
    register_actions(cx);
    if cfg!(target_os = "macos") {
        let shortcut = |command: Command| global_shortcut(keymap, &command);
        let bindings = [
            (shortcut(Command::Quit), Box::new(QuitApp) as Box<dyn gpui::Action>),
            (shortcut(Command::CloseWindow), Box::new(CloseWindow)),
            (shortcut(Command::Minimize), Box::new(MinimizeWindow)),
            (shortcut(Command::Hide), Box::new(HideApp)),
            (shortcut(Command::ToggleFullscreen), Box::new(ToggleFullScreen)),
            (shortcut(Command::OpenConfig), Box::new(OpenConfig)),
            (Some("alt-cmd-h".to_string()), Box::new(HideOtherApps)),
        ];
        let mut loaded = Vec::new();
        for (keys, action) in bindings {
            let Some(keys) = keys else { continue };
            match KeyBinding::load(&keys, action, None, false, None, cx) {
                Ok(binding) => loaded.push(binding),
                Err(error) => log::warn(format_args!("the menu shortcut {keys} cannot be used: {error}")),
            }
        }
        cx.bind_keys(loaded);
    }
    cx.set_menus(menus());
}

/// The first single key that the keymap binds to `command` everywhere, in GPUI's
/// notation (`cmd-q`), if it uses a modifier: a plain key stays with the keymap of
/// the window, where it may mean something else while typing.
fn global_shortcut(keymap: &Keymap, command: &Command) -> Option<String> {
    keymap.bindings(Context::Global).filter(|(_, bound)| *bound == command).find_map(|(keys, _)| match keys.strokes() {
        [stroke] => gpui_keystroke(stroke),
        _ => None,
    })
}

/// A key stroke in GPUI's notation, or `None` for one without Control, Option or
/// Command.
fn gpui_keystroke(stroke: &KeyStroke) -> Option<String> {
    let held = stroke.modifiers;
    if !(held.ctrl || held.alt || held.cmd) {
        return None;
    }
    let key = match stroke.key {
        Key::Char(c) => c.to_lowercase().to_string(),
        Key::Space => "space".into(),
        Key::Enter => "enter".into(),
        Key::Escape => "escape".into(),
        Key::Tab => "tab".into(),
        Key::Backspace => "backspace".into(),
        Key::Delete => "delete".into(),
        Key::Insert => "insert".into(),
        Key::Up => "up".into(),
        Key::Down => "down".into(),
        Key::Left => "left".into(),
        Key::Right => "right".into(),
        Key::Home => "home".into(),
        Key::End => "end".into(),
        Key::PageUp => "pageup".into(),
        Key::PageDown => "pagedown".into(),
        Key::F(n) => format!("f{n}"),
    };
    let mut parts: Vec<String> = [(held.ctrl, "ctrl"), (held.alt, "alt"), (held.shift, "shift"), (held.cmd, "cmd")]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_string())
        .collect();
    parts.push(key);
    Some(parts.join("-"))
}

/// The menu bar, left to right.
fn menus() -> Vec<Menu> {
    vec![
        Menu::new("honeyamp").items([
            MenuItem::action("Settings…", OpenConfig),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide honeyamp", HideApp),
            MenuItem::action("Hide Others", HideOtherApps),
            MenuItem::action("Show All", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action("Quit honeyamp", QuitApp),
        ]),
        Menu::new("File").items([
            MenuItem::action("Show Main Window", ShowMainWindow),
            MenuItem::action("Search…", ToggleSearch),
            MenuItem::separator(),
            MenuItem::action("Reload Config", ReloadConfig),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", text_input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", text_input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", text_input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", text_input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", text_input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", text_input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([MenuItem::action("Toggle Full Screen", ToggleFullScreen)]),
        Menu::new("Controls").items([
            MenuItem::action("Play/Pause", PlayPause),
            MenuItem::action("Next", NextTrack),
            MenuItem::action("Previous", PreviousTrack),
        ]),
        // AppKit lists the open windows in the menu named "Window".
        Menu::new("Window").items([MenuItem::action("Minimize", MinimizeWindow), MenuItem::action("Zoom", ZoomWindow)]),
        Menu::new("Help").items([
            MenuItem::action("Keyboard Shortcuts", ShowKeys),
            MenuItem::action("honeyamp on GitHub", OpenWebsite),
        ]),
    ]
}

/// Makes every menu action do its work, as an app-wide handler.
fn register_actions(cx: &mut App) {
    command_action::<ShowMainWindow>(Command::ShowWindow, cx);
    command_action::<ToggleSearch>(Command::ToggleSearchPopup, cx);
    command_action::<ReloadConfig>(Command::ReloadConfig, cx);
    command_action::<PlayPause>(Command::PlayPause, cx);
    command_action::<NextTrack>(Command::Next, cx);
    command_action::<PreviousTrack>(Command::Previous, cx);
    command_action::<QuitApp>(Command::Quit, cx);
    command_action::<OpenConfig>(Command::OpenConfig, cx);
    command_action::<CloseWindow>(Command::CloseWindow, cx);
    command_action::<MinimizeWindow>(Command::Minimize, cx);
    command_action::<ToggleFullScreen>(Command::ToggleFullscreen, cx);
    command_action::<HideApp>(Command::Hide, cx);
    platform_action::<ZoomWindow>(window_actions::zoom_window, cx);
    platform_action::<HideOtherApps>(window_actions::hide_other_apps, cx);
    platform_action::<ShowAllApps>(window_actions::show_all_apps, cx);
    platform_action::<ShowKeys>(show_keys, cx);
    cx.on_action(|_: &OpenWebsite, cx| cx.open_url(WEBSITE));
}

/// Makes the action `A` run a core command through the dispatcher.
fn command_action<A: gpui::Action>(command: Command, cx: &mut App) {
    cx.on_action(move |_: &A, cx| dispatch::post(Action::Command(command.clone()), Origin::System, cx));
}

/// Makes the action `A` run `f` once the current update is over, logging a failure.
fn platform_action<A: gpui::Action>(f: fn(&mut App) -> Outcome, cx: &mut App) {
    cx.on_action(move |_: &A, cx| {
        cx.defer(move |cx| {
            let outcome = f(cx);
            dispatch::report(outcome, Origin::System, cx);
        });
    });
}

/// Opens the main window with the sheet of keys over it.
fn show_keys(cx: &mut App) -> Outcome {
    app::show_main_window(cx)?;
    app::toggle_key_help(cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(text: &str) -> KeyStroke {
        text.parse().expect("valid key")
    }

    #[test]
    fn keymap_keys_in_the_notation_of_gpui() {
        assert_eq!(gpui_keystroke(&stroke("<D-q>")).as_deref(), Some("cmd-q"));
        assert_eq!(gpui_keystroke(&stroke("<C-D-f>")).as_deref(), Some("ctrl-cmd-f"));
        assert_eq!(gpui_keystroke(&stroke("<D-,>")).as_deref(), Some("cmd-,"));
        assert_eq!(gpui_keystroke(&stroke("<A-S-Right>")).as_deref(), Some("alt-shift-right"));
        assert_eq!(gpui_keystroke(&stroke("q")), None, "a plain key stays with the window");
    }

    #[test]
    fn the_default_keymap_gives_the_standard_macos_shortcuts() {
        let keymap = Keymap::with_defaults(stroke("<Space>"));
        let shortcut = |command| global_shortcut(&keymap, &command);
        assert_eq!(shortcut(Command::Quit).as_deref(), Some("cmd-q"));
        assert_eq!(shortcut(Command::CloseWindow).as_deref(), Some("cmd-w"));
        assert_eq!(shortcut(Command::Minimize).as_deref(), Some("cmd-m"));
        assert_eq!(shortcut(Command::Hide).as_deref(), Some("cmd-h"));
        assert_eq!(shortcut(Command::ToggleFullscreen).as_deref(), Some("ctrl-cmd-f"));
        assert_eq!(shortcut(Command::OpenConfig).as_deref(), Some("cmd-,"));
    }
}
