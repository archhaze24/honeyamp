//! Coalesce library scans while a rule provider is working. Playlist changes do
//! not trigger another scan, even if a provider writes the same list twice.
mod draft;
use super::{Directory, Host, PlayerHost, RULES, Registry, SourceId, open_registry, rule_provider};
use gpui::{App, AppContext};
use honeyamp_plugins::Permission;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Weak,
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
    cx.default_global::<Directory>().invalidate_pages();
    let changes = &mut cx.default_global::<Directory>().changes;
    changes.revisions.library.fetch_add(1, Ordering::Release);
    changes.invalidate();
    super::super::queries::library_changed(cx);
    cx.defer(|cx| {
        schedule(cx);
        if let Some(window) = crate::app::main_window(cx) {
            let _ = window.update(cx, |main, _, cx| main.refresh_rule_preview(cx));
        }
    });
}

pub(crate) fn playlists_changed(cx: &mut App) {
    cx.default_global::<Directory>().invalidate_pages();
    cx.default_global::<Directory>().changes.revisions.playlists.fetch_add(1, Ordering::Release);
    super::super::queries::playlists_changed(cx);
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
    let scope = changes.revisions.scope.lock().expect("library scope").clone();
    let job = rule_job(source, json!({"op":"refresh"}), None, cx);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(300)).await;
        let result = cx.background_spawn(async move { job() }).await;
        cx.update(|cx| {
            let changes = &mut cx.default_global::<Directory>().changes;
            changes.running = false;
            if std::mem::take(&mut changes.pending) {
                schedule(cx);
            } else if !scope.load(Ordering::Acquire) {
                let message = honeyamp_i18n::tr("playlist-refresh-failed");
                match result {
                    Err(_) => crate::app::notify_main_window(message.to_owned(), cx),
                    Ok(report) => {
                        if let Some(names) = report["failed_lists"].as_str() {
                            crate::app::notify_main_window(format!("{names}. {message}"), cx);
                        }
                    }
                }
            }
        });
    })
    .detach();
}

struct RuleHost<'a> {
    player: &'a mut PlayerHost,
    dialog: Option<Weak<()>>,
    end: Instant,
    operation: &'a str,
    provider: Option<&'a str>,
    draft: draft::Draft,
}

impl Host for RuleHost<'_> {
    fn deadline(&self) -> Option<Instant> {
        Some(self.end)
    }
    fn cancelled(&self) -> bool {
        cancelled(&self.player.scope, self.dialog.as_ref())
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if self.cancelled() || Instant::now() >= self.end {
            return Err("Playlist operation cancelled.".into());
        }
        if let Some(provider) = self.provider {
            match method {
                "playlists.rule" => return draft::read(provider, params),
                "playlists.stage" if matches!(self.operation, "save" | "refresh") => return self.draft.stage(params),
                _ => {}
            }
        }
        let allowed = match method {
            "library.tracks" | "library.albums" | "history.read" | "history.counts" | "playlists.list"
            | "playlists.get" => true,
            "playlists.create" | "playlists.rename" => self.provider.is_none() && self.operation == "save",
            "playlists.replace" | "playlists.splice" => {
                self.provider.is_none() && matches!(self.operation, "save" | "refresh")
            }
            _ => false,
        };
        if !allowed {
            return Err("Operation unavailable in playlist rules.".into());
        }
        self.player.started = Instant::now();
        self.player.call(method, params)
    }
}

fn cancelled(scope: &AtomicBool, dialog: Option<&Weak<()>>) -> bool {
    scope.load(Ordering::Acquire) || dialog.is_some_and(|job| job.strong_count() == 0)
}

pub(crate) fn rule_job(
    source: SourceId,
    request: Value,
    dialog: Option<Weak<()>>,
    cx: &App,
) -> impl FnOnce() -> Result<Value, String> + Send + 'static {
    let mut player = PlayerHost::new(cx);
    let enabled = crate::app::state(cx).config.library.playlists && rule_provider(cx).as_ref() == Some(&source);
    move || {
        if !enabled || cancelled(&player.scope, dialog.as_ref()) {
            return Err("Playlist provider changed.".into());
        }
        let registry = open_registry()?;
        let entry = registry.get(&source.0).map_err(|e| e.to_string())?;
        let atomic = entry.manifest.provides.get(RULES).is_some_and(|v| v.minor >= 2);
        if atomic {
            if !entry.enabled
                || entry.digest != source.1
                || !entry.manifest.permissions.contains(&Permission::PlaylistRead)
                || !entry.manifest.permissions.contains(&Permission::PlaylistWrite)
            {
                return Err("Playlist permission denied.".into());
            }
            if request["op"] == "refresh" {
                let scope = player.scope.clone();
                return refresh(draft::managed(&source.0)?, &scope, |params| {
                    invoke(&registry, &source, &mut player, params, true, None)
                });
            }
        }
        let refresh = request["op"] == "refresh";
        let result = invoke(&registry, &source, &mut player, request, atomic, dialog)?;
        // Legacy providers return arbitrary JSON. Only display names read from our store.
        Ok(if refresh { Value::Null } else { result })
    }
}

fn refresh(
    lists: Vec<(i64, i64, String)>,
    scope: &AtomicBool,
    mut run: impl FnMut(Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let mut failed = Vec::new();
    for (id, revision, name) in lists {
        if scope.load(Ordering::Acquire) {
            return Err("Playlist refresh cancelled.".into());
        }
        if run(json!({"op":"refresh","playlist_id":id,"revision":revision})).is_err() {
            failed.push(name);
        }
    }
    if failed.is_empty() {
        return Ok(json!({}));
    }
    let mut names =
        failed.iter().take(3).map(|name| name.chars().take(36).collect::<String>()).collect::<Vec<_>>().join(", ");
    if failed.len() > 3 {
        names.push_str(&format!(" +{}", failed.len() - 3));
    }
    Ok(json!({"failed_lists":names}))
}

fn invoke(
    registry: &Registry,
    source: &SourceId,
    player: &mut PlayerHost,
    request: Value,
    atomic: bool,
    dialog: Option<Weak<()>>,
) -> Result<Value, String> {
    let operation = request["op"].as_str().ok_or("missing rule operation")?;
    let mut host = RuleHost {
        player,
        dialog,
        end: Instant::now() + Duration::from_secs(30),
        operation,
        provider: atomic.then_some(&source.0),
        draft: draft::Draft::default(),
    };
    let params = if !atomic && operation == "refresh" { json!({}) } else { request.clone() };
    let mut result = registry
        .invoke_selected_matching(RULES, operation, params, &mut host, |manifest, digest| {
            manifest.id == source.0 && digest == source.1
        })?
        .ok_or("Playlist provider changed.")?;
    if !atomic || !matches!(operation, "save" | "refresh") {
        return Ok(result);
    }
    if operation == "refresh" && result == json!({}) {
        return Ok(result);
    }
    let commit = result.get_mut("commit").ok_or("Missing playlist commit.")?.take();
    let mut store = super::super::playlist_store().map_err(|e| e.message)?;
    let summary = host.draft.commit(store.playlists(true), &source.0, &request, commit, || {
        registry.selections().is_ok_and(|s| s.get(RULES) == Some(&source.0))
            && registry.get(&source.0).is_ok_and(|e| e.enabled && e.digest == source.1)
            && !host.cancelled()
            && Instant::now() < host.end
    })?;
    let _ = host.player.events.try_send(crate::app::AppEvent::RulePlaylistChanged);
    Ok(summary)
}

#[test]
fn closing_the_dialog_cancels_only_its_worker() {
    let scope = AtomicBool::new(false);
    let open = Arc::new(());
    let job = Arc::downgrade(&open);
    assert!(!cancelled(&scope, Some(&job)));
    drop(open);
    assert!(cancelled(&scope, Some(&job)));
    assert!(!cancelled(&scope, None));
    scope.store(true, Ordering::Release);
    assert!(cancelled(&scope, None));
}

#[test]
fn each_managed_list_runs_independently_until_the_library_changes() {
    let lists: Vec<_> = (1..=64).map(|id| (id, id + 2, format!("Mix {id}"))).collect();
    let scope = AtomicBool::new(false);
    let mut seen = Vec::new();
    let result = refresh(lists.clone(), &scope, |params| {
        let id = params["playlist_id"].as_i64().unwrap();
        seen.push((id, params["revision"].as_i64().unwrap(), format!("Mix {id}")));
        if id == 3 { Err("plugin call budget exceeded".into()) } else { Ok(json!({})) }
    });
    assert_eq!(result.unwrap()["failed_lists"], "Mix 3");
    assert_eq!(seen, lists);
    let mut count = 0;
    let result = refresh(lists, &scope, |_| {
        count += 1;
        scope.store(true, Ordering::Release);
        Ok(json!({}))
    });
    assert!(result.is_err());
    assert_eq!(count, 1);
}
