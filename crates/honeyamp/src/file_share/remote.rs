//! User-initiated copies of individual MP3 tracks from opted-in sources.
use super::*;
use crate::api;
use honeyamp_core::{command::Command, net::playback::Mp3Transfer, share_archive::portable_component};
use honeyamp_ui::context_menu::MenuItem;

/// Keep a menu action and every song it downloads on the original sign-in.
#[derive(Clone)]
pub(super) struct Export {
    pub source: api::SourceId,
    pub session: u64,
}

impl Export {
    pub fn new(source: &api::SourceId, cx: &App) -> Option<Self> {
        api::mp3_export_folder(source, cx)?;
        Some(Self { source: source.clone(), session: api::active_session(source, cx)? })
    }

    pub fn folder(&self, cx: &App) -> Option<String> {
        if api::active_session(&self.source, cx) != Some(self.session) {
            return None;
        }
        api::mp3_export_folder(&self.source, cx)
    }
}

pub(crate) fn shortcut(source: &api::SourceId, track: &str, save: bool, window: &mut Window, cx: &mut App) -> bool {
    run_shortcut(source, save, window, cx, |export, root, w, cx| start(export, track.to_owned(), root, w, cx))
}

pub(super) fn run_shortcut(
    source: &api::SourceId,
    save: bool,
    window: &Window,
    cx: &mut App,
    run: impl FnOnce(Export, Option<PathBuf>, &Window, &mut App),
) -> bool {
    let Some(export) = Export::new(source, cx) else { return false };
    let root = match app::state(cx).config.library.roots.as_slice() {
        _ if !save => None,
        [] => {
            notice(window.window_handle(), ToastText::Error(tr("source-export-folder").into()), cx);
            return true;
        }
        [root] => Some(root.clone()),
        _ => return false,
    };
    run(export, root, window, cx);
    true
}

pub(crate) fn actions(source: &api::SourceId, track: &str, cx: &App) -> Vec<MenuItem> {
    let Some(export) = Export::new(source, cx) else { return Vec::new() };
    let track = track.to_owned();
    menu("source-export-copy", move |root, w, cx| start(export.clone(), track.clone(), root, w, cx), cx)
}

pub(super) fn menu(
    copy: &'static str,
    run: impl Fn(Option<PathBuf>, &Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Vec<MenuItem> {
    let roots = &app::state(cx).config.library.roots;
    let action = |label: String, root: Option<PathBuf>| {
        let run = run.clone();
        let command = if root.is_none() { Command::CopyFile } else { Command::Download };
        let hint = if root.is_some() && roots.len() != 1 {
            None
        } else {
            crate::main_window::mouse::shortcut_hint(cx, honeyamp_core::keymap::Context::Global, &command)
        };
        MenuItem::new(label, hint, move |w, cx| run(root.clone(), w, cx))
    };
    let mut items = vec![action(tr(copy).into(), None)];
    if roots.is_empty() {
        items.push(MenuItem::new(tr("source-export-save"), None, |w, cx| {
            notice(w.window_handle(), ToastText::Error(tr("source-export-folder").into()), cx)
        }));
    }
    for root in roots {
        let label = if roots.len() == 1 {
            tr("source-export-save").to_owned()
        } else {
            format!("{} · {}", folder_label(root, roots), tr("source-export-save"))
        };
        items.push(action(label, Some(root.clone())));
    }
    if roots.len() > 1 {
        MenuItem::fit_labels(&mut items[1..]);
    }
    items
}

fn start(export: Export, track: String, root: Option<PathBuf>, window: &Window, cx: &mut App) {
    let owner = window.window_handle();
    let online = crate::main_window::setup::plugin_network(cx);
    let Some(folder) = export.folder(cx) else {
        return notice(owner, ToastText::Error(tr("source-export-failed").into()), cx);
    };
    if !online.allowed() || root.as_ref().is_some_and(|path| !app::state(cx).config.library.roots.contains(path)) {
        return notice(owner, ToastText::Error(tr("source-export-failed").into()), cx);
    }
    let cache = player::with(cx, |p, _| p.media_cache());
    let cancelled = Arc::new(AtomicBool::new(false));
    cx.global_mut::<FileShare>().item = None;
    let id = replace(owner, Feedback::Working { label: tr("card-preparing"), cancelled: cancelled.clone() }, cx);
    #[cfg(not(target_os = "linux"))]
    let generation = clipboard::generation();
    let source = export.source.clone();
    let job = cx.background_spawn(async move {
        let mut transfer = Mp3Transfer::open(
            source,
            export.session,
            track,
            cache,
            move || online.allowed(),
            cancelled.clone(),
            |_| {},
        )?;
        let t = transfer.track();
        if let Some(root) = root {
            let (base, name) = destination(&library_folder(&root, &folder)?.path, t)?;
            if base.join(&name).try_exists()? {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            save(&base, &name, |output| transfer.write(output), &cancelled)?;
            Ok::<_, io::Error>(None)
        } else {
            let name = filename(&t.artist, &t.album, &t.title, t.number, t.disc, &t.id);
            let base = archive_dir().ok_or(io::ErrorKind::NotFound)?;
            fs::create_dir_all(&base)?;
            let dir = private_directory(&base, TRACK_PREFIX)?;
            let file = dir.path().join(name);
            let mut output = fs::File::create_new(&file)?;
            transfer.write(&mut output)?;
            drop(output);
            FileToShare::temporary(file, SharedFile::Audio, dir).map(Some)
        }
    });
    cx.spawn(async move |cx| {
        let result = job.await;
        cx.update(|cx| {
            if matches!(result, Ok(None)) {
                // The user-facing rescan command is disabled while browsing a service.
                // Ask the local player directly without switching the visible source.
                let scan = player::PlayerCommand::new(Command::Rescan).expect("player command");
                if player::with(cx, |p, cx| p.run(scan, cx)).is_err() {
                    crate::log::warn(format_args!("could not schedule scan after saving MP3"));
                }
            }
            if !is_working(id, cx) {
                return;
            }
            let recipient = cx.global::<FileShare>().owner.unwrap_or(owner);
            match result {
                Ok(Some(_)) if export.folder(cx).is_none() => {
                    notice(recipient, ToastText::Error(tr("source-export-failed").into()), cx)
                }
                Ok(None) => notice(recipient, ToastText::Note(tr("source-export-saved").into()), cx),
                Ok(Some(file)) => {
                    #[cfg(not(target_os = "linux"))]
                    let mut file = file;
                    #[cfg(not(target_os = "linux"))]
                    if generation.is_some()
                        && owner.update(cx, |_, window, _| file.publish(window, generation)).is_ok_and(|r| r.is_ok())
                    {
                        return notice(recipient, ToastText::Note(file.copied()), cx);
                    }
                    replace(recipient, Feedback::Ready { file, failed: false }, cx);
                }
                Err(error) => {
                    let key = if error.kind() == io::ErrorKind::AlreadyExists {
                        "source-export-exists"
                    } else {
                        "source-export-failed"
                    };
                    notice(recipient, ToastText::Error(tr(key).into()), cx);
                }
            }
        });
    })
    .detach();
}

pub(super) fn save(
    base: &Path,
    name: &str,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    let mut temporary = tempfile::Builder::new().prefix(".honeyamp-").suffix(".part").tempfile_in(base)?;
    write(temporary.as_file_mut())?;
    temporary.as_file().sync_all()?;
    if cancelled.load(Ordering::Acquire) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    temporary.persist_noclobber(base.join(name)).map_err(|error| error.error)?;
    Ok(())
}

pub(super) struct LibraryFolder {
    pub(super) path: PathBuf,
    indexed: PathBuf,
}

impl LibraryFolder {
    // The scanner keeps the configured root, including symlinks. Windows
    // canonicalization can also add a verbatim prefix to an ordinary path.
    pub(super) fn indexed_file(&self, file: &Path) -> io::Result<PathBuf> {
        let relative = file.strip_prefix(&self.path).map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(self.indexed.join(relative))
    }
}

fn scan_root(root: &Path) -> io::Result<PathBuf> {
    std::path::absolute(paths::expand_home(root))
}

pub(super) fn library_folder(root: &Path, folder: &str) -> io::Result<LibraryFolder> {
    let root = scan_root(root)?;
    let path = child_folder(&root.canonicalize()?, folder)?;
    Ok(LibraryFolder { path, indexed: root.join(folder) })
}

fn child_folder(parent: &Path, folder: &str) -> io::Result<PathBuf> {
    if !parent.symlink_metadata()?.is_dir() || parent.canonicalize()? != parent {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let dir = parent.join(folder);
    if let Err(e) = fs::create_dir(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    if !dir.symlink_metadata()?.is_dir() || dir.canonicalize()? != dir {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}

pub(super) fn destination(base: &Path, t: &honeyamp_core::net::playback::Remote) -> io::Result<(PathBuf, String)> {
    let artist = t.album_artist.as_deref().unwrap_or(&t.artist);
    let artist = child_folder(base, &component(artist, "Unknown artist"))?;
    let album = component(&t.album, "Unknown album");
    let album = match t.year {
        Some(y) if y > 0 => format!("{y} - {album}"),
        _ => album,
    };
    let dir = child_folder(&artist, &album)?;
    let title = component(&t.title, "Track");
    let name = match t.number.filter(|&n| n > 0) {
        Some(n) => format!("{}-{n:02}. {title}.mp3", t.disc.unwrap_or(1).max(1)),
        None => format!("{title}.mp3"),
    };
    Ok((dir, name))
}

fn component(text: &str, fallback: &str) -> String {
    // Hidden directories and files are ignored by library scans.
    portable_component(text.trim().trim_start_matches('.').trim_start(), 180, fallback)
}

pub(super) fn filename(
    artist: &str,
    album: &str,
    title: &str,
    number: Option<u16>,
    disc: Option<u16>,
    id: &str,
) -> String {
    let position = number.map(|n| format!("{}-{n:02}. ", disc.unwrap_or(1))).unwrap_or_default();
    let label = portable_component(&format!("{artist} - {album} - {position}{title}"), 160, "Track");
    let id = portable_component(id, 56, "track");
    format!("{label} [{id}].mp3")
}

// Menus truncate the right edge. Start with the shortest unique path suffix.
fn folder_label<'a>(root: &'a Path, roots: &[PathBuf]) -> std::path::Display<'a> {
    for parent in root.ancestors().skip(1) {
        let suffix = root.strip_prefix(parent).expect("ancestor of the library folder");
        if !roots.iter().any(|other| other != root && other.ends_with(suffix)) {
            return suffix.display();
        }
    }
    root.display()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn downloads_expand_the_home_folder_like_library_scans() {
        let root = Path::new("~/Music");
        let home = paths::expand_home(Path::new("~"));
        assert_eq!(scan_root(root).unwrap(), std::path::absolute(home.join("Music")).unwrap());
    }

    #[test]
    fn menu_distinguishes_matching_music_folders() {
        let roots = ["Local/Music", "Drive/Music", "Drive/Other"].map(PathBuf::from);
        assert_eq!(folder_label(&roots[0], &roots).to_string(), roots[0].display().to_string());
        assert_eq!(folder_label(&roots[1], &roots).to_string(), roots[1].display().to_string());
        assert_eq!(folder_label(&roots[2], &roots).to_string(), "Other");
    }

    #[test]
    fn downloads_group_guests_by_release_and_preserve_disc_numbers() {
        let root = tempfile::tempdir().unwrap();
        let base = library_folder(root.path(), "Example Music").unwrap().path;
        let metadata = serde_json::json!({
            "title":"雨 / Sun", "artist":"Sky feat. Star", "album_artist":"Sky", "album":"Night",
            "duration_ms":1000, "extension":"mp3","year":2024,"disc":2,"number":5
        });
        let mut track = honeyamp_core::net::playback::Remote::from_metadata(
            "music".into(),
            [1; 32],
            "id".into(),
            serde_json::from_value(metadata).unwrap(),
        );
        let (dir, name) = destination(&base, &track).unwrap();
        assert_eq!(dir, base.join("Sky/2024 - Night"));
        assert_eq!(name, "2-05. 雨 _ Sun.mp3");
        track.album_artist = None;
        track.artist = "..".into();
        track.year = None;
        track.album = "CON".into();
        track.number = None;
        let (dir, name) = destination(&base, &track).unwrap();
        assert_eq!(dir, base.join("Unknown artist/_CON"));
        assert_eq!(name, "雨 _ Sun.mp3");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.path(), base.join("Link")).unwrap();
            track.artist = "Link".into();
            assert!(destination(&base, &track).is_err());
            assert!(!root.path().join("_CON").exists());
        }
    }

    #[test]
    fn only_a_complete_new_track_is_published() {
        let root = tempfile::tempdir().unwrap();
        let base = library_folder(root.path(), "Example Music").unwrap().path;
        assert_eq!(base, root.path().canonicalize().unwrap().join("Example Music"));
        let name = filename("../NUL", "..", "雨/\\:*?", Some(3), Some(2), "track:42:album:7");
        assert_eq!(Path::new(&name).components().count(), 1);
        assert!(name.ends_with(".mp3"));
        let stop = AtomicBool::new(false);
        let write = |f: &mut fs::File| f.write_all(b"audio");
        assert!(
            save(
                &base,
                &name,
                |f| {
                    write(f)?;
                    Err(io::ErrorKind::UnexpectedEof.into())
                },
                &stop
            )
            .is_err()
        );
        assert!(save(&base, &name, write, &AtomicBool::new(true)).is_err());
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        save(&base, &name, write, &stop).unwrap();
        assert_eq!(
            save(&base, &name, |f| f.write_all(b"other"), &stop).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(base.join(name)).unwrap(), b"audio");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_redirected_library_folder() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), root.path().join("Example Music")).unwrap();
        assert!(library_folder(root.path(), "Example Music").is_err());
    }
}
