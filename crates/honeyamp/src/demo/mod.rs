//! A made-up library for trying the interface without music: `honeyamp --demo`.
//!
//! Forty invented albums with painted covers and invented lyrics; playback is
//! simulated (the position advances, nothing is audible). The demo talks to the app
//! only through [`Player`], [`CoverProvider`] and the methods of [`MainWindow`], the
//! same way a real player does, and nothing else depends on it.

mod data;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, AppContext, SharedString, Task, WeakEntity};
use honeyamp_core::command::Command;
use honeyamp_core::player::UiSettings;
use honeyamp_core::queue::Placement;
use honeyamp_ui::album_grid::{AlbumDetails, AlbumKey, AlbumTrack, GridAlbum, MetaPart, TrackMark};
use honeyamp_ui::format;
use honeyamp_ui::images;
use honeyamp_ui::queue::{QueueAlbum, QueueTrack};
use honeyamp_ui::search_popup::{SearchMeta, SearchRow, SearchSection};

use crate::app::Backend;
use crate::covers::{Cover, CoverProvider, CoverSink};
use crate::main_window::{Filtered, LinkTags, MainWindow, NowPlaying};
use crate::player::{Pick, Player, PlayerCommand, PlayerError, SearchResults, named};
use data::{Album, Art};

/// How often the simulated position advances.
const TICK: Duration = Duration::from_millis(33);
/// "Previous" restarts the track after this many seconds.
const RESTART_AFTER: f32 = 3.0;
/// Side of the grid covers, in pixels.
const COVER_SIDE: u32 = 256;

/// The demo's player and covers.
pub fn backend() -> Backend {
    Backend {
        player: Box::new(DemoPlayer { state: Rc::new(RefCell::new(State::new())) }),
        covers: Box::new(DemoCovers::default()),
    }
}

/// An entry of the queue: some tracks of an album.
struct Entry {
    id: u64,
    album: usize,
    tracks: Vec<usize>,
}

struct State {
    albums: Vec<Album>,
    queue: Vec<Entry>,
    next_id: u64,
    /// The playing entry and the place in its tracks.
    current: Option<(usize, usize)>,
    position: f32,
    playing: bool,
    volume: f32,
    muted: bool,
    ui: UiSettings,
    /// The current browse view, an index into the config's views.
    view: usize,
    /// The pictures of the playing album, once painted.
    art: Option<(usize, Art)>,
    window: Option<WeakEntity<MainWindow>>,
    ticker: Option<Task<()>>,
}

impl State {
    /// The tiles of the grid: the albums whose title or artist contains `filter`, all
    /// of them for an empty one.
    fn tiles(&self, filter: &str) -> Vec<GridAlbum> {
        let needle = filter.trim().to_lowercase();
        let matches = |text: &str| text.to_lowercase().contains(&needle);
        self.albums
            .iter()
            .enumerate()
            .filter(|(_, album)| matches(&album.title) || matches(&album.artist))
            .map(|(index, album)| GridAlbum {
                missing_cover: false,
                key: data::key(index),
                title: album.title.clone().into(),
                artist: album.artist.clone().into(),
                colors: album.colors,
                collage: Vec::new(),
                notes: Vec::new(),
            })
            .collect()
    }

    fn new() -> Self {
        Self {
            albums: data::albums(),
            queue: Vec::new(),
            next_id: 1,
            current: None,
            position: 0.0,
            playing: false,
            volume: 0.8,
            muted: false,
            ui: UiSettings::default(),
            view: 0,
            art: None,
            window: None,
            ticker: None,
        }
    }

    fn entry(&mut self, album: usize, tracks: Vec<usize>) -> Entry {
        self.next_id += 1;
        Entry { id: self.next_id, album, tracks }
    }

    fn whole(&mut self, album: usize) -> Entry {
        let tracks = (0..self.albums[album].tracks.len()).collect();
        self.entry(album, tracks)
    }

    fn selection_entries(&mut self, picks: &[Pick]) -> Option<Vec<Entry>> {
        let mut entries: Vec<Entry> = Vec::new();
        for &pick in picks {
            match pick {
                Pick::Album { album } => entries.push(self.whole(data::index(album)?)),
                Pick::AlbumTrack { album, track } => {
                    let album = data::index(album)?;
                    self.albums[album].tracks.get(track)?;
                    if let Some(last) = entries.last_mut().filter(|last| last.album == album) {
                        last.tracks.push(track);
                    } else {
                        entries.push(self.entry(album, vec![track]));
                    }
                }
                _ => return None,
            }
        }
        (!entries.is_empty()).then_some(entries)
    }

    fn insert_selection(&mut self, mut entries: Vec<Entry>, placement: Placement) {
        if placement == Placement::End {
            self.queue.extend(entries);
            return;
        }
        // Play next interrupts the current album after the playing track.
        let at = if let Some((current, place)) = self.current {
            let playing = &mut self.queue[current];
            let album = playing.album;
            if place + 1 < playing.tracks.len() {
                let rest = playing.tracks.split_off(place + 1);
                entries.push(self.entry(album, rest));
            }
            current + 1
        } else {
            0
        };
        self.queue.splice(at..at, entries);
    }

    /// The playing album and track.
    fn playing_track(&self) -> Option<(usize, usize)> {
        let (entry, place) = self.current?;
        let entry = self.queue.get(entry)?;
        Some((entry.album, *entry.tracks.get(place)?))
    }

    fn duration(&self) -> f32 {
        self.playing_track().map_or(0.0, |(album, track)| self.albums[album].tracks[track].1)
    }

    /// An album or track named by a search result id.
    fn decode(&self, id: u64) -> Option<(usize, Option<usize>)> {
        let album = usize::try_from(id >> 16).ok().filter(|album| *album < self.albums.len())?;
        let track = (id & 0xffff) as usize;
        Some((album, track.checked_sub(1)))
    }

    fn time_left(&self) -> f32 {
        let Some((entry, place)) = self.current else { return 0.0 };
        let mut seconds = -self.position;
        for (index, queued) in self.queue.iter().enumerate().skip(entry) {
            let skip = if index == entry { place } else { 0 };
            seconds +=
                queued.tracks.iter().skip(skip).map(|track| self.albums[queued.album].tracks[*track].1).sum::<f32>();
        }
        seconds
    }
}

/// The simulated player. Its state is shared with the task that advances the
/// position.
struct DemoPlayer {
    state: Rc<RefCell<State>>,
}

impl DemoPlayer {
    /// Starts the track at `place` of entry `entry`.
    fn start(&self, entry: usize, place: usize, cx: &mut App) {
        {
            let mut state = self.state.borrow_mut();
            state.current = Some((entry, place));
            state.position = 0.0;
            state.playing = true;
        }
        self.paint_art(cx);
        self.run_ticker(cx);
        show_track(&self.state, cx);
        show_queue(&self.state, cx);
    }

    /// Paints the pictures of the playing album in the background, once per album.
    fn paint_art(&self, cx: &mut App) {
        let Some((album, _)) = self.state.borrow().playing_track() else { return };
        if self.state.borrow().art.as_ref().is_some_and(|(painted, _)| *painted == album) {
            return;
        }
        let colors = self.state.borrow().albums[album].colors;
        let job = cx.background_spawn(async move { data::art(colors, album as u64) });
        let state = self.state.clone();
        cx.spawn(async move |cx| {
            let art = job.await;
            cx.update(|cx| {
                if state.borrow().playing_track().map(|(playing, _)| playing) == Some(album) {
                    state.borrow_mut().art = Some((album, art));
                    show_track(&state, cx);
                }
            });
        })
        .detach();
    }

    /// Advances the position while playing; there is no timer while paused.
    fn run_ticker(&self, cx: &mut App) {
        let playing = self.state.borrow().playing;
        let state = self.state.clone();
        let ticker = playing.then(|| {
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if !cx.update(|cx| tick(&state, cx)) {
                        break;
                    }
                }
            })
        });
        self.state.borrow_mut().ticker = ticker;
    }

    fn next(&self, cx: &mut App) {
        let next = {
            let state = self.state.borrow();
            state.current.and_then(|(entry, place)| {
                if place + 1 < state.queue[entry].tracks.len() {
                    Some((entry, place + 1))
                } else {
                    (entry + 1 < state.queue.len()).then_some((entry + 1, 0))
                }
            })
        };
        match next {
            Some((entry, place)) => self.start(entry, place, cx),
            None => {
                // The queue has ended: stop.
                self.state.borrow_mut().playing = false;
                self.run_ticker(cx);
                show_track(&self.state, cx);
            }
        }
    }

    fn previous(&self, cx: &mut App) {
        let (current, position) = {
            let state = self.state.borrow();
            (state.current, state.position)
        };
        match current {
            Some((entry, place)) if position < RESTART_AFTER && place > 0 => self.start(entry, place - 1, cx),
            Some((entry, place)) => self.start(entry, place, cx),
            None => {}
        }
    }
}

/// One step of the simulated playback. Returns whether to go on.
fn tick(state: &Rc<RefCell<State>>, cx: &mut App) -> bool {
    let (position, duration, window) = {
        let mut state = state.borrow_mut();
        if !state.playing {
            return false;
        }
        state.position += TICK.as_secs_f32();
        (state.position, state.duration(), state.window.clone())
    };
    if position >= duration {
        // The track is over: the next one, as "next" does.
        DemoPlayer { state: state.clone() }.next(cx);
        return false;
    }
    if let Some(window) = window {
        window.update(cx, |window, cx| window.set_position(position, cx)).ok();
    }
    true
}

/// Shows the playing track, its lyrics and waveform, or that nothing plays.
fn show_track(state: &Rc<RefCell<State>>, cx: &mut App) {
    let state = state.borrow();
    let Some(window) = state.window.clone() else { return };
    let playing = state.playing_track();
    let art = state.art.as_ref().filter(|(album, _)| playing.map(|(playing, _)| playing) == Some(*album));
    let now = playing.map(|(album, track)| {
        let record = &state.albums[album];
        let (title, duration) = &record.tracks[track];
        let art = art.map(|(_, art)| art.clone());
        NowPlaying {
            seek_mode: honeyamp_ui::waveform::SeekMode::Immediate,
            album: data::key(album),
            track,
            title: title.clone().into(),
            artist: record.artist.clone().into(),
            album_title: record.title.clone().into(),
            album_line: format!("{} · {}", record.title, record.year).into(),
            codec: "Opus".into(),
            detail: "48 kHz · 160 kbps".into(),
            duration: *duration,
            colors: record.colors,
            cover: art.as_ref().and_then(|art| art.cover.clone()),
            hero: art.as_ref().and_then(|art| art.hero.clone()),
            pending_palette: false,
            backdrop: art.and_then(|art| art.backdrop),
            // Every fifth made-up album lacks loudness tags, so that the mark shows.
            no_gain: album % 5 == 2,
            explicit: false,
            group: None,
            // The made-up library has no views to link to.
            artists: Vec::new(),
            album_parts: Vec::new(),
            tags: LinkTags {
                artist: record.artist.clone(),
                album_artist: record.artist.clone(),
                album: record.title.clone(),
                title: title.clone(),
                year: u16::try_from(record.year).ok(),
                genre: None,
            },
        }
    });
    let lyrics = now.as_ref().map(|now| data::lyrics(now.duration)).unwrap_or_default();
    let peaks = playing.map(|(album, track)| data::peaks((album * 131 + track) as u64));
    let muted = state.muted;
    let (position, is_playing, volume) = (state.position, state.playing, state.volume);
    drop(state);
    window
        .update(cx, |window, cx| {
            let new_track = now.is_some();
            window.set_now_playing(now, cx);
            if new_track {
                window.set_lyrics(lyrics, position, false, false, cx);
            }
            if let Some(peaks) = peaks {
                window.set_peaks(peaks, cx);
            }
            window.set_position(position, cx);
            window.set_playing(is_playing, cx);
            window.set_volume(volume, muted, cx);
        })
        .ok();
}

/// Shows the queue.
fn show_queue(state: &Rc<RefCell<State>>, cx: &mut App) {
    let state = state.borrow();
    let Some(window) = state.window.clone() else { return };
    let mut rank = 0;
    let albums: Vec<QueueAlbum> = state
        .queue
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let album = &state.albums[entry.album];
            QueueAlbum {
                playlist: false,
                collection: None,
                missing_cover: false,
                id: entry.id,
                title: album.title.clone().into(),
                artist: album.artist.clone().into(),
                detail: format!("{} · {}", album.year, format::duration(album.duration())).into(),
                colors: album.colors,
                cover: None,
                tracks: entry
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(row, track)| {
                        let (title, seconds) = &album.tracks[*track];
                        let upcoming = state.current.is_none_or(|current| (index, row) > current).then(|| {
                            let next = rank;
                            rank += 1;
                            next
                        });
                        QueueTrack {
                            explicit: false,
                            disc: 1,
                            artist: None,
                            upcoming,
                            id: (entry.id << 32) | *track as u64,
                            number: (track + 1).to_string().into(),
                            title: title.clone().into(),
                            duration: format::duration(*seconds).into(),
                        }
                    })
                    .collect(),
                whole: entry.tracks.len() == album.tracks.len(),
            }
        })
        .collect();
    let playing = state.current.and_then(|(entry, place)| Some((state.queue.get(entry)?.id, place)));
    let remaining = if state.queue.is_empty() {
        String::new()
    } else {
        honeyamp_i18n::format("app-time-left", &[("time", format::duration(state.time_left()).into())])
    };
    drop(state);
    window.update(cx, |window, cx| window.set_queue(albums, playing, remaining, cx)).ok();
}

impl Player for DemoPlayer {
    fn window_opened(&mut self, window: WeakEntity<MainWindow>, cx: &mut App) {
        let albums = self.state.borrow().tiles("");
        let ui = self.state.borrow().ui;
        window
            .update(cx, |window, cx| {
                window.set_albums(albums, cx);
                window.set_ui_settings(ui, cx);
            })
            .ok();
        self.state.borrow_mut().window = Some(window.clone());
        show_track(&self.state, cx);
        window.update(cx, MainWindow::finish_track_restore).ok();
        show_queue(&self.state, cx);
    }

    fn run(&mut self, command: PlayerCommand, cx: &mut App) -> Result<(), PlayerError> {
        match command.command() {
            Command::Language(language) => {
                if honeyamp_i18n::select(*language) {
                    let state = self.state.clone();
                    cx.defer(move |cx| {
                        crate::app::refresh_language(cx);
                        let window = state.borrow().window.clone();
                        if let Some(window) = window {
                            window.update(cx, |window, cx| window.refresh_language(cx)).ok();
                        }
                        show_queue(&state, cx);
                    });
                }
            }
            Command::UiScale(percent) => honeyamp_ui::set_ui_scale(*percent, cx),
            toggle @ (Command::ToggleFormatInfo | Command::ToggleWaveform | Command::ToggleSpectrum) => {
                let (ui, window) = {
                    let mut state = self.state.borrow_mut();
                    let visible = match toggle {
                        Command::ToggleFormatInfo => &mut state.ui.format_info,
                        Command::ToggleWaveform => &mut state.ui.waveform,
                        _ => &mut state.ui.spectrum,
                    };
                    *visible = !*visible;
                    (state.ui, state.window.clone())
                };
                if let Some(window) = window {
                    window.update(cx, |window, cx| window.set_ui_settings(ui, cx)).ok();
                }
            }
            Command::PlayPause | Command::Play | Command::Pause | Command::Stop => {
                let wanted = match command.command() {
                    Command::PlayPause => !self.state.borrow().playing,
                    Command::Play => true,
                    _ => false,
                };
                let has_track = self.state.borrow().current.is_some();
                if wanted && !has_track {
                    if self.state.borrow().queue.is_empty() {
                        let entry = self.state.borrow_mut().whole(0);
                        self.state.borrow_mut().queue.push(entry);
                    }
                    self.start(0, 0, cx);
                    return Ok(());
                }
                self.state.borrow_mut().playing = wanted && has_track;
                self.run_ticker(cx);
                show_track(&self.state, cx);
            }
            Command::Next => self.next(cx),
            Command::Previous => self.previous(cx),
            Command::Seek(change) => {
                let position = {
                    let mut state = self.state.borrow_mut();
                    let millis = change.apply((f64::from(state.position) * 1000.0) as i64);
                    state.position = (millis as f32 / 1000.0).clamp(0.0, state.duration());
                    state.position
                };
                if let Some(window) = self.state.borrow().window.clone() {
                    window.update(cx, |window, cx| window.set_position(position, cx)).ok();
                }
            }
            Command::ToggleMute => {
                let mut state = self.state.borrow_mut();
                state.muted = !state.muted;
                let (volume, muted, window) = (state.volume, state.muted, state.window.clone());
                drop(state);
                if let Some(window) = window {
                    window.update(cx, |window, cx| window.set_volume(volume, muted, cx)).ok();
                }
            }
            Command::Volume(change) => {
                let volume = {
                    let mut state = self.state.borrow_mut();
                    let percent = change.apply((f64::from(state.volume) * 100.0).round() as i64).clamp(0, 100);
                    state.muted = false;
                    state.volume = percent as f32 / 100.0;
                    state.volume
                };
                if let Some(window) = self.state.borrow().window.clone() {
                    window.update(cx, |window, cx| window.set_volume(volume, false, cx)).ok();
                }
            }
            Command::QueueRandomAlbum => {
                let album = {
                    let state = self.state.borrow();
                    (state.position * 1000.0) as usize % state.albums.len()
                };
                let entry = self.state.borrow_mut().whole(album);
                self.state.borrow_mut().queue.push(entry);
                show_queue(&self.state, cx);
            }
            Command::QueueClear => {
                {
                    let mut state = self.state.borrow_mut();
                    match state.current {
                        Some((entry, place)) => {
                            let kept = state.queue.swap_remove(entry);
                            state.queue = vec![kept];
                            state.current = Some((0, place));
                        }
                        None => state.queue.clear(),
                    }
                }
                show_queue(&self.state, cx);
            }
            // The demo has one order for every view: only the tab changes.
            Command::View(_) | Command::NextView | Command::PreviousView => {
                let views = &crate::app::state(cx).config.views;
                let count = views.len().max(1);
                let view = {
                    let mut state = self.state.borrow_mut();
                    state.view = match command.command() {
                        Command::View(name) => honeyamp_core::config::resolve_view(views, name).unwrap_or(state.view),
                        Command::NextView => (state.view + 1) % count,
                        _ => (state.view + count - 1) % count,
                    };
                    views.get(state.view).map(|view| view.name.clone()).unwrap_or_default()
                };
                if let Some(window) = self.state.borrow().window.clone() {
                    window.update(cx, |window, cx| window.show_view(&view, cx)).ok();
                }
            }
            // Shuffle and lyric offsets change nothing that the demo shows.
            _ => {}
        }
        Ok(())
    }

    fn play(&mut self, pick: Pick, cx: &mut App) -> Result<(), PlayerError> {
        let (album, track) = match pick {
            Pick::Album { album } => (data::index(album), 0),
            // The demo shows no groups.
            Pick::Group { .. } => (None, 0),
            Pick::AlbumTrack { album, track } => (data::index(album), track),
            Pick::SearchResult { id } => match self.state.borrow().decode(id) {
                Some((album, track)) => (Some(album), track.unwrap_or(0)),
                None => (None, 0),
            },
            Pick::QueueAlbum { entry } | Pick::QueueTrack { entry, .. } => {
                let track = if let Pick::QueueTrack { track, .. } = pick { track } else { 0 };
                let place = self.state.borrow().queue.iter().position(|queued| queued.id == entry);
                if let Some(place) = place {
                    self.start(place, track, cx);
                }
                return Ok(());
            }
        };
        if let Some(album) = album {
            let entry = self.state.borrow_mut().whole(album);
            let track = track.min(entry.tracks.len().saturating_sub(1));
            self.state.borrow_mut().queue = vec![entry];
            self.start(0, track, cx);
        }
        Ok(())
    }

    fn describe(&mut self, pick: Pick, separator: &str, _: &mut App) -> Option<String> {
        let state = self.state.borrow();
        let queued = |entry| state.queue.iter().find(|queued| queued.id == entry);
        let (album, track) = match pick {
            Pick::Album { album } => (data::index(album)?, None),
            Pick::AlbumTrack { album, track } => (data::index(album)?, Some(track)),
            Pick::SearchResult { id } => state.decode(id)?,
            Pick::QueueAlbum { entry } => (queued(entry)?.album, None),
            Pick::QueueTrack { entry, track } => {
                let queued = queued(entry)?;
                (queued.album, Some(*queued.tracks.get(track)?))
            }
            Pick::Group { .. } => return None,
        };
        let album = state.albums.get(album)?;
        let title = match track {
            Some(track) => &album.tracks.get(track)?.0,
            None => &album.title,
        };
        Some(named(title, &album.artist, separator))
    }

    fn enqueue(&mut self, pick: Pick, placement: Placement, cx: &mut App) -> Result<(), PlayerError> {
        let entry = {
            let mut state = self.state.borrow_mut();
            match pick {
                Pick::Album { album } => data::index(album).map(|album| state.whole(album)),
                Pick::AlbumTrack { album, track } => data::index(album).map(|album| state.entry(album, vec![track])),
                Pick::SearchResult { id } => match state.decode(id) {
                    Some((album, Some(track))) => Some(state.entry(album, vec![track])),
                    Some((album, None)) => Some(state.whole(album)),
                    None => None,
                },
                Pick::Group { .. } | Pick::QueueAlbum { .. } | Pick::QueueTrack { .. } => None,
            }
        };
        let Some(entry) = entry else { return Ok(()) };
        {
            let mut state = self.state.borrow_mut();
            let at = match (placement, state.current) {
                (Placement::Next, Some((current, _))) => current + 1,
                _ => state.queue.len(),
            };
            state.queue.insert(at, entry);
        }
        show_queue(&self.state, cx);
        Ok(())
    }

    fn selection(&mut self, picks: Vec<Pick>, placement: Option<Placement>, cx: &mut App) -> Result<(), PlayerError> {
        Pick::validate_selection(&picks)?;
        let state = self.state.clone();
        let entries = state
            .borrow_mut()
            .selection_entries(&picks)
            .ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-selection") })?;
        // Starting playback and publishing the queue both update the calling window.
        cx.defer(move |cx| {
            if let Some(placement) = placement {
                state.borrow_mut().insert_selection(entries, placement);
                show_queue(&state, cx);
            } else {
                state.borrow_mut().queue = entries;
                DemoPlayer { state }.start(0, 0, cx);
            }
        });
        Ok(())
    }

    fn remove(&mut self, pick: Pick, cx: &mut App) -> Result<(), PlayerError> {
        if let Pick::QueueAlbum { entry } = pick {
            let mut state = self.state.borrow_mut();
            if let Some(place) = state.queue.iter().position(|queued| queued.id == entry) {
                state.queue.remove(place);
                state.current = match state.current {
                    Some((current, _)) if current == place => None,
                    Some((current, at)) if current > place => Some((current - 1, at)),
                    other => other,
                };
            }
            drop(state);
            show_queue(&self.state, cx);
            return Ok(());
        }
        let Pick::QueueTrack { entry, track } = pick else { return Ok(()) };
        {
            let mut state = self.state.borrow_mut();
            let Some(place) = state.queue.iter().position(|queued| queued.id == entry) else { return Ok(()) };
            if track >= state.queue[place].tracks.len() {
                return Ok(());
            }
            state.queue[place].tracks.remove(track);
            let emptied = state.queue[place].tracks.is_empty();
            if emptied {
                state.queue.remove(place);
            }
            // The playing track keeps playing; the marks after it move up.
            state.current = match state.current {
                Some((current, _)) if current == place && emptied => None,
                Some((current, at)) if current == place && track < at => Some((current, at - 1)),
                Some((current, at)) if current > place && emptied => Some((current - 1, at)),
                other => other,
            };
        }
        show_queue(&self.state, cx);
        Ok(())
    }

    fn remove_entries(&mut self, entries: Vec<u64>, cx: &mut App) -> Result<(), PlayerError> {
        let state = self.state.clone();
        cx.defer(move |cx| {
            let removed: std::collections::HashSet<_> = entries.into_iter().collect();
            let mut s = state.borrow_mut();
            let current = s.current.and_then(|(block, row)| {
                let entry = s.queue.get(block)?;
                Some((entry.id, *entry.tracks.get(row)?))
            });
            for entry in &mut s.queue {
                entry.tracks.retain(|&track| !removed.contains(&((entry.id << 32) | track as u64)));
            }
            s.queue.retain(|entry| !entry.tracks.is_empty());
            s.current = current.and_then(|(id, track)| {
                let block = s.queue.iter().position(|entry| entry.id == id)?;
                Some((block, s.queue[block].tracks.iter().position(|&i| i == track)?))
            });
            drop(s);
            show_queue(&state, cx);
        });
        Ok(())
    }

    fn queue_menu_entries(&self, block: u64) -> Option<Vec<u64>> {
        let state = self.state.borrow();
        let entry = state.queue.iter().find(|entry| entry.id == block)?;
        Some(entry.tracks.iter().map(|&track| track as u64).collect())
    }

    fn album_details(&mut self, album: AlbumKey, _: &mut App) -> Option<AlbumDetails> {
        let state = self.state.borrow();
        let index = data::index(album)?;
        let record = state.albums.get(index)?;
        let playing = state.playing_track().filter(|(playing, _)| *playing == index).map(|(_, track)| track);
        Some(AlbumDetails {
            layout: Default::default(),
            meta: vec![
                MetaPart::text(record.artist.clone()),
                MetaPart::text(record.year.to_string()),
                MetaPart::text(honeyamp_i18n::format("ui-tracks", &[("count", record.tracks.len().into())])),
                MetaPart::text(format::duration(record.duration())),
            ],
            tracks: record
                .tracks
                .iter()
                .enumerate()
                .map(|(number, (title, seconds))| AlbumTrack {
                    explicit: false,
                    id: number as u128,
                    disc: 1,
                    number: (number + 1).to_string().into(),
                    title: title.clone().into(),
                    duration: format::duration(*seconds).into(),
                    mark: TrackMark::None,
                })
                .collect(),
            playing,
            reasons: Vec::new(),
            notes: Vec::new(),
        })
    }

    fn search(&mut self, query: &str, _: u32, _: &mut App) -> SearchResults {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return SearchResults::default();
        }
        let state = self.state.borrow();
        // One marked range per text: where the query starts in it.
        let found = |text: &str| {
            text.to_lowercase().find(&needle).map(|at| std::iter::once(at..at + needle.len()).collect::<Vec<_>>())
        };
        let row =
            |id: u64, album: &Album, title: &str, matches, subtitle: String, meta: String, action: &str| SearchRow {
                explicit: false,
                missing_cover: false,
                id,
                covers: Vec::new(),
                artist_picture: None,
                colors: album.colors,
                round: false,
                title: title.to_string().into(),
                matches,
                subtitle: subtitle.into(),
                stacked: false,
                meta: SearchMeta::Text(meta.into()),
                action: action.to_string().into(),
            };
        let (mut albums, mut tracks) = (Vec::new(), Vec::new());
        for (index, album) in state.albums.iter().enumerate() {
            if let Some(matches) = found(&album.title) {
                let meta = honeyamp_i18n::format("ui-tracks", &[("count", album.tracks.len().into())]);
                let subtitle = format!("{} · {}", album.artist, album.year);
                albums.push(row(
                    (index as u64) << 16,
                    album,
                    &album.title,
                    matches,
                    subtitle,
                    meta,
                    honeyamp_i18n::tr("app-play-album"),
                ));
            }
            for (track, (title, seconds)) in album.tracks.iter().enumerate() {
                if let Some(matches) = found(title) {
                    let id = ((index as u64) << 16) | (track as u64 + 1);
                    let subtitle = format!("{} · {}", album.artist, album.title);
                    tracks.push(row(
                        id,
                        album,
                        title,
                        matches,
                        subtitle,
                        format::duration(*seconds),
                        honeyamp_i18n::tr("app-play-track"),
                    ));
                }
            }
        }
        let total = albums.len() + tracks.len();
        let section = |title: &str, mut rows: Vec<SearchRow>| {
            let found = rows.len();
            rows.truncate(4);
            let count = if found > rows.len() {
                honeyamp_i18n::format("app-out-of", &[("shown", rows.len().into()), ("total", found.into())])
            } else {
                found.to_string()
            };
            SearchSection { title: title.to_string().into(), count: count.into(), rows }
        };
        SearchResults {
            sections: vec![section("Albums", albums), section("Tracks", tracks)],
            summary: SharedString::from(format!("{total} matches")),
            pending: false,
        }
    }

    fn filter(&mut self, text: &str, cx: &mut App) {
        let state = self.state.clone();
        let text = text.to_string();
        // The window is being updated while it asks; it hears back right after.
        cx.defer(move |cx| {
            let state = state.borrow();
            let Some(window) = state.window.clone() else { return };
            let tiles = state.tiles(&text);
            let count = (!text.trim().is_empty()).then_some(tiles.len());
            let filtered = Filtered {
                view: String::new(),
                generation: 0,
                text,
                tiles,
                groups: false,
                letters: Vec::new(),
                count,
                correction: None,
            };
            window.update(cx, |window, cx| window.set_filtered(filtered, cx)).ok();
        });
    }
}

/// Paints the covers of the grid in the background.
#[derive(Default)]
struct DemoCovers {
    /// The covers being painted: asked for again meanwhile, they are not painted twice.
    painting: Rc<RefCell<std::collections::HashSet<AlbumKey>>>,
}

impl CoverProvider for DemoCovers {
    fn request(&mut self, albums: Vec<AlbumKey>, sink: CoverSink, cx: &mut App) {
        let wanted: Vec<(AlbumKey, usize)> = albums
            .into_iter()
            .filter(|key| self.painting.borrow_mut().insert(*key))
            .filter_map(|key| Some((key, data::index(key)?)))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let painting = self.painting.clone();
        let job = cx.background_spawn(async move {
            wanted
                .into_iter()
                .filter_map(|(key, index)| {
                    let rgba = data::paint(data::colors(index), index as u64, COVER_SIDE);
                    Some((key, images::render_image(COVER_SIDE, COVER_SIDE, rgba)?))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |cx| {
            let covers = job.await;
            cx.update(|cx| {
                for (album, image) in covers {
                    painting.borrow_mut().remove(&album);
                    sink.deliver(album, Cover { image, colors: None }, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_plays_next_before_the_rest_of_the_current_album() {
        let mut state = State::new();
        let playing = state.whole(0);
        let rest = playing.tracks[2..].to_vec();
        state.queue.push(playing);
        state.current = Some((0, 1));
        let picks = [1, 2].map(|track| Pick::AlbumTrack { album: data::key(1), track });
        Pick::validate_selection(&picks).expect("one album");
        let entries = state.selection_entries(&picks).expect("available tracks");
        state.insert_selection(entries, Placement::Next);
        assert_eq!(state.playing_track(), Some((0, 1)));
        assert_eq!(state.queue[0].tracks, [0, 1]);
        assert_eq!(state.queue[1].album, 1);
        assert_eq!(state.queue[1].tracks, [1, 2]);
        assert_eq!(state.queue[2].tracks, rest);
        let albums = [3, 2].map(|index| Pick::Album { album: data::key(index) });
        let entries = state.selection_entries(&albums).expect("available albums");
        state.insert_selection(entries, Placement::End);
        assert_eq!(state.queue.iter().map(|entry| entry.album).collect::<Vec<_>>(), [0, 1, 0, 3, 2]);
        let mixed = [picks[0], albums[0], Pick::AlbumTrack { album: data::key(2), track: 0 }];
        Pick::validate_selection(&mixed).unwrap();
        let entries = state.selection_entries(&mixed).unwrap();
        assert_eq!(entries.iter().map(|entry| entry.album).collect::<Vec<_>>(), [1, 3, 2]);
        assert_eq!(entries[0].tracks, [1]);
        assert_eq!(entries[2].tracks, [0]);
        assert!(Pick::validate_selection(&[]).is_err());
    }
}
