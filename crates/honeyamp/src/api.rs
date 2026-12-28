//! Versioned local API. The socket client has the same authority as the CLI.
//! Plugins must be authorized before calling the shared query handlers.

mod playlists;
mod plugins;
pub(crate) use plugins::notifications::stream_event;
pub(crate) use plugins::radio::{retry_radio, start_radio_job};
pub(crate) use plugins::{
    PluginInput, SourceId, active_library, background_chip, browse_local, cached_playlist_tracks, context_action,
    context_actions, directory_update, intercept_transport, item_actions, library_changed, library_revision,
    load_directory, mp3_export_folder, music_sources, playlist_preview, playlists_changed, plugin_action,
    plugin_actions, plugin_aliases, plugin_focus, plugin_name, rule_job, rule_provider, search_revision, select_source,
    select_source_then, selected_source, set_directory, source_job, source_login, start_account, stop_plugins,
    stream_like, stream_like_actions, subject_action, supports_likes, supports_playing_like,
};
pub(crate) use plugins::{
    ServicePlayback, ServiceTrack, external_item, external_selection, invalidate_collection, service_playback,
};
pub(crate) use plugins::{cached_list, collection_resolver, playlist_export_source};
pub(crate) use plugins::{device, external};
mod queries;
pub(crate) use plugins::stream_available;
pub(crate) use plugins::{active_session, approved_source, batch_metadata, current_stream, playlist_resolver};
pub(crate) use queries::record;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::SyncSender,
    },
    time::Duration,
};

use gpui::{App, AppContext, AsyncApp};
use honeyamp_core::{
    catalog::Catalog,
    command,
    net::playback::QueueContext,
    paths,
    queue::Placement,
    store::{Playlist, PlaylistTrack, UserStore},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    app,
    dispatch::{self, Action, Origin},
    instance::Reply,
    player,
};

const VERSION: u32 = 1;
pub(crate) const METHODS: &[&str] = &[
    "api.info",
    "player.state",
    "queue.list",
    "library.albums",
    "library.tracks",
    "command.run",
    "events.read",
    "plugins.list",
    "plugins.call",
    "plugins.review",
    "source.describe",
    "source.browse",
    "source.search",
    "source.detail",
    "source.resolve",
    "playlists.list",
    "playlists.get",
    "playlists.create",
    "playlists.rename",
    "playlists.set_cover",
    "playlists.replace",
    "playlists.splice",
    "playlists.delete",
    "playlists.play",
];

#[derive(Debug, Serialize)]
struct ApiError {
    code: &'static str,
    message: String,
}

type Answer = Result<Value, ApiError>;

impl ApiError {
    fn new(code: &'static str, message: impl ToString) -> Self {
        Self { code, message: message.to_string() }
    }

    fn invalid(message: impl ToString) -> Self {
        Self::new("invalid_params", message)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    api: u32,
    #[serde(default)]
    id: Value,
    method: String,
    #[serde(default = "empty")]
    params: Value,
}

fn empty() -> Value {
    json!({})
}

fn reply(id: &Value, answer: Answer) -> Reply {
    let body = match answer {
        Ok(result) => json!({"api": VERSION, "id": id, "result": result}),
        Err(error) => json!({"api": VERSION, "id": id, "error": error}),
    };
    let text = body.to_string();
    if text.len() > 1024 * 1024 - 16 {
        return Reply::Ok(Some(
            json!({"api":VERSION,"id":id,"error":{
            "code":"response_too_large","message":"Use a smaller page."}})
            .to_string(),
        ));
    }
    Reply::Ok(Some(text))
}

fn params<T: DeserializeOwned>(input: Value) -> Result<T, ApiError> {
    serde_json::from_value(input).map_err(ApiError::invalid)
}

fn no_params(value: Value) -> Result<(), ApiError> {
    if value == empty() { Ok(()) } else { Err(ApiError::invalid("Expected an empty object.")) }
}

fn parse(text: &str) -> Result<Envelope, Reply> {
    let request: Envelope = serde_json::from_str(text)
        .map_err(|error| reply(&Value::Null, Err(ApiError::new("invalid_request", error))))?;
    let id = &request.id;
    if !(id.is_null() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 128)) {
        return Err(reply(&Value::Null, Err(ApiError::new("invalid_request", "Invalid request ID."))));
    }
    if request.api != VERSION {
        return Err(reply(id, Err(ApiError::new("unsupported_version", "Supported API version: 1."))));
    }
    if !METHODS.contains(&request.method.as_str()) {
        return Err(reply(id, Err(ApiError::new("method_not_found", "Unknown API method."))));
    }
    if !request.params.is_object() {
        return Err(reply(id, Err(ApiError::invalid("Expected a JSON object."))));
    }
    Ok(request)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    command: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Play {
    id: i64,
}

fn playlist_store() -> Result<UserStore, ApiError> {
    let path = paths::user_store_file().ok_or_else(|| ApiError::new("unavailable", "No user profile."))?;
    UserStore::open_with_patience(&path, Duration::from_millis(500))
        .map_err(|_| ApiError::new("storage_error", "Could not open the playlist database."))
}

pub(crate) fn search_playlist_store() -> Option<UserStore> {
    playlist_store().ok()
}

// Resolution runs concurrently. Each enqueue waits for the preceding command
// to finish dispatching, even if it failed. A successful replacement can skip
// the wait and makes older commands obsolete.
#[derive(Default)]
pub(crate) struct PlaylistOrder {
    issued: u64,
    cancelled: Arc<Cancelled>,
    tail: Option<async_channel::Receiver<()>>,
}

#[derive(Default)]
struct Cancelled {
    replaced: AtomicU64,
    jumped: AtomicU64,
}

impl Cancelled {
    fn superseded(&self, serial: u64, placement: Option<Placement>) -> bool {
        serial <= self.replaced.load(Ordering::Relaxed)
            || (placement.is_none() && serial <= self.jumped.load(Ordering::Relaxed))
    }
}

impl gpui::Global for PlaylistOrder {}

/// One playback request, including its page loads and retries. A jump leaves
/// additions to the current queue intact, but cancels an outstanding Play.
#[derive(Clone)]
pub(crate) struct PlaybackChoice {
    serial: u64,
    placement: Option<Placement>,
    cancelled: Arc<Cancelled>,
}

impl PlaybackChoice {
    pub(crate) fn begin(placement: Option<Placement>, cx: &mut App) -> Self {
        cx.default_global::<PlaylistOrder>().begin(placement)
    }

    pub(crate) fn superseded(&self) -> bool {
        self.cancelled.superseded(self.serial, self.placement)
    }

    pub(crate) fn accepted(&self) {
        if self.placement.is_none() {
            self.cancelled.replaced.store(self.serial, Ordering::Relaxed);
        }
    }
}

enum PlaylistOutcome {
    Accepted(usize),
    Failed(ApiError),
    Superseded,
}

impl PlaylistOutcome {
    fn respond(self, id: &Value, sender: SyncSender<Reply>) -> bool {
        let answer = match self {
            Self::Accepted(count) => Ok(json!({"accepted":true,"track_count":count})),
            Self::Failed(error) => Err(error),
            Self::Superseded => Err(ApiError::new("unavailable", "Playlist playback was superseded.")),
        };
        sender.send(reply(id, answer)).is_ok()
    }
}

impl PlaylistOrder {
    pub(crate) fn interrupt(&mut self, replace_queue: bool) {
        self.cancelled.jumped.store(self.issued, Ordering::Relaxed);
        if replace_queue {
            self.cancelled.replaced.store(self.issued, Ordering::Relaxed);
            self.tail = None;
        }
    }

    pub(crate) fn begin(&mut self, placement: Option<Placement>) -> PlaybackChoice {
        if placement.is_none() {
            self.interrupt(false);
        }
        self.issued += 1;
        PlaybackChoice { serial: self.issued, placement, cancelled: self.cancelled.clone() }
    }

    fn reserve(
        &mut self,
        placement: Option<Placement>,
    ) -> (PlaybackChoice, Option<async_channel::Receiver<()>>, async_channel::Sender<()>) {
        let (done, next) = async_channel::bounded(1);
        (self.begin(placement), self.tail.replace(next), done)
    }
}

/// A later explicit playback choice wins over an unfinished playlist lookup.
/// Jumping within the queue preserves enqueues, replacing the queue cancels them.
pub(crate) fn interrupt_playlists(replace_queue: bool, cx: &mut App) {
    cx.default_global::<PlaylistOrder>().interrupt(replace_queue);
}

// The artist overview contains the provider's featured tracks alongside releases.
// Never follow its discography or pagination links for a quick play.
fn artist_tracks(page: honeyamp_plugins::source::Page) -> Vec<honeyamp_plugins::source::Item> {
    use honeyamp_plugins::source::Kind;
    page.items.into_iter().filter(|row| row.kind == Kind::Track && row.play).collect()
}

// A profile can lead with releases or contain several lists of tracks.
// Only label the whole queue when the playable tracks share one section.
fn track_section(page: &honeyamp_plugins::source::Page) -> Option<String> {
    let playable = |row: &honeyamp_plugins::source::Item| row.kind == honeyamp_plugins::source::Kind::Track && row.play;
    let first = page.items.iter().position(playable)?;
    let end = page.sections.partition_point(|section| section.start <= first);
    if let Some(next) = page.sections.get(end)
        && page.items.get(next.start..)?.iter().any(playable)
    {
        return None;
    }
    Some(page.sections[..end].last()?.title.clone())
}

fn followup_artist(item: &honeyamp_plugins::source::Item, placement: Option<Placement>) -> Option<&str> {
    if placement.is_some() || item.kind != honeyamp_plugins::source::Kind::Track || item.radio_cursor.is_some() {
        return None;
    }
    item.artist_id.as_deref().or_else(|| item.queue_metadata.as_ref()?.artist_id.as_deref())
}

fn artist_followups(
    page: honeyamp_plugins::source::Page,
    artist: &str,
    selected: &str,
    fallback_name: &str,
) -> (Vec<honeyamp_plugins::source::Item>, Option<Arc<QueueContext>>) {
    let subject = page.subject.as_deref().filter(|item| item.kind == honeyamp_plugins::source::Kind::Artist);
    let heading = page.heading.as_ref();
    let name = subject.map(|item| &item.title).or_else(|| heading.map(|h| &h.title));
    let name = name.map(String::as_str).unwrap_or(fallback_name);
    let context = (!name.is_empty()).then(|| {
        Arc::new(QueueContext {
            name: name.to_owned(),
            subtitle: track_section(&page),
            portrait: subject.and_then(|item| item.artwork.clone()).or_else(|| heading?.artwork.clone()),
        })
    });
    let mut seen = std::collections::HashSet::from([selected.to_owned()]);
    let rows = artist_tracks(page)
        .into_iter()
        .filter(|row| row.radio_cursor.is_none())
        .filter(|row| followup_artist(row, None).is_none_or(|id| id == artist) && seen.insert(row.id.clone()))
        .collect();
    (rows, context)
}

pub(crate) fn source_session(source: &SourceId) -> Option<u64> {
    plugins::open_registry().ok()?.session_epoch(&source.0, source.1).ok()
}

fn quick_play_detail(item: &honeyamp_plugins::source::Item, placement: Option<Placement>) -> Option<String> {
    use honeyamp_plugins::source::Kind;
    (placement.is_none() && matches!(item.kind, Kind::Album | Kind::Playlist)).then(|| item.id.clone())
}

fn playlist_tracks_ready(tracks: &[PlaylistTrack], catalog: Option<&Catalog>) -> bool {
    tracks.iter().all(|track| match track {
        PlaylistTrack::Local(key) => catalog.is_some_and(|catalog| {
            catalog
                .playlist_track(*key)
                .and_then(|id| catalog.queue_track(id))
                .is_some_and(|t| catalog.is_reachable(&t.path))
        }),
        PlaylistTrack::Stream(_) => true,
        PlaylistTrack::Provider { .. } => false,
    })
}

fn quick_play_request(
    provider: String,
    mut tracks: Vec<PlaylistTrack>,
    rows: Vec<honeyamp_plugins::source::Item>,
    context: Option<Arc<QueueContext>>,
    placement: Option<Placement>,
) -> Option<honeyamp_core::player::Request> {
    use honeyamp_core::player::Request;
    if tracks.is_empty() || tracks.len() != rows.len() {
        return None;
    }
    for (track, mut row) in tracks.iter_mut().zip(rows) {
        let remote = match track {
            PlaylistTrack::Local(_) => continue,
            PlaylistTrack::Stream(stream) => Arc::make_mut(stream),
            PlaylistTrack::Provider { .. } => return None,
        };
        remote.queue_context.clone_from(&context);
        remote.event_context = row.event_context.take();
        if placement.is_none() {
            remote.radio_cursor = row.radio_cursor.take();
        }
        crate::main_window::source::apply_row(remote, row);
    }
    if context.is_none()
        && let [PlaylistTrack::Stream(stream)] = tracks.as_slice()
    {
        return Some(Request::Stream(stream.clone(), placement));
    }
    // The player checks all local files and stream grants before changing the queue.
    Some(Request::SourceTracks(provider, context.map(|c| c.name.clone()), tracks, 0, placement))
}

/// Resolve one provider result without opening a window. Share cancellation and
/// enqueue ordering with playlist lookups, including when the popup closes.
pub(crate) fn play_service_hit(
    source: SourceId,
    item: honeyamp_plugins::source::Item,
    placement: Option<Placement>,
    cx: &mut App,
) {
    let Some(session) = active_session(&source, cx) else { return };
    let playback = service_playback(&source, cx);
    if !playback.accepts(&item, placement) {
        return;
    }
    if playback.external {
        external_item(&source, &item, placement, cx);
        return;
    }
    if placement.is_none() {
        interrupt_playlists(true, cx);
    }
    let (choice, previous, done) = cx.default_global::<PlaylistOrder>().reserve(placement);
    let worker = choice.clone();
    let resolve = playlist_resolver(cx, Origin::Window, move || worker.superseded());
    use crate::main_window::source::collection;
    use honeyamp_plugins::source::{Kind, Reply, Request};
    let detail = matches!(item.kind, Kind::Artist | Kind::Album | Kind::Playlist)
        .then(|| source_job(source.clone(), Request::Detail { id: item.id.clone(), cursor: None }, None, cx));
    let lookup = source.clone();
    let pending = choice.clone();
    let followups = followup_artist(&item, placement).map(|artist| {
        let req = Request::Detail { id: artist.to_owned(), cursor: None };
        (artist.to_owned(), source_job(source.clone(), req, None, cx))
    });
    let followups = followups.map(|(artist, profile)| {
        let worker = pending.clone();
        let resolve = playlist_resolver(cx, Origin::Window, move || worker.superseded());
        (artist, profile, resolve)
    });
    let provider = source.0.clone();
    let job = cx.spawn(async move |cx| {
        let (mut rows, mut context, list) = match detail {
            Some(detail) => {
                let origin = quick_play_detail(&item, placement);
                let (mut page, list) = cx
                    .background_spawn(async move {
                        let list = origin.map(|id| Arc::new(collection::detail_list(&id, session)));
                        let Reply::Page(page) = detail().ok()? else { return None };
                        Some((page, list))
                    })
                    .await?;
                if item.kind != Kind::Artist {
                    let mut seen = std::collections::HashSet::new();
                    while let Some(token) = page.next_cursor.take() {
                        if seen.len() >= 500 || !seen.insert(token.clone()) || pending.superseded() {
                            return None;
                        }
                        let req = Request::Detail { id: item.id.clone(), cursor: Some(token) };
                        let next = cx.update(|cx| {
                            if active_session(&lookup, cx) != Some(session) {
                                return None;
                            }
                            let job = source_job(lookup.clone(), req, None, cx);
                            Some(cx.background_spawn(async move { job() }))
                        })?;
                        let Reply::Page(more) = next.await.ok()? else { return None };
                        page.next_cursor = more.next_cursor;
                        page.items.extend(more.items);
                    }
                }
                let context = (placement.is_none() && item.kind != Kind::Album).then(|| {
                    Arc::new(QueueContext {
                        name: item.title,
                        subtitle: track_section(&page),
                        portrait: (item.kind == Kind::Artist).then_some(item.artwork).flatten(),
                    })
                });
                (artist_tracks(*page), context, list)
            }
            None => (vec![item], None, None),
        };
        if rows.is_empty() {
            return None;
        }
        let queued = move |row: &honeyamp_plugins::source::Item| match row.queue_metadata.clone() {
            Some(metadata) => PlaylistTrack::Stream(
                honeyamp_core::net::playback::Remote::from_metadata(
                    provider.clone(),
                    source.1,
                    row.id.clone(),
                    *metadata,
                )
                .in_session(session)
                .into(),
            ),
            None => PlaylistTrack::Provider { provider: provider.clone(), id: row.id.clone() },
        };
        let ids = rows.iter().map(&queued).collect();
        let catalog = cx.update(|cx| player::with(cx, |player, _| player.snapshot()).map(|s| s.catalog));
        cx.background_spawn(async move {
            let (mut tracks, grants) = resolve(ids)?;
            if !playlist_tracks_ready(&tracks, catalog.as_deref()) {
                return None;
            }
            // The profile and its metadata are optional. A failed lookup must
            // still leave the selected track playable with its original metadata.
            if let Some((artist, profile, resolve_more)) = followups
                && !pending.superseded()
                && let Some(PlaylistTrack::Stream(selected)) = tracks.first()
                && let Ok(Reply::Page(page)) = profile()
            {
                let (more, group) = artist_followups(*page, &artist, &rows[0].id, &selected.artist);
                if !more.is_empty()
                    && let Some((resolved, _)) = resolve_more(more.iter().map(queued).collect())
                {
                    for (track, row) in resolved.into_iter().zip(more) {
                        if matches!(track, PlaylistTrack::Stream(_)) {
                            tracks.push(track);
                            rows.push(row);
                        }
                    }
                    if tracks.len() > 1 {
                        context = group;
                    }
                }
            }
            if let Some(list) = list {
                // Pagination and metadata lookup may span a change of account.
                if source_session(&lookup)? != list.session {
                    return None;
                }
                let numbers = collection::occurrences(rows.iter().map(|row| row.id.as_str()));
                for (track, n) in tracks.iter_mut().zip(numbers) {
                    if let PlaylistTrack::Stream(remote) = track {
                        Arc::make_mut(remote).queue_origin = Some((list.clone(), n));
                    }
                }
            }
            Some((tracks, grants, rows, context))
        })
        .await
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = job.await;
        if let Some(previous) = previous {
            let _ = previous.recv().await;
        }
        cx.update(|cx| {
            if active_library(cx).as_ref() != Some(&source)
                || active_session(&source, cx) != Some(session)
                || choice.superseded()
            {
                return;
            }
            let request = result
                .filter(|(_, grants, _, _)| grants.valid(cx))
                .and_then(|(tracks, _, rows, context)| quick_play_request(source.0, tracks, rows, context, placement));
            let Some(request) = request else {
                app::notify_main_window(honeyamp_i18n::tr("playlist-missing").into(), cx);
                return;
            };
            player::with(cx, |p, _| p.source_request(request));
        });
        drop(done);
    })
    .detach();
}

pub(crate) fn jump_playlist(entry: honeyamp_core::queue::EntryId, cx: &mut App) {
    interrupt_playlists(false, cx);
    player::with(cx, |p, _| p.source_request(honeyamp_core::player::Request::JumpTo(entry)));
}

pub(crate) fn play_playlist_hit(id: i64, placement: Option<Placement>, snapshot: player::Snapshot, cx: &mut App) {
    let enabled = app::state(cx).config.library.playlists;
    submit_playlist(
        move |library| playlists::playback(playlist_store()?.playlists_for(enabled, library), id),
        Origin::Window,
        placement,
        snapshot,
        cx,
        |result, cx| {
            if let PlaylistOutcome::Failed(error) = result {
                let message = honeyamp_i18n::tr(match error.code {
                    "invalid_params" => "playlist-empty",
                    "not_found" => "playlist-stale",
                    "disabled" => "playlist-off",
                    _ => "playlist-missing",
                });
                dispatch::report(Err(dispatch::DispatchError::NotHere(message)), Origin::Window, cx);
            }
            true
        },
    );
}

pub(crate) fn play_playlist_selection(
    list: Playlist,
    placement: Option<Placement>,
    snapshot: player::Snapshot,
    cx: &mut App,
    feedback: impl FnOnce(bool, &mut App) + 'static,
) {
    submit_playlist(
        move |_| Ok(list),
        Origin::Window,
        placement,
        snapshot,
        cx,
        move |result, cx| {
            if !matches!(result, PlaylistOutcome::Superseded) {
                feedback(matches!(result, PlaylistOutcome::Accepted(_)), cx);
            }
            true
        },
    );
}

fn submit_playlist(
    load: impl FnOnce(Option<&str>) -> Result<Playlist, ApiError> + Send + 'static,
    origin: Origin,
    placement: Option<Placement>,
    snapshot: player::Snapshot,
    cx: &mut App,
    acknowledge: impl FnOnce(PlaylistOutcome, &mut App) -> bool + 'static,
) {
    let (choice, mut previous, done) = cx.default_global::<PlaylistOrder>().reserve(placement);
    let worker = choice.clone();
    let prepare = playlist_resolver(cx, origin, move || worker.superseded());
    let unavailable = || ApiError::new("unavailable", "A playlist track is unavailable.");
    let source = active_library(cx);
    let library = source.as_ref().map(|s| s.0.clone());
    let job = cx.background_spawn(async move {
        let list = load(library.as_deref())?;
        if list.entries.is_empty() {
            return Err(ApiError::invalid("The playlist is empty."));
        }
        let (ids, tracks): (Vec<_>, Vec<_>) = list.entries.into_iter().map(|e| (e.id, e.track)).unzip();
        let (tracks, grants) = prepare(tracks).ok_or_else(unavailable)?;
        if tracks.len() != ids.len() || !playlist_tracks_ready(&tracks, Some(&snapshot.catalog)) {
            return Err(unavailable());
        }
        Ok((list.summary, ids.into_iter().zip(tracks).collect::<Vec<_>>(), grants))
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = job.await;
        if placement.is_some()
            && let Some(previous) = previous.take()
        {
            let _ = previous.recv().await;
        }
        let accepted = cx.update(|cx| {
            if choice.superseded() || active_library(cx) != source {
                acknowledge(PlaylistOutcome::Superseded, cx);
                return false;
            }
            let prepared = result.and_then(|(summary, rows, grants)| {
                if !app::state(cx).config.library.playlists {
                    return Err(ApiError::new("disabled", "Playlists are turned off."));
                }
                if !grants.valid(cx)
                    || rows.iter().any(|(_, t)| matches!(t, PlaylistTrack::Stream(item) if !stream_available(item, cx)))
                {
                    return Err(unavailable());
                }
                Ok((summary, rows))
            });
            let (summary, rows) = match prepared {
                Ok(list) => list,
                Err(error) => {
                    acknowledge(PlaylistOutcome::Failed(error), cx);
                    return false;
                }
            };
            // A timed-out API caller has dropped its reply channel.
            if !acknowledge(PlaylistOutcome::Accepted(rows.len()), cx) {
                return false;
            }
            choice.accepted();
            let request = honeyamp_core::player::Request::LibraryPlaylist(
                source.map(|s| s.0),
                summary.id,
                summary.name,
                rows,
                placement,
            );
            player::with(cx, |player, _| player.source_request(request));
            true
        });
        // Failed replacements leave the earlier enqueue chain intact.
        if !accepted && let Some(previous) = previous {
            let _ = previous.recv().await;
        }
        drop(done);
    })
    .detach();
}

pub(crate) fn answer(text: &str, sender: SyncSender<Reply>, cx: &mut App) {
    let Envelope { id, method, params: input, .. } = match parse(text) {
        Ok(request) => request,
        Err(error) => {
            let _ = sender.send(error);
            return;
        }
    };
    let result = match method.as_str() {
        "api.info" => no_params(input).map(|()| {
            json!({"methods":METHODS,"version":VERSION,
            "player_version":crate::build_info::VERSION,"max_page_size":500})
        }),
        "command.run" => {
            match params::<Run>(input).and_then(|run| command::parse(&run.command).map_err(ApiError::invalid)) {
                Err(error) => Err(error),
                Ok(command::Command::MergeData(_) | command::Command::CacheBuild(command::CacheBuildAction::Ask)) => {
                    Err(ApiError::invalid("Use honeyamp cmd for this command."))
                }
                Ok(command) => {
                    return dispatch::dispatch(
                        Action::Command(command),
                        Origin::Remote,
                        None,
                        cx,
                        move |outcome, _| {
                            let result = outcome
                                .map(|message| json!({"accepted":true,"message":message}))
                                .map_err(|e| ApiError::new("command_failed", e));
                            let _ = sender.send(reply(&id, result));
                        },
                    );
                }
            }
        }
        "events.read" => queries::events(input, cx),
        "plugins.review" => return plugins::review(id, input, sender, cx),
        "plugins.list" | "plugins.call" | "source.describe" | "source.browse" | "source.detail" | "source.search"
        | "source.resolve" => {
            plugins::answer(id, method, input, sender, cx);
            return;
        }
        _ => {
            let enabled = app::state(cx).config.library.playlists;
            let Some(snapshot) = player::with(cx, |player, _| player.snapshot()) else {
                let _ = sender.send(reply(&id, Err(ApiError::new("unavailable", "Player is not ready."))));
                return;
            };
            if method == "playlists.play" {
                submit_playlist(
                    move |library| {
                        playlists::playback(
                            playlist_store()?.playlists_for(enabled, library),
                            params::<Play>(input)?.id,
                        )
                    },
                    Origin::Remote,
                    None,
                    snapshot,
                    cx,
                    move |result, _| result.respond(&id, sender),
                );
                return;
            }
            let changed =
                method.starts_with("playlists.") && !matches!(method.as_str(), "playlists.get" | "playlists.list");
            let library = active_library(cx).map(|s| s.0);
            let external = external::snapshot(cx).cloned();
            let job = cx.background_spawn(async move {
                let result = if method.starts_with("playlists.") {
                    playlist_store().and_then(|mut store| {
                        playlists::call(store.playlists_for(enabled, library.as_deref()), &method, input)
                    })
                } else {
                    queries::query(&snapshot, &method, input).map(|mut result| {
                        if method == "player.state"
                            && let Some(state) = external
                        {
                            result["external"] = json!(state);
                        }
                        result
                    })
                };
                (result, library)
            });
            cx.spawn(async move |cx| {
                let (result, library) = job.await;
                if changed && result.is_ok() {
                    cx.update(|cx| {
                        if active_library(cx).map(|s| s.0) != library {
                            return;
                        }
                        player::with(cx, |p, _| p.playlists_changed());
                        playlists_changed(cx);
                        if let Some(window) = app::main_window(cx) {
                            let _ = window.update(cx, |main, _, cx| main.refresh_playlists(cx));
                        }
                    });
                }
                let _ = sender.send(reply(&id, result));
            })
            .detach();
            return;
        }
    };
    let _ = sender.send(reply(&id, result));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_play_keeps_a_single_local_result_for_play_and_enqueue() {
        let key = "h:abcdef1234567890abcdef1234567890".parse().unwrap();
        let row: honeyamp_plugins::source::Item =
            serde_json::from_value(json!({"id":"song","kind":"track","title":"Song","play":true})).unwrap();
        for placement in [None, Some(Placement::Next), Some(Placement::End)] {
            let tracks = vec![PlaylistTrack::Local(key)];
            let request = quick_play_request("music".into(), tracks, vec![row.clone()], None, placement);
            let Some(honeyamp_core::player::Request::SourceTracks(provider, None, tracks, 0, target)) = request else {
                panic!("expected tracks in the selected library");
            };
            assert_eq!(provider, "music");
            assert_eq!(target, placement);
            assert_eq!(tracks, [PlaylistTrack::Local(key)]);
        }
    }

    #[test]
    fn quick_play_requires_every_row_and_keeps_stream_metadata_in_mixed_results() {
        use honeyamp_core::{net::playback::Remote, player::Request};
        let local = PlaylistTrack::Local("h:abcdef1234567890abcdef1234567890".parse().unwrap());
        let metadata = json!({"title":"Song","artist":"Sky","album":"Night","duration_ms":1000,"extension":"flac"});
        let remote =
            Remote::from_metadata("music".into(), [1; 32], "song".into(), serde_json::from_value(metadata).unwrap());
        let stream = PlaylistTrack::Stream(Arc::new(remote));
        let catalog = Catalog::new(Arc::default());
        assert!(playlist_tracks_ready(std::slice::from_ref(&stream), None));
        assert!(!playlist_tracks_ready(&[stream.clone(), local.clone()], Some(&catalog)));
        let row: honeyamp_plugins::source::Item = serde_json::from_value(json!({
            "id":"song","kind":"track","title":"Song","play":true,"event_context":"start"
        }))
        .unwrap();
        let request = |tracks, rows| quick_play_request("music".into(), tracks, rows, None, None);
        assert!(matches!(request(vec![stream.clone()], vec![row.clone()]), Some(Request::Stream(_, None))));
        let rows = vec![row.clone(), row];
        assert!(request(vec![local.clone()], rows.clone()).is_none());
        let pending = PlaylistTrack::Provider { provider: "music".into(), id: "missing".into() };
        assert!(request(vec![local.clone(), pending], rows.clone()).is_none());
        let Some(Request::SourceTracks(_, None, tracks, 0, None)) = request(vec![local.clone(), stream], rows) else {
            panic!("expected a mixed queue");
        };
        assert_eq!(tracks[0], local);
        let PlaylistTrack::Stream(remote) = &tracks[1] else { panic!("expected a stream") };
        assert_eq!(remote.event_context.as_deref(), Some("start"));
    }

    #[test]
    fn quick_play_only_identifies_whole_album_and_playlist_replacements() {
        for kind in ["album", "playlist", "artist", "track"] {
            let item = serde_json::from_value(json!({"id":"detail","kind":kind,"title":"Title"})).unwrap();
            let expected = matches!(kind, "album" | "playlist").then_some("detail");
            assert_eq!(quick_play_detail(&item, None).as_deref(), expected);
            assert_eq!(quick_play_detail(&item, Some(Placement::Next)), None);
            assert_eq!(quick_play_detail(&item, Some(Placement::End)), None);
        }
    }

    #[test]
    fn only_direct_track_play_requests_an_artist_profile() {
        let mut item = serde_json::from_value(json!({
            "id":"song","kind":"track","title":"Song","artist_id":"sky","play":true
        }))
        .unwrap();
        assert_eq!(followup_artist(&item, None), Some("sky"));
        assert_eq!(followup_artist(&item, Some(Placement::Next)), None);
        assert_eq!(followup_artist(&item, Some(Placement::End)), None);
        item.radio_cursor = Some("radio".into());
        assert_eq!(followup_artist(&item, None), None);
        item.radio_cursor = None;
        item.artist_id = None;
        assert_eq!(followup_artist(&item, None), None);
    }

    #[test]
    fn quick_play_follows_the_selection_in_profile_order_without_duplicates() {
        let page = serde_json::from_value(json!({"items": [
            {"id":"two","kind":"track","title":"Two","artist_id":"sky","play":true},
            {"id":"song","kind":"track","title":"Song","play":true},
            {"id":"skip","kind":"track","title":"Other artist","artist_id":"sea","play":true},
            {"id":"two","kind":"track","title":"Two","play":true},
            {"id":"one","kind":"track","title":"One","play":true}
        ]}))
        .unwrap();
        let (rows, group) = artist_followups(page, "sky", "song", "Sky");
        assert_eq!(group.unwrap().name, "Sky");
        assert_eq!(rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), ["two", "one"]);
    }

    #[test]
    fn quick_play_groups_an_unlisted_selection_with_the_localized_artist_section() {
        let page = serde_json::from_value(json!({
            "heading":{"title":"Sky"},
            "sections":[{"title":"Популярные треки","start":0,"layout":"rows"}],
            "items":[{"id":"one","kind":"track","title":"One","play":true}]
        }))
        .unwrap();
        let (rows, group) = artist_followups(page, "sky", "other", "Sky & Sea");
        let group = group.unwrap();
        assert_eq!(group.name, "Sky");
        assert_eq!(group.subtitle.as_deref(), Some("Популярные треки"));
        assert_eq!(rows[0].id, "one");
    }

    #[test]
    fn quick_play_labels_the_tracks_instead_of_the_first_release_section() {
        let mut page: honeyamp_plugins::source::Page = serde_json::from_value(json!({
            "sections":[{"title":"Albums","start":0,"layout":"grid"},
                        {"title":"Popular tracks","start":1,"layout":"rows"},
                        {"title":"Guests","start":2,"layout":"rows"}],
            "items":[{"id":"album","kind":"album","title":"Album","open":true},
                     {"id":"one","kind":"track","title":"One","play":true},
                     {"id":"two","kind":"track","title":"Two","play":true}]
        }))
        .unwrap();
        assert_eq!(track_section(&page), None);
        page.items[2].play = false;
        let (_, group) = artist_followups(page, "sky", "other", "Sky");
        assert_eq!(group.unwrap().subtitle.as_deref(), Some("Popular tracks"));
    }

    #[test]
    fn quick_play_keeps_only_playable_tracks_in_profile_order() {
        let page = serde_json::from_value(serde_json::json!({"items": [
            {"id":"two","kind":"track","title":"Two","play":true},
            {"id":"skip","kind":"track","title":"Unavailable"},
            {"id":"one","kind":"track","title":"One","play":true},
            {"id":"album","kind":"album","title":"Album","open":true}
        ]}))
        .unwrap();
        let rows = artist_tracks(page);
        assert_eq!(rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), ["two", "one"]);
    }

    #[test]
    fn playlist_enqueues_wait_in_order_and_survive_a_jump() {
        use async_channel::TryRecvError;

        let mut order = PlaylistOrder::default();
        let (first, before, done) = order.reserve(Some(Placement::Next));
        assert!(before.is_none());
        let (second, before, next) = order.reserve(Some(Placement::End));
        let before = before.unwrap();
        assert_eq!(before.try_recv(), Err(TryRecvError::Empty));
        order.interrupt(false);
        assert!(!first.superseded());
        assert!(!second.superseded());
        drop(done);
        assert_eq!(before.try_recv(), Err(TryRecvError::Closed));
        let (third, before, _) = order.reserve(None);
        assert!(!third.superseded());
        third.accepted();
        assert!(second.superseded());
        drop(next);
        assert_eq!(before.unwrap().try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn playback_order_cancels_station_retries_and_earlier_play_requests() {
        let mut order = PlaylistOrder::default();
        let station = order.begin(None);
        let retry = station.clone();
        let enqueue = order.begin(Some(Placement::Next));
        assert!(!station.superseded());
        order.interrupt(false);
        assert!(station.superseded() && retry.superseded());
        assert!(!enqueue.superseded());

        let album = order.begin(None);
        let (playlist, _, _) = order.reserve(None);
        assert!(album.superseded());
        let track = order.begin(None);
        assert!(playlist.superseded());
        assert!(!track.superseded());
        order.interrupt(true);
        assert!(track.superseded() && enqueue.superseded());
    }

    #[test]
    fn playback_order_only_replaces_earlier_enqueues() {
        let mut order = PlaylistOrder::default();
        let old = order.begin(Some(Placement::Next));
        let album = order.begin(None);
        let new = order.begin(Some(Placement::End));
        assert!(!old.superseded());
        album.accepted();
        assert!(old.superseded());
        assert!(!new.superseded());
    }

    #[test]
    fn timed_out_playlist_request_cannot_replace_the_queue() {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        drop(receiver);
        assert!(!PlaylistOutcome::Accepted(4).respond(&Value::Null, sender));
    }

    #[test]
    fn envelope_validation_precedes_dispatch() {
        for (request, code) in [
            ("{}", "invalid_request"),
            (r#"{"api":2,"method":"command.run","id":"test"}"#, "unsupported_version"),
            (r#"{"api":1,"method":"unknown"}"#, "method_not_found"),
            (r#"{"api":1,"method":"command.run","params":[]}"#, "invalid_params"),
            (r#"{"api":1,"method":"api.info","id":{}}"#, "invalid_request"),
        ] {
            let Err(Reply::Ok(Some(text))) = parse(request) else { panic!("{request}") };
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value["error"]["code"], code);
            assert!(value.get("result").is_none());
            if code == "unsupported_version" {
                assert_eq!(value["id"], "test");
            }
        }
    }
}
