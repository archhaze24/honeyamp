//! A resident service reports a device's state. It may start playback only
//! after the core confirms that the built-in player is silent.
use crate::{platform::media, player};
use gpui::{App, Global};
use honeyamp_core::{
    command::Command,
    player::{Playback, PlayerState, Request},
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

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Snapshot {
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
}

impl Snapshot {
    fn parse(value: Value) -> Result<Self, String> {
        let state: Self = serde_json::from_value(value).map_err(|_| "Invalid external playback state.")?;
        if state.title.trim().is_empty()
            || [&state.title, &state.artist, &state.album]
                .into_iter()
                .chain(&state.id)
                .any(|s| s.len() > 1024 || s.contains(char::is_control))
            || state.duration_ms.is_some_and(|d| d == 0 || state.position_ms > d)
            || state.duration_ms.unwrap_or(state.position_ms) > 604_800_000
        {
            return Err("Invalid external track or position.".into());
        }
        Ok(state)
    }

    fn command(&self, command: &Command) -> Option<Value> {
        let name = match command {
            Command::Play => "play",
            Command::Pause => "pause",
            Command::PlayPause if self.playing => "pause",
            Command::PlayPause => "play",
            Command::Stop => "stop",
            Command::Next => "next",
            Command::Previous => "previous",
            Command::Seek(change) => {
                let position = change.apply(self.position_ms as i64).clamp(0, self.duration_ms? as i64);
                return Some(json!({"command":"seek","position_ms":position}));
            }
            _ => return None,
        };
        Some(json!({"command":name}))
    }
}

pub(super) struct Worker {
    reports: async_channel::Sender<Snapshot>,
    grant: Receiver<bool>,
    commands: Arc<Mutex<Controls>>,
    acquired: bool,
    stopping: bool,
}

#[derive(Default)]
struct Controls {
    action: Arc<ActionStop>,
    pending: VecDeque<Value>,
    stopping: bool,
}

impl Controls {
    fn stop(&mut self) -> bool {
        if self.stopping {
            return false;
        }
        self.pending.clear();
        self.pending.push_back(json!({"command":"stop"}));
        self.stopping = true;
        self.action.request_tick();
        true
    }

    fn enqueue(&mut self, control: Value, count: u32) -> Result<(), String> {
        if control["command"] == "stop" {
            self.stop();
            return Ok(());
        }
        if self.stopping || count as usize > 16 - self.pending.len() {
            return Err("External player is busy.".into());
        }
        self.pending.extend(std::iter::repeat_n(control, count as usize));
        Ok(())
    }
}

impl Worker {
    pub(super) fn context(&mut self, context: &mut Value) {
        if let Some(command) = self.commands.lock().expect("external controls").pending.pop_front() {
            self.stopping = command["command"] == "stop";
            context["external_control"] = command;
        }
    }

    pub(super) fn report(&mut self, reply: &Value, allowed: bool) -> Result<(), String> {
        let continuing = reply.get("next_ms").is_some();
        if self.stopping && continuing {
            return Err("External player did not stop.".into());
        }
        let Some(value) = reply.get("external") else {
            if self.acquired && continuing {
                return Err("External playback state missing.".into());
            }
            return Ok(());
        };
        if !allowed || !reply["next_ms"].is_u64() {
            return Err("External playback requires a manual service with playback_control.".into());
        }
        // A slow frame must not disconnect the device. Every tick supplies
        // another complete report, so an intermediate one can be skipped.
        let report = self.reports.try_send(Snapshot::parse(value.clone())?);
        if !self.acquired {
            report.map_err(|_| "External playback unavailable.")?;
            // Wait on the worker only. Never let a slow core stall the UI.
            let granted =
                self.grant.recv_timeout(Duration::from_secs(5)).map_err(|_| "Could not acquire external playback.")?;
            if !granted {
                return Err("External playback already in use.".into());
            }
            self.acquired = true;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Slot(Option<Session>);

impl Global for Slot {}

struct Session {
    chip: u64,
    grant: SyncSender<bool>,
    commands: Arc<Mutex<Controls>>,
    acquired: bool,
    state: Snapshot,
    refreshed: Instant,
}

impl Session {
    fn confirm(&mut self, local: &PlayerState) -> bool {
        if self.acquired || local.external_session != Some(self.chip) || local.playback == Playback::Playing {
            return false;
        }
        let mut controls = self.commands.lock().expect("external controls");
        if self.grant.try_send(true).is_err() {
            return false;
        }
        controls.pending.push_back(json!({"command":"acquired"}));
        self.acquired = true;
        true
    }
}

pub(crate) fn snapshot(cx: &App) -> Option<&Snapshot> {
    let session = cx.try_global::<Slot>()?.0.as_ref()?;
    session.acquired.then_some(&session.state)
}

pub(super) fn start(chip: u64, stopped: Arc<ActionStop>, cx: &mut App) -> Worker {
    let (reports, rx) = async_channel::bounded::<Snapshot>(2);
    let (tx, grant) = mpsc::sync_channel(1);
    let commands = Arc::new(Mutex::new(Controls { action: stopped.clone(), ..Controls::default() }));
    let worker = Worker { reports, grant, commands: commands.clone(), acquired: false, stopping: false };
    cx.spawn(async move |cx| {
        while let Ok(state) = rx.recv().await {
            if stopped.cancelled() || rx.is_closed() {
                break;
            }
            cx.update(|cx| {
                let slot = cx.default_global::<Slot>();
                let Some(session) = slot.0.as_mut() else {
                    slot.0 = Some(Session {
                        chip,
                        grant: tx.clone(),
                        commands: commands.clone(),
                        acquired: false,
                        state,
                        refreshed: Instant::now(),
                    });
                    crate::api::interrupt_playlists(false, cx);
                    player::with(cx, |p, _| p.source_request(Request::ExternalSession(Some(chip))));
                    return;
                };
                if session.chip != chip {
                    let _ = tx.try_send(false);
                    return;
                }
                if state != session.state
                    && (session.refreshed.elapsed() >= Duration::from_millis(200)
                        || state.playing != session.state.playing
                        || state.title != session.state.title
                        || state.id != session.state.id)
                {
                    session.state = state;
                    session.refreshed = Instant::now();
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
        media::external(cx);
        cx.refresh_windows();
    }
}

pub(crate) fn control(command: &Command, steps: u32, cx: &App) -> Result<bool, String> {
    let Some(session) = cx.try_global::<Slot>().and_then(|slot| slot.0.as_ref()) else { return Ok(false) };
    let Some(control) = session.state.command(command) else {
        if matches!(command, Command::Seek(_) | Command::NextAlbum | Command::PreviousAlbum | Command::ResumeLibrary) {
            return Err(honeyamp_i18n::tr("external-stop-first").into());
        }
        return Ok(false);
    };
    if !session.acquired {
        return Err("External playback is not ready.".into());
    }
    let count = if matches!(command, Command::Next | Command::Previous) { steps } else { 1 };
    session.commands.lock().expect("external controls").enqueue(control, count)?;
    Ok(true)
}

pub(super) fn shutdown(cx: &App) -> Option<u64> {
    let session = cx.try_global::<Slot>()?.0.as_ref().filter(|s| s.acquired)?;
    session.commands.lock().expect("external controls").stop();
    Some(session.chip)
}

pub(super) fn stop(chip: u64, cx: &App) -> bool {
    cx.try_global::<Slot>().and_then(|slot| slot.0.as_ref()).is_some_and(|session| {
        session.chip == chip && session.acquired && session.commands.lock().expect("external controls").stop()
    })
}

pub(super) fn finish(chip: u64, cx: &mut App) {
    let slot = cx.default_global::<Slot>();
    if slot.0.as_ref().is_some_and(|s| s.chip == chip) {
        slot.0 = None;
        player::with(cx, |p, _| p.source_request(Request::ExternalSession(None)));
        media::external(cx);
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::command::Change;

    fn track() -> Value {
        json!({"title":"Drone","playing":false,"position_ms":2500,"duration_ms":10000})
    }

    #[test]
    fn invalid_reports_never_publish() {
        for invalid in [
            json!({"title":"Track"}),
            json!({"title":" ","playing":false}),
            json!({"title":"x\n","playing":true}),
            json!({"title":"x","playing":true,"duration_ms":1,"position_ms":2}),
            json!({"title":"x","playing":true,"duration_ms":u64::MAX}),
            json!({"title":"x","playing":true,"url":"file:///tmp/cover"}),
        ] {
            assert!(Snapshot::parse(invalid).is_err());
        }
    }

    #[test]
    fn controls_use_the_last_reported_position_and_playback() {
        let mut state = Snapshot::parse(track()).unwrap();
        assert_eq!(state.command(&Command::PlayPause).unwrap()["command"], "play");
        assert!(!state.playing);
        state.playing = true;
        assert_eq!(state.command(&Command::PlayPause).unwrap()["command"], "pause");
        for (change, expected) in [(Change::By(500), 3000), (Change::By(i64::MAX), 10000), (Change::To(-1), 0)] {
            assert_eq!(state.command(&Command::Seek(change)), Some(json!({"command":"seek","position_ms":expected})));
        }
        state.duration_ms = None;
        assert!(state.command(&Command::Seek(Change::By(-1))).is_none());
    }

    #[test]
    fn stop_command_interrupts_the_tick_delay_without_cancelling_the_action() {
        let mut queue = Controls::default();
        queue.enqueue(json!({"command":"stop"}), 1).unwrap();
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
        let mut worker = Worker { reports, grant, commands: commands.clone(), acquired: false, stopping: false };
        let reply = json!({"next_ms":100,"external":track()});
        assert!(worker.report(&reply, false).is_err());
        assert!(worker.report(&json!({"next_ms":"invalid","external":track()}), true).is_err());
        assert!(rx.try_recv().is_err());
        let mut session = Session {
            chip: 2,
            grant: tx,
            commands,
            acquired: false,
            state: Snapshot::parse(track()).unwrap(),
            refreshed: Instant::now(),
        };
        let mut local = PlayerState { external_session: Some(1), ..Default::default() };
        assert!(!session.confirm(&local));
        local.external_session = Some(2);
        local.playback = Playback::Playing;
        assert!(!session.confirm(&local));
        local.playback = Playback::Paused;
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
        {
            let mut queue = session.commands.lock().unwrap();
            queue.enqueue(json!({"command":"next"}), 16).unwrap();
            assert!(queue.enqueue(json!({"command":"previous"}), 1).is_err());
            assert!(queue.stop());
            assert!(!queue.stop());
        }
        worker.context(&mut context);
        assert_eq!(context["external_control"]["command"], "stop");
        assert!(worker.report(&reply, true).is_err());
        worker.report(&json!({}), true).unwrap();
    }
}
