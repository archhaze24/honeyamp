//! Resolve service navigation by stable tab IDs, even when titles or ordering change.
use super::*;
use honeyamp_core::{
    command::Area,
    keymap::{Context as Keys, Keymap},
};

pub(super) fn tab(d: &Descriptor, name: &str) -> Option<usize> {
    let alias = match name {
        "Albums" => "library-albums",
        "Artists" => "library-artists",
        "Playlists" => "library-owned",
        _ => name,
    };
    d.tabs
        .iter()
        .position(|t| t.id.eq_ignore_ascii_case(alias))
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
            for (keys, id) in [("g o", "home"), ("g f", "library-tracks"), ("g u", "picks")] {
                if let Some(index) = tab(d, id) {
                    map.fallback(context, keys, Command::View(d.tabs[index].title.clone()));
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
    pub(crate) fn source_shortcuts(&self, context: Keys, cx: &mut App) -> Keymap {
        let mut map = self.source.tab_keys(&app::state(cx).config.keymap, context);
        map.retain_commands(|area, command| {
            if let Command::View(name) = command {
                let Some(title) = self.source.view_title(name) else { return false };
                *name = title.to_owned();
                return true;
            }
            self.source_shortcut_allowed(if area == Keys::Global { context } else { area }, command, cx)
        });
        map
    }

    pub(crate) fn source_shortcut_allowed(&self, context: Keys, command: &Command, cx: &mut App) -> bool {
        if !self.source.active || context == Keys::CommandLine {
            return true;
        }
        if crate::dispatch::local_library_command(command.name()) {
            return false;
        }
        let grid = matches!(context, Keys::Grid | Keys::Album);
        let loc = self.source.current.as_ref();
        match command {
            Command::View(name) => self.source.view_title(name).is_some(),
            Command::Back if grid => {
                self.source.return_source.is_some()
                    || !self.source.history.is_empty()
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
            Command::OpenFolder | Command::CopyFile | Command::CopyOriginal if grid || context == Keys::Search => false,
            Command::OpenFolder | Command::CopyFile | Command::CopyOriginal if context == Keys::Queue => self
                .navigation_pick(Area::Queue, cx)
                .is_some_and(|pick| player::with(cx, |p, _| p.folder_for(pick)).is_some()),
            Command::ShowInWindow(Some(Facet::Year | Facet::Genre)) if context == Keys::Search => false,
            Command::Like if context == Keys::Queue => self.queue.read(cx).cursor().is_some_and(|(entry, row)| {
                row.is_some_and(|row| self.queue.read(cx).track_like(entry, row).is_some())
            }),
            Command::Like if matches!(context, Keys::Lyrics | Keys::LyricsFullscreen) => api::supports_playing_like(cx),
            Command::PlayAlbum | Command::PlaySelection if grid => loc
                .and_then(|l| l.focused_item(cx).filter(|i| i.kind != Kind::Playlist || l.native.grid.is_some()))
                .is_some_and(|item| item.play || item.open && matches!(item.kind, Kind::Album | Kind::Playlist)),
            Command::Visual | Command::VisualRange | Command::SelectionOrder | Command::PlayFromLine if grid => false,
            Command::AddToPlaylist | Command::NewPlaylist if !app::state(cx).config.library.playlists => false,
            Command::PlayNext | Command::QueueAdd | Command::AddToPlaylist if grid => loc
                .and_then(|l| l.focused_item(cx).filter(|i| i.kind == Kind::Track || l.native.grid.is_some()))
                .is_some_and(|i| {
                    i.kind == Kind::Track && i.play || matches!(i.kind, Kind::Album | Kind::Playlist) && i.open
                }),
            Command::Like if grid => {
                loc.and_then(
                    |l| if l.native.navigation.is_some() { l.page.subject.as_deref() } else { l.focused_item(cx) },
                )
                .and_then(likes::heart)
                .is_some()
                    && api::supports_likes(cx)
            }
            Command::LikePlaying => api::supports_playing_like(cx),
            _ => true,
        }
    }
}
