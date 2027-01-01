//! Resolve service navigation by stable tab IDs, even when titles or ordering change.
use super::*;
use crate::file_share::{collection, remote};
use crate::main_window::key_sheet::ServiceKeys;
use honeyamp_core::{
    command::Area,
    keymap::{Context as Keys, Keymap},
};

pub(crate) fn exportable(item: &Item) -> bool {
    match item.kind {
        Kind::Track => item.play,
        Kind::Album | Kind::Playlist => item.open,
        _ => false,
    }
}

pub(crate) fn export_menu(source: &api::SourceId, item: &Item, cx: &App) -> Vec<honeyamp_ui::context_menu::MenuItem> {
    if !exportable(item) {
        Vec::new()
    } else if item.kind == Kind::Track {
        remote::actions(source, &item.id, cx)
    } else {
        collection::catalog(source, item, cx)
    }
}

/// Return a folder picker only for downloads with more than one destination.
pub(crate) fn export_shortcut(
    source: &api::SourceId,
    item: &Item,
    save: bool,
    window: &Window,
    cx: &mut App,
) -> Option<Vec<honeyamp_ui::context_menu::MenuItem>> {
    if !exportable(item) {
        return None;
    }
    if item.kind == Kind::Track {
        remote::shortcut(source, &item.id, save, window, cx)
    } else {
        collection::shortcut(source, item, save, window, cx)
    }
}

pub(in crate::main_window) fn queue_remote(entry: u64, row: usize, cx: &mut App) -> Option<Arc<Remote>> {
    let snapshot = player::with(cx, |p, _| p.snapshot())?;
    let block = snapshot.state.queue.albums.iter().find(|block| block.id.0 == entry)?;
    block.tracks.get(row)?.remote.clone()
}

pub(super) fn tab(d: &Descriptor, name: &str) -> Option<usize> {
    let alias = match name {
        "Albums" => "albums",
        "Artists" => "artists",
        "Playlists" => "playlists",
        _ => name,
    };
    d.tabs
        .iter()
        .position(|t| d.roles.get(alias) == Some(&t.id))
        .or_else(|| d.tabs.iter().position(|t| t.id.eq_ignore_ascii_case(name) || t.title.eq_ignore_ascii_case(name)))
}

pub(super) fn history_view(name: &str) -> bool {
    name.eq_ignore_ascii_case("Recently played") || name == tr("app-played")
}

pub(crate) fn related(item: &Item, facet: Facet) -> Option<&str> {
    match facet {
        Facet::Artist if item.kind == Kind::Artist && item.open => Some(&item.id),
        Facet::Album if item.kind == Kind::Album && item.open => Some(&item.id),
        Facet::Artist => item.artist_id.as_deref(),
        Facet::Album => item.album_id.as_deref(),
        _ => None,
    }
}

impl Browser {
    pub(super) fn playlist_target(&self, cx: &App) -> Option<api::ServiceTrack> {
        if self.preview.is_some() || self.waiting_for_destination() || self.blocks_input() {
            return None;
        }
        let loc = self.current.as_ref()?;
        let item = loc.action_target(loc.focused_item(cx))?;
        let allow_recent = self.descriptor.as_ref().is_some_and(|d| d.playlist_add_for_recent);
        let row = loc.playlist_item(item, allow_recent)?;
        api::ServiceTrack::selected(self.selected.as_ref()?, &row, cx)
    }

    pub(super) fn export_target(&self, cx: &App) -> Option<(&api::SourceId, &Item)> {
        if self.preview.is_some() || self.waiting_for_destination() || self.blocks_input() {
            return None;
        }
        let loc = self.current.as_ref()?;
        let item = if loc.native.navigation.is_some() {
            loc.page.subject.as_deref()?
        } else {
            let item = loc.focused_item(cx)?;
            // A track panel that is still loading must not fall back to its parent album.
            if loc.native.grid.as_ref().is_some_and(|g| g.read(cx).in_tracks()) && item.kind != Kind::Track {
                return None;
            }
            item
        };
        Some((self.selected.as_ref()?, item))
    }

    /// A track's service page replaces the local folder action. Resolve the
    /// focused row, including a track inside an expanded album or playlist.
    pub(in crate::main_window) fn track_key(&self, context: Keys, command: &mut Command, cx: &App) {
        if *command == Command::OpenFolder
            && matches!(context, Keys::Grid | Keys::Album)
            && self.active
            && self.preview.is_none()
            && let Some(loc) = self.current.as_ref()
            && loc.native.navigation.is_none()
            && loc.focused_item(cx).is_some_and(|item| item.kind == Kind::Track && item.open)
        {
            *command = Command::Open;
        }
    }

    pub(in crate::main_window) fn can_search(&self) -> bool {
        self.descriptor.as_ref().is_some_and(|d| d.search)
    }

    pub(crate) fn selection_text(&self, cx: &App) -> Option<String> {
        let item = self.current.as_ref()?.focused_item(cx)?;
        Some(match item.subtitle.as_deref().filter(|s| !s.is_empty()) {
            Some(detail) => format!("{detail} - {}", item.title),
            None => item.title.clone(),
        })
    }

    pub(crate) fn tab_keys(&self, base: &Keymap, context: Keys) -> Keymap {
        let mut map = base.clone();
        if let Some(d) = &self.descriptor
            && !context.is_text_input()
        {
            for (keys, role) in [("g o", "home"), ("g f", "favorites"), ("g u", "discover")] {
                if d.roles.contains_key(role) {
                    map.fallback(context, keys, Command::View(role.into()));
                }
            }
        }
        map
    }

    fn view_title(&self, name: &str) -> Option<&str> {
        if history_view(name) {
            return (!self.listened.items.is_empty()).then_some(tr("app-played"));
        }
        let d = self.descriptor.as_ref()?;
        let i = match name.parse::<usize>() {
            Ok(number) => number.checked_sub(1)?,
            Err(_) => tab(d, name)?,
        };
        Some(&d.tabs.get(i)?.title)
    }
}

impl MainWindow {
    /// Keyboard help follows the visible source. Playback and queue selection
    /// can still belong to another library.
    pub(crate) fn source_shortcuts(&self, context: Keys, cx: &mut App) -> ServiceKeys {
        let mut keys = ServiceKeys::from(self.source.tab_keys(&app::state(cx).config.keymap, context));
        keys.map.retain_commands(|area, command| {
            if let Command::View(name) = command {
                let Some(title) = self.source.view_title(name) else { return false };
                keys.titles.insert(name.clone(), title.to_owned());
                return true;
            }
            let context = if area == Keys::Global { context } else { area };
            self.source.track_key(context, command, cx);
            self.source_shortcut_allowed(context, command, cx)
        });
        keys
    }

    pub(in crate::main_window) fn track_station(&self, context: Keys, cx: &mut App) -> Option<api::TrackStation> {
        match context {
            Keys::Lyrics | Keys::LyricsFullscreen => api::TrackStation::playing(cx),
            Keys::Queue if !self.queue.read(cx).visual_active() => {
                let (entry, row) = self.queue.read(cx).cursor()?;
                api::TrackStation::for_stream(queue_remote(entry, row?, cx)?.as_ref(), cx)
            }
            Keys::Grid | Keys::Album if self.source.active && !self.source.showing_offline() => {
                let source = self.source.selected.as_ref()?;
                let item = self.selected_source_item(source, cx)?;
                api::TrackStation::for_item(source, &item, cx)
            }
            Keys::Grid | Keys::Album if self.playlists.active => self.playlists.track_station(None, cx),
            _ => None,
        }
    }

    pub(crate) fn source_shortcut_allowed(&self, context: Keys, command: &Command, cx: &mut App) -> bool {
        if matches!(command, Command::KeepOffline | Command::KeepListOffline) {
            return matches!(context, Keys::Grid | Keys::Album)
                && self.source.can_keep(*command == Command::KeepListOffline, cx);
        }
        if command == &Command::TrackWave {
            return self.track_station(context, cx).is_some();
        }
        if context == Keys::Queue && matches!(command, Command::Download | Command::CopyFile) {
            if let Some((entry, Some(row))) = self.queue.read(cx).cursor()
                && let Some(remote) = queue_remote(entry, row, cx)
            {
                return api::mp3_export_folder(&(remote.provider.clone(), remote.digest), cx).is_some();
            }
            if command == &Command::Download {
                return false;
            }
        }
        if command == &Command::Download && !self.source.active {
            return self.playlists.active
                && matches!(context, Keys::Grid | Keys::Album)
                && self.playlists.file_commands(cx).contains(command);
        }
        if !self.source.active || context == Keys::CommandLine {
            return true;
        }
        if crate::dispatch::needs_local_library(command, crate::palette::building_caches(cx)) {
            return false;
        }
        let grid = matches!(context, Keys::Grid | Keys::Album);
        let loc = self.source.current.as_ref();
        match command {
            Command::View(name) => self.source.view_title(name).is_some(),
            Command::Back if grid => {
                self.source.can_go_back()
                    || loc.is_some_and(|l| l.native.panel.is_some() || l.native.navigation.is_some())
            }
            Command::GotoCursor(facet) if grid => {
                loc.and_then(|l| l.focused_item(cx)).and_then(|item| related(item, *facet)).is_some()
            }
            Command::GotoCursor(facet) => {
                context == Keys::Queue
                    && self
                        .navigation_pick(Area::Queue, cx)
                        .is_some_and(|pick| player::with(cx, |p, cx| p.locate_related(pick, *facet, cx)).is_some())
            }
            Command::GotoPlayingIn(facet) => player::with(cx, |p, cx| p.playing_target(*facet, cx)).is_some(),
            Command::GotoPlaying | Command::GotoPlayingTrack => {
                player::with(cx, |p, cx| p.playing_target(Facet::Album, cx)).is_some()
            }
            Command::GotoLyricsCurrent | Command::SeekLine(_) if context != Keys::LyricsFullscreen => {
                !self.lyrics.read(cx).is_empty()
            }
            Command::GotoQueueCurrent => !self.queue.read(cx).is_empty(),
            Command::Filter(_) => {
                self.source.searchable_list() || self.source.descriptor.as_ref().is_some_and(|d| d.search)
            }
            Command::SearchNext | Command::SearchPrevious => self.source.matches().is_some(),
            Command::FilterClear => context == Keys::Filter || self.can_clear_filter(cx),
            Command::PlayFromLine if context == Keys::Filter => false,
            Command::TagNotes if grid => false,
            Command::Search(_) | Command::ToggleSearchPopup => self.source.can_search(),
            Command::CopyFile | Command::Download if grid => self
                .source
                .export_target(cx)
                .is_some_and(|(source, i)| exportable(i) && api::mp3_export_folder(source, cx).is_some()),
            Command::Download => false,
            Command::OpenFolder | Command::CopyFile | Command::CopyOriginal if grid || context == Keys::Search => false,
            Command::OpenFolder | Command::CopyFile | Command::CopyOriginal if context == Keys::Queue => self
                .navigation_pick(Area::Queue, cx)
                .is_some_and(|pick| player::with(cx, |p, _| p.folder_for(pick)).is_some()),
            Command::ShowInWindow(Some(Facet::Year | Facet::Genre)) if context == Keys::Search => false,
            Command::Like if context == Keys::Queue => self.queue.read(cx).cursor().is_some_and(|(entry, row)| {
                row.is_some_and(|row| self.queue.read(cx).track_like(entry, row).is_some())
            }),
            Command::Like if matches!(context, Keys::Lyrics | Keys::LyricsFullscreen) => api::supports_playing_like(cx),
            Command::PlayAlbum | Command::PlaySelection if grid => loc.is_some_and(|loc| {
                let playback = self.source.playback_options(cx);
                if let Some((key, panel)) = &loc.native.panel
                    && key.0 as usize == loc.cursor
                    && loc.native.navigation.is_none()
                {
                    return panel.items.iter().any(|row| playback.supports(row, command));
                }
                loc.focused_item(cx).is_some_and(|item| {
                    (matches!(item.kind, Kind::Track | Kind::Album)
                        || item.kind == Kind::Playlist && loc.native.grid.is_some()
                        || item.kind == Kind::Artist && loc.native.navigation.is_none())
                        && playback.supports(item, command)
                })
            }),
            Command::Visual | Command::VisualRange | Command::SelectionOrder | Command::PlayFromLine if grid => false,
            // Route the shortcut to the same explanation as the command line.
            // Offline rows never submit edits, even when the network returns.
            Command::Like | Command::AddToPlaylist if grid && self.source.showing_offline() => loc.is_some_and(|l| {
                l.native.navigation.is_none() && l.focused_item(cx).is_some_and(|item| item.kind == Kind::Track)
            }),
            Command::AddToPlaylist => grid && self.source.playlist_target(cx).is_some_and(|t| t.can_add()),
            Command::PlayNext | Command::QueueAdd if grid => loc
                .and_then(|l| l.focused_item(cx).filter(|i| i.kind == Kind::Track || l.native.grid.is_some()))
                .is_some_and(|item| {
                    item.kind != Kind::Artist && self.source.playback_options(cx).supports(item, command)
                }),
            Command::Like if grid => {
                self.source.action_item(cx).and_then(likes::heart).is_some() && api::supports_likes(cx)
            }
            Command::LikePlaying => api::supports_playing_like(cx),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Keymap, Keys, history_view, tab};
    use honeyamp_core::{
        keymap::KeyMatch,
        keys::{Key, KeyStroke},
    };
    use honeyamp_plugins::source::Tab;

    #[test]
    fn tab_shortcuts_do_not_interpret_titles_as_names_history_or_numbers() {
        let mut browser = super::super::tests::browser();
        let d = browser.descriptor.as_mut().unwrap();
        d.tabs = ["Mix", "Mix", "Recently played", "1"]
            .into_iter()
            .enumerate()
            .map(|(i, title)| Tab { id: format!("shelf{i}"), title: title.into() })
            .collect();
        d.roles = ["home", "favorites", "discover"]
            .into_iter()
            .enumerate()
            .map(|(i, role)| (role.to_string(), format!("shelf{}", i + 1)))
            .collect();
        let map = browser.tab_keys(&Keymap::default(), Keys::Grid);
        let d = browser.descriptor.as_ref().unwrap();
        for (letter, index) in [('o', 1), ('f', 2), ('u', 3)] {
            let seq = ['g', letter].map(|key| KeyStroke::plain(Key::Char(key)));
            let KeyMatch::Command(Command::View(name)) = map.lookup(Keys::Grid, &seq) else { panic!() };
            assert!(!history_view(name));
            assert_eq!(tab(d, name), Some(index));
            assert_eq!(browser.view_title(name), Some(d.tabs[index].title.as_str()));
        }
        assert!(history_view("Recently played"));
        assert_eq!(browser.view_title("1"), Some("Mix"));
    }
}
