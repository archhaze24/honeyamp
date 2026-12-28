//! Short local reports for Rust panics, including panics caught by a worker.

use std::env::consts::{ARCH, OS};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::panic::{self, Location};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use honeyamp_core::paths;

use crate::build_info::VERSION;

const KEEP: usize = 10;
const STAMP: &str = "%Y-%m-%d_%H-%M-%S%.6fZ";
const MAX_ENTRIES: usize = 128;
const HEADER: &str = "honeyamp Rust panic\n";
pub(crate) const FOLDER: &str = "crashes";

/// Call once the GUI has selected its profile. Resolve the cache before a
/// panic so the hook needs no app state, environment lookup or UI thread.
pub(crate) fn install() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let Some(cache) = paths::cache_dir() else { return };
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            // Only the compiler's location crosses this boundary. Panic text,
            // thread names and backtraces can all contain private data.
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            let _ = save(&cache, now, info.location());
            previous(info);
        }));
    });
}

/// Create the folder on request, even if the player has never panicked.
pub(crate) fn directory() -> io::Result<PathBuf> {
    prepare(&paths::cache_dir().ok_or(io::ErrorKind::NotFound)?)
}

fn prepare(cache: &Path) -> io::Result<PathBuf> {
    let folder = cache.join(FOLDER);
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    for path in [cache, &folder] {
        builder.recursive(true).create(path)?;
        let meta = path.symlink_metadata()?;
        if !meta.is_dir() || linked(&meta) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    Ok(folder)
}

#[cfg(unix)]
fn linked(meta: &fs::Metadata) -> bool {
    meta.is_symlink()
}

#[cfg(windows)]
fn linked(meta: &fs::Metadata) -> bool {
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn save(cache: &Path, now: Duration, location: Option<&Location<'_>>) -> io::Result<()> {
    let dir = prepare(cache)?;
    // If unrelated files or failed removals fill the folder, stop adding
    // reports. Keep both directory scans short even in a panic loop.
    if fs::read_dir(&dir)?.nth(MAX_ENTRIES - 1).is_some() {
        return Err(io::Error::other("too many entries in the panic report folder"));
    }
    let site = location.map_or_else(
        || "unknown".to_owned(),
        |loc| {
            let source = source(loc.file()).unwrap_or_else(|| "unknown".to_owned());
            format!("{source}:{}:{}", loc.line(), loc.column())
        },
    );
    let micros = i64::try_from(now.as_micros()).map_err(|_| io::ErrorKind::InvalidData)?;
    let timestamp = |offset| {
        micros.checked_add(offset).and_then(chrono::DateTime::from_timestamp_micros).ok_or(io::ErrorKind::InvalidData)
    };
    let report =
        format!("{HEADER}Version: {VERSION}\nPlatform: {OS} {ARCH}\nTime: {}\nLocation: {site}\n", timestamp(0)?);
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    // Two workers can panic in the same clock tick. Never wait for a lock
    // or open an existing file, even if an earlier report has the same name.
    for offset in 0..=KEEP {
        let time = timestamp(offset as i64)?;
        let path = dir.join(format!("honeyamp-panic-{}.txt", time.format(STAMP)));
        match options.open(&path) {
            Ok(mut file) => {
                file.write_all(report.as_bytes())?;
                drop(file);
                return prune(&dir, &path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Keep only a recognized crate and its Rust source, never the build path.
fn source(file: &str) -> Option<String> {
    let file = file.replace('\\', "/");
    let (parent, path) = file.rsplit_once("/src/")?;
    let package = parent.rsplit('/').next()?;
    let valid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if path.len() > 160 || !path.strip_suffix(".rs")?.split('/').all(valid) {
        return None;
    }
    if package == "honeyamp"
        || matches!(
            package.strip_prefix("honeyamp-"),
            Some(
                "audio" | "bundled" | "core" | "i18n" | "library" | "lrc" | "plugin-sdk" | "plugins" | "search" | "ui"
            )
        )
    {
        return Some(format!("{package}/src/{path}"));
    }
    let crate_name = package
        .rsplit_once('-')
        .filter(|(_, version)| version.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .map_or(package, |(name, _)| name);
    match crate_name {
        "std"
        | "core"
        | "alloc"
        | "gpui"
        | "gpui_platform"
        | "gpui_platform_apple"
        | "gpui_platform_windows"
        | "gpui_platform_linux"
        | "gpui_platform_macos"
        | "gpui_renderer_d3d11"
        | "gpui_renderer_wgpu"
        | "gpui_scheduler" => Some(format!("{crate_name}/{}", path.rsplit('/').next()?)),
        _ => None,
    }
}

fn prune(dir: &Path, current: &Path) -> io::Result<()> {
    let mut reports = Vec::new();
    for entry in fs::read_dir(dir)?.take(MAX_ENTRIES).flatten() {
        let name = entry.file_name();
        let stamp = name.to_str().and_then(|s| s.strip_prefix("honeyamp-panic-")?.strip_suffix(".txt"));
        if stamp.is_some_and(|s| s.len() == 27 && chrono::NaiveDateTime::parse_from_str(s, STAMP).is_ok())
            && entry.metadata().is_ok_and(|m| m.is_file() && !linked(&m))
        {
            reports.push(entry.path());
        }
    }
    if reports.len() <= KEEP {
        return Ok(());
    }
    reports.sort_unstable();
    // Keep this report if the clock moved backwards. Count only reports
    // with our header, even if a different file matches the name pattern.
    let mut kept = 1;
    for path in reports.into_iter().rev().filter(|path| path != current) {
        let mut options = File::options();
        #[cfg(unix)]
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        #[cfg(windows)]
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
        let mut header = [0; HEADER.len()];
        if options.read(true).open(&path).and_then(|mut file| file.read_exact(&mut header)).is_ok()
            && header == HEADER.as_bytes()
        {
            if kept < KEEP {
                kept += 1;
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_omits_build_paths_and_unknown_sources() {
        assert_eq!(
            source("/home/someone/work/crates/honeyamp/src/main_window/swipe.rs").as_deref(),
            Some("honeyamp/src/main_window/swipe.rs")
        );
        assert_eq!(
            source(r"C:\Users\someone\.cargo\registry\src\index\gpui-0.3.0\src\window.rs").as_deref(),
            Some("gpui/window.rs")
        );
        assert_eq!(
            source("/tmp/registry/gpui_platform_linux-0.3.0/src/linux/wayland/client.rs").as_deref(),
            Some("gpui_platform_linux/client.rs")
        );
        for path in [
            "/home/someone/song.rs",
            "honeyamp-other/src/private.rs",
            "honeyamp/src/../private.rs",
            "honeyamp/src/a\nprivate.rs",
            "gpui_platform_private/src/input.rs",
        ] {
            assert_eq!(source(path), None);
        }
    }

    #[test]
    fn demo_panic_keeps_stderr_and_omits_private_data() {
        // The hook and demo profile are process wide.
        const CHILD: &str = "HONEYAMP_TEST_PANIC_REPORT";
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "crash::tests::demo_panic_keeps_stderr_and_omits_private_data", "--nocapture"])
                .env(CHILD, "1")
                .env("RUST_BACKTRACE", "0")
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            assert!(String::from_utf8_lossy(&result.stderr).contains("private-payload"), "{result:?}");
            return;
        }

        let profile = paths::demo_profile().unwrap();
        let folder = profile.path().join("cache/crashes");
        install();
        install();
        assert!(!folder.exists());
        let worker = std::thread::Builder::new()
            .name("private-thread".into())
            .spawn(|| panic!("private-payload https://example.org/song?user=test"))
            .unwrap();
        assert!(worker.join().is_err());
        assert_eq!(directory().unwrap(), folder);
        let reports: Vec<_> = fs::read_dir(&folder).unwrap().collect();
        assert_eq!(reports.len(), 1);
        let path = reports[0].as_ref().unwrap().path();
        let report = fs::read_to_string(&path).unwrap();
        assert!(report.starts_with(&format!("{HEADER}Version: {VERSION}\nPlatform: {OS} {ARCH}\nTime: ")));
        assert!(report.contains("\nLocation: honeyamp/src/crash.rs:"));
        assert_eq!(report.lines().count(), 5);
        for secret in ["private", "example.org", "user=test", "https:", "crash::tests"] {
            assert!(!report.contains(secret));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uncaught_panic_preserves_failure_with_or_without_a_writable_cache() {
        const CHILD: &str = "HONEYAMP_TEST_PANIC_CACHE";
        if let Some(cache) = std::env::var_os(CHILD) {
            assert_eq!(paths::cache_dir(), Some(PathBuf::from(cache).join("honeyamp")));
            install();
            panic!("private input /home/listener/Music/song.flac");
        }

        for blocked in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let cache = temp.path().join("honeyamp");
            if blocked {
                fs::write(&cache, "unrelated file").unwrap();
            }
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "crash::tests::uncaught_panic_preserves_failure_with_or_without_a_writable_cache"])
                .arg("--nocapture")
                .env(CHILD, temp.path())
                .env("XDG_CACHE_HOME", temp.path())
                .env("RUST_BACKTRACE", "0")
                .output()
                .unwrap();
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains("private input"));
            if blocked {
                assert_eq!(fs::read_to_string(cache).unwrap(), "unrelated file");
            } else {
                let mut entries = fs::read_dir(cache.join(FOLDER)).unwrap();
                let report = fs::read_to_string(entries.next().unwrap().unwrap().path()).unwrap();
                assert!(entries.next().is_none());
                assert!(report.contains("\nLocation: honeyamp/src/crash.rs:"));
                assert!(!report.contains("private") && !report.contains("/home/"));
            }
        }
    }

    #[test]
    fn concurrent_panics_in_the_same_clock_tick_get_distinct_reports() {
        let temp = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| save(temp.path(), Duration::ZERO, None).unwrap());
            }
        });
        assert_eq!(fs::read_dir(temp.path().join("crashes")).unwrap().count(), 4);
    }

    #[test]
    fn keep_recent_reports_without_touching_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path();
        let dir = prepare(cache).unwrap();
        let unrelated = dir.join("honeyamp-panic-1970-01-01_00-00-00.000000Z.txt");
        let newer = dir.join("honeyamp-panic-2099-12-31_23-59-59.000000Z.txt");
        fs::write(&unrelated, "unrelated file").unwrap();
        fs::write(&newer, "another unrelated file").unwrap();
        for i in 0..KEEP + 3 {
            save(cache, Duration::from_secs(i as u64), None).unwrap();
        }
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "unrelated file");
        assert_eq!(fs::read_to_string(newer).unwrap(), "another unrelated file");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), KEEP + 2);
        let oldest = dir.join("honeyamp-panic-1970-01-01_00-00-03.000000Z.txt");
        assert!(fs::read_to_string(&oldest).unwrap().contains("Time: 1970-01-01 00:00:03 UTC\nLocation: unknown"));
        // A clock correction must not discard the report we just wrote.
        save(cache, Duration::from_secs(1), None).unwrap();
        assert!(dir.join("honeyamp-panic-1970-01-01_00-00-01.000000Z.txt").is_file());
        assert!(!oldest.exists());
    }

    #[test]
    fn stop_writing_if_the_report_folder_fills_up_with_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = prepare(temp.path()).unwrap();
        for i in 0..MAX_ENTRIES {
            File::create(dir.join(i.to_string())).unwrap();
        }
        assert!(save(temp.path(), Duration::ZERO, None).is_err());
        assert_eq!(fs::read_dir(dir).unwrap().count(), MAX_ENTRIES);
    }

    #[cfg(unix)]
    #[test]
    fn refuse_linked_folders_and_never_follow_or_prune_linked_reports() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path();
        let other = tempfile::tempdir().unwrap();
        symlink(other.path(), cache.join("crashes")).unwrap();
        assert!(save(cache, Duration::ZERO, None).is_err());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);

        let dir = prepare(other.path()).unwrap();
        let target = cache.join("unrelated");
        fs::write(&target, HEADER).unwrap();
        let link = dir.join("honeyamp-panic-1970-01-01_00-00-00.000000Z.txt");
        symlink(&target, &link).unwrap();
        for i in 0..=KEEP {
            save(other.path(), Duration::from_secs(i as u64), None).unwrap();
        }
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(target).unwrap(), HEADER);
    }
}
