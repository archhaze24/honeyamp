//! Resolve service result actions against the current playback target and item grants.
use super::*;
use honeyamp_plugins::source::search_actions::{Action, Overrides};

pub(super) struct Actions<'a> {
    pub source: &'a str,
    pub playback: ServicePlayback,
    pub track_radio: bool,
    pub rules: &'a Overrides,
    pub declared: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResultAction<'a> {
    Play(Option<Placement>),
    Open(&'a str),
    Item(&'a str, &'a str),
}

impl ResultAction<'_> {
    pub fn label(self, item: &Item) -> gpui::SharedString {
        let play = match self {
            Self::Item(_, label) => return label.to_owned().into(),
            Self::Play(_) => true,
            Self::Open(_) => false,
        };
        tr(match item.kind {
            Kind::Album if play => "app-play-album",
            Kind::Album => "app-open-album",
            Kind::Playlist if play => "playlist-play",
            Kind::Playlist => "app-open-playlist",
            Kind::Artist if play => "app-play-artist",
            Kind::Artist => "app-open-artist",
            Kind::Track if play => "app-play-track",
            Kind::Track if !item.open && item.album_id.is_some() => "app-open-album",
            Kind::Track => "app-open-track",
            _ => "ui-open",
        })
        .into()
    }

    /// Keep a menu click tied to the action that was advertised when the menu opened.
    pub fn intent(self) -> Action {
        match self {
            Self::Play(_) => Action::Play,
            Self::Open(_) => Action::Open,
            Self::Item(id, _) => Action::Item(id.into()),
        }
    }
}

impl Actions<'_> {
    pub fn owns(&self, id: &str, action: &str) -> bool {
        id == self.source && self.declared.iter().any(|(name, _)| name == action)
    }

    pub fn item<'a>(&'a self, item: &Item, action: &str) -> Option<ResultAction<'a>> {
        if !item.allows_action(action) || matches!(action, "like" | "unlike") && like_action(item) != Some(action) {
            return None;
        }
        let (id, label) = self.declared.iter().find(|(id, _)| id == action)?;
        Some(ResultAction::Item(id, label))
    }

    pub fn command<'a>(&'a self, item: &'a Item, command: &Command) -> Option<ResultAction<'a>> {
        if !accessible(item) {
            return None;
        }
        let open = open_id(item).map(ResultAction::Open);
        let play = |placement| self.playback.accepts(item, placement).then_some(ResultAction::Play(placement));
        let rule = self.rules.get(item.kind);
        let requested = match command {
            Command::Like => return self.item(item, like_action(item)?),
            Command::Plugin { id, action } if id == self.source => return self.item(item, action),
            Command::PlayNext => return play(Some(Placement::Next)),
            Command::QueueAdd => return play(Some(Placement::End)),
            Command::ShowInWindow(None) => return open,
            Command::Activate => rule.and_then(|rule| rule.primary.as_ref()),
            Command::PlayFromLine => rule.and_then(|rule| rule.secondary.as_ref()),
            _ => return None,
        };
        let available = match requested {
            Some(Action::Open) => open,
            Some(Action::Play) => play(None),
            Some(Action::Item(id)) => self.item(item, id),
            None => None,
        };
        available.or_else(|| {
            if *command == Command::Activate {
                return play(None).or(open);
            }
            // Older playlists also play on Alt+Enter. Keep this shortcut even when hidden.
            let play = play(None)?;
            if item.kind == Kind::Playlist { Some(play) } else { open }
        })
    }

    pub fn alternate<'a>(&'a self, item: &'a Item) -> Option<ResultAction<'a>> {
        let alternate = self.command(item, &Command::PlayFromLine)?;
        (Some(alternate) != self.command(item, &Command::Activate)).then_some(alternate)
    }

    pub fn supports(&self, item: Option<&Item>, command: &Command) -> bool {
        match command {
            Command::TrackWave => {
                self.track_radio
                    && item.is_some_and(|item| {
                        item.kind == Kind::Track && item.play && item.radio_cursor.is_none() && accessible(item)
                    })
            }
            Command::OpenFolder | Command::CopyOriginal => false,
            Command::Download | Command::CopyFile => item.is_some_and(exportable),
            Command::ShowInWindow(Some(facet)) => item.and_then(|i| related(i, *facet)).is_some(),
            Command::PlayFromLine => item.and_then(|i| self.alternate(i)).is_some(),
            Command::Plugin { id, action } if !self.owns(id, action) => true,
            Command::ShowInWindow(None)
            | Command::Like
            | Command::QueueAdd
            | Command::PlayNext
            | Command::Activate
            | Command::Plugin { .. } => item.and_then(|i| self.command(i, command)).is_some(),
            _ => true,
        }
    }

    pub fn filter_keys(&self, keys: &mut Keymap, item: Option<&Item>, export: bool) {
        keys.retain_commands(|context, command| {
            context != KeyContext::Search
                || (export || !matches!(command, Command::Download | Command::CopyFile)) && self.supports(item, command)
        });
    }
}
