//! What plays, for what shows it or controls it outside the main window: the media
//! keys and the Now Playing widget of macOS, MPRIS on Linux, the media overlay of
//! Windows (its media keys are global hotkeys, `hotkey`), and the tray panel.
//!
//! The backend reports the player's state here ([`player_state`], [`position`],
//! [`artwork`], [`waveform`]). The [`Media`] global keeps the latest of it, sends what changed to
//! the system's media controls, and notifies its observers (the panel) when something
//! they show changes; the position, which moves all the time, reaches the controls
//! only when it jumps. What the user asks of the controls is posted to the app's
//! events like a click in the tray menu, and ends in the dispatcher.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Global, RenderImage, SharedString};
use honeyamp_core::command::{Change, Command};
use honeyamp_core::library::AlbumKey;
use honeyamp_core::player::{Playback, PlayerState, QueueView};
use honeyamp_core::queue::EntryId;
use honeyamp_core::task::{TaskKind, TaskProgress};
use honeyamp_ui::album_grid::MetaPart;
use honeyamp_ui::player_bar::TransportAvailability;
use honeyamp_ui::tint::{CoverColors, Rgb};

use crate::api;
use crate::app::AppEvent;
use crate::backend::stream_art;
use crate::dispatch::{Action, Origin};
use crate::main_window::{setup, source::artwork};
use crate::platform::remote::{RemoteCommand, Snapshot, Status, Track};

/// How far the playback clock may drift before a position change counts as a seek.
const SEEK_TOLERANCE: Duration = Duration::from_millis(1500);

/// What plays, and the system's media controls that show it.
pub(crate) struct Media {
    state: RefCell<State>,
    #[cfg(target_os = "macos")]
    now_playing: super::macos::now_playing::NowPlaying,
    #[cfg(target_os = "linux")]
    mpris: super::mpris::Mpris,
    /// `None` when Windows refused them.
    #[cfg(windows)]
    smtc: Option<super::windows::smtc::Smtc>,
}

impl Global for Media {}

/// The latest state, as reported.
#[derive(Default)]
struct State {
    external: Option<Snapshot>,
    external_id: Option<String>,
    external_art: Option<Rc<DeviceArt>>,
    serial: u64,
    available: TransportAvailability,
    /// What the system's controls show; its position is the one at `at`.
    snapshot: Snapshot,
    /// When the snapshot's position was the position.
    at: Option<Instant>,
    /// The album of the current track.
    album: Option<AlbumKey>,
    /// The colours of its cover, once the library knows them.
    colors: Option<CoverColors>,
    /// The track after the current one.
    next: Option<NextTrack>,
    next_source: Option<(Weak<QueueView>, EntryId)>,
    /// The cover of an album, as an image for the panel; the image file for the
    /// system's controls is in the snapshot.
    cover: Option<(AlbumKey, Arc<RenderImage>)>,
    /// The waveform of a queue entry, as the bars of a seek bar from 0 to 1.
    waveform: Option<(EntryId, Arc<[f32]>)>,
    /// The links of a queue entry's track, as the main window has them.
    links: Option<(EntryId, TrackLinks)>,
    /// Whether seek bars show the waveform (`toggle-waveform`).
    waveform_shown: bool,
    /// What the work running in the background says of itself, in a few words.
    task: Option<SharedString>,
}

impl State {
    fn peaks(&self) -> Option<Arc<[f32]>> {
        let current = self.snapshot.track.as_ref()?.id;
        self.waveform.as_ref().filter(|(entry, _)| entry.0 == current).map(|(_, peaks)| peaks.clone())
    }

    // Volume, position and output latency can change many times between
    // tracks. Search the rows only when the queue or its successor changes.
    fn update_next(&mut self, queue: &Arc<QueueView>, entry: Option<EntryId>) -> bool {
        let Some(entry) = entry else {
            self.next_source = None;
            return self.next.take().is_some();
        };
        if let Some((source, previous)) = &self.next_source
            && entry == *previous
            && source.upgrade().is_some_and(|old| Arc::ptr_eq(&old, queue))
        {
            return false;
        }
        let next = queue
            .albums
            .iter()
            .flat_map(|album| &album.tracks)
            .find(|track| track.entry == entry)
            .map(|track| NextTrack { title: track.title.clone().into(), artist: track.artist.clone().into() });
        self.next_source = Some((Arc::downgrade(queue), entry));
        let changed = self.next != next;
        self.next = next;
        changed
    }

    /// The position now, moved on by the time since it was reported while playing.
    fn position_now(&self) -> Duration {
        let elapsed = match (self.snapshot.status, self.at) {
            (Status::Playing, Some(at)) => at.elapsed().mul_f64(self.snapshot.tempo()),
            _ => Duration::ZERO,
        };
        let position = self.snapshot.position.saturating_add(elapsed);
        match self.snapshot.track.as_ref().and_then(|track| track.duration) {
            Some(duration) => position.min(duration),
            None => position,
        }
    }

    /// The snapshot with the position of this moment.
    fn snapshot_now(&self) -> Snapshot {
        Snapshot { position: self.position_now(), ..self.snapshot.clone() }
    }

    fn position_jumped(&self, position: Duration) -> bool {
        let tolerance = match self.snapshot.status {
            Status::Paused => Duration::ZERO,
            Status::Playing | Status::Stopped => SEEK_TOLERANCE,
        };
        self.position_now().abs_diff(position) > tolerance
    }
}

/// The track after the current one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NextTrack {
    /// The title.
    pub title: SharedString,
    /// The artist.
    pub artist: SharedString,
}

/// The playing track's artists, album and year as text and links, the same as the
/// main window's player bar and left panel show: the links lead into the window
/// ([`crate::dispatch::Action::FollowLink`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TrackLinks {
    /// Each credited artist a link, in the track's own artist text (`A feat. B`).
    pub artists: Vec<MetaPart>,
    /// The album (a link to it with the track under the cursor), then its year.
    pub album: Vec<MetaPart>,
}

impl TrackLinks {
    /// Where the track itself leads: its album, with it under the cursor.
    pub fn album_link(&self) -> Option<u64> {
        self.album.first().and_then(|part| part.link)
    }
}

/// What the menu bar panel shows.
#[derive(Clone)]
pub(crate) struct NowShowing {
    pub available: TransportAvailability,
    /// Playing, paused or stopped.
    pub status: Status,
    /// The current track, if any.
    pub track: Option<Track>,
    /// The position now.
    pub position: Duration,
    /// Media seconds per wall second, only when advancing between player reports.
    pub running_tempo: Option<f64>,
    /// The track after it.
    pub next: Option<NextTrack>,
    /// The cover, once loaded.
    pub cover: Option<Arc<RenderImage>>,
    /// The colours of the cover, once known.
    pub colors: Option<CoverColors>,
    /// The waveform of the current track, once known: bar heights from 0 to 1.
    pub peaks: Option<Arc<[f32]>>,
    /// Whether the seek bar shows the waveform, or a plain row of dots.
    pub waveform_shown: bool,
    /// The current track's links, once known.
    pub links: TrackLinks,
    /// The work running in the background, in a few words: `Building caches · 42%`.
    pub task: Option<SharedString>,
}

/// Starts following the player and takes the system's media controls; their commands
/// are posted to `events`.
pub(crate) fn install(events: async_channel::Sender<AppEvent>, cx: &mut App) {
    #[cfg(windows)]
    let overlay_events = events.clone();
    let handler: Rc<dyn Fn(RemoteCommand)> = Rc::new(move |command| {
        let action = Action::Command(command_for(command));
        let _ = events.try_send(AppEvent::Dispatch { action, origin: Origin::System });
    });
    #[cfg(target_os = "macos")]
    let media = Media {
        state: RefCell::default(),
        now_playing: super::macos::now_playing::NowPlaying::new(move |command| handler(command)),
    };
    #[cfg(target_os = "linux")]
    let media = Media { state: RefCell::default(), mpris: super::mpris::Mpris::start(handler, cx) };
    #[cfg(windows)]
    let media = {
        let _ = handler;
        // The overlay asks on a thread of its own: the command goes straight to the
        // app's events, which are safe to send to from any thread.
        let smtc = super::windows::smtc::Smtc::start(move |command| {
            let action = Action::Command(command_for(command));
            let _ = overlay_events.try_send(AppEvent::Dispatch { action, origin: Origin::System });
        })
        .inspect_err(|error| crate::log::warn(format_args!("no media overlay of Windows: {error}")))
        .ok();
        Media { state: RefCell::default(), smtc }
    };
    cx.set_global(media);
}

/// The core command for what a media control asks.
fn command_for(command: RemoteCommand) -> Command {
    let millis = |duration: Duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    match command {
        RemoteCommand::Play => Command::Play,
        RemoteCommand::Pause => Command::Pause,
        RemoteCommand::PlayPause => Command::PlayPause,
        RemoteCommand::Stop => Command::Stop,
        RemoteCommand::Next => Command::Next,
        RemoteCommand::Previous => Command::Previous,
        RemoteCommand::SeekBy(offset) => Command::Seek(Change::By(offset)),
        RemoteCommand::SeekTo(position) => Command::Seek(Change::To(millis(position))),
        RemoteCommand::Raise => Command::ShowWindow,
        RemoteCommand::Quit => Command::Quit,
    }
}

pub(crate) fn transport(state: &PlayerState) -> TransportAvailability {
    TransportAvailability {
        play: state.queue.track_count > 0,
        // Repeat can put the current track back into up_next. After the queue
        // ends there is no current track, but Previous can still go back.
        previous: state.queue.current.is_some() || state.queue.track_count > state.up_next.len(),
        next: state.can_advance,
    }
}

/// The player published its state: playback, track, queue. Call it with every state
/// the core player publishes.
pub(crate) fn player_state(state: &PlayerState, stream_art: Option<(Arc<RenderImage>, Option<PathBuf>)>, cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    let now = Instant::now();
    let status = match state.playback {
        Playback::Playing => Status::Playing,
        Playback::Paused => Status::Paused,
        Playback::Stopped => Status::Stopped,
    };
    let current = state.now_playing.as_ref();
    let tempo = state.speed.tempo_factor();
    let track = current.map(|now| Track {
        sequential: !now.seekable(),
        buffered: now.remote.as_ref().is_some_and(|r| r.buffered),
        id: now.entry.0,
        title: now.title.clone(),
        artist: now.artist.clone(),
        album: now.album_title.clone(),
        album_artist: now.album_artist.clone(),
        number: now.number,
        duration: now.duration,
    });
    let album = current.map(|now| now.album);
    let colors = current.and_then(|now| now.cover_colour).map(|c| CoverColors::single(Rgb::new(c.r, c.g, c.b)));
    let next = state.up_next.iter().copied().find(|entry| Some(*entry) != current.map(|now| now.entry));

    let (changed, seeked) = {
        let mut held = media.state.borrow_mut();
        let next_changed = held.update_next(&state.queue, next);
        let same_track = held.snapshot.track == track;
        let seeked = same_track && held.snapshot.status == status && held.position_jumped(state.position);
        let waveform_shown = state.ui.waveform;
        let available = transport(state);
        let mut changed = !same_track
            || held.album != album
            || held.available != available
            || held.snapshot.status != status
            || held.snapshot.local_tempo != Some(tempo)
            || next_changed
            || held.colors != colors
            || held.waveform_shown != waveform_shown
            || seeked;
        held.available = available;
        held.waveform_shown = waveform_shown;
        if let Some(now) = current.filter(|now| now.remote.is_some()) {
            // Streams can change artwork within an album or reuse it across albums.
            let (cover, file) = stream_art.unzip();
            let file = file.flatten();
            changed |= held.snapshot.artwork != file;
            held.snapshot.artwork = file;
            held.cover = cover.map(|image| (now.album, image));
        } else if held.album != album {
            // Another album: its cover comes with `artwork`.
            held.snapshot.artwork = None;
            if held.cover.as_ref().is_some_and(|(cover, _)| Some(*cover) != album) {
                held.cover = None;
            }
        }
        held.snapshot.status = status;
        held.snapshot.track = track;
        held.snapshot.position = state.position;
        held.snapshot.local_tempo = Some(tempo);
        held.at = Some(now);
        held.album = album;
        held.colors = colors;
        (changed, seeked)
    };
    if changed {
        publish(seeked, cx);
    }
}

/// The player reported where it is in the current track (`entry`). Only a jump (a
/// seek) is passed on to the system's controls and the panel.
pub(crate) fn position(entry: EntryId, position: Duration, cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    let seeked = {
        let mut held = media.state.borrow_mut();
        if held.snapshot.track.as_ref().is_none_or(|track| track.id != entry.0) {
            return;
        }
        let seeked = held.position_jumped(position);
        held.snapshot.position = position;
        held.at = Some(Instant::now());
        seeked
    };
    if media.state.borrow().external.is_some() {
        return;
    }
    update_position(media, position);
    if seeked {
        publish(true, cx);
    }
}

fn update_position(media: &Media, position: Duration) {
    #[cfg(target_os = "macos")]
    let _ = (media, position);
    #[cfg(target_os = "linux")]
    media.mpris.set_position(position);
    #[cfg(windows)]
    if let Some(smtc) = &media.smtc {
        smtc.set_position(position);
    }
}

/// The cover of `album` is loaded: `image` for the panel, `file` (an image file) for
/// the system's controls. A cover of an album that no longer plays is dropped.
pub(crate) fn artwork(album: AlbumKey, image: Option<Arc<RenderImage>>, file: Option<PathBuf>, cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    {
        let mut held = media.state.borrow_mut();
        if held.album != Some(album) {
            return;
        }
        held.cover = image.map(|image| (album, image));
        held.snapshot.artwork = file;
    }
    publish(false, cx);
}

/// The queue entry or device track whose position the controls are showing.
pub(crate) fn displayed_track(cx: &App) -> Option<u64> {
    let held = cx.try_global::<Media>()?.state.borrow();
    held.external.as_ref().unwrap_or(&held.snapshot).track.as_ref().map(|track| track.id)
}

/// Sound shows the same waveform as the seek bar, even when it arrives after
/// the track starts. Other media updates do not change these samples.
pub(crate) fn visible_waveform(cx: &App) -> Option<Arc<[f32]>> {
    let state = cx.try_global::<Media>()?.state.borrow();
    if state.external.is_some() || !state.waveform_shown {
        return None;
    }
    state.peaks().filter(|peaks| !peaks.is_empty())
}

/// What the panel shows now, or `None` before the media controls are installed.
pub(crate) fn now_showing(cx: &App) -> Option<NowShowing> {
    let held = cx.try_global::<Media>()?.state.borrow();
    if let Some(snapshot) = &held.external {
        return Some(NowShowing {
            available: TransportAvailability { play: true, next: true, previous: true },
            links: TrackLinks::default(),
            status: snapshot.status,
            track: snapshot.track.clone(),
            position: snapshot.position,
            running_tempo: None,
            next: None,
            cover: held.external_art.as_ref().and_then(|art| art.cover.clone()),
            colors: held.external_art.as_ref().and_then(|art| art.hero.as_ref()?.colors),
            peaks: None,
            waveform_shown: false,
            task: held.task.clone(),
        });
    }
    let cover = held.cover.as_ref().filter(|(album, _)| Some(*album) == held.album).map(|(_, image)| image.clone());
    let current = held.snapshot.track.as_ref().map(|track| track.id);
    let peaks = held.peaks();
    let links = held
        .links
        .as_ref()
        .filter(|(entry, _)| Some(entry.0) == current)
        .map(|(_, links)| links.clone())
        .unwrap_or_default();
    Some(NowShowing {
        available: held.available,
        links,
        status: held.snapshot.status,
        track: held.snapshot.track.clone(),
        position: held.position_now(),
        running_tempo: held
            .snapshot
            .local_tempo
            .filter(|_| held.snapshot.status == Status::Playing && held.at.is_some()),
        next: held.next.clone(),
        cover,
        colors: held.colors,
        peaks,
        waveform_shown: held.waveform_shown,
        task: held.task.clone(),
    })
}

/// The work running in the background, as the main window shows it (the cache build
/// before a rescan): the panel says it in a few words. Only the panel is told; the
/// system's media controls have nothing to do with it.
pub(crate) fn tasks(shown: &[TaskProgress], cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    let progress =
        shown.iter().find(|task| task.kind == TaskKind::CacheBuild).or_else(|| shown.first()).map(|progress| {
            SharedString::from(format!(
                "{} · {}",
                progress.kind.label(),
                crate::main_window::tasks::progress_text(progress)
            ))
        });
    {
        let mut held = media.state.borrow_mut();
        if held.task == progress {
            return;
        }
        held.task = progress;
    }
    // Asking for the global mutably is what notifies its observers.
    cx.global_mut::<Media>();
}

/// The waveform of the track of queue entry `entry` is known: `peaks`, the heights of
/// the bars of a seek bar from 0 to 1, the same as the main window's seek bar shows. The
/// panel shows it while that entry plays. Call it with every waveform the player
/// publishes.
pub(crate) fn waveform(entry: EntryId, peaks: Arc<[f32]>, cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    let current = {
        let mut held = media.state.borrow_mut();
        if held.waveform.as_ref().is_some_and(|(known, shown)| *known == entry && **shown == *peaks) {
            return;
        }
        held.waveform = Some((entry, peaks));
        held.snapshot.track.as_ref().is_some_and(|track| track.id == entry.0)
    };
    if current {
        // Asking for the global mutably is what notifies its observers (the panel).
        cx.global_mut::<Media>();
    }
}

/// The links of the track of queue entry `entry` are known, as the main window shows
/// them; the panel offers them while that entry plays. Call it whenever the backend
/// makes them for the window.
pub(crate) fn track_links(entry: EntryId, links: TrackLinks, cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    let current = {
        let mut held = media.state.borrow_mut();
        if held.links.as_ref().is_some_and(|(known, shown)| *known == entry && *shown == links) {
            return;
        }
        held.links = Some((entry, links));
        held.snapshot.track.as_ref().is_some_and(|track| track.id == entry.0)
    };
    if current {
        cx.global_mut::<Media>();
    }
}

/// The session owns the temporary file even while the main window is closed.
pub(crate) struct DeviceArt {
    source: api::SourceId,
    session: u64,
    url: Option<honeyamp_plugins::source::ArtworkUrl>,
    album: Option<String>,
    pub(crate) cover: Option<Arc<RenderImage>>,
    pub(crate) hero: Option<stream_art::Hero>,
}

impl DeviceArt {
    fn matches(
        &self,
        source: &api::SourceId,
        session: u64,
        device: &api::external::Snapshot,
        same_track: bool,
    ) -> bool {
        self.source == *source
            && self.session == session
            && self.url == device.artwork_url
            && (self.url.is_some() || same_track && self.album == device.album_id)
    }
}

pub(crate) fn device_art(cx: &App) -> Option<Rc<DeviceArt>> {
    let art = cx.try_global::<Media>()?.state.borrow().external_art.clone()?;
    (api::active_session(&art.source, cx) == Some(art.session)).then_some(art)
}

fn load_device_art(art: Rc<DeviceArt>, cx: &mut App) {
    let online = setup::plugin_network(cx);
    if !online.allowed() || api::active_session(&art.source, cx) != Some(art.session) {
        return;
    }
    let source = art.source.clone();
    let session = art.session;
    let url = art.url.clone();
    let cached = art.cover.clone();
    let task = cx.background_spawn(async move {
        if let Some(cover) = cached.as_ref()
            && i32::from(cover.size(0).width) >= 320
            && let Some(hero) = stream_art::faded_cover(cover)
        {
            return Some((cover.clone(), Some(hero)));
        }
        let cover = url
            .as_ref()
            .and_then(|url| {
                artwork::fetch_queue(&source, session, url, || online.allowed(), online.server(&source.0))
                    .ok()
                    .flatten()
            })
            .or(cached)?;
        let hero = stream_art::faded_cover(&cover);
        Some((cover, hero))
    });
    cx.spawn(async move |cx| {
        let Some((cover, hero)) = task.await else { return };
        cx.update(|cx| {
            if api::active_session(&art.source, cx) != Some(art.session) || !setup::plugin_network(cx).allowed() {
                return;
            }
            let mut held = cx.global::<Media>().state.borrow_mut();
            if !held.external_art.as_ref().is_some_and(|active| Rc::ptr_eq(active, &art)) {
                return;
            }
            let Some(snapshot) = &mut held.external else { return };
            snapshot.artwork = hero.as_ref().and_then(|h| h.file.as_ref()).map(|file| file.path().to_owned());
            held.external_art = Some(Rc::new(DeviceArt {
                source: art.source.clone(),
                session,
                url: art.url.clone(),
                album: art.album.clone(),
                cover: Some(cover),
                hero,
            }));
            drop(held);
            publish(false, cx);
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Keep the queue's snapshot intact so its artwork, links and position return
/// even if the device disconnects while the main window is closed.
pub(crate) fn external(cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    let mut held = media.state.borrow_mut();
    let Some(device) = crate::api::external::snapshot(cx) else {
        held.external = None;
        held.external_id = None;
        held.external_art = None;
        crate::nap::set_playing(held.snapshot.status == Status::Playing);
        drop(held);
        publish(false, cx);
        return;
    };
    crate::nap::set_playing(device.playing);
    let status = if device.playing { Status::Playing } else { Status::Paused };
    let position = Duration::from_millis(device.position_ms);
    let duration = device.duration_ms.map(Duration::from_millis);
    let mut track = Track {
        id: u64::MAX - held.serial,
        title: device.title.clone(),
        artist: device.artist.clone(),
        album: device.album.clone(),
        sequential: duration.is_none(),
        buffered: false,
        duration,
        ..Default::default()
    };
    let last = held.external.as_ref();
    let same_track = held.external_id == device.id && last.and_then(|s| s.track.as_ref()) == Some(&track);
    let Some((source, _)) = api::external::provider(cx) else { return };
    let Some(session) = api::active_session(source, cx) else { return };
    let new_art = held.external_art.as_ref().is_none_or(|art| !art.matches(source, session, device, same_track));
    let same = same_track && !new_art && last.is_some_and(|s| s.status == status);
    let seeked = same
        && last.is_some_and(|s| {
            s.position.abs_diff(position) > SEEK_TOLERANCE || status == Status::Paused && s.position != position
        });
    if !same_track {
        held.serial += 1;
        track.id = u64::MAX - held.serial;
        held.external_id = device.id.clone();
    }
    let pending = new_art.then(|| {
        let cover = crate::app::main_window(cx).and_then(|main| main.read(cx).ok()?.cached_device_art(source, device));
        let art = Rc::new(DeviceArt {
            source: source.clone(),
            session,
            url: device.artwork_url.clone(),
            album: device.album_id.clone(),
            cover,
            hero: None,
        });
        held.external_art = Some(art.clone());
        art
    });
    let artwork = held.external.as_mut().filter(|_| !new_art).and_then(|s| s.artwork.take());
    held.external = Some(Snapshot { status, position, track: Some(track), local_tempo: None, artwork });
    drop(held);
    if same && !seeked {
        update_position(media, position);
        cx.global_mut::<Media>();
    } else {
        publish(seeked, cx);
    }
    if let Some(art) = pending {
        load_device_art(art, cx);
    }
}

/// Sends the current state to the system's controls and tells the observers of
/// [`Media`] that it changed.
fn publish(seeked: bool, cx: &mut App) {
    let Some(media) = cx.try_global::<Media>() else { return };
    let snapshot = {
        let held = media.state.borrow();
        held.external.clone().unwrap_or_else(|| held.snapshot_now())
    };
    #[cfg(target_os = "macos")]
    {
        let _ = seeked;
        media.now_playing.update(&snapshot);
    }
    #[cfg(target_os = "linux")]
    {
        let mpris = media.mpris.clone();
        mpris.update(&snapshot, seeked, cx);
    }
    #[cfg(windows)]
    {
        let _ = seeked;
        if let Some(smtc) = &media.smtc {
            smtc.update(&snapshot);
        }
    }
    // Asking for the global mutably is what notifies its observers.
    cx.global_mut::<Media>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_art_follows_the_url_or_the_track_when_only_cached_art_is_available() {
        let source = ("source".to_string(), [1; 32]);
        let mut device: api::external::Snapshot = serde_json::from_value(serde_json::json!({
            "title": "Song", "playing": true, "artwork_url": "https://example.org/album.png"
        }))
        .unwrap();
        let mut art = DeviceArt {
            source: source.clone(),
            session: 11,
            url: device.artwork_url.clone(),
            album: None,
            cover: None,
            hero: None,
        };
        assert!(art.matches(&source, 11, &device, false));
        assert!(!art.matches(&("source".into(), [2; 32]), 11, &device, true));
        assert!(!art.matches(&source, 12, &device, true));
        device.artwork_url = None;
        assert!(!art.matches(&source, 11, &device, true));
        art.url = None;
        assert!(art.matches(&source, 11, &device, true));
        assert!(!art.matches(&source, 11, &device, false));
        device.album_id = Some("new".into());
        assert!(!art.matches(&source, 11, &device, true));
    }

    #[test]
    fn next_track_follows_reordered_entries_and_refreshed_metadata() {
        let queue = |title: &str| {
            let tracks = ["First", title]
                .into_iter()
                .enumerate()
                .map(|(i, name)| {
                    let metadata = serde_json::from_value(serde_json::json!({
                        "artist":"Sky","album":"Light","title":name,"duration_ms":1000,"extension":"mp3"
                    }))
                    .unwrap();
                    Arc::new(honeyamp_core::net::playback::Remote::from_metadata(
                        "one".into(),
                        [1; 32],
                        i.to_string(),
                        metadata,
                    ))
                })
                .collect();
            Arc::new(QueueView::for_device(tracks, 0, None))
        };
        let mut state = State::default();
        let initial = queue("Second");
        let mut rows = initial.albums.iter().flat_map(|album| &album.tracks);
        let first = rows.next().unwrap().entry;
        let second = rows.next().unwrap().entry;
        assert!(state.update_next(&initial, Some(second)));
        assert!(!state.update_next(&initial, Some(second)));
        assert_eq!(state.next.as_ref().unwrap().title.as_ref(), "Second");
        assert!(state.update_next(&initial, Some(first)));
        assert_eq!(state.next.as_ref().unwrap().title.as_ref(), "First");
        assert!(state.update_next(&initial, Some(second)));
        assert!(state.update_next(&queue("Updated"), Some(second)));
        assert_eq!(state.next.as_ref().unwrap().title.as_ref(), "Updated");
        assert!(state.update_next(&initial, None));
        assert!(state.next.is_none());
        assert!(!state.update_next(&initial, None));
    }

    #[test]
    fn media_controls_map_to_core_commands() {
        assert_eq!(command_for(RemoteCommand::PlayPause), Command::PlayPause);
        assert_eq!(command_for(RemoteCommand::SeekBy(-5000)), Command::Seek(Change::By(-5000)));
        assert_eq!(
            command_for(RemoteCommand::SeekTo(Duration::from_millis(61_500))),
            Command::Seek(Change::To(61_500))
        );
        assert_eq!(command_for(RemoteCommand::Raise), Command::ShowWindow);
        assert_eq!(command_for(RemoteCommand::Quit), Command::Quit);
    }

    #[test]
    fn the_position_moves_on_only_while_playing_and_stops_at_the_end() {
        let mut state = State {
            snapshot: Snapshot {
                status: Status::Paused,
                track: Some(Track { duration: Some(Duration::from_secs(10)), ..Track::default() }),
                position: Duration::from_secs(4),
                local_tempo: Some(1.5),
                artwork: None,
            },
            at: Some(Instant::now() - Duration::from_secs(3)),
            ..State::default()
        };
        assert_eq!(state.position_now(), Duration::from_secs(4));
        state.snapshot.status = Status::Playing;
        assert!(state.position_now() >= Duration::from_millis(8500));
        state.at = Some(Instant::now() - Duration::from_secs(60));
        assert_eq!(state.position_now(), Duration::from_secs(10));
    }

    #[test]
    fn even_short_seeks_are_published_while_paused() {
        let mut state = State::default();
        state.snapshot.status = Status::Paused;
        state.snapshot.position = Duration::from_secs(5);
        let sought = Duration::from_millis(6200);
        assert!(state.position_jumped(sought));
        assert!(!state.position_jumped(state.snapshot.position));

        state.snapshot.status = Status::Playing;
        assert!(!state.position_jumped(sought));
    }
}
