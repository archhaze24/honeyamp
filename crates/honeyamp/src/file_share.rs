//! File clipboard actions and background preparation of audio copies and ZIPs.

pub(crate) mod collection;
pub(crate) mod remote;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use std::{fs, io};

use futures_util::future::{Either, select};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Global, Rgba, SharedString, Window, div, prelude::*, px,
};
use honeyamp_core::library::FileStamp;
use honeyamp_core::{
    paths,
    share_archive::{ArchiveError, TrackPlan},
};
use honeyamp_i18n::tr;
use honeyamp_ui::controls::{Button, IconButton, Tooltip, palette};
use honeyamp_ui::icon::Icon;
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::theme;
use honeyamp_ui::toast::{Toast, ToastText};
use tempfile::TempDir;

use crate::app;
use crate::player::{self, Pick, ShareArchive, ShareItem};

#[cfg(target_os = "linux")]
use crate::platform::linux_file_clipboard as clipboard;
#[cfg(target_os = "macos")]
use crate::platform::macos::file_clipboard as clipboard;
#[cfg(windows)]
use crate::platform::windows::file_clipboard as clipboard;

const TRACK_PREFIX: &str = "track-";
const ALBUM_ARCHIVE_PREFIX: &str = "album-";
const ARTIST_ARCHIVE_PREFIX: &str = "artist-";
const ARCHIVE_GRACE: Duration = Duration::from_secs(24 * 60 * 60);
const SHOW_PROGRESS_AFTER: Duration = Duration::from_millis(120);
const NOTICE_TIME: Duration = Duration::from_secs(3);

enum SharedFile {
    Audio,
    OriginalFallback,
    AlbumZip { skipped: usize },
    PlaylistZip { skipped: usize },
    ArtistZip { skipped: Vec<String> },
}

enum Source {
    Original,
    CheckedOriginal(Arc<TrackPlan>),
    Temporary(TempDir, FileStamp),
    Revealed(Option<FileStamp>),
}

struct FileToShare {
    path: PathBuf,
    kind: SharedFile,
    source: Source,
}

impl FileToShare {
    fn temporary(path: PathBuf, kind: SharedFile, directory: TempDir) -> io::Result<Self> {
        let stamp = FileStamp::from_metadata(&path.symlink_metadata()?);
        Ok(Self { path, kind, source: Source::Temporary(directory, stamp) })
    }

    fn original(path: PathBuf, plan: Option<Arc<TrackPlan>>) -> Self {
        Self { path, kind: SharedFile::Audio, source: plan.map_or(Source::Original, Source::CheckedOriginal) }
    }

    fn is_zip(&self) -> bool {
        matches!(self.kind, SharedFile::PlaylistZip { .. } | SharedFile::AlbumZip { .. } | SharedFile::ArtistZip { .. })
    }

    // A ready button can outlive the file it refers to. In particular,
    // a failed tag export leaves the original in the library, still editable.
    fn available(&self) -> bool {
        match &self.source {
            Source::CheckedOriginal(plan) => plan.original_unchanged(),
            Source::Revealed(None) => false,
            Source::Temporary(_, stamp) | Source::Revealed(Some(stamp)) => self
                .path
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_file() && FileStamp::from_metadata(&metadata) == *stamp),
            Source::Original => self.path.is_file(),
        }
    }

    fn keep(&mut self) {
        self.keep_at(SystemTime::now());
    }

    fn keep_at(&mut self, copied: SystemTime) {
        if !matches!(self.source, Source::Temporary(..) | Source::Revealed(_)) {
            return;
        }
        // Show and Copy can be a day apart. Start the grace period again
        // without ever refreshing the timestamp of a library original.
        if let Ok(file) = fs::File::options().write(true).open(&self.path) {
            let _ = file.set_modified(copied);
        }
        let next =
            Source::Revealed(self.path.symlink_metadata().ok().map(|metadata| FileStamp::from_metadata(&metadata)));
        if let Source::Temporary(directory, _) = std::mem::replace(&mut self.source, next) {
            let _ = directory.keep();
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn publish(&mut self, window: &Window, generation: Option<u64>) -> Result<(), String> {
        if generation.is_some() && !self.available() {
            return Err(tr("card-missing").into());
        }
        clipboard::write_file(&self.path, window, generation)?;
        self.keep();
        Ok(())
    }

    fn copied(&self) -> SharedString {
        self.with_skipped(match self.kind {
            SharedFile::Audio => tr("card-copied"),
            SharedFile::OriginalFallback => tr("card-copied-original"),
            SharedFile::AlbumZip { .. } => tr("card-copied-album"),
            SharedFile::PlaylistZip { .. } => tr("card-clipboard"),
            SharedFile::ArtistZip { .. } => tr("card-copied-artist"),
        })
    }

    fn with_skipped(&self, label: &str) -> SharedString {
        if let SharedFile::AlbumZip { skipped } | SharedFile::PlaylistZip { skipped } = self.kind {
            return collection::summary(label, skipped).into();
        }
        if let SharedFile::ArtistZip { skipped } = &self.kind
            && !skipped.is_empty()
        {
            // A large offline drive can account for thousands of missing albums.
            if skipped.len() > 5 || skipped.iter().map(String::len).sum::<usize>() > 200 {
                return honeyamp_i18n::format(
                    "card-skipped-many",
                    &[("label", label.into()), ("count", skipped.len().into())],
                )
                .into();
            }
            let titles = skipped.join(", ").replace(['\n', '\r'], " ");
            return match skipped.len() {
                1 => {
                    honeyamp_i18n::format("card-skipped", &[("label", label.into()), ("titles", titles.into())]).into()
                }
                count => honeyamp_i18n::format(
                    "card-skipped-list",
                    &[("label", label.into()), ("count", count.into()), ("titles", titles.into())],
                )
                .into(),
            };
        }
        label.to_owned().into()
    }
}

enum Feedback {
    Working { label: SharedString, cancelled: Arc<AtomicBool> },
    Ready { file: FileToShare, failed: bool },
    Notice(ToastText),
}

// Scope a repeated copy shortcut to the same selection and sign-in.
// None covers saves to disk and errors. Neither can publish a previous copy.
#[derive(PartialEq, Eq)]
enum CopyItem {
    Local(ShareItem),
    Service { export: remote::Export, kind: honeyamp_plugins::source::Kind, id: String },
    Playlist { export: Option<remote::Export>, id: i64, revision: i64 },
}

#[derive(Default)]
pub(crate) struct FileShare {
    id: u64,
    owner: Option<AnyWindowHandle>,
    item: Option<CopyItem>,
    held_key: Option<(AnyWindowHandle, String)>,
    feedback: Option<Feedback>,
    message: Option<Message>,
}

impl Global for FileShare {}

impl FileShare {
    fn ready_row(&self) -> bool {
        matches!(self.message, Some(Message::Ready { .. }))
    }

    // A fast batch can finish before the progress delay. Keep its count
    // without replacing a pending ready row or flashing a Cancel button.
    fn update_progress(&mut self, id: u64, progress: SharedString) {
        if self.id == id
            && let Some(Feedback::Working { label, .. }) = &mut self.feedback
        {
            *label = progress;
            if matches!(self.message, Some(Message::Working(_))) {
                self.show_progress(id);
            }
        }
    }

    fn show_progress(&mut self, id: u64) {
        if self.id == id
            && let Some(Feedback::Working { label, .. }) = &self.feedback
        {
            self.message = Some(Message::Working(label.clone()));
        }
    }
}

pub(crate) fn install(cx: &mut App) {
    cx.set_global(FileShare::default());
    cx.background_spawn(async {
        if let Some(directory) = archive_dir() {
            expire_archives(&directory, SystemTime::now());
        }
    })
    .detach();
}

pub(crate) fn claim_file_key(key: &str, window: &Window, cx: &mut App) -> bool {
    let handle = window.window_handle();
    let share = cx.global_mut::<FileShare>();
    if share.held_key.as_ref().is_some_and(|(owner, pressed)| *owner == handle && key.eq_ignore_ascii_case(pressed)) {
        return false;
    }
    share.held_key = Some((handle, key.to_owned()));
    true
}

pub(crate) fn release_file_key(key: Option<&str>, window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    if cx
        .global::<FileShare>()
        .held_key
        .as_ref()
        .is_some_and(|(owner, pressed)| *owner == handle && key.is_none_or(|key| key.eq_ignore_ascii_case(pressed)))
    {
        cx.global_mut::<FileShare>().held_key = None;
    }
}

/// Move the controls when their window goes away, even if the remaining
/// window is paused and has no other reason to draw another frame.
pub(crate) fn windows_changed(cx: &mut App) {
    let share = cx.global::<FileShare>();
    if share.feedback.is_none() {
        return;
    }
    let popup = app::popup_window(cx);
    let main = app::main_window(cx).map(Into::<AnyWindowHandle>::into);
    if share.owner != popup
        && share.owner != main
        && let Some(next) = popup.or(main)
    {
        cx.global_mut::<FileShare>().owner = Some(next);
    }
}

fn replace(owner: AnyWindowHandle, feedback: Feedback, cx: &mut App) -> u64 {
    let share = cx.global_mut::<FileShare>();
    if let Some(Feedback::Working { cancelled, .. }) = &share.feedback {
        cancelled.store(true, Ordering::Release);
    }
    share.id = share.id.wrapping_add(1);
    share.owner = Some(owner);
    if matches!(feedback, Feedback::Notice(_)) {
        share.item = None;
    }
    share.message = Some(feedback.message(share.item.as_ref()));
    share.feedback = Some(feedback);
    share.id
}

// Esc and a second copy act on the new job immediately. Keep the old row
// disabled and its space reserved until there is something new to show.
fn begin_copy(owner: AnyWindowHandle, label: &'static str, cx: &mut App) -> (u64, Arc<AtomicBool>) {
    let share = cx.global_mut::<FileShare>();
    let previous = if share.owner == Some(owner) && share.ready_row() { share.message.take() } else { None };
    let cancelled = Arc::new(AtomicBool::new(false));
    let id = replace(owner, Feedback::Working { label: label.into(), cancelled: cancelled.clone() }, cx);
    cx.global_mut::<FileShare>().message = previous;
    (id, cancelled)
}

async fn await_copy<T>(id: u64, job: impl Future<Output = T>, cx: &mut gpui::AsyncApp) -> T {
    let delay = cx.background_executor().timer(SHOW_PROGRESS_AFTER);
    with_progress(job, delay, || cx.update(|cx| cx.global_mut::<FileShare>().show_progress(id))).await
}

async fn with_progress<T>(job: impl Future<Output = T>, delay: impl Future + Unpin, show: impl FnOnce()) -> T {
    match select(std::pin::pin!(job), delay).await {
        Either::Left((result, _)) => result,
        Either::Right((_, job)) => {
            show();
            job.await
        }
    }
}

fn dismiss(id: u64, cx: &mut App) {
    let share = cx.global_mut::<FileShare>();
    if share.id != id {
        return;
    }
    share.item = None;
    share.message = None;
    if let Some(Feedback::Working { cancelled, .. }) = share.feedback.take() {
        cancelled.store(true, Ordering::Release);
    }
}

fn notice(owner: AnyWindowHandle, text: ToastText, cx: &mut App) {
    let id = replace(owner, Feedback::Notice(text), cx);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(NOTICE_TIME).await;
        cx.update(|cx| dismiss(id, cx));
    })
    .detach();
}

// A second press finishes a prepared copy, or leaves the current job running.
fn reuse_copy(item: CopyItem, window: &Window, cx: &mut App) -> bool {
    let share = cx.global::<FileShare>();
    if is_feedback_owner(window, cx) && share.item.as_ref() == Some(&item) {
        match share.feedback {
            Some(Feedback::Ready { .. }) => {
                copy_ready(share.id, window, cx);
                return true;
            }
            Some(Feedback::Working { .. }) => return true,
            _ => {}
        }
    }
    cx.global_mut::<FileShare>().item = Some(item);
    false
}

pub(crate) fn copy_at(pick: Pick, original: bool, window: &Window, cx: &mut App) {
    let Some(item) = player::with(cx, |player, _| player.file_to_share(pick)) else { return };
    copy_item(item, original, window, cx);
}

pub(crate) fn copy_item(item: Result<ShareItem, ArchiveError>, original: bool, window: &Window, cx: &mut App) {
    let owner = window.window_handle();
    if original {
        if let Ok(ShareItem::Track { path, label, plan }) = item {
            cx.global_mut::<FileShare>().item =
                Some(CopyItem::Local(ShareItem::Track { path: path.clone(), label, plan: None }));
            publish(FileToShare::original(path, plan), window, cx);
        }
        return;
    }
    if let Ok(selection) = &item
        && reuse_copy(CopyItem::Local(selection.clone()), window, cx)
    {
        return;
    }
    match item {
        Ok(ShareItem::Track { plan: Some(plan), .. }) if plan.has_additions() => {
            prepare(Preparation::Track(plan), owner, cx)
        }
        Ok(ShareItem::Track { path, plan, .. }) => {
            publish(FileToShare::original(path, plan), window, cx);
        }
        Ok(ShareItem::Archive(plan)) => prepare(Preparation::Archive(plan), owner, cx),
        Err(ArchiveError::LooseTracks) => {
            notice(owner, ToastText::Note(tr("card-pick").into()), cx);
        }
        Err(ArchiveError::NoArtistReleases | ArchiveError::UnknownArtist) => {
            notice(owner, ToastText::Error(tr("card-no-albums").into()), cx);
        }
        Err(error) => {
            crate::log::warn(format_args!("album ZIP: {error}"));
            notice(owner, ToastText::Error(tr("card-album-error").into()), cx);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn publish(mut file: FileToShare, window: &Window, cx: &mut App) {
    let owner = window.window_handle();
    if !file.available() {
        notice(owner, ToastText::Error(tr("card-missing").into()), cx);
        return;
    }
    match file.publish(window, None) {
        Ok(()) => notice(owner, ToastText::Note(file.copied()), cx),
        Err(error) => {
            crate::log::warn(format_args!("file clipboard: {error}"));
            replace(owner, Feedback::Ready { file, failed: true }, cx);
        }
    }
}

#[cfg(target_os = "linux")]
fn publish(mut file: FileToShare, window: &Window, cx: &mut App) {
    let owner = window.window_handle();
    if !file.available() {
        notice(owner, ToastText::Error(tr("card-missing").into()), cx);
        return;
    }
    let label = match file.kind {
        SharedFile::Audio | SharedFile::OriginalFallback => tr("card-copying"),
        SharedFile::AlbumZip { .. } => tr("card-copying-album"),
        SharedFile::PlaylistZip { .. } => tr("card-copying"),
        SharedFile::ArtistZip { .. } => tr("card-copying-artist"),
    };
    let (id, cancelled) = begin_copy(owner, label, cx);
    match clipboard::write_file(&file.path, window, cancelled) {
        Ok(done) => {
            cx.spawn(async move |cx| {
                let result = await_copy(id, done.recv(), cx).await.map_err(|error| error.to_string()).and_then(|r| r);
                let copied = result.is_ok();
                if copied {
                    file.keep();
                }
                cx.update(|cx| {
                    if is_working(id, cx) {
                        let owner = cx.global::<FileShare>().owner.unwrap_or(owner);
                        if copied {
                            notice(owner, ToastText::Note(file.copied()), cx);
                        } else {
                            if let Err(error) = result {
                                crate::log::warn(format_args!("file clipboard: {error}"));
                            }
                            replace(owner, Feedback::Ready { file, failed: true }, cx);
                        }
                    }
                });
            })
            .detach();
        }
        Err(error) => {
            crate::log::warn(format_args!("file clipboard: {error}"));
            replace(owner, Feedback::Ready { file, failed: true }, cx);
        }
    }
}

fn is_working(id: u64, cx: &App) -> bool {
    let share = cx.global::<FileShare>();
    share.id == id && matches!(share.feedback, Some(Feedback::Working { .. }))
}

enum Preparation {
    Track(Arc<TrackPlan>),
    Archive(ShareArchive),
}

fn prepare(plan: Preparation, owner: AnyWindowHandle, cx: &mut App) {
    #[cfg(not(target_os = "linux"))]
    let generation = clipboard::generation();
    let (label, error_message) = match &plan {
        Preparation::Track(_) => (tr("card-preparing"), tr("card-audio-missing")),
        Preparation::Archive(ShareArchive::Album(_)) => (tr("card-preparing-album"), tr("card-album-error")),
        Preparation::Archive(ShareArchive::Artist(_)) => (tr("card-preparing-artist"), tr("card-artist-error")),
    };
    let (id, cancelled) = begin_copy(owner, label, cx);
    let build = cx.background_spawn(async move {
        match plan {
            Preparation::Archive(plan) => create_archive(&plan, &cancelled),
            Preparation::Track(plan) => {
                let result = create_track(&plan, &cancelled);
                if cancelled.load(Ordering::Acquire) {
                    return Err(ArchiveError::Cancelled);
                }
                match result {
                    Ok(Some(file)) => Ok(file),
                    result => {
                        let path = plan.path().to_owned();
                        if !plan.original_unchanged() {
                            return Err(ArchiveError::InvalidPath(path));
                        }
                        let kind = if let Err(error) = result {
                            crate::log::warn(format_args!("audio copy: {error}"));
                            SharedFile::OriginalFallback
                        } else {
                            SharedFile::Audio
                        };
                        Ok(FileToShare { path, kind, source: Source::CheckedOriginal(plan) })
                    }
                }
            }
        }
    });
    cx.spawn(async move |cx| {
        let result = await_copy(id, build, cx).await;
        cx.update(|cx| {
            if !is_working(id, cx) {
                return;
            }
            let recipient = cx.global::<FileShare>().owner.unwrap_or(owner);
            match result {
                Ok(file) => {
                    #[cfg(not(target_os = "linux"))]
                    let mut file = file;
                    #[cfg(not(target_os = "linux"))]
                    if generation.is_some()
                        && owner
                            .update(cx, |_, window, _| file.publish(window, generation))
                            .is_ok_and(|result| result.is_ok())
                    {
                        notice(recipient, ToastText::Note(file.copied()), cx);
                        return;
                    }
                    replace(recipient, Feedback::Ready { file, failed: false }, cx);
                }
                Err(ArchiveError::NoArtistReleases) => {
                    notice(recipient, ToastText::Error(tr("card-no-albums").into()), cx)
                }
                Err(error) => {
                    crate::log::warn(format_args!("file sharing: {error}"));
                    notice(recipient, ToastText::Error(error_message.into()), cx);
                }
            }
        });
    })
    .detach();
}

fn archive_dir() -> Option<PathBuf> {
    Some(paths::cache_dir()?.join("share-zips"))
}

fn create_track(plan: &TrackPlan, cancelled: &AtomicBool) -> io::Result<Option<FileToShare>> {
    let base = archive_dir().ok_or_else(|| io::Error::other("no cache directory"))?;
    fs::create_dir_all(&base)?;
    let directory = private_directory(&base, TRACK_PREFIX)?;
    let name = plan.path().file_name().ok_or_else(|| io::Error::other("missing file name"))?;
    let path = directory.path().join(name);
    if !plan.write(&path, || cancelled.load(Ordering::Acquire))? {
        return Ok(None);
    }
    FileToShare::temporary(path, SharedFile::Audio, directory).map(Some)
}

fn private_directory(base: &Path, prefix: &str) -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.prefix(prefix).tempdir_in(base)
}

fn create_archive(plan: &ShareArchive, cancelled: &AtomicBool) -> Result<FileToShare, ArchiveError> {
    let base = archive_dir().ok_or_else(|| ArchiveError::Output {
        path: PathBuf::from("share-zips"),
        source: io::Error::other("no cache directory"),
    })?;
    let output_error = |source| ArchiveError::Output { path: base.clone(), source };
    fs::create_dir_all(&base).map_err(output_error)?;
    let (prefix, name) = match plan {
        ShareArchive::Album(plan) => (ALBUM_ARCHIVE_PREFIX, plan.file_name()),
        ShareArchive::Artist(plan) => (ARTIST_ARCHIVE_PREFIX, plan.file_name()),
    };
    let directory = private_directory(&base, prefix).map_err(output_error)?;
    let path = directory.path().join(name);
    let stopped = || cancelled.load(Ordering::Relaxed);
    let kind = match plan {
        ShareArchive::Album(plan) => {
            plan.write(&path, stopped)?;
            SharedFile::AlbumZip { skipped: 0 }
        }
        ShareArchive::Artist(plan) => {
            let report = plan.write(&path, stopped)?;
            SharedFile::ArtistZip { skipped: report.skipped_titles }
        }
    };
    FileToShare::temporary(path, kind, directory).map_err(output_error)
}

fn expire_archives(directory: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with(TRACK_PREFIX)
            || name.starts_with(ALBUM_ARCHIVE_PREFIX)
            || name.starts_with(ARTIST_ARCHIVE_PREFIX))
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let path = entry.path();
        let initial = entry.metadata().and_then(|metadata| metadata.modified()).ok();
        let latest = fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|file| file.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|file| file.metadata().and_then(|metadata| metadata.modified()).ok())
            .chain(initial)
            .max();
        if latest.is_some_and(|time| now.duration_since(time).is_ok_and(|age| age >= ARCHIVE_GRACE)) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn copy_ready(id: u64, window: &Window, cx: &mut App) {
    let share = cx.global_mut::<FileShare>();
    if share.id == id
        && let Some(Feedback::Ready { file, .. }) = share.feedback.take()
    {
        publish(file, window, cx);
    }
}

fn show_file(id: u64, window: &Window, cx: &mut App) {
    let share = cx.global_mut::<FileShare>();
    if share.id == id
        && let Some(Feedback::Ready { file, .. }) = share.feedback.as_mut()
    {
        if !file.available() {
            notice(window.window_handle(), ToastText::Error(tr("card-missing").into()), cx);
            return;
        }
        file.keep();
        let path = file.path.clone();
        cx.reveal_path(&path);
    }
}

fn is_feedback_owner(window: &Window, cx: &App) -> bool {
    cx.global::<FileShare>().owner == Some(window.window_handle())
}

/// Reserve space for persistent actions even while a modal hides the row.
pub(crate) fn ready_in(window: &Window, cx: &App) -> bool {
    is_feedback_owner(window, cx) && cx.global::<FileShare>().ready_row()
}

pub(crate) fn dismiss_pending(window: &Window, cx: &mut App) -> bool {
    let share = cx.global::<FileShare>();
    if !matches!(share.feedback, Some(Feedback::Working { .. } | Feedback::Ready { .. }))
        || !is_feedback_owner(window, cx)
    {
        return false;
    }
    dismiss(share.id, cx);
    true
}

pub(crate) enum FeedbackElement {
    Notice(AnyElement),
    Controls(AnyElement),
}

impl FeedbackElement {
    pub(crate) fn into_element(self) -> AnyElement {
        match self {
            Self::Notice(element) | Self::Controls(element) => element,
        }
    }
}

// Keep only what was painted. Cancellation and dropping a temporary ZIP
// must not wait for the outgoing buttons to fade.
#[derive(Clone, PartialEq)]
enum Message {
    Notice(ToastText),
    Working(SharedString),
    Ready { name: SharedString, label: SharedString, zip: bool },
}

impl Feedback {
    fn message(&self, item: Option<&CopyItem>) -> Message {
        match self {
            Self::Notice(text) => Message::Notice(text.clone()),
            Self::Working { label, .. } => Message::Working(label.clone()),
            Self::Ready { file, failed } => {
                let label = match (&file.kind, failed) {
                    (SharedFile::Audio, false) => tr("card-audio-ready"),
                    (SharedFile::OriginalFallback, false) => tr("card-original-ready"),
                    (SharedFile::PlaylistZip { .. }, false) => tr("playlist-zip-ready"),
                    (SharedFile::AlbumZip { .. }, false) => tr("card-album-ready"),
                    (SharedFile::ArtistZip { .. }, false) => tr("card-artist-ready"),
                    _ if file.is_zip() => tr("card-zip-failed"),
                    _ => tr("card-copy-failed"),
                };
                let name = match item {
                    Some(CopyItem::Local(ShareItem::Track { label, .. })) if !label.is_empty() => label.clone(),
                    _ => file.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                };
                let name = name.replace(['\n', '\r'], " ");
                Message::Ready { name: name.into(), label: file.with_skipped(label), zip: file.is_zip() }
            }
        }
    }
}

struct Presentation {
    message: Option<Message>,
    shown: Tween,
}

impl Presentation {
    fn new() -> Self {
        Self { message: None, shown: Tween::fixed(0.0) }
    }

    fn update(&mut self, next: Option<Message>, now: Time, clock: &Clock) {
        // Toast already animates changes between two notices. For buttons,
        // finish fading the old row before mounting the latest replacement.
        let notices = matches!(
            (&self.message, &next),
            (Some(Message::Notice(_)), Some(Message::Notice(_)))
                | (Some(Message::Working(_)), Some(Message::Working(_)))
        );
        let shown = self.shown.value(now);
        if shown == 0.0 || notices || (clock.reduce_motion() && next.is_some()) {
            self.message = next.clone();
        }
        let opening = next.is_some() && self.message == next;
        let target = if opening { 1.0 } else { 0.0 };
        if self.shown.target() != target {
            let motion = if opening { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
            let seconds = motion.seconds * (target - shown).abs();
            self.shown = clock.tween_at(now, shown, target, Motion { seconds, ..motion });
        }
    }
}

pub(crate) fn feedback(controls: bool, window: &mut Window, cx: &mut App) -> Option<FeedbackElement> {
    let state = window.use_keyed_state("file-share-feedback", cx, |_, _| Presentation::new());
    let share = cx.global::<FileShare>();
    let id = share.id;
    let held = share.ready_row() && matches!(share.feedback, Some(Feedback::Working { .. }));
    let next = share
        .message
        .as_ref()
        .filter(|message| is_feedback_owner(window, cx) && (controls || matches!(message, Message::Notice(_))))
        .cloned();
    let (message, shown, active) = state.update(cx, |state, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        state.update(next, now, clock);
        if !state.shown.done(now) {
            honeyamp_ui::debug::animate(window, cx, "file share");
        }
        (state.message.clone(), state.shown.value(now), !held && state.shown.target() > 0.0)
    });
    let (name, label, actions) = match message? {
        Message::Notice(text) => {
            return Some(FeedbackElement::Notice(Toast::new(text).shown(shown).into_any_element()));
        }
        Message::Working(label) => (
            None,
            label,
            div().child(
                Button::new("cancel-file-share", tr("card-cancel"))
                    .when(active, |button| button.on_click(move |_, _, cx| dismiss(id, cx))),
            ),
        ),
        Message::Ready { name, label, zip } => {
            let (copy, show) = if zip {
                (tr("card-copy-zip"), tr("card-show-zip"))
            } else {
                (tr("card-copy-file"), tr("card-show-file"))
            };
            (
                Some(name),
                label,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("share-copy-ready", copy)
                            .when(active, |button| button.on_click(move |_, window, cx| copy_ready(id, window, cx))),
                    )
                    .child(
                        Button::new("share-reveal-file", show)
                            .when(active, |button| button.on_click(move |_, window, cx| show_file(id, window, cx))),
                    )
                    .child(IconButton::new("share-dismiss", Icon::Close).when(active, |button| {
                        button.tooltip(tr("card-dismiss")).on_click(move |_, _, cx| dismiss(id, cx))
                    })),
            )
        }
    };
    let palette = palette(window, cx);
    let tip = name.clone();
    let lift = if Clock::global(cx).reduce_motion() { 0.0 } else { (1.0 - shown) * 8.0 };
    Some(FeedbackElement::Controls(
        div()
            .id(("file-share", id))
            .relative()
            .top(px(lift))
            .opacity(shown)
            .min_w_0()
            .max_w_full()
            .mx(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .occlude()
            .rounded(px(18.0))
            .bg(Rgba { a: 0.96, ..palette.overlay })
            .border_1()
            .border_color(palette.white(0.14))
            .shadow(theme::drop_shadow(14.0, 30.0, -10.0, 0.7))
            .text_color(palette.text_2)
            .text_size(px(theme::text::SMALL.size))
            .child(
                div()
                    .id("share-label")
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .line_height(px(15.0))
                    .when_some(name, |text, name| text.child(div().truncate().text_color(palette.text).child(name)))
                    .child(div().truncate().child(label.clone()))
                    .when_some(tip, |text, name| {
                        text.tooltip(move |_, cx| Tooltip::view(format!("{name} · {label}"), cx))
                    }),
            )
            .child(actions.flex_none())
            .when(!active || shown == 0.0, |row| row.child(div().absolute().inset_0().occlude()))
            .into_any_element(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_message_identifies_the_source_even_for_numbered_files() {
        let path = PathBuf::from("01.flac");
        let item = ShareItem::Track { path: path.clone(), label: "Glasshouse\n · Test Signal".into(), plan: None };
        let file = FileToShare { path, kind: SharedFile::Audio, source: Source::Original };
        let ready = Feedback::Ready { file, failed: false };
        let Message::Ready { name, .. } = ready.message(Some(&CopyItem::Local(item))) else { panic!() };
        assert!(name.contains("Glasshouse") && name.contains("Test Signal") && !name.contains('\n'));
    }

    #[test]
    fn skipped_track_count_survives_copy_and_clipboard_retry() {
        for kind in [SharedFile::AlbumZip { skipped: 2 }, SharedFile::PlaylistZip { skipped: 2 }] {
            let file = FileToShare { path: "Demo.zip".into(), kind, source: Source::Original };
            assert!(file.copied().ends_with(" 2"));
            let ready = Feedback::Ready { file, failed: true };
            let Message::Ready { label, .. } = ready.message(None) else { panic!() };
            assert!(label.ends_with(" 2"));
        }
    }

    #[test]
    fn artist_zip_names_missing_albums_without_listing_a_whole_offline_drive() {
        let file = FileToShare {
            path: "Artist.zip".into(),
            kind: SharedFile::ArtistZip { skipped: vec!["Record".into(); 1000] },
            source: Source::Original,
        };
        let copied = file.copied();
        assert!(copied.contains("1000 albums skipped"));
        assert!(copied.contains("Check ZIP contents") && copied.len() < 100);
        let file = FileToShare { kind: SharedFile::ArtistZip { skipped: vec!["Missing".into()] }, ..file };
        let Message::Ready { name, label, .. } = (Feedback::Ready { file, failed: true }).message(None) else {
            panic!()
        };
        assert!(name.contains("Artist.zip") && label.contains("Missing"));
    }

    #[test]
    fn copy_finishing_by_the_deadline_skips_progress() {
        use std::future::{pending, ready};
        use std::task::{Context, Waker};

        let mut cx = Context::from_waker(Waker::noop());
        let quick = with_progress(ready(42), ready(()), || panic!("copy already finished"));
        assert_eq!(std::pin::pin!(quick).poll(&mut cx), std::task::Poll::Ready(42));
        let mut shown = false;
        {
            let slow = with_progress(pending::<()>(), ready(()), || shown = true);
            assert!(std::pin::pin!(slow).poll(&mut cx).is_pending());
        }
        assert!(shown);
    }

    #[test]
    fn progress_only_replaces_the_ready_row_for_the_current_copy() {
        let mut share = FileShare {
            id: 2,
            feedback: Some(Feedback::Working { label: "Preparing".into(), cancelled: Arc::default() }),
            message: Some(Message::Ready { name: "Blue.zip".into(), label: "Ready".into(), zip: true }),
            ..FileShare::default()
        };
        share.update_progress(2, "1 / 3".into());
        share.update_progress(1, "Stale".into());
        share.show_progress(1);
        assert!(share.ready_row());
        share.show_progress(2);
        assert!(share.message == Some(Message::Working("1 / 3".into())));
        share.update_progress(2, "2 / 3".into());
        assert!(share.message == Some(Message::Working("2 / 3".into())));
        share.message = None;
        share.feedback = None;
        share.show_progress(2);
        assert!(share.message.is_none());
    }

    #[test]
    fn interrupted_share_shows_only_the_latest_result() {
        let clock = Clock::new();
        let mut state = Presentation::new();
        let working = Some(Message::Working("Preparing".into()));
        let done = Some(Message::Notice(ToastText::Note("Copied".into())));
        state.update(working.clone(), Time(0.0), &clock);
        let now = Time(0.06);
        let shown = state.shown.value(now);
        assert!(shown > 0.0 && shown < 1.0);
        state.update(Some(Message::Ready { name: "test.zip".into(), label: "Ready".into(), zip: true }), now, &clock);
        assert_eq!(state.shown.value(now), shown);
        assert_eq!(state.shown.target(), 0.0);
        let hidden = state.shown.end().after(0.001);
        state.update(done.clone(), now.after(0.01), &clock);
        assert!(state.message == working);
        state.update(done.clone(), hidden, &clock);
        assert!(state.message == done);
        assert_eq!(state.shown.value(hidden), 0.0);
        state.update(None, Time(1.0), &clock);
        assert!(state.message == done);
        state.update(None, Time(2.0), &clock);
        assert!(state.message.is_none());
    }

    #[test]
    fn reduced_motion_changes_buttons_immediately_and_keeps_dismissal_fade() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut state = Presentation::new();
        state.update(Some(Message::Working("Preparing".into())), Time(0.0), &clock);
        let ready = Some(Message::Ready { name: "test.zip".into(), label: "Ready".into(), zip: true });
        state.update(ready.clone(), Time(1.0), &clock);
        assert!(state.message == ready);
        assert_eq!(state.shown.value(Time(1.0)), 1.0);
        state.update(None, Time(1.0), &clock);
        let shown = state.shown.value(Time(1.05));
        assert!(shown > 0.0 && shown < 1.0);
    }

    #[test]
    fn replacing_a_prepared_copy_before_the_first_click_invalidates_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("music.zip");
        fs::write(&path, "prepared").unwrap();
        let file = FileToShare::temporary(path.clone(), SharedFile::AlbumZip { skipped: 0 }, directory).unwrap();
        assert!(file.available());
        fs::write(path, "another version").unwrap();
        assert!(!file.available());
    }

    #[test]
    fn revealing_then_copying_refreshes_only_the_same_temporary_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("music.zip");
        fs::write(&path, "test").unwrap();
        let mut file = FileToShare::temporary(path.clone(), SharedFile::AlbumZip { skipped: 0 }, directory).unwrap();
        file.keep();
        assert!(file.available());
        let shown = path.metadata().unwrap().modified().unwrap();
        file.keep_at(shown + ARCHIVE_GRACE);
        assert!(path.metadata().unwrap().modified().unwrap() > shown);
        assert!(file.available());
        fs::write(&path, "different contents").unwrap();
        assert!(!file.available());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn archive_expiry_keeps_recently_copied_files_and_unrelated_entries() {
        let cache = tempfile::tempdir().unwrap();
        let album = cache.path().join("album-expired");
        let artist = cache.path().join("artist-expired");
        let track = cache.path().join("track-expired");
        let refreshed = cache.path().join("album-refreshed");
        let unrelated = cache.path().join("unrelated");
        for directory in [&album, &artist, &track, &refreshed, &unrelated] {
            fs::create_dir(directory).unwrap();
            fs::write(directory.join("music.zip"), b"fixture").unwrap();
        }
        let now = SystemTime::now();
        expire_archives(cache.path(), now);
        assert!(album.is_dir() && artist.is_dir() && refreshed.is_dir() && unrelated.is_dir());

        let later = now + ARCHIVE_GRACE * 2;
        fs::File::options().write(true).open(refreshed.join("music.zip")).unwrap().set_modified(later).unwrap();
        expire_archives(cache.path(), later);
        assert!(!album.exists());
        assert!(!artist.exists());
        assert!(!track.exists());
        assert!(refreshed.join("music.zip").is_file());
        assert!(unrelated.join("music.zip").is_file());
    }
}
