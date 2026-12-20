//! The application menu of macOS: honeyamp, File, Edit, View, Controls, Window and
//! Help, with the app's commands.
//!
//! Every item that runs a core command goes through the dispatcher, like a key of the
//! keymap ([`RunCommand`]). An item shows the key the keymap binds to its command when
//! that is a single key with Command or Control: it becomes the item's shortcut. It is
//! bound, for the menu to show, in a key context no element has, so GPUI never runs it
//! itself: the keymap of the window takes the key where it is bound, and AppKit runs
//! the menu item where nothing took the key (another window, a text field).
//!
//! Other bindings (a plain key, Option or Shift alone, a sequence such as `g q`) are not
//! shown: as a shortcut AppKit would take a plain key from the text fields, Option keys
//! type characters there, and a menu has no place for a sequence of keys. The sheet of
//! keys (Help > Keyboard Shortcuts) lists them.
//!
//! The View menu has no full-screen item of its own: macOS adds one to the menu named
//! "View".
//!
//! The menus follow the config: [`rebuild`] builds them again after `reload-config`.
//! GPUI shows no application menu elsewhere; the actions are registered everywhere.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, AsyncApp, Global, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, Menu, MenuItem, OsAction,
    PathPromptOptions, SystemMenuType, actions,
};
use honeyamp_core::command::{Change, Command, LyricsVisual, Panel, Switch, Zoom};
use honeyamp_core::keymap::{Context, Keymap};
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_core::queue::{Repeat, Shuffle};
use honeyamp_i18n::{Language, tr};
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
/// How far the seek and volume items go.
const SEEK_STEP_MS: i64 = 10_000;
const VOLUME_STEP: i64 = 5;
const LYRICS_OFFSET_STEP_MS: i64 = 100;

/// The library folders the File menu offers to remove: the config's, and those
/// added or removed from the menu since.
struct MenuRoots(Vec<String>);

impl Global for MenuRoots {}

#[derive(Default)]
struct SourceViews(Option<Vec<String>>);

impl Global for SourceViews {}

/// Keep AppKit's numbered shortcuts in sync even when a text field owns focus.
pub(crate) fn source_views(tabs: Option<&[gpui::SharedString]>, cx: &mut App) {
    let names = tabs.map(|tabs| tabs.iter().map(ToString::to_string).collect());
    if cx.default_global::<SourceViews>().0 != names {
        cx.global_mut::<SourceViews>().0 = names;
        if cfg!(target_os = "macos") {
            set_menus(cx);
        }
    }
}

pub(crate) fn active_views(cx: &App) -> Vec<String> {
    if crate::api::active_library(cx).is_some() {
        cx.try_global::<SourceViews>().and_then(|views| views.0.clone()).unwrap_or_default()
    } else {
        app::state(cx).config.tab_names()
    }
}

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
    let source = cx.try_global::<SourceViews>().and_then(|views| views.0.as_ref());
    let views = source.cloned().unwrap_or_else(|| state.config.tab_names());
    let mut builder = Builder::new(&state.config.keymap);
    let menus =
        menus(&mut builder, &views, source.is_some(), &cx.global::<MenuRoots>().0, super::login::state().is_set());
    let shortcuts = builder.shortcuts;
    if cfg!(target_os = "macos") {
        bind_shortcuts(shortcuts, cx);
    }
    cx.set_menus(menus);
    #[cfg(target_os = "macos")]
    super::macos::application::localize_menus();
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

    /// An item that runs `action`, with `shortcut` (keys in GPUI's notation, `cmd-q`).
    fn item(&mut self, name: &str, action: impl gpui::Action, shortcut: Option<String>) -> MenuItem {
        if let Some(keys) = shortcut {
            self.shortcuts.push((keys, action.boxed_clone()));
        }
        MenuItem::action(name.to_string(), action)
    }
}

/// The shortcut of an item for `commands`, in GPUI's notation (`cmd-q`): the first
/// single key with Command or Control bound to one of them, if any.
fn shortcut(keymap: &Keymap, commands: &[Command]) -> Option<String> {
    SHORTCUT_CONTEXTS
        .iter()
        .flat_map(|&context| keymap.bindings(context))
        .filter(|(_, command)| commands.contains(command))
        .find_map(|(keys, _)| match keys.strokes() {
            [stroke] => gpui_keystroke(stroke),
            _ => None,
        })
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

/// The menu bar, left to right; `launch_at_login` checks its item.
fn menus(b: &mut Builder, views: &[String], streaming: bool, roots: &[String], launch_at_login: bool) -> Vec<Menu> {
    let mut file = Vec::new();
    if !streaming {
        let remove_folders: Vec<MenuItem> = if roots.is_empty() {
            vec![
                MenuItem::action(tr("platform-no-music-folders"), RunCommand { command: Command::ShowWindow })
                    .disabled(true),
            ]
        } else {
            roots.iter().map(|root| b.command(root, Command::LibraryRemove(root.clone()))).collect()
        };
        file.extend([
            b.action(tr("platform-add-music-folder"), AddMusicFolder, &[]),
            MenuItem::submenu(Menu::new(tr("platform-remove-music-folder")).items(remove_folders)),
            MenuItem::separator(),
        ]);
    }
    file.extend([
        b.command(tr("platform-run-command"), Command::CommandLine),
        MenuItem::separator(),
        b.command(tr("platform-close-window"), Command::CloseWindow),
    ]);
    let mut edit = vec![
        MenuItem::os_action(tr("platform-undo"), text_input::Undo, OsAction::Undo),
        MenuItem::os_action(tr("platform-redo"), text_input::Redo, OsAction::Redo),
        MenuItem::separator(),
        MenuItem::os_action(tr("platform-cut"), text_input::Cut, OsAction::Cut),
        MenuItem::os_action(tr("platform-copy"), text_input::Copy, OsAction::Copy),
        MenuItem::os_action(tr("platform-paste"), text_input::Paste, OsAction::Paste),
        MenuItem::os_action(tr("platform-select-all"), text_input::SelectAll, OsAction::SelectAll),
        MenuItem::separator(),
        b.command(tr("platform-filter-view"), Command::Filter(None)),
    ];
    if streaming {
        edit.push(b.command(tr("source-search-all"), Command::Search(None)));
    } else {
        edit.extend([
            b.command(tr("platform-next-match"), Command::SearchNext),
            b.command(tr("platform-previous-match"), Command::SearchPrevious),
        ]);
    }
    edit.extend([
        b.command(tr("platform-clear-filter"), Command::FilterClear),
        b.command(tr("platform-search-everywhere"), Command::ToggleSearchPopup),
    ]);
    let mut controls = vec![
        b.command(tr("platform-play-pause"), Command::PlayPause),
        b.command(tr("platform-stop"), Command::Stop),
        MenuItem::separator(),
        b.command(tr("platform-next-track"), Command::Next),
        b.command(tr("platform-previous-track"), Command::Previous),
        b.command(tr("platform-next-album"), Command::NextAlbum),
        b.command(tr("platform-previous-album"), Command::PreviousAlbum),
        MenuItem::separator(),
        b.command(tr("platform-seek-forward-10-s"), Command::Seek(Change::By(SEEK_STEP_MS))),
        b.command(tr("platform-seek-back-10-s"), Command::Seek(Change::By(-SEEK_STEP_MS))),
        MenuItem::separator(),
        b.command(tr("platform-volume-up"), Command::Volume(Change::By(VOLUME_STEP))),
        b.command(tr("platform-volume-down"), Command::Volume(Change::By(-VOLUME_STEP))),
        b.command(tr("ui-mute"), Command::ToggleMute),
        MenuItem::separator(),
        MenuItem::submenu(Menu::new(tr("platform-shuffle")).items([
            b.command(tr("platform-next-mode"), Command::Shuffle(None)),
            MenuItem::separator(),
            b.command(tr("platform-off"), Command::Shuffle(Some(Shuffle::Off))),
            b.command(tr("platform-tracks"), Command::Shuffle(Some(Shuffle::Tracks))),
            b.command(tr("platform-albums"), Command::Shuffle(Some(Shuffle::Albums))),
        ])),
        MenuItem::submenu(Menu::new(tr("card-repeat")).items([
            b.command(tr("platform-next-mode"), Command::Repeat(None)),
            MenuItem::separator(),
            b.command(tr("platform-off"), Command::Repeat(Some(Repeat::Off))),
            b.command(tr("ui-repeat-all"), Command::Repeat(Some(Repeat::All))),
            b.command(tr("ui-repeat-block"), Command::Repeat(Some(Repeat::Block))),
            b.command(tr("ui-repeat-one"), Command::Repeat(Some(Repeat::One))),
        ])),
    ];
    if !streaming {
        controls.push(b.command(tr("platform-add-random-album"), Command::QueueRandomAlbum));
    }
    controls.extend([
        MenuItem::separator(),
        b.command(tr("platform-play-next"), Command::PlayNext),
        b.command(tr("platform-add-to-queue"), Command::QueueAdd),
        b.command(tr("platform-clear-queue"), Command::QueueClear),
        MenuItem::separator(),
        MenuItem::submenu(Menu::new(tr("platform-lyrics-offset")).items([
            b.command(tr("platform-later-by-0-1-s"), Command::LyricsOffset(Change::By(LYRICS_OFFSET_STEP_MS))),
            b.command(tr("platform-earlier-by-0-1-s"), Command::LyricsOffset(Change::By(-LYRICS_OFFSET_STEP_MS))),
            b.command(tr("platform-reset"), Command::LyricsOffset(Change::To(0))),
        ])),
    ]);
    let view_items: Vec<MenuItem> = views
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let numbered = Command::View((index + 1).to_string());
            if streaming {
                b.command(name, numbered)
            } else {
                b.command_or(honeyamp_i18n::view_name(name), Command::View(name.clone()), &[numbered])
            }
        })
        .collect();
    let visual_items: Vec<MenuItem> =
        [b.command(tr("platform-next"), Command::LyricsVisual(None)), MenuItem::separator()]
            .into_iter()
            .chain(LyricsVisual::ALL.map(|visual| {
                let name = match visual {
                    LyricsVisual::Off => tr("platform-off"),
                    LyricsVisual::Glow => tr("platform-glow"),
                    LyricsVisual::Aurora => tr("platform-aurora"),
                    LyricsVisual::Halo => tr("platform-halo"),
                    LyricsVisual::Drift => tr("platform-drift"),
                };
                b.command(name, Command::LyricsVisual(Some(visual)))
            }))
            .collect();
    let languages: Vec<_> = Language::choices()
        .map(|language| {
            b.command(language.name(), Command::Language(language)).checked(language == honeyamp_i18n::selected())
        })
        .collect();
    vec![
        Menu::new("honeyamp").items([
            b.command(tr("platform-about-honeyamp"), Command::About),
            MenuItem::separator(),
            b.command(tr("platform-settings"), Command::Settings),
            MenuItem::submenu(Menu::new(tr("platform-language")).items(languages)),
            b.command(tr("platform-reload-config"), Command::ReloadConfig),
            b.command(tr("platform-launch-at-login"), Command::LaunchAtLogin(Switch::Toggle)).checked(launch_at_login),
            MenuItem::separator(),
            MenuItem::os_submenu(tr("platform-services"), SystemMenuType::Services),
            MenuItem::separator(),
            b.command(tr("platform-hide-honeyamp"), Command::Hide),
            b.item(tr("platform-hide-others"), HideOtherApps, Some("alt-cmd-h".into())),
            b.action(tr("platform-show-all"), ShowAllApps, &[]),
            MenuItem::separator(),
            b.command(tr("platform-quit-honeyamp"), Command::Quit),
        ]),
        Menu::new(tr("platform-file")).items(file),
        Menu::new(tr("platform-edit")).items(edit),
        Menu::new("View").items(
            view_items
                .into_iter()
                .chain([
                    b.command(tr("platform-next-view"), Command::NextView),
                    b.command(tr("platform-previous-view"), Command::PreviousView),
                    MenuItem::separator(),
                    b.command(tr("platform-toggle-left-panel"), Command::TogglePanel(Panel::Left)),
                    b.command(tr("platform-toggle-right-panel"), Command::TogglePanel(Panel::Right)),
                    b.command(tr("platform-full-screen-lyrics"), Command::ToggleLyricsFullscreen),
                    MenuItem::submenu(Menu::new(tr("platform-lyrics-background")).items(visual_items)),
                    b.command(tr("platform-toggle-waveform"), Command::ToggleWaveform),
                    b.command(tr("platform-toggle-spectrum"), Command::ToggleSpectrum),
                    b.command(tr("platform-toggle-format-info"), Command::ToggleFormatInfo),
                    MenuItem::separator(),
                    b.command(tr("platform-zoom-in"), Command::Zoom(Zoom::In)),
                    b.command(tr("platform-zoom-out"), Command::Zoom(Zoom::Out)),
                    b.command(tr("platform-actual-size"), Command::Zoom(Zoom::Reset)),
                    MenuItem::separator(),
                    b.command(tr("platform-go-to-playing-album"), Command::GotoPlaying),
                    b.command(tr("platform-go-to-queue"), Command::GotoQueueCurrent),
                    b.command(tr("platform-go-to-lyrics"), Command::GotoLyricsCurrent),
                    b.command(tr("platform-scroll-to-selection"), Command::RevealCursor),
                    b.command(tr("platform-back"), Command::Back),
                    MenuItem::separator(),
                    // macOS adds "Enter Full Screen" after these.
                    b.action(tr("platform-keyboard-shortcuts"), ShowKeys, &[Command::Help(None)]),
                ])
                .collect::<Vec<_>>(),
        ),
        Menu::new(tr("platform-controls")).items(controls),
        // AppKit lists the open windows in the menu named "Window".
        Menu::new("Window").items([
            b.command(tr("platform-minimize"), Command::Minimize),
            b.action(tr("platform-zoom"), ZoomWindow, &[]),
            MenuItem::separator(),
            b.command("honeyamp", Command::ShowWindow),
            b.command(tr("ui-search"), Command::ToggleSearchPopup),
            MenuItem::separator(),
            b.action(tr("platform-bring-all-to-front"), BringAllToFront, &[]),
        ]),
        Menu::new(tr("platform-help")).items([
            b.action(tr("platform-keyboard-shortcuts"), ShowKeys, &[Command::Help(None)]),
            b.command(tr("platform-all-commands"), Command::CommandLine),
            MenuItem::separator(),
            b.action(tr("platform-honeyamp-on-github"), OpenWebsite, &[]),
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
    cx.on_action(|_: &BringAllToFront, cx| {
        cx.activate(true);
        #[cfg(target_os = "macos")]
        crate::platform::macos::application::bring_all_to_front();
    });
    cx.on_action(|_: &OpenWebsite, cx| cx.open_url(WEBSITE));
}

/// Asks for a folder and adds it to the library folders (`library-add`).
pub(crate) fn add_music_folder(cx: &mut App) {
    cx.activate(true);
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: true,
        prompt: Some(tr("platform-add-to-library").into()),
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
    fn service_menus_keep_search_and_playback_but_hide_local_library_actions() {
        let keymap = Keymap::default();
        for streaming in [false, true] {
            let menus = menus(&mut Builder::new(&keymap), &[], streaming, &[], false);
            let shown = |label: &str| {
                menus.iter().flat_map(|menu| &menu.items).any(|item| match item {
                    MenuItem::Action { name, .. } => name.as_ref() == label,
                    MenuItem::Submenu(menu) => menu.name.as_ref() == label,
                    _ => false,
                })
            };
            assert_eq!(shown(tr("source-search-all")), streaming);
            for label in [
                "platform-add-music-folder",
                "platform-remove-music-folder",
                "platform-next-match",
                "platform-previous-match",
                "platform-add-random-album",
            ] {
                assert_eq!(shown(tr(label)), !streaming, "{label}");
            }
            for label in
                ["platform-filter-view", "platform-clear-filter", "platform-search-everywhere", "platform-play-next"]
            {
                assert!(shown(tr(label)), "{label}");
            }
        }
    }

    #[test]
    fn items_show_the_keys_of_the_default_keymap() {
        let keymap = Keymap::with_defaults(stroke("<Space>"));
        let shown = |command: Command| shortcut(&keymap, &[command]);
        let chord = |keys: &str| Some(keys.to_string());
        if cfg!(target_os = "macos") {
            assert_eq!(shown(Command::Quit), chord("cmd-q"));
            assert_eq!(shown(Command::CloseWindow), chord("cmd-w"));
            assert_eq!(shown(Command::Minimize), chord("cmd-m"));
            assert_eq!(shown(Command::Hide), chord("cmd-h"));
            assert_eq!(shown(Command::ToggleFullscreen), chord("ctrl-cmd-f"));
            assert_eq!(shown(Command::Settings), chord("cmd-,"));
            assert_eq!(shown(Command::Filter(None)), chord("cmd-f"));
            assert_eq!(shown(Command::Next), chord("cmd-right"));
            assert_eq!(shown(Command::NextAlbum), chord("shift-cmd-right"));
            assert_eq!(shortcut(&keymap, &[Command::View("Albums".into()), Command::View("1".into())]), chord("cmd-1"));
        } else {
            assert_eq!(shown(Command::Quit), chord("ctrl-q"));
            assert_eq!(shown(Command::CloseWindow), chord("ctrl-w"));
            assert_eq!(shown(Command::Settings), chord("ctrl-,"));
            assert_eq!(shown(Command::Filter(None)), chord("ctrl-f"));
            assert_eq!(shown(Command::Next), None, "Alt shortcuts stay with the window");
        }
        // Plain keys, Shift or Option alone and sequences are not shown.
        assert_eq!(shown(Command::PlayPause), None);
        assert_eq!(shown(Command::GotoQueueCurrent), None);
        assert_eq!(shown(Command::Seek(Change::By(SEEK_STEP_MS))), None);
        assert_eq!(shown(Command::TogglePanel(Panel::Left)), None);
        assert_eq!(shown(Command::Help(None)), None);
        assert_eq!(shown(Command::LibraryAdd("x".into())), None);
    }
}
