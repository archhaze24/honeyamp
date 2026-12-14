//! Coalesce library scans while a rule provider is working. Playlist changes do
//! not trigger another scan, even if a provider writes the same list twice.
use super::{Directory, Host, PlayerHost, RULES, SourceId, open_registry, rule_provider};
use gpui::{App, AppContext};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Revisions {
    pub(super) scope: std::sync::Mutex<Arc<AtomicBool>>,
    pub(super) library: AtomicU64,
    pub(super) playlists: AtomicU64,
    pub(super) player: AtomicU64,
}

#[derive(Default)]
pub(super) struct Changes {
    pub(super) revisions: Arc<Revisions>,
    pub(super) automatic: bool,
    running: bool,
    pending: bool,
}

impl Changes {
    pub(super) fn invalidate(&mut self) {
        let mut scope = self.revisions.scope.lock().expect("library scope");
        scope.store(true, Ordering::Release);
        *scope = Arc::default();
        self.revisions.playlists.fetch_add(1, Ordering::Release);
    }
}

pub(crate) fn library_revision(cx: &App) -> u64 {
    cx.try_global::<Directory>().map_or(0, |d| d.changes.revisions.library.load(Ordering::Acquire))
}

pub(crate) fn library_changed(cx: &mut App) {
    let changes = &mut cx.default_global::<Directory>().changes;
    changes.revisions.library.fetch_add(1, Ordering::Release);
    changes.invalidate();
    cx.defer(|cx| {
        schedule(cx);
        if let Some(window) = crate::app::main_window(cx) {
            let _ = window.update(cx, |main, _, cx| main.refresh_rule_preview(cx));
        }
    });
}

pub(crate) fn playlists_changed(cx: &mut App) {
    cx.default_global::<Directory>().changes.revisions.playlists.fetch_add(1, Ordering::Release);
}

pub(super) fn schedule(cx: &mut App) {
    let Some(source) = rule_provider(cx) else { return };
    if !crate::app::state(cx).config.library.playlists {
        return;
    }
    let changes = &mut cx.default_global::<Directory>().changes;
    if !changes.automatic {
        return;
    }
    if changes.running {
        changes.pending = true;
        return;
    }
    changes.running = true;
    let job = rule_job(source, json!({"op":"refresh"}), cx);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(300)).await;
        let result = cx.background_spawn(async move { job() }).await;
        cx.update(|cx| {
            let changes = &mut cx.default_global::<Directory>().changes;
            changes.running = false;
            if std::mem::take(&mut changes.pending) {
                schedule(cx);
            } else if result.is_err() {
                eprintln!("honeyamp: playlist refresh did not complete");
            }
        });
    })
    .detach();
}

struct RuleHost {
    player: PlayerHost,
    end: Instant,
    operation: String,
}

impl Host for RuleHost {
    fn deadline(&self) -> Option<Instant> {
        Some(self.end)
    }
    fn cancelled(&self) -> bool {
        self.player.scope.load(Ordering::Acquire)
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let allowed = match method {
            "library.tracks" | "library.albums" | "history.read" | "history.counts" | "playlists.list"
            | "playlists.get" => true,
            "playlists.create" | "playlists.rename" => self.operation == "save",
            "playlists.replace" | "playlists.splice" => matches!(self.operation.as_str(), "save" | "refresh"),
            _ => false,
        };
        if !allowed || self.cancelled() {
            return Err("Operation unavailable in playlist rules.".into());
        }
        self.player.started = Instant::now();
        self.player.call(method, params)
    }
}

pub(crate) fn rule_job(
    source: SourceId,
    request: Value,
    cx: &App,
) -> impl FnOnce() -> Result<Value, String> + Send + 'static {
    let player = PlayerHost::new(cx);
    move || {
        let registry = open_registry()?;
        let method = request["op"].as_str().ok_or("missing rule operation")?.to_owned();
        let mut host = RuleHost { player, end: Instant::now() + Duration::from_secs(30), operation: method.clone() };
        let params = if method == "refresh" { json!({}) } else { request };
        registry
            .invoke_selected_matching(RULES, &method, params, &mut host, |manifest, digest| {
                manifest.id == source.0 && digest == source.1
            })?
            .ok_or_else(|| "Playlist provider changed.".into())
    }
}
