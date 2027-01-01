//! Stable release checks for the title bar and About. Only a user action can open a URL.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{App, AppContext, Global, Task};
use honeyamp_core::net::releases::{Error, History, Release};
use honeyamp_i18n::tr;

use crate::{app, build_info::CRATE_VERSION, main_window::setup};

pub(crate) struct State {
    path: PathBuf,
    history: Option<History>,
    request: Option<Request>,
    timer: Option<Task<()>>,
    release: Option<Release>,
    feedback: Option<&'static str>,
}

impl Global for State {}

struct Request {
    manual: bool,
    cancelled: Arc<AtomicBool>,
    report: bool,
}

impl Request {
    fn cancel(&mut self, network_allowed: bool) {
        // A manual check may continue in Data Saver. Revoking network
        // access also withdraws any manual request waiting for this worker.
        self.report &= network_allowed;
        self.cancelled.store(true, Ordering::Release);
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn checking(&self) -> bool {
        !self.cancelled() || self.report
    }

    fn needs_manual_check(&self, online: bool, cached: bool) -> bool {
        self.report && online && (self.cancelled() || (!self.manual && cached))
    }
}

pub(crate) fn initialize(cache: &std::path::Path, cx: &mut App) {
    cx.set_global(State {
        path: cache.join("release-check.json"),
        history: None,
        request: None,
        timer: None,
        release: None,
        feedback: None,
    });
}

pub(crate) fn available(cx: &App) -> Option<String> {
    cx.try_global::<State>()?.release.map(|release| release.version())
}

pub(crate) fn feedback(cx: &App) -> Option<&'static str> {
    let state = cx.try_global::<State>()?;
    let feedback = state.feedback?;
    // The release link itself is the success message on the About card.
    (feedback != "update-available").then(|| tr(feedback))
}

pub(crate) fn checking(cx: &App) -> bool {
    cx.try_global::<State>().is_some_and(|s| s.request.as_ref().is_some_and(Request::checking))
}

pub(crate) fn open(cx: &mut App) {
    if let Some(release) = cx.try_global::<State>().and_then(|s| s.release) {
        cx.open_url(&release.url());
    }
}

fn automatic(cx: &App) -> bool {
    let online = setup::plugin_network(cx);
    online.allowed() && !online.saving_data() && app::state(cx).config.network.check_for_updates == Some(true)
}

/// Called on setup completion, a change in network access or a configuration reload.
pub(crate) fn sync(cx: &mut App) {
    if !cx.has_global::<State>() {
        return;
    }
    let enabled = automatic(cx);
    let allowed = setup::plugin_network(cx).allowed();
    let state = cx.global_mut::<State>();
    if !allowed || state.feedback == Some("plugins-source-offline") {
        state.feedback = None;
    }
    if !enabled {
        state.timer = None;
        if let Some(request) = &mut state.request
            && (!request.manual || !allowed)
        {
            request.cancel(allowed);
        }
        if !allowed {
            state.release = None;
        }
    } else if state.request.is_none() && state.timer.is_none() {
        start(false, cx);
    }
}

pub(crate) fn manual(cx: &mut App) {
    if !cx.has_global::<State>() || !setup::plugin_network(cx).allowed() {
        notify("plugins-source-offline", cx);
        return;
    }
    if let Some(request) = &mut cx.global_mut::<State>().request {
        request.report = true;
        return;
    }
    start(true, cx);
}

fn start(manual: bool, cx: &mut App) {
    let online = setup::plugin_network(cx);
    let state = cx.global_mut::<State>();
    state.timer = None;
    state.feedback = None;
    let cancelled = Arc::new(AtomicBool::new(false));
    state.request = Some(Request { manual, cancelled: cancelled.clone(), report: manual });
    let path = state.path.clone();
    let history = state.history.take();
    let check = cx.background_spawn(async move {
        let allowed = || !cancelled.load(Ordering::Acquire) && online.allowed() && (manual || !online.saving_data());
        let mut history = history.unwrap_or_else(|| History::load(&path));
        let result = history.check(&path, manual, &allowed);
        (history, result, allowed())
    });
    cx.spawn(async move |cx| {
        let (history, result, allowed) = check.await;
        cx.update(|cx| finish(history, result, allowed, cx));
    })
    .detach();
}

fn finish(history: History, result: Result<Option<Release>, Error>, allowed: bool, cx: &mut App) {
    let daily = automatic(cx);
    let online = setup::plugin_network(cx).allowed();
    let state = cx.global_mut::<State>();
    let Some(request) = state.request.take() else { return };
    let valid = allowed && !request.cancelled();
    let delay = history.delay(false);
    // The worker still owns the history until now. A manual request that
    // joined a cache read or a cancelled worker needs its own check.
    let cached = valid && matches!(result, Ok(None)) && history.delay(true).is_zero();
    let check_now = request.needs_manual_check(online, cached);
    if valid {
        state.release = history.release().filter(|release| release.newer_than(CRATE_VERSION));
    }
    state.history = Some(history);
    if check_now {
        start(true, cx);
        return;
    }
    if request.report {
        let message = match result {
            _ if !valid => "plugins-source-offline",
            Err(Error::Offline { .. }) => "plugins-source-offline",
            Err(Error::Unavailable { .. }) => "update-failed",
            Ok(None) => "update-wait",
            Ok(Some(_)) if state.release.is_some() => "update-available",
            Ok(Some(_)) => "update-current",
        };
        notify(message, cx);
    }
    if daily {
        // Wake once when due. Bound untrusted Retry-After values and recheck the clock when waking.
        let timer = cx.spawn(async move |cx| {
            cx.background_executor().timer(delay.min(Duration::from_secs(86_400))).await;
            cx.update(|cx| {
                if automatic(cx) {
                    start(false, cx);
                }
            });
        });
        cx.global_mut::<State>().timer = Some(timer);
    }
}

fn notify(message: &'static str, cx: &mut App) {
    if cx.has_global::<State>() {
        cx.global_mut::<State>().feedback = Some(message);
    }
    // A command can run during an update of the main view.
    cx.defer(move |cx| {
        if let Some(window) = app::main_window(cx) {
            window
                .update(cx, |view, window, cx| {
                    view.notify_update(tr(message), window, cx);
                })
                .ok();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manual_check_waits_for_the_cancelled_worker_and_respects_revocation() {
        let mut request = Request { manual: false, cancelled: Arc::default(), report: false };
        request.cancel(true);
        assert!(!request.checking());
        assert!(!request.needs_manual_check(true, false));
        request.report = true;
        assert!(request.checking());
        assert!(request.needs_manual_check(true, false));
        assert!(!request.needs_manual_check(false, false));
        request.cancel(false);
        assert!(!request.checking());
        assert!(!request.needs_manual_check(true, false));
    }

    #[test]
    fn joining_a_live_check_only_retries_if_it_read_the_daily_cache() {
        let mut request = Request { manual: false, cancelled: Arc::default(), report: true };
        assert!(!request.needs_manual_check(true, false));
        assert!(request.needs_manual_check(true, true));
        request.manual = true;
        assert!(!request.needs_manual_check(true, true));
    }
}
