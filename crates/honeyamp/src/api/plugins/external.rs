//! A resident service reports a device's state. It may start playback only
//! after the core confirms that the built-in player is silent.
use crate::{platform::media, player};
use gpui::{App, Global};
use honeyamp_core::{
    command::{Change, Command},
    player::{ExternalLyrics, Playback, PlayerState, Request},
    queue::{Repeat, Shuffle},
};
use honeyamp_plugins::native::ActionStop;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Upcoming {
    pub album_id: Option<String>,
    pub number: Option<u16>,
    pub disc: Option<u16>,
    pub year: Option<u16>,
    pub artwork_url: Option<honeyamp_plugins::source::ArtworkUrl>,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
    #[serde(skip_serializing)]
    pub shuffle: Option<bool>,
    #[serde(default, deserialize_with = "device_repeat", skip_serializing)]
    pub repeat: Option<Repeat>,
    #[serde(skip_serializing)]
    pub volume: Option<u8>,
    #[serde(skip_serializing)]
    pub number: Option<u16>,
    #[serde(skip_serializing)]
    pub disc: Option<u16>,
    #[serde(skip_serializing)]
    pub year: Option<u16>,
    pub playing: bool,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub id: Option<String>,
    #[serde(skip_serializing)]
    pub artwork_url: Option<honeyamp_plugins::source::ArtworkUrl>,
    #[serde(skip_serializing)]
    pub album_id: Option<String>,
    #[serde(skip_serializing)]
    pub artist_id: Option<String>,
    #[serde(default, skip_serializing)]
    pub upcoming: Vec<Upcoming>,
}

/// The controls the device reported for the current track. A missing value
/// means the control is unavailable, even if the previous track reported it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeviceCommands {
    pub volume: bool,
    pub shuffle: bool,
    pub repeat: bool,
    pub seek: bool,
}

impl DeviceCommands {
    pub(crate) fn unavailable(self, name: &str) -> Option<&'static str> {
        match name {
            "seek" if !self.seek => Some("external-no-seek"),
            "volume" | "mute" if !self.volume => Some("external-no-volume"),
            "shuffle" if !self.shuffle => Some("external-no-mode"),
            "repeat" if !self.repeat => Some("external-no-mode"),
            "next-album" | "previous-album" | "resume-library" | "queue-clear" | "queue-random-album" | "undo" => {
                Some("external-stop-first")
            }
            _ => None,
        }
    }

    pub(crate) fn blocked(self, command: &Command) -> Option<&'static str> {
        match command {
            Command::Shuffle(Some(Shuffle::Albums)) | Command::Repeat(Some(Repeat::Block)) => Some("external-no-mode"),
            _ => self.unavailable(command.name()),
        }
    }

    pub(crate) fn description(self, name: &str) -> Option<&'static str> {
        let key = self.unavailable(name).or(match name {
            "shuffle" => Some("external-shuffle"),
            "repeat" => Some("external-repeat"),
            "stop" => Some("external-stop"),
            _ => None,
        })?;
        Some(honeyamp_i18n::tr(key))
    }
}

fn device_repeat<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Repeat>, D::Error> {
    Option::<String>::deserialize(input)?
        .map(|name| {
            Repeat::from_name(&name)
                .filter(|mode| *mode != Repeat::Block)
                .ok_or_else(|| serde::de::Error::custom("Invalid device repeat mode"))
        })
        .transpose()
}

impl Snapshot {
    fn parse(value: Value) -> Result<Self, String> {
        let mut state: Self = serde_json::from_value(value).map_err(|_| "Invalid external playback state.")?;
        if state.id.as_deref().is_some_and(|id| id.trim().is_empty()) {
            state.id = None;
        }
        if state.title.trim().is_empty()
            || state.volume.is_some_and(|v| v > 100)
            || state.upcoming.len() > 20
            || state.upcoming.iter().any(|t| t.artwork_url.as_ref().is_some_and(|url| url.as_str().len() > 8192))
            || state.upcoming.iter().any(|t| {
                t.title.trim().is_empty()
                    || t.id.is_empty()
                    || !(1..=604_800_000).contains(&t.duration_ms)
                    || [&t.id, &t.title, &t.album, &t.artist]
                        .into_iter()
                        .chain(&t.album_id)
                        .any(|s| s.len() > 1024 || s.contains(char::is_control))
            })
            || state.artwork_url.as_ref().is_some_and(|url| url.as_str().len() > 8192)
            || [&state.title, &state.artist, &state.album]
                .into_iter()
                .chain(&state.id)
                .chain(&state.album_id)
                .chain(&state.artist_id)
                .any(|s| s.len() > 1024 || s.contains(char::is_control))
            || state.duration_ms.is_some_and(|d| d == 0 || state.position_ms > d)
            || state.duration_ms.unwrap_or(state.position_ms) > 604_800_000
        {
            return Err("Invalid external track or position.".into());
        }
        Ok(state)
    }

    pub(crate) fn same_song(&self, other: &Self) -> bool {
        self.id == other.id
            && self.artist == other.artist
            && self.album == other.album
            && self.title == other.title
            && self.duration_ms == other.duration_ms
    }

    fn transport(&self) -> Transport {
        Transport {
            playing: self.playing,
            position_ms: self.position_ms,
            duration_ms: self.duration_ms,
            shuffle: self.shuffle,
            repeat: self.repeat,
            volume: self.volume,
            unmuted: self.volume.filter(|v| *v > 0),
        }
    }

    pub(crate) fn commands(&self) -> DeviceCommands {
        DeviceCommands {
            volume: self.volume.is_some(),
            shuffle: self.shuffle.is_some(),
            repeat: self.repeat.is_some(),
            seek: self.duration_ms.is_some(),
        }
    }

    fn command(&self, command: &Command) -> Option<Control> {
        if self.commands().blocked(command).is_some() {
            return None;
        }
        let name = match command {
            Command::Play => "play",
            Command::Pause => "pause",
            Command::PlayPause => return Some(Control::Toggle),
            Command::Stop => "stop",
            Command::Next => "next",
            Command::Previous => "previous",
            Command::Shuffle(mode) => {
                return Some(Control::Shuffle(*mode));
            }
            Command::Repeat(mode) => {
                return Some(Control::Repeat(*mode));
            }
            Command::Volume(change) => return Some(Control::Volume(Some(*change))),
            Command::ToggleMute => return Some(Control::Volume(None)),
            Command::Seek(change) => return Some(Control::Seek(*change)),
            _ => return None,
        };
        Some(Control::Named(name))
    }
}

#[derive(Clone)]
pub(crate) struct Selection {
    pub header: Option<Arc<gpui::RenderImage>>,
    pub source: crate::api::SourceId,
    pub rows: Vec<honeyamp_plugins::source::Item>,
    pub index: usize,
    pub context: Option<honeyamp_core::net::playback::QueueContext>,
    pub collection: Option<honeyamp_core::net::playback::CollectionArt>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DeviceOwner {
    pub source: crate::api::SourceId,
    pub session: u64,
    pub chip: u64,
}

#[derive(Default)]
pub(crate) struct DeviceQueue {
    pub view: honeyamp_core::player::QueueView,
    pub selection: Option<Selection>,
    owner: Option<DeviceOwner>,
    pending: Option<(DeviceOwner, Selection)>,
}
impl Global for DeviceQueue {}

impl DeviceQueue {
    pub(crate) fn prepare(&mut self, owner: DeviceOwner, selection: Option<Selection>) {
        self.pending = selection.filter(|list| list.source == owner.source).map(|list| (owner, list));
    }

    pub(crate) fn owned_by(&self, owner: &DeviceOwner) -> bool {
        self.owner.as_ref() == Some(owner)
    }

    pub(crate) fn follow(&mut self, owner: &DeviceOwner, id: &str) {
        if !self.owned_by(owner) {
            self.view = Default::default();
            self.selection = None;
            self.owner = Some(owner.clone());
        }
        if let Some((pending, list)) = &self.pending {
            if pending != owner {
                self.pending = None;
            } else if list.rows.get(list.index).is_some_and(|row| row.id == id) {
                self.selection = self.pending.take().map(|(_, list)| list);
            }
        }
    }

    fn discard(&mut self, matches: impl Fn(&DeviceOwner) -> bool) {
        if self.pending.as_ref().is_some_and(|(owner, _)| matches(owner)) {
            self.pending = None;
        }
        if self.owner.as_ref().is_some_and(matches) {
            self.owner = None;
            self.selection = None;
            self.view = Default::default();
        }
    }
}

pub(super) fn set_pending(chip: u64, source: &crate::api::SourceId, selection: Option<Selection>, cx: &mut App) {
    let Some(session) = super::active_session(source, cx) else { return };
    let owner = DeviceOwner { source: source.clone(), session, chip };
    cx.default_global::<DeviceQueue>().prepare(owner, selection);
}

struct Transport {
    playing: bool,
    position_ms: u64,
    duration_ms: Option<u64>,
    shuffle: Option<bool>,
    repeat: Option<Repeat>,
    volume: Option<u8>,
    unmuted: Option<u8>,
}

#[derive(Clone)]
enum Control {
    Item {
        queue: bool,
        kind: honeyamp_plugins::source::Kind,
        id: String,
        context: Option<String>,
        following: Vec<String>,
    },
    Named(&'static str),
    Toggle,
    Seek(Change),
    Shuffle(Option<Shuffle>),
    Repeat(Option<Repeat>),
    Volume(Option<Change>),
}

impl Control {
    fn resolve(self, state: &Transport) -> Option<Value> {
        let name = match self {
            Self::Item { queue, kind, id, context, following } => {
                let mut control = json!({
                    "command": if queue { "queue_item" } else { "play_item" }, "kind":kind, "id":id
                });
                if let Some(context) = context {
                    control["event_context"] = context.into();
                }
                if !following.is_empty() {
                    control["following"] = following.into();
                }
                return Some(control);
            }
            Self::Named(name) => name,
            Self::Toggle if state.playing => "pause",
            Self::Toggle => "play",
            Self::Shuffle(mode) => {
                let active = state.shuffle?;
                let shuffle = mode.map_or(!active, |m| m == Shuffle::Tracks);
                return Some(json!({"command":"shuffle","shuffle":shuffle}));
            }
            Self::Repeat(mode) => {
                let active = state.repeat?;
                let repeat = mode.unwrap_or_else(|| match active {
                    Repeat::All => Repeat::One,
                    other => other.cycled(),
                });
                return Some(json!({"command":"repeat","repeat":repeat.name()}));
            }
            Self::Volume(change) => {
                let active = state.volume?;
                let volume = match change {
                    Some(change) => change.apply(i64::from(active)).clamp(0, 100) as u8,
                    None if active == 0 => state.unmuted.unwrap_or(25),
                    None => 0,
                };
                return Some(json!({"command":"volume","volume":volume}));
            }
            Self::Seek(change) => {
                let position = change.apply(state.position_ms as i64).clamp(0, state.duration_ms? as i64);
                return Some(json!({"command":"seek","position_ms":position}));
            }
        };
        Some(json!({"command":name}))
    }
}

pub(super) struct Worker {
    reports: async_channel::Sender<Snapshot>,
    grant: Receiver<bool>,
    commands: Arc<Mutex<Controls>>,
    latest: Option<Transport>,
    stopping: bool,
}

#[derive(Default)]
pub(super) struct Controls {
    action: Arc<ActionStop>,
    // Granting control is a protocol step. Stop can discard user commands,
    // but the plugin must know it owns the device before it can pause it.
    acknowledge: bool,
    pending: VecDeque<Control>,
    stopping: bool,
}

impl Controls {
    fn next_control(&mut self) -> Option<Control> {
        if std::mem::take(&mut self.acknowledge) {
            // Tick requests coalesce. A command queued before this tick
            // needs another wake, especially during the short quit grace.
            if !self.pending.is_empty() {
                self.action.request_tick();
            }
            return Some(Control::Named("acquired"));
        }
        self.pending.pop_front()
    }

    pub(super) fn select(
        &mut self,
        kind: honeyamp_plugins::source::Kind,
        id: &str,
        context: Option<&str>,
        queue: bool,
        following: Vec<String>,
    ) -> Result<(), String> {
        if !queue && matches!(self.pending.back(), Some(Control::Item { queue: false, .. })) {
            self.pending.pop_back();
        }
        self.enqueue(
            Control::Item { kind, id: id.to_owned(), context: context.map(str::to_owned), queue, following },
            1,
        )?;
        self.action.request_tick();
        Ok(())
    }

    fn stop(&mut self) -> bool {
        if self.stopping {
            return false;
        }
        self.pending.clear();
        self.pending.push_back(Control::Named("stop"));
        self.stopping = true;
        self.action.request_tick();
        true
    }

    fn enqueue(&mut self, control: Control, count: u32) -> Result<(), &'static str> {
        // A drag can outpace device reports. Only send the last absolute position.
        if matches!(control, Control::Volume(Some(Change::To(_))))
            && matches!(self.pending.back(), Some(Control::Volume(Some(Change::To(_)))))
        {
            self.pending.pop_back();
        }
        if matches!(control, Control::Named("stop")) {
            self.stop();
            return Ok(());
        }
        if self.stopping || count as usize > 16usize.saturating_sub(self.pending.len()) {
            return Err(honeyamp_i18n::tr("external-busy"));
        }
        self.pending.extend(std::iter::repeat_n(control, count as usize));
        Ok(())
    }
}

impl Worker {
    pub(super) fn controls(&self) -> Arc<Mutex<Controls>> {
        self.commands.clone()
    }

    pub(super) fn context(&mut self, context: &mut Value) {
        let Some(state) = &self.latest else { return };
        let control = self.commands.lock().expect("external controls").next_control();
        if let Some(control) = control {
            self.stopping = matches!(control, Control::Named("stop"));
            if let Some(command) = control.resolve(state) {
                context["external_control"] = command;
            }
        }
    }

    pub(super) fn report(&mut self, reply: &Value, allowed: bool) -> Result<(), String> {
        let continuing = reply.get("next_ms").is_some();
        if self.stopping && continuing {
            return Err("External player did not stop.".into());
        }
        let Some(value) = reply.get("external") else {
            if self.latest.is_some() && continuing {
                return Err("External playback state missing.".into());
            }
            return Ok(());
        };
        if !allowed || !reply["next_ms"].is_u64() {
            return Err("External playback requires a manual service with playback_control.".into());
        }
        // A slow frame must not disconnect the device. Every tick supplies
        // another complete report, so an intermediate one can be skipped.
        let state = Snapshot::parse(value.clone())?;
        let mut transport = state.transport();
        if transport.volume == Some(0) {
            transport.unmuted = self.latest.as_ref().and_then(|previous| previous.unmuted);
        }
        let report = self.reports.try_send(state);
        if self.latest.is_none() {
            report.map_err(|_| "External playback unavailable.")?;
            // Wait on the worker only. Never let a slow core stall the UI.
            let granted =
                self.grant.recv_timeout(Duration::from_secs(5)).map_err(|_| "Could not acquire external playback.")?;
            if !granted {
                return Err("External playback already in use.".into());
            }
        }
        // Resolve the next control against this turn even if the UI missed it.
        self.latest = Some(transport);
        Ok(())
    }
}

#[derive(Default)]
struct Slot(Option<Session>);

impl Global for Slot {}

struct Session {
    owner: DeviceOwner,
    name: String,
    grant: SyncSender<bool>,
    commands: Arc<Mutex<Controls>>,
    acquired: bool,
    state: Snapshot,
    lyrics: Option<Arc<ExternalLyrics>>,
    refreshed: Instant,
}

impl Session {
    fn request_stop(&self, chip: u64) -> bool {
        if self.owner.chip != chip || !self.acquired {
            return false;
        }
        // A second click must leave the worker alive to deliver the first Stop.
        self.commands.lock().expect("external controls").stop();
        true
    }

    fn confirm(&mut self, local: &PlayerState) -> bool {
        if self.acquired || local.external_session != Some(self.owner.chip) || local.playback == Playback::Playing {
            return false;
        }
        let mut controls = self.commands.lock().expect("external controls");
        if self.grant.try_send(true).is_err() {
            return false;
        }
        controls.acknowledge = true;
        controls.action.request_tick();
        self.acquired = true;
        true
    }
}

pub(crate) fn snapshot(cx: &App) -> Option<&Snapshot> {
    let session = cx.try_global::<Slot>()?.0.as_ref()?;
    session.acquired.then_some(&session.state)
}

pub(crate) fn device_owner(cx: &App) -> Option<&DeviceOwner> {
    let session = cx.try_global::<Slot>()?.0.as_ref()?;
    session.acquired.then_some(&session.owner)
}

pub(super) fn requested_owner(cx: &App) -> Option<&DeviceOwner> {
    Some(&cx.try_global::<Slot>()?.0.as_ref()?.owner)
}

// Update the command target even when the main window is closed. An idle
// device must clear the previous target just as a new song replaces it.
fn request_lyrics(cx: &mut App) {
    let Some(session) = cx.default_global::<Slot>().0.as_mut().filter(|s| s.acquired) else { return };
    session.lyrics = None;
    let state = &session.state;
    let request = Request::ExternalLyrics {
        session: session.owner.chip,
        source: session.owner.source.clone(),
        id: state.id.clone(),
        artist: state.artist.clone(),
        title: state.title.clone(),
        album: state.album.clone(),
        duration_ms: state.duration_ms.unwrap_or_default(),
    };
    player::with(cx, |p, _| p.source_request(request));
}

pub(crate) fn lyrics(cx: &App) -> Option<&Arc<ExternalLyrics>> {
    let session = cx.try_global::<Slot>()?.0.as_ref()?;
    session.lyrics.as_ref().filter(|_| crate::api::approved_source(&session.owner.source, cx))
}

pub(crate) fn accept_lyrics(update: Arc<ExternalLyrics>, cx: &mut App) -> bool {
    let Some(session) = cx.default_global::<Slot>().0.as_mut() else { return false };
    if !session.acquired
        || session.owner.chip != update.session
        || !session.state.id.as_ref().is_some_and(|id| {
            honeyamp_core::library::TrackKey::from_source(&session.owner.source.0, id) == update.track
        })
    {
        return false;
    }
    session.lyrics = Some(update);
    cx.refresh_windows();
    true
}

pub(crate) fn watch(watched: &mut crate::main_window::Watched, cx: &App) {
    let Some(state) = snapshot(cx) else { return };
    watched.device = Some(state.commands());
    watched.shuffle = if state.shuffle == Some(true) { Shuffle::Tracks } else { Shuffle::Off };
    watched.repeat = state.repeat.unwrap_or_default();
    watched.volume = state.volume.unwrap_or_default();
    watched.muted = state.volume == Some(0);
    watched.paused_at_zero_volume = false;
    let song = lyrics(cx);
    watched.lyrics_local = song.filter(|s| s.local_only).map(|_| true);
    watched.lyrics_offset = song.and_then(|s| s.lyrics.as_deref()).filter(|l| l.is_synced()).map(|l| l.offset_ms);
}

pub(crate) fn provider(cx: &App) -> Option<(&crate::api::SourceId, &str)> {
    let session = cx.try_global::<Slot>()?.0.as_ref()?;
    session.acquired.then_some((&session.owner.source, &session.name))
}

pub(super) fn start(
    chip: u64,
    source: crate::api::SourceId,
    name: String,
    stopped: Arc<ActionStop>,
    cx: &mut App,
) -> Worker {
    let owner = super::active_session(&source, cx).map(|session| DeviceOwner { source, session, chip });
    let (reports, rx) = async_channel::bounded::<Snapshot>(2);
    let (tx, grant) = mpsc::sync_channel(1);
    let commands = Arc::new(Mutex::new(Controls { action: stopped.clone(), ..Controls::default() }));
    let worker = Worker { reports, grant, commands: commands.clone(), latest: None, stopping: false };
    cx.spawn(async move |cx| {
        while let Ok(state) = rx.recv().await {
            if stopped.cancelled() || rx.is_closed() {
                break;
            }
            cx.update(|cx| {
                let Some(owner) = owner.as_ref().filter(|o| super::active_session(&o.source, cx) == Some(o.session))
                else {
                    let _ = tx.try_send(false);
                    return;
                };
                let slot = cx.default_global::<Slot>();
                let Some(session) = slot.0.as_mut() else {
                    slot.0 = Some(Session {
                        owner: owner.clone(),
                        name: name.clone(),
                        grant: tx.clone(),
                        commands: commands.clone(),
                        acquired: false,
                        lyrics: None,
                        state,
                        refreshed: Instant::now(),
                    });
                    crate::api::interrupt_playlists(false, cx);
                    player::with(cx, |p, _| p.source_request(Request::ExternalSession(Some(chip))));
                    return;
                };
                if session.owner != *owner {
                    let _ = tx.try_send(false);
                    return;
                }
                let song_changed = !session.state.same_song(&state);
                if state != session.state
                    && (song_changed
                        || session.refreshed.elapsed() >= Duration::from_millis(200)
                        || state.playing != session.state.playing
                        || state.volume != session.state.volume
                        || state.repeat != session.state.repeat
                        || state.shuffle != session.state.shuffle)
                {
                    session.state = state;
                    session.refreshed = Instant::now();
                    if song_changed {
                        request_lyrics(cx);
                    }
                    media::external(cx);
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
    worker
}

pub(crate) fn confirm(state: &PlayerState, cx: &mut App) {
    if state.external_session.is_some() && cx.default_global::<Slot>().0.as_mut().is_some_and(|s| s.confirm(state)) {
        request_lyrics(cx);
        media::external(cx);
        cx.refresh_windows();
    }
}

pub(crate) fn control(command: &Command, steps: u32, cx: &App) -> Result<bool, &'static str> {
    let Some(session) = cx.try_global::<Slot>().and_then(|slot| slot.0.as_ref()) else { return Ok(false) };
    let Some(control) = session.state.command(command) else {
        if let Some(reason) = session.state.commands().blocked(command) {
            return Err(honeyamp_i18n::tr(reason));
        }
        return Ok(false);
    };
    if !session.acquired {
        return Err(honeyamp_i18n::tr("external-wait"));
    }
    let count = if matches!(command, Command::Next | Command::Previous) { steps } else { 1 };
    let mut controls = session.commands.lock().expect("external controls");
    controls.enqueue(control, count)?;
    controls.action.request_tick();
    Ok(true)
}

pub(super) fn shutdown(cx: &App) -> Option<u64> {
    let session = cx.try_global::<Slot>()?.0.as_ref()?;
    session.request_stop(session.owner.chip).then_some(session.owner.chip)
}

pub(super) fn stop(chip: u64, cx: &App) -> bool {
    cx.try_global::<Slot>().and_then(|slot| slot.0.as_ref()).is_some_and(|session| session.request_stop(chip))
}

pub(super) fn finish(chip: u64, cx: &mut App) {
    release(|owner| owner.chip == chip, cx);
}

pub(super) fn retire(id: &str, cx: &mut App) {
    release(|owner| owner.source.0 == id, cx);
}

fn release(matches: impl Fn(&DeviceOwner) -> bool, cx: &mut App) {
    // A worker can fail before its first report, while its selection is already pending.
    cx.default_global::<DeviceQueue>().discard(&matches);
    let slot = cx.default_global::<Slot>();
    if slot.0.as_ref().is_some_and(|s| matches(&s.owner)) {
        slot.0 = None;
        player::with(cx, |p, _| p.source_request(Request::ExternalSession(None)));
        media::external(cx);
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Value {
        json!({"title":"Drone","playing":false,"position_ms":2500,"duration_ms":10000})
    }

    #[test]
    fn a_failed_start_discards_its_pending_selection_without_clearing_another_device() {
        let owner = DeviceOwner { source: ("service".into(), [1; 32]), session: 7, chip: 2 };
        let other = DeviceOwner { chip: 3, ..owner.clone() };
        let selection = Selection {
            source: owner.source.clone(),
            rows: serde_json::from_value(json!([{"id":"a","kind":"track","title":"A"}])).unwrap(),
            index: 0,
            header: None,
            context: None,
            collection: None,
        };
        let mut queue = DeviceQueue::default();
        queue.prepare(owner.clone(), Some(selection.clone()));
        queue.discard(|device| device.chip == other.chip);
        queue.follow(&owner, "a");
        assert!(queue.selection.is_some());
        queue.prepare(other.clone(), Some(selection));
        queue.discard(|device| device.chip == other.chip);
        assert!(queue.pending.is_none());
        assert!(queue.owned_by(&owner));
        assert!(queue.selection.is_some());
    }

    #[test]
    fn queue_preview_is_bounded_and_stays_out_of_public_transport() {
        let row = json!({"title":"Drone","artist":"Artist","album":"Album","id":"track:42","duration_ms":10000,
            "artwork_url":"https://example.com/image.jpg"});
        let mut state = json!({"title":"Drone","playing":false,"album_id":"album:1","upcoming": vec![row.clone();20]});
        let parsed = Snapshot::parse(state.clone()).unwrap();
        assert_eq!(parsed.upcoming.len(), 20);
        let public = serde_json::to_value(parsed).unwrap();
        assert!(public.get("upcoming").is_none());
        assert!(public.get("album_id").is_none());
        state["upcoming"].as_array_mut().unwrap().push(row);
        assert!(Snapshot::parse(state.clone()).is_err());
        state["upcoming"].as_array_mut().unwrap().truncate(1);
        state["upcoming"][0]["duration_ms"] = 0.into();
        assert!(Snapshot::parse(state).is_err());
    }

    #[test]
    fn invalid_reports_never_publish() {
        for invalid in [
            json!({"title":"Track"}),
            json!({"title":" ","playing":false}),
            json!({"title":"x\n","playing":true}),
            json!({"title":"x","playing":true,"duration_ms":1,"position_ms":2}),
            json!({"title":"x","playing":true,"duration_ms":u64::MAX}),
            json!({"title":"x","playing":true,"volume":101}),
            json!({"title":"x","playing":true,"repeat":"block"}),
            json!({"title":"x","playing":true,"url":"file:///tmp/cover"}),
        ] {
            assert!(Snapshot::parse(invalid).is_err());
        }
    }

    #[test]
    fn device_controls_follow_reported_modes_and_reject_local_only_choices() {
        let legacy = Snapshot::parse(track()).unwrap();
        let mut state = Snapshot::parse(json!({
            "title":"Drone","playing":true,"volume":97,"shuffle":false,"repeat":"all"
        }))
        .unwrap();
        for (command, expected) in [
            (Command::Shuffle(None), json!({"command":"shuffle","shuffle":true})),
            (Command::Repeat(None), json!({"command":"repeat","repeat":"one"})),
            (Command::Volume(Change::By(5)), json!({"command":"volume","volume":100})),
            (Command::ToggleMute, json!({"command":"volume","volume":0})),
        ] {
            assert!(legacy.command(&command).is_none());
            let control = state.command(&command).unwrap();
            assert_eq!(control.clone().resolve(&state.transport()), Some(expected));
            assert!(control.resolve(&legacy.transport()).is_none());
        }
        assert!(state.command(&Command::Repeat(Some(Repeat::Block))).is_none());
        assert!(state.command(&Command::Shuffle(Some(Shuffle::Albums))).is_none());
        state.repeat = Some(Repeat::One);
        assert_eq!(Control::Repeat(None).resolve(&state.transport()).unwrap()["repeat"], "off");
    }

    #[test]
    fn a_drag_replaces_pending_volume_targets_and_mute_restores_the_last_level() {
        let (reports, _rx) = async_channel::bounded(2);
        let (_tx, grant) = mpsc::sync_channel(1);
        let commands = Arc::new(Mutex::new(Controls::default()));
        let mut worker = Worker {
            reports,
            grant,
            commands: commands.clone(),
            latest: Some(Snapshot::parse(track()).unwrap().transport()),
            stopping: false,
        };
        for level in 1..=42 {
            commands.lock().unwrap().enqueue(Control::Volume(Some(Change::To(level))), 1).unwrap();
        }
        assert_eq!(commands.lock().unwrap().pending.len(), 1);
        let mut reply = json!({"external":{"title":"Drone","playing":true,"volume":42},"next_ms":100});
        worker.report(&reply, true).unwrap();
        reply["external"]["volume"] = 0.into();
        worker.report(&reply, true).unwrap();
        let mut context = json!({});
        worker.context(&mut context);
        assert_eq!(context["external_control"]["volume"], 42);
        commands.lock().unwrap().enqueue(Control::Volume(None), 1).unwrap();
        let mut context = json!({});
        worker.context(&mut context);
        assert_eq!(context["external_control"]["volume"], 42);
    }

    #[test]
    fn controls_use_the_last_reported_position_and_playback() {
        let mut state = Snapshot::parse(track()).unwrap();
        assert_eq!(Control::Toggle.resolve(&state.transport()).unwrap()["command"], "play");
        assert!(!state.playing);
        state.playing = true;
        assert_eq!(Control::Toggle.resolve(&state.transport()).unwrap()["command"], "pause");
        for (change, expected) in [(Change::By(500), 3000), (Change::By(i64::MAX), 10000), (Change::To(-1), 0)] {
            assert_eq!(
                Control::Seek(change).resolve(&state.transport()),
                Some(json!({"command":"seek","position_ms":expected}))
            );
        }
        state.duration_ms = None;
        assert!(state.command(&Command::Seek(Change::By(-1))).is_none());
        assert!(Control::Seek(Change::By(-1)).resolve(&state.transport()).is_none());
    }

    #[test]
    fn queued_toggles_and_seeks_follow_each_reply_even_when_the_ui_channel_is_full() {
        let (reports, rx) = async_channel::bounded(1);
        let (tx, grant) = mpsc::sync_channel(1);
        let commands = Arc::new(Mutex::new(Controls::default()));
        let mut worker = Worker { reports, grant, commands, latest: None, stopping: false };
        let mut reply = json!({"next_ms":100,"external":track()});
        tx.try_send(true).unwrap();
        worker.report(&reply, true).unwrap();
        let initial = Snapshot::parse(track()).unwrap();
        {
            let mut queue = worker.commands.lock().unwrap();
            for command in [Command::PlayPause, Command::Seek(Change::By(500))] {
                for _ in 0..2 {
                    queue.enqueue(initial.command(&command).unwrap(), 1).unwrap();
                }
            }
        }
        for expected in [
            json!({"command":"play"}),
            json!({"command":"pause"}),
            json!({"command":"seek","position_ms":3000}),
            json!({"command":"seek","position_ms":3500}),
        ] {
            let mut context = json!({});
            worker.context(&mut context);
            assert_eq!(context["external_control"], expected);
            reply["external"]["playing"] = json!(expected["command"] == "play");
            if let Some(position) = expected.get("position_ms") {
                reply["external"]["position_ms"] = position.clone();
            }
            worker.report(&reply, true).unwrap();
        }
        assert_eq!(rx.try_recv().unwrap(), initial);
    }

    #[test]
    fn immediate_stop_keeps_acquisition_and_wakes_both_device_steps() {
        let (reports, _rx) = async_channel::bounded(2);
        let (tx, grant) = mpsc::sync_channel(1);
        let commands = Arc::new(Mutex::new(Controls::default()));
        let action = commands.lock().unwrap().action.clone();
        let mut worker = Worker { reports, grant, commands: commands.clone(), latest: None, stopping: false };
        let mut session = Session {
            owner: DeviceOwner { source: ("test".into(), [0; 32]), session: 1, chip: 2 },
            name: "Test".into(),
            grant: tx,
            commands,
            acquired: false,
            lyrics: None,
            state: Snapshot::parse(track()).unwrap(),
            refreshed: Instant::now(),
        };
        let local = PlayerState { external_session: Some(2), playback: Playback::Paused, ..Default::default() };
        assert!(!session.request_stop(2));
        assert!(session.confirm(&local));
        assert!(!session.request_stop(3));
        let reply = json!({"next_ms":1000,"external":track()});
        worker.report(&reply, true).unwrap();
        session.commands.lock().unwrap().enqueue(Control::Named("next"), 2).unwrap();
        assert!(session.request_stop(2));
        assert!(session.request_stop(2));
        for name in ["acquired", "stop"] {
            let deadline = Instant::now() + Duration::from_secs(2);
            action.wait_until(deadline).unwrap();
            assert!(Instant::now() < deadline, "slept through {name}");
            let mut context = json!({});
            worker.context(&mut context);
            assert_eq!(context["external_control"]["command"], name);
            if name == "acquired" {
                worker.report(&reply, true).unwrap();
            }
        }
        assert!(session.commands.lock().unwrap().pending.is_empty());
        worker.report(&json!({}), true).unwrap();
    }

    #[test]
    fn stop_command_interrupts_the_tick_delay_without_cancelling_the_action() {
        let mut queue = Controls::default();
        queue.enqueue(Control::Named("stop"), 1).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        queue.action.wait_until(deadline).unwrap();
        assert!(Instant::now() < deadline);
        assert!(!queue.action.cancelled());
    }

    #[test]
    fn only_a_matching_paused_queue_grants_control_and_stop_replaces_pending_steps() {
        let (reports, rx) = async_channel::bounded(2);
        let (tx, grant) = mpsc::sync_channel(1);
        let commands = Arc::new(Mutex::new(Controls::default()));
        let mut worker = Worker { reports, grant, commands: commands.clone(), latest: None, stopping: false };
        let reply = json!({"next_ms":100,"external":track()});
        assert!(worker.report(&reply, false).is_err());
        assert!(worker.report(&json!({"next_ms":"invalid","external":track()}), true).is_err());
        assert!(rx.try_recv().is_err());
        let mut session = Session {
            owner: DeviceOwner { source: ("test".into(), [0; 32]), session: 1, chip: 2 },
            name: "Test".into(),
            grant: tx,
            commands,
            acquired: false,
            lyrics: None,
            state: Snapshot::parse(track()).unwrap(),
            refreshed: Instant::now(),
        };
        let mut local = PlayerState { external_session: Some(1), ..Default::default() };
        assert!(!session.confirm(&local));
        local.external_session = Some(2);
        local.playback = Playback::Playing;
        assert!(!session.confirm(&local));
        local.playback = Playback::Paused;
        for id in ["first", "last"] {
            session
                .commands
                .lock()
                .unwrap()
                .select(honeyamp_plugins::source::Kind::Track, id, None, false, vec![])
                .unwrap();
        }
        let mut early = json!({});
        worker.context(&mut early);
        assert!(early.get("external_control").is_none());
        assert!(session.confirm(&local));
        assert!(!session.confirm(&local));
        worker.report(&reply, true).unwrap();
        assert_eq!(rx.try_recv().unwrap(), session.state);
        for _ in 0..4 {
            worker.report(&reply, true).unwrap();
        }
        let mut context = json!({});
        worker.context(&mut context);
        assert_eq!(context["external_control"]["command"], "acquired");
        worker.context(&mut context);
        assert_eq!(context["external_control"], json!({"command":"play_item","kind":"track","id":"last"}));
        {
            let mut queue = session.commands.lock().unwrap();
            queue.enqueue(Control::Named("next"), 16).unwrap();
            assert!(queue.enqueue(Control::Named("previous"), 1).is_err());
            assert!(queue.stop());
            assert!(!queue.stop());
        }
        worker.context(&mut context);
        assert_eq!(context["external_control"]["command"], "stop");
        assert!(worker.report(&reply, true).is_err());
        worker.report(&json!({}), true).unwrap();
    }
}
