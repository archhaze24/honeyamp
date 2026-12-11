//! Pointer menus use the clicked target and the same actions as the keyboard.

use gpui::{App, Context, Pixels, Point, SharedString};
use honeyamp_core::command::{Change, Command, Facet};
use honeyamp_core::keymap::Context as KeyContext;
use honeyamp_core::queue::Placement;
use honeyamp_ui::album_grid::{GridEvent, GridMenuTarget, TrackMark};
use honeyamp_ui::context_menu::{ContextMenu, MenuItem};
use honeyamp_ui::queue::QueueMenuTarget;

use super::{MainWindow, key_sheet};
use crate::app;
use crate::dispatch::{self, Action, Origin};
use crate::player::Pick;

pub(crate) fn shortcut_hint(cx: &App, context: KeyContext, command: &Command) -> Option<SharedString> {
    let keymap = &app::state(cx).config.keymap;
    let (keys, _) = keymap
        .effective_bindings(context)
        .filter(|(_, bound)| *bound == command)
        .min_by_key(|(keys, _)| keys.strokes().len())?;
    Some(key_sheet::keys_text(keys.strokes()).into())
}

pub(crate) fn menu_action(
    label: &str,
    context: KeyContext,
    shortcut: Option<Command>,
    action: Action,
    origin: Origin,
    cx: &App,
) -> MenuItem {
    let hint = shortcut.and_then(|command| shortcut_hint(cx, context, &command));
    MenuItem::new(label.to_owned(), hint, move |_, cx| dispatch::post(action.clone(), origin, cx))
}

impl MainWindow {
    pub(super) fn dismiss_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if self.context_menu.take().is_none() {
            return false;
        }
        self.grid.update(cx, |grid, cx| grid.set_menu_target(None, cx));
        self.queue.update(cx, |queue, cx| queue.set_menu_target(None, cx));
        for view in [&self.lyrics, &self.screen_lyrics[0], &self.screen_lyrics[1]] {
            view.update(cx, |view, cx| view.set_menu_line(None, cx));
        }
        cx.notify();
        true
    }

    pub(super) fn open_application_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let command = |label, command: Command| {
            menu_action(label, KeyContext::Grid, Some(command.clone()), Action::Command(command), Origin::Window, cx)
        };
        let items = vec![
            command("Search library", Command::Search(None)),
            command("Filter this view", Command::Filter(None)),
            command("Clear filter", Command::FilterClear).disabled(!self.filtered),
            command("Full-screen lyrics", Command::ToggleLyricsFullscreen).disabled(self.playing_album.is_none()),
            MenuItem::separator(),
            MenuItem::new("Add music folder…", None, |_, cx| crate::platform::menu::add_music_folder(cx)),
            command("Open config", Command::OpenConfig),
            MenuItem::separator(),
            command("Command palette", Command::CommandLine),
            command("Keyboard shortcuts", Command::Help(None)),
            command("About honeyamp", Command::About),
        ];
        self.context_menu = Some(ContextMenu::new(position, items));
        cx.notify();
    }

    pub(super) fn open_queue_menu(&mut self, target: QueueMenuTarget, position: Point<Pixels>, cx: &mut Context<Self>) {
        let action =
            |label, command, action| menu_action(label, KeyContext::Queue, command, action, Origin::Window, cx);
        let queue = self.queue.read(cx);
        let title = match target {
            QueueMenuTarget::Panel => Some(("Queue".into(), "Queue actions")),
            QueueMenuTarget::Album(entry) => queue.menu_album(entry).map(|(album, _)| (album.title.clone(), "Album")),
            QueueMenuTarget::Track { entry, track } => queue
                .menu_album(entry)
                .and_then(|(album, _)| album.tracks.get(track))
                .map(|track| (track.title.clone(), "Track")),
        };
        let items = match target {
            QueueMenuTarget::Panel => vec![
                action(
                    "Go to playing track",
                    Some(Command::GotoQueueCurrent),
                    Action::Command(Command::GotoQueueCurrent),
                ),
                action(
                    "Add a random album",
                    Some(Command::QueueRandomAlbum),
                    Action::Command(Command::QueueRandomAlbum),
                ),
                MenuItem::separator(),
                action("Clear queue", Some(Command::QueueClear), Action::Command(Command::QueueClear)).destructive(),
            ],
            QueueMenuTarget::Album(_) | QueueMenuTarget::Track { .. } => {
                let (pick, label, play) = match target {
                    QueueMenuTarget::Album(entry) => (Pick::QueueAlbum { entry }, "Play album", None),
                    QueueMenuTarget::Track { entry, track } => {
                        (Pick::QueueTrack { entry, track }, "Play now", Some(Command::Activate))
                    }
                    QueueMenuTarget::Panel => unreachable!(),
                };
                let mut items = vec![action(label, play, Action::Play(pick))];
                if let QueueMenuTarget::Album(entry) = target
                    && let Some((_, Some(expanded))) = queue.menu_album(entry)
                {
                    let queue = self.queue.downgrade();
                    let label = if expanded { "Hide tracks" } else { "Show tracks" };
                    let hint = shortcut_hint(cx, KeyContext::Queue, &Command::Activate);
                    items.insert(
                        0,
                        MenuItem::new(label, hint, move |_, cx| {
                            queue.update(cx, |queue, cx| queue.toggle_fold(entry, cx)).ok();
                        }),
                    );
                }
                items.extend([
                    MenuItem::separator(),
                    action(
                        "Show album",
                        Some(Command::GotoCursor(Facet::Album)),
                        Action::ShowInWindow(pick, Some(Facet::Album)),
                    ),
                    action("Open folder", None, Action::OpenFolder(pick)),
                    MenuItem::separator(),
                    action("Remove from queue", Some(Command::QueueRemove), Action::Remove(pick)).destructive(),
                ]);
                items
            }
        };
        let Some((title, kind)) = title else { return };
        self.queue.update(cx, |queue, cx| queue.set_menu_target(Some(target), cx));
        self.context_menu = Some(ContextMenu::new(position, items).with_title(title, kind));
        cx.notify();
    }

    pub(super) fn open_grid_menu(&mut self, target: GridMenuTarget, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (pick, context, label, play) = match target {
            GridMenuTarget::Tile(album) => match self.tile_pick(album, cx) {
                pick @ Pick::Group { .. } => (pick, KeyContext::Grid, "Play group", Command::PlaySelection),
                pick => (pick, KeyContext::Grid, "Play album", Command::PlayAlbum),
            },
            GridMenuTarget::Album(album) => {
                (Pick::Album { album }, KeyContext::Album, "Play album", Command::PlayAlbum)
            }
            GridMenuTarget::Track { album, track } => {
                (Pick::AlbumTrack { album, track }, KeyContext::Album, "Play from here", Command::Activate)
            }
        };
        let action = |label, command, action| menu_action(label, context, command, action, Origin::Window, cx);
        let grid = self.grid.read(cx);
        let group = matches!(pick, Pick::Group { .. });
        let (title, kind, open) = match target {
            GridMenuTarget::Tile(album) => (
                grid.menu_title(album),
                if group { "Group" } else { "Album" },
                (grid.open_album() != Some(album)).then_some(GridEvent::OpenRequested(album)),
            ),
            GridMenuTarget::Album(album) => (
                grid.menu_title(album),
                "Album",
                grid.open_album()
                    .filter(|open| self.view_groups && *open != album && grid.group_album() != Some(album))
                    .map(|group| GridEvent::GroupAlbumOpenRequested { group, album }),
            ),
            GridMenuTarget::Track { album, track } => {
                (grid.menu_track(album, track).map(|track| track.title.clone()), "Track", None)
            }
        };
        let Some(title) = title else { return };
        let mut items = vec![action(label, Some(play), Action::Play(pick))];
        if let Some(event) = open {
            let main = cx.entity().downgrade();
            let hint = shortcut_hint(cx, KeyContext::Grid, &Command::Open);
            let label = if group { "Open group" } else { "Open album" };
            items.insert(
                0,
                MenuItem::new(label, hint, move |window, cx| {
                    main.update(cx, |main, cx| main.on_grid_event(&main.grid.clone(), &event, window, cx)).ok();
                }),
            );
        }
        if let GridMenuTarget::Track { album, track } = target {
            if grid.menu_track(album, track).is_some_and(|track| track.mark == TrackMark::Lyrics) {
                items.push(action("Play from matched line", Some(Command::PlayFromLine), Action::PlayFromLine(pick)));
            }
            items.push(action("Play album", Some(Command::PlayAlbum), Action::Play(Pick::Album { album })));
        }
        if !group {
            items.extend([
                MenuItem::separator(),
                action("Play next", Some(Command::PlayNext), Action::Enqueue(pick, Placement::Next)),
                action("Add to queue", Some(Command::QueueAdd), Action::Enqueue(pick, Placement::End)),
                MenuItem::separator(),
                action(
                    "Show artist",
                    Some(Command::GotoCursor(Facet::Artist)),
                    Action::ShowInWindow(pick, Some(Facet::Artist)),
                ),
                action("Open folder", None, Action::OpenFolder(pick)),
            ]);
        }
        self.grid.update(cx, |grid, cx| grid.set_menu_target(Some(target), cx));
        self.context_menu = Some(ContextMenu::new(position, items).with_title(title, kind));
        cx.notify();
    }

    pub(super) fn open_lyrics_menu(
        &mut self,
        time: Option<f32>,
        title: Option<SharedString>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let context = if self.screen_shown { KeyContext::LyricsFullscreen } else { KeyContext::Lyrics };
        let action = |label, command: Command| {
            menu_action(label, context, Some(command.clone()), Action::Command(command), Origin::Window, cx)
        };
        let mut items = Vec::new();
        if let Some(time) = time {
            let seek = Command::Seek(Change::To((f64::from(time) * 1000.0).round() as i64));
            let shortcut = (!self.screen_shown).then_some(Command::Activate);
            items.push(menu_action("Seek to this line", context, shortcut, Action::Command(seek), Origin::Window, cx));
            items.push(MenuItem::separator());
        }
        items.extend([
            action("Show lyrics earlier", Command::LyricsOffset(Change::By(-100))),
            action("Show lyrics later", Command::LyricsOffset(Change::By(100))),
            action("Reset lyric timing", Command::LyricsOffset(Change::To(0))),
            MenuItem::separator(),
            action(
                if self.screen_shown { "Exit full-screen lyrics" } else { "Full-screen lyrics" },
                Command::ToggleLyricsFullscreen,
            ),
        ]);
        if self.screen_shown {
            items.push(action("Next visual", Command::LyricsVisual(None)));
        }
        let menu = ContextMenu::new(position, items).with_title(title.unwrap_or_else(|| "Lyrics".into()), "Lyrics");
        self.context_menu = Some(menu);
        cx.notify();
    }
}
