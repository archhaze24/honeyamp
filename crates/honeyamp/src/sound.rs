//! One sound chain for all local audio, independent of the lifetime of the editor.

mod adjust;
mod catalogue;
mod dialogs;
mod edit;
mod files;
mod keys;
mod overlay;
mod pages;
pub(crate) mod palette;
mod placement;
mod plot;
mod presets;
mod scroll;
mod session;
mod view;
mod wash;

use gpui::{AnyWindowHandle, App, Global, Task, WindowHandle, WindowId};
use honeyamp_core::{
    audio::output::OutputInfo,
    command::sound::{SoundCommand, SoundPage},
    paths,
    player::{PlayerState, Request},
    sound::{SoundLibrary, built_in_presets},
};
use honeyamp_i18n::tr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::{
    app,
    dispatch::{DispatchError, Outcome},
    player,
};
use session::Session;
use view::SoundWindow;

pub(crate) use catalogue::{dismiss_suggestion, has_suggestion, suggestion};

pub(crate) struct Sound {
    session: Session,
    signal: Signal,
    catalogue: catalogue::Catalogue,
    window: Option<WindowHandle<view::SoundRoot>>,
    window_size: Option<gpui::Size<gpui::Pixels>>,
    opening: bool,
    pending: Option<view::Show>,
    storage: Storage,
    initial: bool,
}

impl Global for Sound {}

#[derive(Default, PartialEq)]
struct Signal {
    device: Option<OutputInfo>,
    format: Option<String>,
    duration: Duration,
    delay: Duration,
    external: bool,
}

impl Signal {
    fn name(&self) -> &str {
        self.device.as_ref().map_or_else(|| tr("sound-unknown"), |device| device.name.as_str())
    }
}

struct Storage {
    path: Option<PathBuf>,
    error: Option<String>,
    revision: u64,
    saved: Arc<Mutex<u64>>,
    timer: Option<Task<()>>,
}

impl Storage {
    fn write(&self, library: Arc<SoundLibrary>) -> impl FnOnce() -> Result<(), String> + Send + use<> {
        let path = self.path.clone();
        let revision = self.revision;
        let saved = self.saved.clone();
        move || {
            let Some(path) = path else { return Ok(()) };
            let mut last = saved.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *last < revision {
                library.save(&path)?;
                *last = revision;
            }
            Ok(())
        }
    }
}

fn library_path() -> Option<PathBuf> {
    paths::data_dir().map(|dir| dir.join("sound.json"))
}

pub(crate) fn install(cx: &mut App) {
    let path = library_path();
    let loaded = path.as_deref().map(SoundLibrary::load).transpose();
    let (library, path, error) = match loaded {
        Ok(library) => (library.unwrap_or_default(), path, None),
        // A broken profile must survive for recovery. Allow listening and exporting edits.
        Err(error) => (SoundLibrary::default(), None, Some(error)),
    };
    cx.set_global(Sound {
        session: Session::new(library),
        signal: Signal::default(),
        catalogue: catalogue::Catalogue::default(),
        window: None,
        window_size: None,
        opening: false,
        pending: None,
        storage: Storage { path, error, revision: 0, saved: Arc::default(), timer: None },
        initial: true,
    });
    app::before_quit(cx, |cx| {
        let sound = cx.global::<Sound>();
        if sound.storage.revision != 0
            && let Err(error) = sound.storage.write(sound.session.library.clone())()
        {
            crate::log::warn(format!("Could not save sound settings: {error}"));
        }
    })
    .detach();
    send(cx);
}

fn save(cx: &mut App) {
    let storage = &mut cx.global_mut::<Sound>().storage;
    if storage.path.is_none() {
        return;
    }
    storage.revision += 1;
    let revision = storage.revision;
    let timer = cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(450)).await;
        let write = cx.update(|cx| {
            let sound = cx.global::<Sound>();
            sound.storage.write(sound.session.library.clone())
        });
        let result = cx.background_executor().spawn(async move { write() }).await;
        cx.update(|cx| {
            if cx.global::<Sound>().storage.revision == revision {
                cx.global_mut::<Sound>().storage.error = result.err();
            }
        });
    });
    cx.global_mut::<Sound>().storage.timer = Some(timer);
}

fn send(cx: &mut App) {
    let session = &cx.global::<Sound>().session;
    let request = Request::Sound { profiles: session.profiles(), speed: session.audible().settings.speed };
    player::with(cx, |player, _| player.source_request(request));
}

/// Only changes to the signal path wake the editor. Playback positions arrive much more often.
pub(crate) fn sync(state: &PlayerState, cx: &mut App) {
    let Some(sound) = cx.try_global::<Sound>() else { return };
    let track = state.now_playing.as_ref();
    let duration = track.and_then(|t| t.duration).unwrap_or_default();
    let format = track.map(|t| t.format.as_str());
    let remote = external(cx);
    let output_changed = sound.initial || sound.signal.device != state.device;
    if !output_changed
        && sound.signal.format.as_deref() == format
        && sound.signal.duration == duration
        && sound.signal.delay == state.output.delay
        && sound.signal.external == remote
    {
        return;
    }
    let sound = cx.global_mut::<Sound>();
    let restore = (output_changed || remote && !sound.signal.external) && sound.session.clear_temporary();
    if remote && !sound.signal.external {
        sound.session.end_drag();
    }
    sound.signal = Signal {
        device: state.device.clone(),
        format: format.map(str::to_owned),
        duration,
        delay: state.output.delay,
        external: remote,
    };
    sound.initial = false;
    if output_changed {
        let device = state.device.as_ref();
        let id = device.and_then(|d| d.device_id.clone()).filter(|id| !id.trim().is_empty());
        sound.session.connect(id, device.map_or(0, |d| d.sample_rate));
        // The engine selected this output's EQ before it started playing.
        cx.defer(catalogue::output_changed);
    }
    if restore {
        send(cx);
    }
}

pub(crate) fn external(cx: &App) -> bool {
    crate::api::external::snapshot(cx).is_some()
}

pub(crate) fn band_count(cx: &App) -> Option<usize> {
    cx.try_global::<Sound>().map(|sound| sound.session.now.settings.eq().bands.len())
}

pub(crate) fn profiles(cx: &App) -> Vec<String> {
    let mut names: Vec<_> = built_in_presets().into_iter().map(|p| p.name).collect();
    if let Some(sound) = cx.try_global::<Sound>() {
        names.extend(sound.session.library.presets.iter().map(|p| p.name.clone()));
    }
    names
}

pub(crate) fn selected(cx: &App) -> Option<String> {
    cx.try_global::<Sound>().and_then(|s| s.session.current())
}

pub(crate) fn current(cx: &App) -> String {
    selected(cx).unwrap_or_else(|| tr("sound-custom").into())
}

pub(crate) fn select(name: &str, cx: &mut App) -> Result<(), String> {
    dispatch(SoundCommand::Preset(name.into()), cx).map(|_| ()).map_err(|e| e.to_string())
}

pub(crate) fn open(cx: &mut App) {
    view::show(view::Show::Page(SoundPage::Equalizer), cx);
}

pub(crate) fn handle(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<Sound>()?.window.map(Into::into)
}

pub(crate) fn close(cx: &mut App) -> bool {
    cx.try_global::<Sound>().and_then(|sound| sound.window).is_some_and(|handle| {
        handle.update(cx, |root, window, cx| root.0.update(cx, |view, cx| view.close(window, cx))).is_ok()
    })
}

pub(crate) fn closed(id: WindowId, cx: &mut App) {
    if handle(cx).is_some_and(|handle| handle.window_id() == id) {
        let sound = cx.global_mut::<Sound>();
        sound.session.end_drag();
        sound.window = None;
        if sound.session.clear_temporary() {
            send(cx);
        }
        if let Some(main) = app::main_window(cx) {
            let _ = main.update(cx, |_, window, _| window.activate_window());
        } else {
            crate::platform::leave_dock_after_close(cx, |cx| !app::main_window_open(cx) && handle(cx).is_none());
        }
    }
}

fn edit_session(
    cx: &mut App,
    edit: impl FnOnce(&mut Session) -> Result<bool, &'static str>,
) -> Result<(), &'static str> {
    if external(cx) {
        return Err(tr("sound-external"));
    }
    let sound = cx.global_mut::<Sound>();
    let before = &sound.session.now.settings;
    let (dsp, speed) = (before.dsp(), before.speed);
    let assigned = sound.session.assigned();
    let auto_preamp = before.eq().auto_preamp;
    // An external command takes over from an unfinished keyboard edit.
    let restore = sound.session.take_preview().is_some();
    let result = edit(&mut sound.session);
    if matches!(result, Ok(true)) {
        let after = &sound.session.now.settings;
        let changed = speed != after.speed
            || dsp != after.dsp()
            || assigned != sound.session.assigned()
            || auto_preamp != after.eq().auto_preamp;
        if sound.session.assigned() {
            sound.catalogue.dismiss();
        }
        if changed || restore {
            send(cx);
        }
        save(cx);
    } else if restore {
        send(cx);
    }
    result.map(|_| ())
}

fn window_request(command: &SoundCommand) -> Option<view::Show> {
    use SoundCommand::*;
    match command {
        Open(page) => Some(view::Show::Page(*page)),
        AutoEq => Some(view::Show::AutoEq),
        Preset(name) if name.is_empty() => Some(view::Show::Browse),
        Save(scope, name) if name.is_empty() => Some(view::Show::Name(*scope)),
        Import => Some(view::Show::Import),
        Export(scope) => Some(view::Show::Export(*scope)),
        _ => None,
    }
}

pub(crate) fn edits_in_place(command: &SoundCommand) -> bool {
    window_request(command).is_none()
}

pub(crate) fn dispatch(command: SoundCommand, cx: &mut App) -> Outcome {
    if let Some(request) = window_request(&command) {
        view::show(request, cx);
        return Ok(None);
    }
    edit_session(cx, |s| s.command(&command)).map_err(DispatchError::NotHere)?;
    if matches!(command, SoundCommand::Save(..))
        && let Some(name) = &cx.global::<Sound>().session.now.settings.preset_name
    {
        return Ok(Some(honeyamp_i18n::format("sound-preset-saved", &[("name", name.as_str().into())])));
    }
    Ok(None)
}
