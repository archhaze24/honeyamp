//! The application menu of macOS: honeyamp, File, Edit, View, Controls, Window and
//! Help, with the app's commands.
//!
//! Every item that runs a core command goes through the dispatcher, like a key of the
//! keymap ([`RunCommand`]). An item shows the key the keymap binds to its command:
//!
//! - A single key with Command or Control becomes the item's shortcut. It is bound,
//!   for the menu to show, in a key context no element has, so GPUI never runs it
//!   itself: the keymap of the window takes the key where it is bound, and AppKit runs
//!   the menu item where nothing took the key (another window, a text field).
//! - Any other binding (a plain key, Option or Shift alone, a sequence such as `g q`)
//!   is written after the item's name. As a shortcut AppKit would take a plain key
//!   from the text fields, and Option keys type characters there.
//!
//! The menus follow the config: [`rebuild`] builds them again after `reload-config`.
//! GPUI shows no application menu elsewhere; the actions are registered everywhere.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, AsyncApp, Global, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, Menu, MenuItem, OsAction,
    PathPromptOptions, SystemMenuType, actions,
};
use honeyamp_core::command::{Change, Command, LyricsVisual, Panel, Zoom};
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeySequence, KeyStroke};
use honeyamp_core::queue::Shuffle;
use honeyamp_ui::text_input;

use crate::dispatch::{self, Action, Origin, Outcome};
use crate::platform::window_actions;
use crate::{app, log};

/// Runs a core command through the dispatcher.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = honeyamp, no_json)]
pub(crate) struct RunCommand {
    /// The command.
    pub command: Command,
}

actions!(
    honeyamp,
    [
        /// Show the About panel.
        About,
        /// Pick a folder and add it to the library.
        AddMusicFolder,
        /// Zoom the main window.
        ZoomWindow,
        /// Hide the other applications.
        HideOtherApps,
        /// Show all applications.
        ShowAllApps,
        /// Bring every window of the app to the front.
        BringAllToFront,
        /// Show the sheet of keys in the main window.
        ShowKeys,
        /// Open the project's page.
        OpenWebsite,
    ]
);

/// The project's page, for the Help menu.
const WEBSITE: &str = "https://github.com/archhaze24/honeyamp";
/// The key context of the menu's shortcuts: no element has it, so GPUI only shows
/// them in the menu.
const MENU_CONTEXT: &str = "HoneyampMenuShortcut";
/// Marks the key bindings of the menu, so that a rebuild replaces only them.
const MENU_BINDING: KeyBindingMetaIndex = KeyBindingMetaIndex(0x4d45_4e55);
/// The contexts whose bindings an item may show, in order of preference: the text
/// fields have no menu commands.
const SHORTCUT_CONTEXTS: [Context; 6] =
    [Context::Global, Context::Grid, Context::Album, Context::Queue, Context::Lyrics, Context::LyricsFullscreen];
/// Between an item's name and a key that is not its shortcut.
const HINT_GAP: &str = "\u{2003}\u{2003}";
/// How far the seek and volume items go.
const SEEK_STEP_MS: i64 = 10_000;
const VOLUME_STEP: i64 = 5;
const LYRICS_OFFSET_STEP_MS: i64 = 100;

/// The library folders the File menu offers to remove: the config's, and those
/// added or removed from the menu since.
struct MenuRoots(Vec<String>);

impl Global for MenuRoots {}

/// Installs the menus and their actions. Call once at start, after the app state.
pub(crate) fn install(cx: &mut App) {
    register_actions(cx);
    rebuild(cx);
}

/// Builds the menus and their shortcuts again from the config: at start and after
/// `reload-config`.
pub(crate) fn rebuild(cx: &mut App) {
    let roots = app::state(cx).config.library.roots.iter().map(|root| root.display().to_string()).collect();
    cx.set_global(MenuRoots(roots));
    set_menus(cx);
}

/// Sets the menus from the config and the known library folders.
fn set_menus(cx: &mut App) {
    let state = app::state(cx);
    let views: Vec<String> = state.config.views.iter().map(|view| view.name.clone()).collect();
    let mut builder = Builder::new(&state.config.keymap);
    let menus = menus(&mut builder, &views, &cx.global::<MenuRoots>().0);
    let shortcuts = builder.shortcuts;
    if cfg!(target_os = "macos") {
        bind_shortcuts(shortcuts, cx);
    }
    cx.set_menus(menus);
}

/// Replaces the menu's key bindings with `shortcuts` (keys in GPUI's notation),
/// leaving every other binding as it is.
fn bind_shortcuts(shortcuts: Vec<(String, Box<dyn gpui::Action>)>, cx: &mut App) {
    let context = match KeyBindingContextPredicate::parse(MENU_CONTEXT) {
        Ok(context) => Rc::new(context),
        Err(error) => {
            log::warn(format_args!("the menu shortcuts cannot be shown: {error}"));
            return;
        }
    };
    let mut bindings: Vec<KeyBinding> = {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap.bindings().filter(|binding| binding.meta() != Some(MENU_BINDING)).cloned().collect()
    };
    for (keys, action) in shortcuts {
        match KeyBinding::load(&keys, action, Some(context.clone()), false, None, cx) {
            Ok(binding) => bindings.push(binding.with_meta(MENU_BINDING)),
            Err(error) => log::warn(format_args!("the menu shortcut {keys} cannot be used: {error}")),
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
}

/// Makes menu items, noting the shortcuts they show.
struct Builder<'a> {
    keymap: &'a Keymap,
    /// The keys (in GPUI's notation) and the action of each item with a shortcut.
    shortcuts: Vec<(String, Box<dyn gpui::Action>)>,
}

impl<'a> Builder<'a> {
    fn new(keymap: &'a Keymap) -> Self {
        Self { keymap, shortcuts: Vec::new() }
    }

    /// An item that runs `command`, with the key bound to it.
    fn command(&mut self, name: &str, command: Command) -> MenuItem {
        self.command_or(name, command, &[])
    }

    /// An item that runs `command`, with the key bound to it or else to one of
    /// `alternates` (the same command written another way).
    fn command_or(&mut self, name: &str, command: Command, alternates: &[Command]) -> MenuItem {
        let lookup: Vec<Command> = std::iter::once(command.clone()).chain(alternates.iter().cloned()).collect();
        self.item(name, RunCommand { command }, shortcut(self.keymap, &lookup))
    }

    /// An item that runs `action`, with the key bound to one of `commands`.
    fn action(&mut self, name: &str, action: impl gpui::Action, commands: &[Command]) -> MenuItem {
        let found = shortcut(self.keymap, commands);
        self.item(name, action, found)
    }

    /// An item that runs `action`, showing `found`.
    fn item(&mut self, name: &str, action: impl gpui::Action, found: Shortcut) -> MenuItem {
        match found {
            Shortcut::Chord(keys) => {
                self.shortcuts.push((keys, action.boxed_clone()));
                MenuItem::action(name.to_string(), action)
            }
            Shortcut::Hint(hint) => MenuItem::action(format!("{name}{HINT_GAP}{hint}"), action),
            Shortcut::None => MenuItem::action(name.to_string(), action),
        }
    }
}

/// What an item shows of the keymap.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shortcut {
    /// A shortcut, in GPUI's notation (`cmd-q`).
    Chord(String),
    /// A key written after the name (`g q`, `Space`).
    Hint(String),
    /// Nothing is bound.
    None,
}

/// What an item for `commands` shows: the first single key with Command or Control
/// bound to one of them as its shortcut, else the shortest binding as a hint.
fn shortcut(keymap: &Keymap, commands: &[Command]) -> Shortcut {
    let bound: Vec<&KeySequence> = SHORTCUT_CONTEXTS
        .iter()
        .flat_map(|&context| keymap.bindings(context))
        .filter(|(_, command)| commands.contains(command))
        .map(|(keys, _)| keys)
        .collect();
    let chord = bound.iter().find_map(|keys| match keys.strokes() {
        [stroke] => gpui_keystroke(stroke),
        _ => None,
    });
    if let Some(chord) = chord {
        return Shortcut::Chord(chord);
    }
    match bound.iter().min_by_key(|keys| keys.strokes().len()) {
        Some(keys) => Shortcut::Hint(keys.strokes().iter().map(key_label).collect::<Vec<_>>().join(" ")),
        None => Shortcut::None,
    }
}

/// A key stroke in GPUI's notation, or `None` for one without Control or Command:
/// such a key stays with the window, where it may be typed text.
fn gpui_keystroke(stroke: &KeyStroke) -> Option<String> {
    let held = stroke.modifiers;
    if !(held.ctrl || held.cmd) {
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

/// A key stroke as macOS writes keys in menus: `⇧→`, `Space`, `G`, `?`.
fn key_label(stroke: &KeyStroke) -> String {
    let held = stroke.modifiers;
    let mut label = String::new();
    // A letter shows Shift by its case.
    let cased = matches!(stroke.key, Key::Char(c) if c.to_uppercase().ne(c.to_lowercase()));
    for (on, symbol) in [(held.ctrl, "⌃"), (held.alt, "⌥"), (held.shift && !cased, "⇧"), (held.cmd, "⌘")] {
        if on {
            label.push_str(symbol);
        }
    }
    let key = match stroke.key {
        Key::Char(c) if held.shift && cased => c.to_uppercase().collect(),
        Key::Char(c) => c.to_string(),
        Key::Space => "Space".into(),
        Key::Enter => "↩".into(),
        Key::Escape => "Esc".into(),
        Key::Tab => "⇥".into(),
        Key::Backspace => "⌫".into(),
        Key::Delete => "⌦".into(),
        Key::Insert => "Ins".into(),
        Key::Up => "↑".into(),
        Key::Down => "↓".into(),
        Key::Left => "←".into(),
        Key::Right => "→".into(),
        Key::Home => "↖".into(),
        Key::End => "↘".into(),
        Key::PageUp => "⇞".into(),
        Key::PageDown => "⇟".into(),
        Key::F(n) => format!("F{n}"),
    };
    label.push_str(&key);
    label
}

/// A command's argument as a menu item's name: `glow` as `Glow`.
fn title_case(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The menu bar, left to right.
fn menus(b: &mut Builder, views: &[String], roots: &[String]) -> Vec<Menu> {
    let remove_folders: Vec<MenuItem> = if roots.is_empty() {
        vec![MenuItem::action("No Music Folders", RunCommand { command: Command::ShowWindow }).disabled(true)]
    } else {
        roots.iter().map(|root| b.command(root, Command::LibraryRemove(root.clone()))).collect()
    };
    let view_items: Vec<MenuItem> = views
        .iter()
        .enumerate()
        .map(|(index, name)| b.command_or(name, Command::View(name.clone()), &[Command::View((index + 1).to_string())]))
        .collect();
    let visual_items: Vec<MenuItem> = [b.command("Next", Command::LyricsVisual(None)), MenuItem::separator()]
        .into_iter()
        .chain(
            LyricsVisual::ALL.map(|visual| b.command(&title_case(visual.name()), Command::LyricsVisual(Some(visual)))),
        )
        .collect();
    vec![
        Menu::new("honeyamp").items([
            b.action("About honeyamp", About, &[]),
            MenuItem::separator(),
            b.command("Settings…", Command::OpenConfig),
            b.command("Reload Config", Command::ReloadConfig),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            b.command("Hide honeyamp", Command::Hide),
            b.item("Hide Others", HideOtherApps, Shortcut::Chord("alt-cmd-h".into())),
            b.action("Show All", ShowAllApps, &[]),
            MenuItem::separator(),
            b.command("Quit honeyamp", Command::Quit),
        ]),
        Menu::new("File").items([
            b.action("Add Music Folder…", AddMusicFolder, &[]),
            MenuItem::submenu(Menu::new("Remove Music Folder").items(remove_folders)),
            MenuItem::separator(),
            b.command("Run Command…", Command::CommandLine),
            MenuItem::separator(),
            b.command("Close Window", Command::CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", text_input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", text_input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", text_input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", text_input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", text_input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", text_input::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            b.command("Filter View", Command::Filter(None)),
            b.command("Next Match", Command::SearchNext),
            b.command("Previous Match", Command::SearchPrevious),
            b.command("Clear Filter", Command::FilterClear),
            b.command("Search Everywhere…", Command::ToggleSearchPopup),
        ]),
        Menu::new("View").items(
            view_items
                .into_iter()
                .chain([
                    b.command("Next View", Command::NextView),
                    b.command("Previous View", Command::PreviousView),
                    MenuItem::separator(),
                    b.command("Toggle Left Panel", Command::TogglePanel(Panel::Left)),
                    b.command("Toggle Right Panel", Command::TogglePanel(Panel::Right)),
                    b.command("Full-Screen Lyrics", Command::ToggleLyricsFullscreen),
                    MenuItem::submenu(Menu::new("Lyrics Background").items(visual_items)),
                    b.command("Toggle Waveform", Command::ToggleWaveform),
                    b.command("Toggle Spectrum", Command::ToggleSpectrum),
                    b.command("Toggle Format Info", Command::ToggleFormatInfo),
                    MenuItem::separator(),
                    b.command("Zoom In", Command::Zoom(Zoom::In)),
                    b.command("Zoom Out", Command::Zoom(Zoom::Out)),
                    b.command("Actual Size", Command::Zoom(Zoom::Reset)),
                    MenuItem::separator(),
                    b.command("Go to Playing Album", Command::GotoPlaying),
                    b.command("Go to Queue", Command::GotoQueueCurrent),
                    b.command("Go to Lyrics", Command::GotoLyricsCurrent),
                    b.command("Scroll to Selection", Command::RevealCursor),
                    b.command("Back", Command::Back),
                    MenuItem::separator(),
                    b.command("Enter Full Screen", Command::ToggleFullscreen),
                    b.action("Keyboard Shortcuts", ShowKeys, &[Command::Help(None)]),
                ])
                .collect::<Vec<_>>(),
        ),
        Menu::new("Controls").items([
            b.command("Play/Pause", Command::PlayPause),
            b.command("Stop", Command::Stop),
            MenuItem::separator(),
            b.command("Next Track", Command::Next),
            b.command("Previous Track", Command::Previous),
            b.command("Next Album", Command::NextAlbum),
            b.command("Previous Album", Command::PreviousAlbum),
            MenuItem::separator(),
            b.command("Seek Forward 10 s", Command::Seek(Change::By(SEEK_STEP_MS))),
            b.command("Seek Back 10 s", Command::Seek(Change::By(-SEEK_STEP_MS))),
            MenuItem::separator(),
            b.command("Volume Up", Command::Volume(Change::By(VOLUME_STEP))),
            b.command("Volume Down", Command::Volume(Change::By(-VOLUME_STEP))),
            b.command("Mute", Command::ToggleMute),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new("Shuffle").items([
                b.command("Next Mode", Command::Shuffle(None)),
                MenuItem::separator(),
                b.command("Off", Command::Shuffle(Some(Shuffle::Off))),
                b.command("Tracks", Command::Shuffle(Some(Shuffle::Tracks))),
                b.command("Albums", Command::Shuffle(Some(Shuffle::Albums))),
            ])),
            b.command("Add Random Album", Command::QueueRandomAlbum),
            MenuItem::separator(),
            b.command("Play Next", Command::PlayNext),
            b.command("Add to Queue", Command::QueueAdd),
            b.command("Clear Queue", Command::QueueClear),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new("Lyrics Offset").items([
                b.command("Later by 0.1 s", Command::LyricsOffset(Change::By(LYRICS_OFFSET_STEP_MS))),
                b.command("Earlier by 0.1 s", Command::LyricsOffset(Change::By(-LYRICS_OFFSET_STEP_MS))),
                b.command("Reset", Command::LyricsOffset(Change::To(0))),
            ])),
        ]),
        // AppKit lists the open windows in the menu named "Window".
        Menu::new("Window").items([
            b.command("Minimize", Command::Minimize),
            b.action("Zoom", ZoomWindow, &[]),
            MenuItem::separator(),
            b.command("honeyamp", Command::ShowWindow),
            b.command("Search", Command::ToggleSearchPopup),
            MenuItem::separator(),
            b.action("Bring All to Front", BringAllToFront, &[]),
        ]),
        Menu::new("Help").items([
            b.action("Keyboard Shortcuts", ShowKeys, &[Command::Help(None)]),
            b.command("All Commands…", Command::CommandLine),
            MenuItem::separator(),
            b.action("honeyamp on GitHub", OpenWebsite, &[]),
        ]),
    ]
}

/// Makes every menu action do its work, as an app-wide handler.
fn register_actions(cx: &mut App) {
    cx.on_action(|action: &RunCommand, cx| {
        if let Command::LibraryRemove(root) = &action.command {
            let root = root.clone();
            cx.defer(move |cx| {
                cx.global_mut::<MenuRoots>().0.retain(|known| *known != root);
                set_menus(cx);
            });
        }
        dispatch::post(Action::Command(action.command.clone()), Origin::System, cx);
    });
    cx.on_action(|_: &AddMusicFolder, cx| add_music_folder(cx));
    platform_action::<ZoomWindow>(window_actions::zoom_window, cx);
    platform_action::<HideOtherApps>(window_actions::hide_other_apps, cx);
    platform_action::<ShowAllApps>(window_actions::show_all_apps, cx);
    platform_action::<ShowKeys>(show_keys, cx);
    cx.on_action(|_: &About, cx| {
        cx.activate(true);
        #[cfg(target_os = "macos")]
        crate::platform::macos::application::show_about_panel();
    });
    cx.on_action(|_: &BringAllToFront, cx| {
        cx.activate(true);
        #[cfg(target_os = "macos")]
        crate::platform::macos::application::bring_all_to_front();
    });
    cx.on_action(|_: &OpenWebsite, cx| cx.open_url(WEBSITE));
}

/// Asks for a folder and adds it to the library folders (`library-add`).
fn add_music_folder(cx: &mut App) {
    cx.activate(true);
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: true,
        prompt: Some("Add to Library".into()),
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let folders: Vec<PathBuf> = match picked.await {
            Ok(Ok(Some(folders))) => folders,
            Ok(Ok(None)) | Err(_) => return,
            Ok(Err(error)) => {
                log::warn(format_args!("cannot ask for a music folder: {error:#}"));
                return;
            }
        };
        cx.update(|cx| {
            for folder in folders {
                let folder = folder.display().to_string();
                let roots = &mut cx.global_mut::<MenuRoots>().0;
                if !roots.contains(&folder) {
                    roots.push(folder.clone());
                }
                dispatch::post(Action::Command(Command::LibraryAdd(folder)), Origin::System, cx);
            }
            set_menus(cx);
        });
    })
    .detach();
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
        assert_eq!(gpui_keystroke(&stroke("<D-S-Right>")).as_deref(), Some("shift-cmd-right"));
        assert_eq!(gpui_keystroke(&stroke("q")), None, "a plain key stays with the window");
        assert_eq!(gpui_keystroke(&stroke("<A-e>")), None, "Option types characters");
    }

    #[test]
    fn keys_as_menus_write_them() {
        assert_eq!(key_label(&stroke("<Space>")), "Space");
        assert_eq!(key_label(&stroke("<S-Right>")), "⇧→");
        assert_eq!(key_label(&stroke("G")), "G");
        assert_eq!(key_label(&stroke("?")), "?");
        assert_eq!(key_label(&stroke("<A-x>")), "⌥x");
    }

    #[test]
    fn items_show_the_keys_of_the_default_keymap() {
        let keymap = Keymap::with_defaults(stroke("<Space>"));
        let shown = |command: Command| shortcut(&keymap, &[command]);
        let chord = |keys: &str| Shortcut::Chord(keys.into());
        let hint = |keys: &str| Shortcut::Hint(keys.into());
        assert_eq!(shown(Command::Quit), chord("cmd-q"));
        assert_eq!(shown(Command::CloseWindow), chord("cmd-w"));
        assert_eq!(shown(Command::Minimize), chord("cmd-m"));
        assert_eq!(shown(Command::Hide), chord("cmd-h"));
        assert_eq!(shown(Command::ToggleFullscreen), chord("ctrl-cmd-f"));
        assert_eq!(shown(Command::OpenConfig), chord("cmd-,"));
        assert_eq!(shown(Command::Filter(None)), chord("cmd-f"));
        assert_eq!(shown(Command::Next), chord("cmd-right"));
        assert_eq!(shown(Command::NextAlbum), chord("shift-cmd-right"));
        assert_eq!(shown(Command::PlayPause), hint("Space"));
        assert_eq!(shown(Command::GotoQueueCurrent), hint("g q"));
        assert_eq!(shown(Command::Seek(Change::By(SEEK_STEP_MS))), hint("⇧→"));
        assert_eq!(shown(Command::TogglePanel(Panel::Left)), hint("Space h"));
        assert_eq!(shown(Command::PlayNext), hint("i"), "from the grid");
        assert_eq!(shown(Command::Help(None)), hint("?"));
        assert_eq!(shown(Command::LibraryAdd("x".into())), Shortcut::None);
        // A view by its number or its name.
        assert_eq!(shortcut(&keymap, &[Command::View("Albums".into()), Command::View("1".into())]), chord("cmd-1"));
    }
}
