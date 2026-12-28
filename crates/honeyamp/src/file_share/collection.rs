//! Ordered ZIP copies and local imports. Only one track is in flight at a time.
use super::*;
use crate::{
    api,
    main_window::{setup, source::apply_row},
};
use gpui::AsyncApp;
use honeyamp_core::{
    catalog::Catalog,
    command::Command,
    keymap::Context as Keys,
    library::TrackKey,
    net::playback::Mp3Transfer,
    share_archive::{CollectionZip, portable_component},
    store::{Playlist, PlaylistTrack},
};
use honeyamp_plugins::source::{Item, Kind, Reply, Request};
use honeyamp_ui::context_menu::MenuItem;
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
enum Selection {
    Catalog(String),
    Playlist(Arc<Playlist>),
}

#[derive(Clone)]
struct Batch {
    title: String,
    playlist: bool,
    selection: Selection,
}

enum Row {
    Local(Box<TrackPlan>),
    Remote(String, Option<Box<Item>>),
}

fn selection(item: &Item) -> Batch {
    Batch {
        title: item.title.clone(),
        playlist: item.kind == Kind::Playlist,
        selection: Selection::Catalog(item.id.clone()),
    }
}

pub(crate) fn catalog(source: &api::SourceId, item: &Item, cx: &App) -> Vec<MenuItem> {
    selection(item).actions(Some(source.clone()), cx)
}

pub(crate) fn shortcut(
    source: &api::SourceId,
    item: &Item,
    save: bool,
    window: &Window,
    cx: &mut App,
) -> Option<Vec<MenuItem>> {
    if !item.open || !matches!(item.kind, Kind::Album | Kind::Playlist) {
        return None;
    }
    if save
        && item.kind == Kind::Playlist
        && !app::state(cx).config.library.playlists
        && remote::Export::new(source, cx).is_some()
    {
        playlists_disabled(window, cx);
        return None;
    }
    let batch = selection(item);
    remote::run_shortcut(source, save, window, cx, move |export, root, w, cx| batch.start(Some(export), root, w, cx))
}

fn saved(list: &Playlist) -> Batch {
    Batch { title: list.summary.name.clone(), playlist: true, selection: Selection::Playlist(Arc::new(list.clone())) }
}

fn export_source(list: &Playlist, cx: &App) -> io::Result<Option<api::SourceId>> {
    playlist_source(list.entries.iter().map(|entry| &entry.track), |id| playlist_export(id, cx))
}

pub(crate) fn playlist_commands(list: &Playlist, cx: &App) -> &'static [Command] {
    if list.entries.is_empty() {
        return &[];
    }
    match export_source(list, cx) {
        Ok(Some(_)) => &[Command::CopyFile, Command::Download],
        Ok(None) => &[Command::CopyFile],
        Err(_) => &[],
    }
}

pub(crate) fn playlist(list: &Playlist, cx: &App) -> Vec<MenuItem> {
    let Ok(source) = export_source(list, cx) else { return vec![] };
    saved(list).actions(source, cx)
}

pub(crate) fn playlist_shortcut(list: &Playlist, save: bool, w: &Window, cx: &mut App) -> Option<Vec<MenuItem>> {
    if list.entries.is_empty() {
        return None;
    }
    match export_source(list, cx) {
        Ok(Some(source)) => {
            let batch = saved(list);
            return remote::run_shortcut(&source, save, w, cx, move |export, root, w, cx| {
                batch.start(Some(export), root, w, cx)
            });
        }
        Ok(None) if !save => saved(list).start(None, None, w, cx),
        Ok(None) => {}
        Err(_) => notice(w.window_handle(), ToastText::Error(export_unavailable(cx).into()), cx),
    }
    None
}

pub(crate) fn export_unavailable(cx: &App) -> &'static str {
    if setup::plugin_network(cx).allowed() { tr("plugins-stream-unavailable") } else { tr("plugins-source-offline") }
}

fn provider(track: &PlaylistTrack) -> Option<&str> {
    match track {
        PlaylistTrack::Provider { provider, .. } => Some(provider),
        PlaylistTrack::Stream(track) => Some(&track.provider),
        PlaylistTrack::Local(_) => None,
    }
}

fn playlist_export(provider: &str, cx: &App) -> Option<api::SourceId> {
    if !setup::plugin_network(cx).allowed() {
        return None;
    }
    api::playlist_export_source(provider, cx)
}

// A bare reference uses the approved package. A saved stream pins its own digest.
fn track_id<'a>(track: &'a PlaylistTrack, source: &api::SourceId) -> Option<&'a str> {
    match track {
        PlaylistTrack::Provider { provider, id } if provider == &source.0 => Some(id),
        PlaylistTrack::Stream(t) if t.provider == source.0 && t.digest == source.1 => Some(&t.id),
        _ => None,
    }
}

pub(crate) fn playlist_row<'a>(track: &'a PlaylistTrack, cx: &App) -> Option<(api::SourceId, &'a str)> {
    let source = playlist_export(provider(track)?, cx)?;
    let id = track_id(track, &source)?;
    Some((source, id))
}

pub(crate) fn row_actions(track: &PlaylistTrack, context: Option<Keys>, cx: &App) -> Vec<MenuItem> {
    let Some((source, id)) = playlist_row(track, cx) else { return Vec::new() };
    let Some(export) = remote::Export::new(&source, cx) else { return Vec::new() };
    let id = id.to_owned();
    remote::menu(
        "source-export-copy",
        context,
        move |root, w, cx| start_row(export.clone(), id.clone(), root, w, cx),
        cx,
    )
}

pub(crate) fn row_shortcut(
    source: &api::SourceId,
    track: &str,
    save: bool,
    w: &Window,
    cx: &mut App,
) -> Option<Vec<MenuItem>> {
    let id = track.to_owned();
    remote::run_shortcut(source, save, w, cx, move |export, root, w, cx| start_row(export, id, root, w, cx))
}

fn start_row(export: remote::Export, id: String, root: Option<PathBuf>, w: &Window, cx: &mut App) {
    if source_changed(&export, cx) {
        return notice(w.window_handle(), ToastText::Error(export_unavailable(cx).into()), cx);
    }
    remote::start(export, id, root, w, cx)
}

fn playlist_source<'a>(
    mut tracks: impl Iterator<Item = &'a PlaylistTrack>,
    approved: impl FnOnce(&str) -> Option<api::SourceId>,
) -> io::Result<Option<api::SourceId>> {
    let Some(first) = tracks.find(|t| !matches!(t, PlaylistTrack::Local(_))) else { return Ok(None) };
    let source = provider(first).and_then(approved).ok_or_else(failed)?;
    for track in std::iter::once(first).chain(tracks) {
        if !matches!(track, PlaylistTrack::Local(_)) && track_id(track, &source).is_none() {
            return Err(failed());
        }
    }
    Ok(Some(source))
}

fn source_changed(export: &remote::Export, cx: &App) -> bool {
    api::playlist_export_source(&export.source.0, cx).as_ref() != Some(&export.source)
}

fn failed() -> io::Error {
    io::Error::other("collection export failed")
}

fn playlists_disabled(w: &Window, cx: &mut App) {
    let label = format!(
        "{} {} → {} → {}",
        tr("source-export-playlists-off"),
        tr("settings-title"),
        tr("settings-section-queue"),
        tr("settings-playlists")
    );
    notice(w.window_handle(), ToastText::Error(label.into()), cx);
}

pub(super) fn summary(label: &str, skipped: usize) -> String {
    if skipped == 0 { label.to_owned() } else { format!("{label} · {} {skipped}", tr("collection-skipped")) }
}

impl Batch {
    fn actions(self, source: Option<api::SourceId>, cx: &App) -> Vec<MenuItem> {
        let copy = if self.playlist { "playlist-zip" } else { "app-album-zip" };
        if let Some(source) = source {
            let Some(export) = remote::Export::new(&source, cx) else { return vec![] };
            let disabled = self.playlist && !app::state(cx).config.library.playlists;
            let mut items = remote::menu(
                copy,
                Some(Keys::Global),
                move |root, w, cx| self.clone().start(Some(export.clone()), root, w, cx),
                cx,
            );
            if disabled {
                items.truncate(1);
                items.push(MenuItem::new(tr("source-export-save"), None, |w, cx| playlists_disabled(w, cx)));
            }
            items
        } else {
            let hint = crate::main_window::mouse::shortcut_hint(cx, Keys::Global, &Command::CopyFile);
            vec![MenuItem::new(tr(copy), hint, move |w, cx| self.clone().start(None, None, w, cx))]
        }
    }

    fn copy_item(&self, export: Option<remote::Export>) -> Option<CopyItem> {
        Some(match &self.selection {
            Selection::Catalog(id) => CopyItem::Service {
                export: export?,
                kind: if self.playlist { Kind::Playlist } else { Kind::Album },
                id: id.clone(),
            },
            Selection::Playlist(list) => {
                CopyItem::Playlist { export, id: list.summary.id, revision: list.summary.revision }
            }
        })
    }

    fn start(self, export: Option<remote::Export>, root: Option<PathBuf>, w: &Window, cx: &mut App) {
        let owner = w.window_handle();
        let saving_playlist = self.playlist && root.is_some();
        if saving_playlist && !app::state(cx).config.library.playlists {
            return playlists_disabled(w, cx);
        }
        let online = setup::plugin_network(cx);
        let from_playlist = matches!(self.selection, Selection::Playlist(_));
        if export.as_ref().is_some_and(|export| {
            !online.allowed() || export.folder(cx).is_none() || (from_playlist && source_changed(export, cx))
        }) {
            return notice(owner, ToastText::Error(tr("collection-failed").into()), cx);
        }
        if root.is_some() {
            cx.global_mut::<FileShare>().item = None;
        } else if let Some(item) = self.copy_item(export.clone())
            && reuse_copy(item, w, cx)
        {
            return;
        }
        let (id, cancel) = begin_copy(owner, tr("collection-preparing"), cx);
        #[cfg(not(target_os = "linux"))]
        let generation = clipboard::generation();
        let mut job =
            Job { id, cancel, root, export, from_playlist, saving_playlist, online, changed: false, skipped: 0 };
        cx.spawn(async move |cx| {
            let mut runner = cx.clone();
            let result = await_copy(id, job.run(self, &mut runner), cx).await;
            cx.update(|cx| {
                let summary = |label: &str| summary(label, job.skipped);
                if job.changed {
                    rescan(cx);
                }
                if !is_working(id, cx) {
                    return;
                }
                let recipient = cx.global::<FileShare>().owner.unwrap_or(owner);
                match result {
                    Ok(Some(_)) if job.check(cx).is_err() => {
                        notice(recipient, ToastText::Error(summary(tr("collection-failed")).into()), cx)
                    }
                    Ok(None) => notice(recipient, ToastText::Note(summary(tr("source-export-saved")).into()), cx),
                    Ok(Some(file)) => {
                        #[cfg(not(target_os = "linux"))]
                        let mut file = file;
                        #[cfg(not(target_os = "linux"))]
                        if generation.is_some()
                            && owner
                                .update(cx, |_, window, _| file.publish(window, generation))
                                .is_ok_and(|r| r.is_ok())
                        {
                            return notice(recipient, ToastText::Note(file.copied()), cx);
                        }
                        replace(recipient, Feedback::Ready { file, failed: false }, cx);
                    }
                    Err(error) => {
                        let label = remote::failure_label(&error, job.root.as_deref(), "collection-failed", cx);
                        notice(recipient, ToastText::Error(summary(&label).into()), cx)
                    }
                }
            });
        })
        .detach();
    }
}

struct Job {
    id: u64,
    cancel: Arc<AtomicBool>,
    root: Option<PathBuf>,
    export: Option<remote::Export>,
    from_playlist: bool,
    saving_playlist: bool,
    online: setup::Online,
    changed: bool,
    skipped: usize,
}

fn rescan(cx: &mut App) -> bool {
    let scan = player::PlayerCommand::new(Command::Rescan).expect("player command");
    player::with(cx, |p, cx| p.run(scan, cx)).is_ok()
}

impl Job {
    fn check(&self, cx: &App) -> io::Result<Option<String>> {
        if self.cancel.load(Ordering::Acquire)
            || (self.saving_playlist && !app::state(cx).config.library.playlists)
            || !is_working(self.id, cx)
            || self.root.as_ref().is_some_and(|p| !app::state(cx).config.library.roots.contains(p))
        {
            return Err(failed());
        }
        let Some(export) = &self.export else { return Ok(None) };
        if !self.online.allowed() || (self.from_playlist && source_changed(export, cx)) {
            return Err(failed());
        }
        export.folder(cx).map(Some).ok_or_else(failed)
    }

    async fn rows(&mut self, selection: Selection, cx: &mut AsyncApp) -> io::Result<Vec<Row>> {
        let mut rows = Vec::new();
        match selection {
            Selection::Catalog(id) => {
                let source = &self.export.as_ref().ok_or_else(failed)?.source;
                let mut seen = HashSet::new();
                let mut cursor = None;
                loop {
                    let request = Request::Detail { id: id.clone(), cursor };
                    let fetch = cx.update(|cx| {
                        self.check(cx)?;
                        let task = api::source_job(source.clone(), request, None, cx);
                        Ok::<_, io::Error>(cx.background_spawn(async move { task() }))
                    })?;
                    let Reply::Page(page) = fetch.await.map_err(|_| failed())? else { return Err(failed()) };
                    for row in page.items.into_iter().filter(|row| row.kind == Kind::Track) {
                        if row.play {
                            rows.push(Row::Remote(row.id.clone(), Some(Box::new(row))));
                        } else {
                            self.skipped += 1;
                        }
                    }
                    let Some(next) = page.next_cursor else { break };
                    if !seen.insert(next.clone()) || seen.len() > 10_000 {
                        return Err(failed());
                    }
                    cursor = Some(next);
                }
            }
            Selection::Playlist(list) => {
                let catalog =
                    cx.update(|cx| player::with(cx, |p, _| p.snapshot()).map(|s| s.catalog)).ok_or_else(failed)?;
                for (index, e) in list.entries.iter().enumerate() {
                    rows.push(match &e.track {
                        PlaylistTrack::Local(k) => Row::Local(Box::new(
                            catalog
                                .playlist_track(*k)
                                .and_then(|id| TrackPlan::new(catalog.library(), id))
                                .ok_or_else(|| remote::missing_track(index + 1))?,
                        )),
                        PlaylistTrack::Provider { id, .. } => Row::Remote(id.clone(), None),
                        PlaylistTrack::Stream(t) => Row::Remote(t.id.clone(), None),
                    });
                }
            }
        }
        if rows.is_empty() {
            return Err(failed());
        }
        Ok(rows)
    }

    async fn run(&mut self, batch: Batch, cx: &mut AsyncApp) -> io::Result<Option<FileToShare>> {
        let folder = cx.update(|cx| self.check(cx))?;
        let library = if let Some(root) = self.root.clone() {
            let folder = folder.ok_or_else(failed)?;
            let prepared = cx.update(|cx| remote::LibraryFolder::prepare(root, folder, cx)).await?;
            cx.update(|cx| self.check(cx))?;
            Some(prepared)
        } else {
            None
        };
        let rows = self.rows(batch.selection, cx).await?;
        let cache = cx.update(|cx| player::with(cx, |p, _| p.media_cache()));
        let mut saved = Vec::new();
        let mut known = HashMap::<String, PathBuf>::new();
        cx.update(|cx| self.check(cx))?;
        let mut output = if let Some(folder) = library {
            Output::Library(folder)
        } else {
            let title = batch.title.clone();
            cx.background_spawn(async move { Output::zip(&title, batch.playlist) }).await?
        };
        let total = rows.len();
        for (index, row) in rows.into_iter().enumerate() {
            cx.update(|cx| {
                self.check(cx)?;
                let progress = format!("{}  {} / {total}", tr("collection-preparing"), index + 1);
                cx.global_mut::<FileShare>().update_progress(self.id, progress.into());
                Ok::<_, io::Error>(())
            })?;
            if self.root.is_some()
                && let Row::Remote(id, _) = &row
                && let Some(path) = known.get(id)
            {
                saved.push(path.clone());
                continue;
            }
            let export = self.export.clone();
            let online = self.online.clone();
            let cancel = self.cancel.clone();
            let cache = cache.clone();
            let (next, path, skipped) = cx
                .background_spawn(async move {
                    let stopped = || cancel.load(Ordering::Acquire);
                    if stopped() {
                        return Err(failed());
                    }
                    let path = match row {
                        Row::Local(plan) => {
                            if let Output::Zip { archive, .. } = &mut output {
                                let name = plan.path().file_name().ok_or_else(failed)?.to_string_lossy();
                                archive.add(&name, |out| {
                                    plan.archive(out, stopped).map_err(|error| {
                                        if error.kind() == io::ErrorKind::NotFound {
                                            remote::missing_track(index + 1)
                                        } else {
                                            error
                                        }
                                    })
                                })?;
                            }
                            Some((None, plan.path().to_owned()))
                        }
                        Row::Remote(id, row) => {
                            let export = export.ok_or_else(failed)?;
                            if let Output::Library(folder) = &output {
                                folder.check()?;
                            }
                            let mut transfer = match Mp3Transfer::open(
                                export.source,
                                export.session,
                                id.clone(),
                                cache,
                                move || online.allowed(),
                                cancel.clone(),
                                |track| {
                                    if let Some(row) = row {
                                        apply_row(track, *row);
                                    }
                                },
                            ) {
                                Ok(t) => t,
                                Err(e) if e.kind() == io::ErrorKind::Unsupported => return Ok((output, None, true)),
                                Err(e) => return Err(e),
                            };
                            let t = transfer.track();
                            match &mut output {
                                Output::Library(folder) => {
                                    let (base, name) = remote::destination(&folder.ensure(&cancel)?, t)?;
                                    let target = base.join(&name);
                                    match target.symlink_metadata() {
                                        Ok(meta) if meta.is_file() && meta.len() > 0 => {
                                            verify_existing(&target, |out| transfer.write(out))
                                                .map_err(|error| remote::existing_file_error(error, &name))?;
                                        }
                                        Ok(_) => return Err(remote::conflict(&name)),
                                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                                            remote::save(&base, &name, |out| transfer.write(out), &cancel)?
                                        }
                                        Err(e) => return Err(e),
                                    }
                                    Some((Some(id), folder.indexed_file(&target)?))
                                }
                                Output::Zip { archive, .. } => {
                                    let name = remote::filename(&t.artist, &t.album, &t.title, t.number, t.disc, &t.id);
                                    archive.add(&name, |out| transfer.write(out))?;
                                    None
                                }
                            }
                        }
                    };
                    Ok::<_, io::Error>((output, path, false))
                })
                .await?;
            output = next;
            if skipped {
                self.skipped += 1;
                // Unavailable tracks have no download to space out requests.
                cx.background_executor().timer(Duration::from_millis(250)).await;
                continue;
            }
            if let Some((id, path)) = path {
                if let Some(id) = id {
                    self.changed = true;
                    known.insert(id, path.clone());
                }
                saved.push(path);
            }
        }
        cx.update(|cx| self.check(cx))?;
        match output {
            Output::Zip { archive, path, dir } => {
                let skipped = self.skipped;
                cx.background_spawn(async move {
                    archive.finish(batch.playlist)?;
                    let kind = if batch.playlist {
                        SharedFile::PlaylistZip { skipped }
                    } else {
                        SharedFile::AlbumZip { skipped }
                    };
                    FileToShare::temporary(path, kind, dir).map(Some)
                })
                .await
            }
            Output::Library(_) => {
                if saved.is_empty() || !cx.update(rescan) {
                    return Err(failed());
                }
                self.changed = false;
                if batch.playlist {
                    self.import(batch.title, saved, cx).await?;
                }
                Ok(None)
            }
        }
    }
}

// A matching filename does not establish that the playlist refers to this recording.
// Compare the complete tagged export without buffering a second track or overwriting the first.
struct Existing(io::BufReader<fs::File>);

impl io::Write for Existing {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        use io::BufRead;
        let bytes = self.0.fill_buf()?;
        let n = bytes.len().min(data.len());
        if (n == 0 && !data.is_empty()) || data[..n] != bytes[..n] {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.0.consume(n);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn verify_existing(path: &Path, write: impl FnOnce(&mut Existing) -> io::Result<()>) -> io::Result<()> {
    use io::BufRead;
    let mut existing = Existing(io::BufReader::new(fs::File::open(path)?));
    write(&mut existing)?;
    if !existing.0.fill_buf()?.is_empty() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(())
}

enum Output {
    Library(remote::LibraryFolder),
    Zip { archive: Box<CollectionZip>, path: PathBuf, dir: TempDir },
}
impl Output {
    fn zip(title: &str, playlist: bool) -> io::Result<Self> {
        let base = archive_dir().ok_or_else(failed)?;
        fs::create_dir_all(&base)?;
        let dir = private_directory(&base, ALBUM_ARCHIVE_PREFIX)?;
        let path = dir
            .path()
            .join(format!("{}.zip", portable_component(title, 150, if playlist { "Playlist" } else { "Album" })));
        let archive = Box::new(CollectionZip::new(&path)?);
        Ok(Self::Zip { archive, path, dir })
    }
}

impl Job {
    async fn import(&self, title: String, paths: Vec<PathBuf>, cx: &mut AsyncApp) -> io::Result<()> {
        let mut previous = None;
        let paths = Arc::new(paths);
        for _ in 0..300 {
            let catalog = cx.update(|cx| {
                self.check(cx)?;
                player::with(cx, |p, _| p.snapshot()).map(|s| s.catalog).ok_or_else(failed)
            })?;
            if previous.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &catalog)) {
                let snapshot = catalog.clone();
                let paths = paths.clone();
                let cancel = self.cancel.clone();
                let tracks = cx.background_spawn(async move { scanned_keys(&snapshot, &paths, &cancel) }).await?;
                previous = Some(catalog.clone());
                if let Some(tracks) = tracks {
                    let current = cx.update(|cx| {
                        self.check(cx)?;
                        Ok::<_, io::Error>(
                            player::with(cx, |p, _| p.snapshot()).is_some_and(|s| Arc::ptr_eq(&s.catalog, &catalog)),
                        )
                    })?;
                    if !current {
                        continue;
                    }
                    let cancel = self.cancel.clone();
                    cx.background_spawn(async move {
                        let mut store = honeyamp_core::store::UserStore::open_with_patience(
                            &paths::user_store_file().ok_or_else(failed)?,
                            Duration::from_millis(500),
                        )
                        .map_err(|_| failed())?;
                        store
                            .playlists(true)
                            .import_scanned(&title, &tracks, || cancel.load(Ordering::Acquire))
                            .map_err(|_| failed())?
                            .map(|_| ())
                            .ok_or_else(failed)
                    })
                    .await?;
                    cx.update(|cx| {
                        api::playlists_changed(cx);
                        player::with(cx, |p, _| p.playlists_changed());
                    });
                    return Ok(());
                }
            }
            cx.background_executor().timer(Duration::from_millis(200)).await;
        }
        Err(failed())
    }
}

// A matching track key in another root can point at a different recording.
fn scanned_keys(catalog: &Catalog, paths: &[PathBuf], cancel: &AtomicBool) -> io::Result<Option<Vec<TrackKey>>> {
    let library = catalog.library();
    let mut wanted: HashSet<_> = paths.iter().map(PathBuf::as_path).collect();
    let names = wanted.iter().filter_map(|path| path.file_name()).collect::<HashSet<_>>();
    let mut keys = HashMap::new();
    for id in library.albums.iter().flat_map(|a| a.track_ids()) {
        if cancel.load(Ordering::Relaxed) {
            return Err(failed());
        }
        let track = library.track(id).ok_or_else(failed)?;
        if !names.contains(std::ffi::OsStr::new(&track.file_name)) {
            continue;
        }
        let Some(path) = library.track_path(id) else { continue };
        if !wanted.remove(path.as_path()) {
            continue;
        }
        if !catalog.is_reachable(&path) || FileStamp::from_metadata(&path.symlink_metadata()?) != track.stamp {
            return Ok(None);
        }
        let chosen = catalog.playlist_track(track.key).ok_or_else(failed)?;
        if chosen != id {
            let other = library.track_path(chosen).ok_or_else(failed)?;
            if !catalog.is_reachable(&other) {
                return Err(failed());
            }
            compare_copies(&path, &other, cancel)
                .map_err(|error| remote::other_copy_error(error, &other, &library.roots))?;
        }
        keys.insert(path, track.key);
        if wanted.is_empty() {
            break;
        }
    }
    Ok(paths.iter().map(|p| keys.get(p).copied()).collect())
}

fn compare_copies(saved: &Path, chosen: &Path, cancel: &AtomicBool) -> io::Result<()> {
    use io::{Read, Write};
    let mut input = fs::File::open(saved)?;
    let mut buffer = vec![0; 64 * 1024];
    verify_existing(chosen, |output| {
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(failed());
            }
            let size = input.read(&mut buffer)?;
            if size == 0 {
                return Ok(());
            }
            output.write_all(&buffer[..size])?;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_import_matches_the_scanned_root_after_a_download() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Music");
        #[cfg(unix)]
        {
            let disk = temp.path().join("Disk");
            fs::create_dir(&disk).unwrap();
            std::os::unix::fs::symlink(disk, &root).unwrap();
        }
        #[cfg(windows)]
        fs::create_dir(&root).unwrap();
        let mut folder = remote::LibraryFolder::new(&root, "Example Music".into(), &Default::default()).unwrap();
        assert!(!root.join("Example Music").exists());
        assert_eq!(folder.ensure(&AtomicBool::new(true)).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(!root.join("Example Music").exists());
        let path = folder.ensure(&AtomicBool::new(false)).unwrap();
        assert_eq!(path, root.canonicalize().unwrap().join("Example Music"));
        let album = path.join("Band").join("Album");
        fs::create_dir_all(&album).unwrap();
        let file = album.join("Song.mp3");
        fs::write(&file, b"example").unwrap();
        let indexed = folder.indexed_file(&file).unwrap();
        assert_eq!(indexed, std::path::absolute(root).unwrap().join("Example Music/Band/Album/Song.mp3"));
        assert_eq!(fs::read(indexed).unwrap(), b"example");
        assert!(folder.indexed_file(&temp.path().join("outside.mp3")).is_err());
    }

    #[test]
    fn identical_export_names_cannot_substitute_another_recording() {
        use io::Write;
        let root = tempfile::tempdir().unwrap();
        let name = remote::filename("Band", "Record", "Song", None, None, "same-id");
        let target = root.path().join(name);
        let original = vec![42u8; 20_000];
        fs::write(&target, &original).unwrap();
        verify_existing(&target, |out| out.write_all(&original)).unwrap();
        for other in [vec![1u8; 20_000], vec![42; 19_999], vec![42; 20_001]] {
            let error = verify_existing(&target, |out| out.write_all(&other)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(fs::read(target).unwrap(), original);
    }

    #[test]
    fn prepared_copies_belong_to_one_item_revision_and_account() {
        use honeyamp_core::store::PlaylistSummary;
        let export = remote::Export { source: ("music".into(), [1; 32]), session: 11 };
        let other = remote::Export { session: 12, ..export.clone() };
        let changed = remote::Export { source: ("music".into(), [2; 32]), ..export.clone() };
        let mut batch = Batch { title: "Record".into(), playlist: false, selection: Selection::Catalog("one".into()) };
        let album = batch.copy_item(Some(export.clone()));
        assert!(album.is_some() && album == batch.copy_item(Some(export.clone())));
        assert!(album != batch.copy_item(Some(other.clone())));
        assert!(album != batch.copy_item(Some(changed)));
        let track = CopyItem::Service { export: export.clone(), kind: Kind::Track, id: "one".into() };
        assert!(album.as_ref() != Some(&track));
        batch.playlist = true;
        assert!(album != batch.copy_item(Some(export.clone())));
        let mut list = Playlist {
            summary: PlaylistSummary { id: 8, revision: 1, name: "Mix".into(), entry_count: 0 },
            entries: vec![],
        };
        let local = saved(&list).copy_item(None);
        assert!(local.is_some() && local == saved(&list).copy_item(None));
        let mixed = saved(&list).copy_item(Some(export.clone()));
        assert!(mixed != local);
        assert!(mixed != saved(&list).copy_item(Some(other)));
        list.summary.revision += 1;
        assert!(mixed != saved(&list).copy_item(Some(export)));
        assert!(local != saved(&list).copy_item(None));
    }

    #[test]
    fn playlist_export_pins_one_package_and_keeps_local_copies_independent() {
        use honeyamp_core::net::playback::Remote;
        let local = PlaylistTrack::Local(honeyamp_core::library::TrackKey::from_names("Band", "Album", 1, None, "A"));
        let reference = PlaylistTrack::Provider { provider: "music".into(), id: "two".into() };
        let metadata =
            serde_json::json!({"title":"Song","artist":"Sky","album":"Night","duration_ms":1000,"extension":"mp3"});
        let stream = PlaylistTrack::Stream(Arc::new(Remote::from_metadata(
            "music".into(),
            [1; 32],
            "three".into(),
            serde_json::from_value(metadata).unwrap(),
        )));
        let package = ("music".to_owned(), [1; 32]);
        assert_eq!(track_id(&local, &package), None);
        assert_eq!(track_id(&reference, &package), Some("two"));
        assert_eq!(track_id(&stream, &package), Some("three"));
        let updated = ("music".to_owned(), [2; 32]);
        assert_eq!(track_id(&stream, &updated), None);
        assert_eq!(track_id(&reference, &updated), Some("two"));
        let other = ("other".to_owned(), [1; 32]);
        assert_eq!(track_id(&reference, &other), None);
        assert_eq!(track_id(&stream, &other), None);
        let selected = Some(package);
        assert_eq!(playlist_source([&local].into_iter(), |_| panic!("local export needs no service")).unwrap(), None);
        assert!(playlist_source([&reference].into_iter(), |_| None).is_err());
        let mixed = [&local, &reference, &stream];
        assert_eq!(
            playlist_source(mixed.into_iter(), |provider| {
                assert_eq!(provider, "music");
                selected.clone()
            })
            .unwrap(),
            selected
        );
        assert!(playlist_source(mixed.into_iter(), |_| Some(updated)).is_err());
        let other = PlaylistTrack::Provider { provider: "other".into(), id: "two".into() };
        assert!(playlist_source([&stream, &other].into_iter(), |_| selected).is_err());
    }

    #[test]
    fn duplicate_tracks_in_another_root_must_be_identical() {
        let temp = tempfile::tempdir().unwrap();
        let saved = temp.path().join("saved");
        let primary = temp.path().join("primary");
        let data = vec![7; 128 * 1024 + 1];
        fs::write(&saved, &data).unwrap();
        fs::write(&primary, &data).unwrap();
        let running = AtomicBool::new(false);
        compare_copies(&saved, &primary, &running).unwrap();
        assert!(compare_copies(&saved, &primary, &AtomicBool::new(true)).is_err());
        let mut other = data.clone();
        *other.last_mut().unwrap() = 9;
        fs::write(&primary, &other).unwrap();
        assert_eq!(compare_copies(&saved, &primary, &running).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&primary).unwrap(), other);
        assert_eq!(fs::read(&saved).unwrap(), data);
    }
}
