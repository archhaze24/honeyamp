//! Pointer menus use the clicked target and the same actions as the keyboard.

use std::rc::Rc;

use gpui::{App, ClipboardItem, Context, Entity, Focusable, Pixels, Point, SharedString, Window};
use honeyamp_core::command::{Area, Change, Command, Facet, LyricsChoice};
use honeyamp_core::keymap::{Context as KeyContext, KeyMatch, Keymap};
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_core::queue::Placement;
use honeyamp_ui::album_grid::{GridEvent, GridFocus, GridMenuTarget, TrackMark};
use honeyamp_ui::context_menu::{ContextMenu, MenuAnchor, MenuItem};
use honeyamp_ui::lyrics::LyricsView;
use honeyamp_ui::queue::QueueMenuTarget;

use super::source::shortcuts::queue_remote;
use super::{MainWindow, feedback, key_sheet};
use crate::app;
use crate::dispatch::{self, Action, Origin};
use crate::player::{self, Pick, ShareArchive, ShareItem};

fn menu_copy_binding(map: &Keymap, context: KeyContext, stroke: KeyStroke) -> bool {
    // The filter and command line keep focus on a right click. Search has
    // its own copy binding, so a search override must stay local.
    let context =
        if matches!(context, KeyContext::Filter | KeyContext::CommandLine) && map.allows_fallback(context, stroke) {
            KeyContext::Global
        } else {
            context
        };
    matches!(map.lookup(context, &[stroke]), KeyMatch::Command(Command::CopySelection))
}

fn field_copy_key() -> KeyStroke {
    let mac = cfg!(target_os = "macos");
    KeyStroke::new(Modifiers { cmd: mac, ctrl: !mac, ..Modifiers::NONE }, Key::Char('c'))
}

/// Leave native Copy and window shortcuts to the field or the system.
pub(crate) fn menu_key(
    menu: &mut ContextMenu,
    key: &gpui::Keystroke,
    context: KeyContext,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some((stroke, _)) = crate::keyseq::read(key, crate::keyseq::layout(cx), false) else { return true };
    if stroke.modifiers == Modifiers::NONE
        && matches!(stroke.key, Key::Down | Key::Up | Key::Char('j' | 'k') | Key::Home | Key::End | Key::Escape)
    {
        honeyamp_ui::keyboard_cursor::show(window, cx);
    }
    match (stroke.modifiers, stroke.key) {
        (Modifiers::NONE, Key::Down | Key::Char('j')) => menu.navigate(true),
        (Modifiers::NONE, Key::Up | Key::Char('k')) => menu.navigate(false),
        (Modifiers::NONE, Key::Home) => menu.navigate_edge(true),
        (Modifiers::NONE, Key::End) => menu.navigate_edge(false),
        (Modifiers::NONE, Key::Escape) => menu.close(cx),
        (Modifiers::NONE, Key::Enter) => {
            if menu.activate(window, cx) {
                menu.close(cx);
            }
        }
        _ if menu_copy_binding(&app::state(cx).config.keymap, context, stroke) => {
            if menu.copy_title(window, cx) {
                menu.close(cx);
            } else if context.is_text_input() && stroke == field_copy_key() {
                return false;
            }
        }
        _ => return !crate::keyseq::native_close_key(key),
    }
    true
}

pub(crate) fn shortcut_hint(cx: &App, context: KeyContext, command: &Command) -> Option<SharedString> {
    let keymap = &app::state(cx).config.keymap;
    if crate::controller::active(cx) {
        return keymap
            .effective_bindings(context)
            .filter(|(_, bound)| *bound == command)
            .find_map(|(keys, _)| crate::controller::hint(cx, context, keys.strokes()))
            .or_else(|| crate::controller::binding(cx, context.is_text_input(), command.name()));
    }
    keyboard_hint(keymap, context, command)
}

fn keyboard_hint(keymap: &Keymap, context: KeyContext, command: &Command) -> Option<SharedString> {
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

fn queue_menu_action(
    label: &str,
    shortcut: Option<Command>,
    action: Action,
    block: u64,
    entries: Rc<[u64]>,
    cx: &App,
) -> MenuItem {
    let hint = shortcut.and_then(|command| shortcut_hint(cx, KeyContext::Queue, &command));
    MenuItem::new(label.to_owned(), hint, move |_, cx| {
        let (action, entries) = (action.clone(), entries.clone());
        cx.defer(move |cx| {
            // Validate when dispatch runs, since another action may have shifted the track indices.
            let current = player::with(cx, |player, _| player.queue_menu_entries(block));
            if current.as_deref() == Some(entries.as_ref()) {
                dispatch::dispatch(action, Origin::Window, None, cx, |outcome, cx| {
                    dispatch::report(outcome, Origin::Window, cx);
                });
            }
        });
    })
}

pub(crate) fn copy_file_menu_items(pick: Pick, context: KeyContext, cx: &mut App) -> Vec<MenuItem> {
    file_menu_items(move |cx| player::with(cx, |player, _| player.file_to_share(pick)?.ok()), Some(context), cx)
}

pub(super) fn file_menu_items(
    resolve: impl Fn(&mut App) -> Option<ShareItem> + Copy + 'static,
    context: Option<KeyContext>,
    cx: &mut App,
) -> Vec<MenuItem> {
    let Some(item) = resolve(cx) else { return Vec::new() };
    let label = match &item {
        ShareItem::Track { .. } => honeyamp_i18n::tr("app-copy"),
        ShareItem::Archive(ShareArchive::Album(_)) => honeyamp_i18n::tr("app-album-zip"),
        ShareItem::Archive(ShareArchive::Artist(_)) => honeyamp_i18n::tr("app-artist-zip"),
    };
    let action = |label: &'static str, hint, original| {
        let expected = item.clone();
        MenuItem::new(label, hint, move |window, cx| {
            // The same index or key can resolve to a different file after an update.
            if resolve(cx).as_ref() == Some(&expected) {
                crate::file_share::copy_item(Ok(expected.clone()), original, window, cx);
            }
        })
    };
    let hint = |cmd| context.and_then(|context| shortcut_hint(cx, context, &cmd));
    let mut items = vec![action(label, hint(Command::CopyFile), false)];
    if matches!(item, ShareItem::Track { plan: Some(ref plan), .. } if plan.has_additions()) {
        items.push(action(honeyamp_i18n::tr("app-original"), hint(Command::CopyOriginal), true));
    }
    items
}

pub(super) fn station_menu_item(station: crate::api::TrackStation, context: Option<KeyContext>, cx: &App) -> MenuItem {
    let hint = context.and_then(|context| shortcut_hint(cx, context, &Command::TrackWave));
    MenuItem::new(honeyamp_i18n::tr("command-track-wave"), hint, move |_, cx| {
        station.clone().start(cx);
    })
}

impl MainWindow {
    pub(super) fn open_playing_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.dialog_open() || self.command_open {
            return;
        }
        if let Some(station) = crate::api::TrackStation::playing(cx) {
            let item = station_menu_item(station, None, cx);
            ContextMenu::new(position, vec![item]).present(&mut self.context_menu, cx);
        }
    }

    pub(super) fn open_cursor_menu(&mut self, area: Area, window: &Window, cx: &mut Context<Self>) {
        match if self.screen_shown { Area::Lyrics } else { area } {
            Area::Lyrics => {
                let view = if self.screen_shown {
                    let stacked = honeyamp_ui::lyrics_screen::is_stacked(f32::from(window.viewport_size().width));
                    self.screen_lyrics[usize::from(stacked)].clone()
                } else {
                    self.lyrics.clone()
                };
                let (line, position) = view.read(cx).menu_anchor();
                self.open_lyrics_menu(view, line, position, cx);
            }
            Area::Queue => {
                let queue = self.queue.read(cx);
                let target = match queue.cursor() {
                    Some((entry, Some(track))) => QueueMenuTarget::Track { entry, track },
                    Some((entry, None)) => QueueMenuTarget::Album(entry),
                    None => QueueMenuTarget::Panel,
                };
                self.open_queue_menu(target, queue.menu_anchor(), cx);
            }
            Area::Grid => {
                let grid = self.grid.read(cx);
                let Some(album) = grid.cursor_album() else { return };
                let target = match grid.focus() {
                    GridFocus::Tiles => GridMenuTarget::Tile(album),
                    GridFocus::Strip => GridMenuTarget::AlbumStrip(album),
                    GridFocus::Meta => GridMenuTarget::Album(album),
                    GridFocus::Tracks => {
                        let Some((album, track)) = grid.track_cursor() else { return };
                        GridMenuTarget::Track { album, track }
                    }
                };
                let Some(position) = grid.menu_anchor() else { return };
                self.open_grid_menu(target, position, cx);
            }
        }
        if let Some(menu) = &self.context_menu {
            menu.navigate(true);
            cx.notify();
        }
    }

    pub(super) fn copyable_menu(menu: ContextMenu, text: String, cx: &Context<Self>) -> ContextMenu {
        let host = cx.entity().downgrade();
        menu.with_title_copy(text, move |_, cx| {
            host.update(cx, |main, cx| main.show_copied(cx)).ok();
        })
    }

    fn show_copied(&mut self, cx: &mut Context<Self>) {
        self.show_toast(feedback::copied(), feedback::STATE_TIME, cx);
    }

    pub(super) fn can_copy_at_cursor(&self, window: &Window, cx: &App) -> bool {
        !self.about
            && !self.details.open()
            && !self.confirming()
            && !self.context_menu.as_ref().is_some_and(ContextMenu::is_open)
            && !self.key_context(window, cx).is_text_input()
    }

    pub(super) fn choose_download_folder(
        &mut self,
        anchor: impl Into<MenuAnchor>,
        items: Vec<MenuItem>,
        cx: &mut Context<Self>,
    ) {
        let menu = ContextMenu::new(anchor, items);
        menu.navigate(true);
        menu.present(&mut self.context_menu, cx);
        cx.notify();
    }

    pub(super) fn file_at_cursor(&mut self, area: Area, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_copy_at_cursor(window, cx) {
            return;
        }
        if area == Area::Queue
            && let Some((entry, Some(row))) = self.queue.read(cx).cursor()
            && let Some(remote) = queue_remote(entry, row, cx)
        {
            let source = (remote.provider.clone(), remote.digest);
            if command != Command::CopyOriginal
                && let Some(items) =
                    crate::file_share::remote::shortcut(&source, &remote.id, command == Command::Download, window, cx)
            {
                self.choose_download_folder(self.queue.read(cx).menu_anchor(), items, cx);
            }
            return;
        }
        if command != Command::Download
            && (area != Area::Grid || self.grid.read(cx).focus() != GridFocus::Meta)
            && let Some(pick) = self.navigation_pick(area, cx)
        {
            crate::file_share::copy_at(pick, command == Command::CopyOriginal, window, cx);
        }
    }

    pub(super) fn copy_at_cursor(&mut self, area: Area, window: &Window, cx: &mut Context<Self>) {
        if !self.can_copy_at_cursor(window, cx) {
            return;
        }
        let text = match area {
            Area::Lyrics => {
                let lyrics = self.lyrics.read(cx);
                if !lyrics.focus_handle(cx).is_focused(window) {
                    return;
                }
                lyrics.cursor().and_then(|index| lyrics.menu_line(index)).map(|line| line.text.to_string())
            }
            Area::Grid if self.source.active => self.source.selection_text(cx),
            Area::Grid if self.playlists.active => self.playlists.selection_text(cx),
            Area::Grid if self.grid.read(cx).focus() == GridFocus::Meta => None,
            Area::Grid | Area::Queue => match self.navigation_pick(area, cx) {
                Some(Pick::Group { group }) => self.grid.read(cx).menu_title(group).map(|title| title.to_string()),
                Some(pick) => player::with(cx, |player, cx| player.describe(pick, " - ", cx)),
                None => None,
            },
        };
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.show_copied(cx);
        }
    }

    pub(super) fn dismiss_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.context_menu.as_mut().filter(|menu| menu.is_open()) else { return false };
        menu.close(cx);
        cx.notify();
        true
    }

    pub(super) fn open_application_menu(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let context = self.key_context(window, cx);
        let command = |label, command: Command| {
            menu_action(label, context, Some(command.clone()), Action::Command(command), Origin::Window, cx)
        };
        let mut items = Vec::new();
        if !self.source.active || self.source.can_search() {
            let name = if self.source.active { "source-search-all" } else { "app-search-lib" };
            items.push(command(honeyamp_i18n::tr(name), Command::Search(None)));
        }
        if !self.source.active || self.source.searchable_list() {
            items.push(command(honeyamp_i18n::tr("app-filter-view"), Command::Filter(None)));
        }
        items.extend([
            command(honeyamp_i18n::tr("app-clear"), Command::FilterClear).disabled(!self.can_clear_filter(cx)),
            command(honeyamp_i18n::tr("app-full"), Command::ToggleLyricsFullscreen)
                .disabled(self.playing_album.is_none()),
        ]);
        items.extend(self.track_view_item(position, cx));
        if cfg!(target_os = "macos") {
            let label = if window.is_simple_fullscreen() || window.is_fullscreen() {
                honeyamp_i18n::tr("app-exit")
            } else {
                honeyamp_i18n::tr("app-enter")
            };
            items.push(command(label, Command::ToggleFullscreen));
        }
        items.push(MenuItem::separator());
        if !self.source.active {
            items.push(MenuItem::new(honeyamp_i18n::tr("app-add"), None, |_, cx| {
                crate::platform::menu::add_music_folder(cx)
            }));
        }
        items.extend([
            command(honeyamp_i18n::tr("platform-settings"), Command::Settings),
            command(honeyamp_i18n::tr("sound-title"), Command::OPEN_SOUND),
            command(honeyamp_i18n::tr("app-config"), Command::OpenConfig),
            MenuItem::separator(),
            command(honeyamp_i18n::tr("app-palette"), Command::CommandLine),
            command(honeyamp_i18n::tr("app-keys"), Command::Help(None)),
            command(honeyamp_i18n::tr("app-about"), Command::About),
        ]);
        ContextMenu::new(position, items).present(&mut self.context_menu, cx);
        cx.notify();
    }

    pub(super) fn open_queue_menu(&mut self, target: QueueMenuTarget, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.keys.cancel(honeyamp_ui::motion::Clock::global(cx));
        let queue = self.queue.read(cx);
        if queue.visual_contains(target) {
            let Some(entries) = queue.visual_entries() else { return };
            let entries = Rc::new(entries);
            let item = |label, command: Command| {
                let main = cx.entity().downgrade();
                let entries = entries.clone();
                let hint = shortcut_hint(cx, KeyContext::Queue, &command);
                MenuItem::new(label, hint, move |_, cx| {
                    let _ = main.update(cx, |main, cx| {
                        if main.queue.read(cx).visual_entries().as_ref() == Some(&entries) {
                            let outcome = main.apply_queue_range(command.clone(), cx);
                            cx.defer(move |cx| dispatch::report(outcome, Origin::Window, cx));
                        }
                    });
                })
            };
            let mut items = vec![item(honeyamp_i18n::tr("app-from-selection"), Command::Activate)];
            let up = queue.visual_move(false).is_some();
            let down = queue.visual_move(true).is_some();
            if up || down {
                items.push(item(honeyamp_i18n::tr("app-up"), Command::QueueMoveUp).disabled(!up));
                items.push(item(honeyamp_i18n::tr("app-down"), Command::QueueMoveDown).disabled(!down));
            }
            items.push(MenuItem::separator());
            items.push(item(honeyamp_i18n::tr("app-remove"), Command::QueueRemove).destructive());
            let title = honeyamp_i18n::format("ui-tracks", &[("count", entries.len().into())]);
            ContextMenu::new(position, items)
                .with_title(title, honeyamp_i18n::tr("app-selected"))
                .present(&mut self.context_menu, cx);
            cx.notify();
            return;
        }
        self.queue.update(cx, |queue, cx| queue.clear_visual(cx));
        let action =
            |label, command, action| menu_action(label, KeyContext::Queue, command, action, Origin::Window, cx);
        let queue = self.queue.read(cx);
        let title = match target {
            QueueMenuTarget::Panel => Some((honeyamp_i18n::tr("app-queue").into(), honeyamp_i18n::tr("app-actions"))),
            QueueMenuTarget::Album(entry) => queue.menu_album(entry).map(|(album, _)| {
                let kind = if album.playlist { "queue-playlist" } else { "app-album" };
                (album.title.clone(), honeyamp_i18n::tr(kind))
            }),
            QueueMenuTarget::Track { entry, track } => queue
                .menu_album(entry)
                .and_then(|(album, _)| album.tracks.get(track))
                .map(|track| (track.title.clone(), honeyamp_i18n::tr("app-track"))),
        };
        let (items, pick) = match target {
            QueueMenuTarget::Panel => {
                let mut items = vec![];
                if !queue.is_empty() {
                    items.push(action(
                        honeyamp_i18n::tr("app-go"),
                        Some(Command::GotoQueueCurrent),
                        Action::Command(Command::GotoQueueCurrent),
                    ));
                }
                if !self.source.active {
                    items.push(action(
                        honeyamp_i18n::tr("app-random"),
                        Some(Command::QueueRandomAlbum),
                        Action::Command(Command::QueueRandomAlbum),
                    ));
                }
                if !queue.is_empty() {
                    items.push(MenuItem::separator());
                    items.push(
                        action(
                            honeyamp_i18n::tr("app-clear-queue"),
                            Some(Command::QueueClear),
                            Action::Command(Command::QueueClear),
                        )
                        .destructive(),
                    );
                }
                if items.is_empty() {
                    return;
                }
                (items, None)
            }
            QueueMenuTarget::Album(_) | QueueMenuTarget::Track { .. } => {
                let (entry, pick, label, play) = match target {
                    QueueMenuTarget::Album(entry) => {
                        let label = if queue.menu_album(entry).is_some_and(|(block, _)| block.playlist) {
                            honeyamp_i18n::tr("playlist-play")
                        } else {
                            honeyamp_i18n::tr("app-play-album")
                        };
                        (entry, Pick::QueueAlbum { entry }, label, None)
                    }
                    QueueMenuTarget::Track { entry, track } => (
                        entry,
                        Pick::QueueTrack { entry, track },
                        honeyamp_i18n::tr("app-now"),
                        Some(Command::Activate),
                    ),
                    QueueMenuTarget::Panel => unreachable!(),
                };
                let expanded = queue.menu_album(entry).and_then(|(_, expanded)| expanded);
                let playlist_header = matches!(target, QueueMenuTarget::Album(_))
                    && queue.menu_album(entry).is_some_and(|(block, _)| block.playlist);
                let Some(entries) = player::with(cx, |player, _| player.queue_menu_entries(entry)) else { return };
                let entries: Rc<[u64]> = entries.into();
                let (album, artist, folder) = if playlist_header {
                    (false, false, false)
                } else {
                    player::with(cx, |p, cx| {
                        (
                            p.locate_related(pick, Facet::Album, cx).is_some(),
                            p.locate_related(pick, Facet::Artist, cx).is_some(),
                            p.folder_for(pick).is_some(),
                        )
                    })
                };
                let station = if let QueueMenuTarget::Track { track, .. } = target {
                    queue_remote(entry, track, cx).and_then(|remote| crate::api::TrackStation::for_stream(&remote, cx))
                } else {
                    None
                };
                let action =
                    |label, command, action| queue_menu_action(label, command, action, entry, entries.clone(), cx);
                let mut items = vec![action(label, play, Action::Play(pick))];
                if let Some(station) = station {
                    let focused = self.queue.read(cx).cursor()
                        == Some((
                            entry,
                            match target {
                                QueueMenuTarget::Track { track, .. } => Some(track),
                                _ => None,
                            },
                        ));
                    items.push(station_menu_item(station, focused.then_some(KeyContext::Queue), cx));
                }
                if matches!(target, QueueMenuTarget::Album(_))
                    && let Some(expanded) = expanded
                {
                    let queue = self.queue.downgrade();
                    let label = if expanded { honeyamp_i18n::tr("app-hide") } else { honeyamp_i18n::tr("app-show") };
                    let hint = shortcut_hint(cx, KeyContext::Queue, &Command::Activate);
                    items.insert(
                        0,
                        MenuItem::new(label, hint, move |_, cx| {
                            queue
                                .update(cx, |queue, cx| {
                                    if queue.menu_album(entry).is_some_and(|(_, open)| open == Some(expanded)) {
                                        queue.toggle_fold(entry, cx);
                                    }
                                })
                                .ok();
                        }),
                    );
                }
                if !playlist_header {
                    let mut links = Vec::new();
                    for (facet, label, available) in
                        [(Facet::Album, "app-show-album", album), (Facet::Artist, "app-show-artist", artist)]
                    {
                        if available {
                            links.push(action(
                                honeyamp_i18n::tr(label),
                                Some(Command::GotoCursor(facet)),
                                Action::ShowInWindow(pick, Some(facet)),
                            ));
                        }
                    }
                    if folder {
                        links.push(action(
                            honeyamp_i18n::tr("app-folder"),
                            Some(Command::OpenFolder),
                            Action::OpenFolder(pick),
                        ));
                    }
                    if !links.is_empty() {
                        items.push(MenuItem::separator());
                        items.extend(links);
                    }
                }
                if let QueueMenuTarget::Track { track, .. } = target
                    && let Some(liked) = self.queue.read(cx).track_like(entry, track)
                {
                    let label = honeyamp_i18n::tr(if liked { "plugins-unlike" } else { "plugins-like" });
                    let hint = shortcut_hint(cx, KeyContext::Queue, &Command::Like);
                    let owner = cx.weak_entity();
                    let expected = entries.clone();
                    items.push(MenuItem::new(label, hint, move |_, cx| {
                        let _ = owner.update(cx, |main, cx| {
                            if main.queue.read(cx).track_like(entry, track) == Some(liked)
                                && player::with(cx, |p, _| p.queue_menu_entries(entry)).as_deref()
                                    == Some(expected.as_ref())
                            {
                                main.toggle_stream_like(Some((entry, track)), cx);
                            }
                        });
                    }));
                }
                let remove = action(honeyamp_i18n::tr("app-remove"), Some(Command::QueueRemove), Action::Remove(pick));
                let track = match target {
                    QueueMenuTarget::Track { track, .. } => Some(track),
                    _ => None,
                };
                let moves = [
                    (honeyamp_i18n::tr("app-up"), Command::QueueMoveUp, false),
                    (honeyamp_i18n::tr("app-down"), Command::QueueMoveDown, true),
                ]
                .map(|(label, command, down)| (label, command, self.queue.read(cx).step_move(entry, track, down)));
                if moves.iter().any(|(_, _, movement)| movement.is_some()) {
                    items.push(MenuItem::separator());
                    for (label, command, movement) in moves {
                        let disabled = movement.is_none();
                        let hint = shortcut_hint(cx, KeyContext::Queue, &command);
                        let queue = self.queue.downgrade();
                        items.push(
                            MenuItem::new(label, hint, move |_, cx| {
                                if let Some(movement) = &movement
                                    && let Some(queue) = queue.upgrade()
                                    && queue
                                        .read(cx)
                                        .step_move(entry, track, command == Command::QueueMoveDown)
                                        .as_ref()
                                        == Some(movement)
                                {
                                    queue.update(cx, |queue, cx| queue.request_reorder(movement.clone(), cx));
                                }
                            })
                            .disabled(disabled),
                        );
                    }
                }
                if let QueueMenuTarget::Track { entry, track } = target
                    && let Some(remote) = queue_remote(entry, track, cx)
                {
                    items.extend(crate::file_share::remote::actions(
                        &(remote.provider.clone(), remote.digest),
                        &remote.id,
                        cx,
                    ));
                }
                items.extend(copy_file_menu_items(pick, KeyContext::Queue, cx));
                items.extend([MenuItem::separator(), remove.destructive()]);
                (items, Some(pick))
            }
        };
        let Some((title, kind)) = title else { return };
        let menu = ContextMenu::new(position, items).with_title(title.clone(), kind);
        match pick {
            Some(pick) => Self::copyable_menu(menu, player::clipboard_text(pick, &title, cx), cx),
            None => menu,
        }
        .present(&mut self.context_menu, cx);
        cx.notify();
    }

    pub(super) fn open_grid_menu(&mut self, target: GridMenuTarget, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.keys.cancel(honeyamp_ui::motion::Clock::global(cx));
        let grid = self.grid.read(cx);
        if grid.visual_contains(target) {
            let selection = grid.visual_items();
            let Some(count) = grid.visual_count() else { return };
            let context = if grid.in_tracks() { KeyContext::Album } else { KeyContext::Grid };
            let item = |label, command, placement| {
                let main = cx.entity().downgrade();
                let selection = selection.clone();
                let hint = shortcut_hint(cx, context, &command);
                MenuItem::new(label, hint, move |_, cx| {
                    let _ = main.update(cx, |main, cx| {
                        if main.grid.read(cx).visual_items() == selection {
                            let outcome = main.apply_visual(placement, cx);
                            cx.defer(move |cx| dispatch::report(outcome, Origin::Window, cx));
                        }
                    });
                })
            };
            let play = if grid.in_tracks() { Command::PlayAlbum } else { Command::PlaySelection };
            let mut items = vec![
                item(honeyamp_i18n::tr("app-selection"), play, None),
                item(honeyamp_i18n::tr("app-play-next"), Command::PlayNext, Some(Placement::Next)),
                item(honeyamp_i18n::tr("app-enqueue"), Command::QueueAdd, Some(Placement::End)),
            ];
            if app::state(cx).config.library.playlists {
                let grid = self.grid.clone();
                let hint = shortcut_hint(cx, context, &Command::AddToPlaylist);
                items.push(MenuItem::new(honeyamp_i18n::tr("playlist-add"), hint, move |_, cx| {
                    if grid.read(cx).visual_items() == selection {
                        dispatch::post(Action::Command(Command::AddToPlaylist), Origin::Window, cx);
                    }
                }));
            }
            ContextMenu::new(position, items)
                .with_title(count.label(), honeyamp_i18n::tr("app-selected"))
                .present(&mut self.context_menu, cx);
            cx.notify();
            return;
        }
        self.grid.update(cx, |grid, cx| grid.clear_visual(cx));
        let (pick, context, label, play) = match target {
            GridMenuTarget::Tile(album) => match self.tile_pick(album, cx) {
                pick @ Pick::Group { .. } => {
                    (pick, KeyContext::Grid, honeyamp_i18n::tr("app-play-group"), Command::PlaySelection)
                }
                pick => (pick, KeyContext::Grid, honeyamp_i18n::tr("app-play-album"), Command::PlayAlbum),
            },
            GridMenuTarget::Album(album) | GridMenuTarget::AlbumStrip(album) => {
                (Pick::Album { album }, KeyContext::Album, honeyamp_i18n::tr("app-play-album"), Command::PlayAlbum)
            }
            GridMenuTarget::Track { album, track } => {
                (Pick::AlbumTrack { album, track }, KeyContext::Album, honeyamp_i18n::tr("app-here"), Command::Activate)
            }
        };
        let action = |label, command, action| menu_action(label, context, command, action, Origin::Window, cx);
        let grid = self.grid.read(cx);
        let group = matches!(pick, Pick::Group { .. });
        let (title, kind, open) = match target {
            GridMenuTarget::Tile(album) => (
                grid.menu_title(album),
                if group { honeyamp_i18n::tr("app-group") } else { honeyamp_i18n::tr("app-album") },
                (grid.open_album() != Some(album)).then_some(GridEvent::OpenRequested(album)),
            ),
            GridMenuTarget::Album(album) | GridMenuTarget::AlbumStrip(album) => (
                grid.menu_title(album),
                honeyamp_i18n::tr("app-album"),
                grid.open_album()
                    .filter(|open| self.view_groups && *open != album && grid.group_album() != Some(album))
                    .map(|group| GridEvent::GroupAlbumOpenRequested { group, album }),
            ),
            GridMenuTarget::Track { album, track } => {
                (grid.menu_track(album, track).map(|track| track.title.clone()), honeyamp_i18n::tr("app-track"), None)
            }
        };
        let Some(title) = title else { return };
        let mut items = vec![action(label, Some(play), Action::Play(pick))];
        if let Some(event) = open {
            let main = cx.entity().downgrade();
            let hint = shortcut_hint(cx, KeyContext::Grid, &Command::Open);
            let label = if group { honeyamp_i18n::tr("app-open-group") } else { honeyamp_i18n::tr("app-open-album") };
            items.insert(
                0,
                MenuItem::new(label, hint, move |window, cx| {
                    main.update(cx, |main, cx| main.on_grid_event(&main.grid.clone(), &event, window, cx)).ok();
                }),
            );
        }
        if let GridMenuTarget::Track { album, track } = target {
            if grid.menu_track(album, track).is_some_and(|track| track.mark == TrackMark::Lyrics) {
                items.push(action(
                    honeyamp_i18n::tr("app-matched"),
                    Some(Command::PlayFromLine),
                    Action::PlayFromLine(pick),
                ));
            }
            items.push(action(
                honeyamp_i18n::tr("app-play-album"),
                Some(Command::PlayAlbum),
                Action::Play(Pick::Album { album }),
            ));
        }
        if !group {
            items.extend([
                MenuItem::separator(),
                action(
                    honeyamp_i18n::tr("app-play-next"),
                    Some(Command::PlayNext),
                    Action::Enqueue(pick, Placement::Next),
                ),
                action(
                    honeyamp_i18n::tr("app-enqueue"),
                    Some(Command::QueueAdd),
                    Action::Enqueue(pick, Placement::End),
                ),
            ]);
            if app::state(cx).config.library.playlists {
                let main = cx.entity().downgrade();
                let hint = shortcut_hint(cx, context, &Command::AddToPlaylist);
                items.push(MenuItem::new(honeyamp_i18n::tr("playlist-add"), hint, move |window, cx| {
                    let _ = main.update(cx, |main, cx| main.add_picks_to_playlist(vec![pick], window, cx));
                }));
            }
            items.extend([
                MenuItem::separator(),
                action(
                    honeyamp_i18n::tr("app-show-artist"),
                    Some(Command::GotoCursor(Facet::Artist)),
                    Action::ShowInWindow(pick, Some(Facet::Artist)),
                ),
                action(honeyamp_i18n::tr("app-folder"), Some(Command::OpenFolder), Action::OpenFolder(pick)),
            ]);
        }
        let copy_context = if matches!(target, GridMenuTarget::AlbumStrip(_)) { KeyContext::Grid } else { context };
        for (id, name, label, digest) in crate::api::context_actions(pick, cx) {
            let hint = shortcut_hint(cx, copy_context, &Command::Plugin { id: id.clone(), action: name.clone() });
            items.push(MenuItem::new(label, hint, move |_, cx| {
                let (id, name) = (id.clone(), name.clone());
                cx.defer(move |cx| {
                    if let Err(error) = crate::api::context_action(&id, &name, digest, pick, cx) {
                        app::notify_main_window(error, cx);
                    }
                });
            }));
        }
        items.extend(copy_file_menu_items(pick, copy_context, cx));
        let copy = player::clipboard_text(pick, &title, cx);
        let menu = ContextMenu::new(position, items).with_title(title, kind);
        Self::copyable_menu(menu, copy, cx).present(&mut self.context_menu, cx);
        cx.notify();
    }

    pub(super) fn open_lyrics_menu(
        &mut self,
        view: Entity<LyricsView>,
        index: Option<usize>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.keys.cancel(honeyamp_ui::motion::Clock::global(cx));
        let context = if self.screen_shown { KeyContext::LyricsFullscreen } else { KeyContext::Lyrics };
        let action = |label, command: Command| {
            menu_action(label, context, Some(command.clone()), Action::Command(command), Origin::Window, cx)
        };
        let picked = index.and_then(|index| view.read(cx).menu_line(index).cloned().map(|line| (index, line)));
        let title = picked.as_ref().map(|(_, line)| line.text.clone());
        let mut items = Vec::new();
        let timed = !view.read(cx).is_plain() && !view.read(cx).is_empty();
        if timed && let Some((index, line)) = picked {
            let hint = if self.screen_shown { None } else { shortcut_hint(cx, context, &Command::Activate) };
            items.push(MenuItem::new(honeyamp_i18n::tr("app-seek"), hint, move |_, cx| {
                view.update(cx, |view, cx| {
                    if view.menu_line(index) == Some(&line) {
                        view.activate_line(index, cx);
                    }
                });
            }));
            items.push(MenuItem::separator());
        }
        if timed {
            items.extend([
                action(honeyamp_i18n::tr("app-early"), Command::LyricsOffset(Change::By(-100))),
                action(honeyamp_i18n::tr("app-later"), Command::LyricsOffset(Change::By(100))),
                action(honeyamp_i18n::tr("app-reset"), Command::LyricsOffset(Change::To(0))),
                MenuItem::separator(),
            ]);
        }
        if let Some(local) = self.feedback.lyrics_local() {
            let (label, choice) = if local {
                (honeyamp_i18n::tr("app-auto"), LyricsChoice::Auto)
            } else {
                (honeyamp_i18n::tr("app-local"), LyricsChoice::Local)
            };
            items.push(action(label, Command::LyricsSource(choice)));
            items.push(MenuItem::separator());
        }
        items.push(action(
            if self.screen_shown { honeyamp_i18n::tr("app-close-lyrics") } else { honeyamp_i18n::tr("app-full") },
            Command::ToggleLyricsFullscreen,
        ));
        if self.screen_shown {
            items.push(action(honeyamp_i18n::tr("app-visual"), Command::LyricsVisual(None)));
        }
        let menu = ContextMenu::new(position, items);
        match title {
            Some(title) if !title.trim().is_empty() => Self::copyable_menu(
                menu.with_title(title.clone(), honeyamp_i18n::tr("app-lyrics")),
                title.to_string(),
                cx,
            ),
            _ => {
                let title = self.shown_track.as_ref().map(|(_, _, title)| title.clone()).unwrap_or_default();
                menu.with_title(title, honeyamp_i18n::tr("app-lyrics"))
            }
        }
        .present(&mut self.context_menu, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::config::Config;

    #[test]
    fn sound_hint_follows_the_focused_keymap_and_ignores_eq_edits() {
        let hint = |map: &Keymap, context| keyboard_hint(map, context, &Command::OPEN_SOUND);
        assert_eq!(hint(&Keymap::default(), KeyContext::Grid).as_deref(), Some("g e"));
        let config = Config::from_toml(
            "[keymap.global]\n'g e' = 'eq on'\n'g x' = 'eq'\n\
             [keymap.queue]\n'g x' = 'mute'",
        )
        .unwrap()
        .config;
        assert_eq!(hint(&config.keymap, KeyContext::Grid).as_deref(), Some("g x"));
        assert_eq!(hint(&config.keymap, KeyContext::Queue), None);
        assert_eq!(hint(&config.keymap, KeyContext::Filter), None);
    }

    #[test]
    fn menu_copy_uses_global_binding_while_filter_keeps_focus() {
        let map = Keymap::default();
        let copy = field_copy_key();
        assert_eq!(map.lookup(KeyContext::Filter, &[copy]), KeyMatch::None);
        for context in [KeyContext::Filter, KeyContext::CommandLine, KeyContext::Search] {
            assert!(menu_copy_binding(&map, context, copy));
        }
    }

    #[test]
    fn menu_copy_respects_unbinds_and_local_overrides() {
        let key = if cfg!(target_os = "macos") { "<D-c>" } else { "<C-c>" };
        for (table, context, binding) in [
            ("global", KeyContext::Filter, ""),
            ("filter", KeyContext::Filter, ""),
            ("filter", KeyContext::Filter, "pause"),
            ("search", KeyContext::Search, ""),
        ] {
            let config = format!("[keymap.{table}]\n\"{key}\" = \"{binding}\"\n");
            let map = Config::from_toml(&config).unwrap().config.keymap;
            assert!(!menu_copy_binding(&map, context, field_copy_key()));
        }
    }
}
