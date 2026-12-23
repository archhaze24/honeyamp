//! User-initiated copies of individual MP3 tracks from opted-in sources.
use super::*;
use crate::api;
use honeyamp_core::{command::Command, net::playback::Mp3Transfer, share_archive::portable_component};
use honeyamp_ui::context_menu::MenuItem;

pub(crate) fn actions(source: &api::SourceId, track: &str, cx: &App) -> Vec<MenuItem> {
    if api::mp3_export_folder(source, cx).is_none() {
        return Vec::new();
    }
    let source = source.clone();
    let track = track.to_owned();
    menu("source-export-copy", move |root, w, cx| start(source.clone(), track.clone(), root, w, cx), cx)
}

pub(super) fn menu(
    copy: &'static str,
    run: impl Fn(Option<PathBuf>, &Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Vec<MenuItem> {
    let action = |label: String, root: Option<PathBuf>| {
        let run = run.clone();
        MenuItem::new(label, None, move |w, cx| run(root.clone(), w, cx))
    };
    let roots = &app::state(cx).config.library.roots;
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
            format!("{} · {}", tr("source-export-save"), root.display())
        };
        items.push(action(label, Some(root.clone())));
    }
    items
}

fn start(source: api::SourceId, track: String, root: Option<PathBuf>, window: &Window, cx: &mut App) {
    let owner = window.window_handle();
    let online = crate::main_window::setup::plugin_network(cx);
    let Some(folder) = api::mp3_export_folder(&source, cx) else {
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
    let job = cx.background_spawn(async move {
        let mut transfer =
            Mp3Transfer::open(source, track, cache, move || online.allowed(), cancelled.clone(), |_| {})?;
        let t = transfer.track();
        let name = filename(&t.artist, &t.album, &t.title, t.number, t.disc, &t.id);
        let base = match &root {
            Some(root) => library_folder(root, &folder)?,
            None => {
                let dir = archive_dir().ok_or(io::ErrorKind::NotFound)?;
                fs::create_dir_all(&dir)?;
                dir
            }
        };
        let target = base.join(&name);
        if root.is_some() && target.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if root.is_some() {
            save(&base, &name, |output| transfer.write(output), &cancelled)?;
            Ok::<_, io::Error>(None)
        } else {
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

pub(super) fn library_folder(root: &Path, folder: &str) -> io::Result<PathBuf> {
    let dir = root.canonicalize()?.join(folder);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_a_complete_new_track_is_published() {
        let root = tempfile::tempdir().unwrap();
        let base = library_folder(root.path(), "Example Music").unwrap();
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
