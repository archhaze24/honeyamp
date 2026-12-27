//! A terminal and the desktop can disagree about XDG_RUNTIME_DIR. Keep the
//! regular socket and lock for older clients. Publish the socket's location
//! to the same user over an abstract Unix socket for this data folder. The
//! kernel frees the address on exit, even if the player crashes.

use std::fs::{self, File, Metadata, OpenOptions, Permissions, TryLockError};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use honeyamp_core::paths;
use serde::{Deserialize, Serialize};

use super::{InstanceError, LOCK_NAME, REQUEST_TIMEOUT, SOCKET_NAME};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Profile {
    name: String,
    cache: Option<PathBuf>,
}

impl Profile {
    pub(super) fn locate(runtime: &Path) -> Option<Self> {
        let data = paths::data_dir()?;
        let cache = paths::cache_dir().filter(|dir| dir != runtime);
        Some(Self::new(&data, cache))
    }

    fn new(data: &Path, cache: Option<PathBuf>) -> Self {
        // A terminal can use a symlink to the desktop's data folder. Resolve
        // its existing parent even on the first launch, before creating any
        // folders. A demo never creates the real profile.
        let resolved = data.ancestors().find_map(|dir| {
            let parent = dir.canonicalize().ok()?;
            Some(parent.join(data.strip_prefix(dir).ok()?))
        });
        // Drop "." and redundant separators. As for the Windows pipe,
        // FNV-1a keeps the name short and stable across builds.
        let data: PathBuf = resolved.as_deref().unwrap_or(data).components().collect();
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in data.as_os_str().as_bytes() {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Self { name: format!("honeyamp-{}-{hash:016x}", uid()), cache }
    }

    fn address(&self) -> io::Result<SocketAddr> {
        SocketAddr::from_abstract_name(self.name.as_bytes())
    }

    pub(super) fn claim(&self) -> Result<Option<UnixListener>, InstanceError> {
        let listen_error = |source| InstanceError::Listen { path: format!("@{}", self.name).into(), source };
        let address = self.address().map_err(listen_error)?;
        let listener = match UnixListener::bind_addr(&address) {
            Ok(listener) => listener,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                // A just-closed listener can survive until a child execs.
                // Wait for the owner's record or for that copy to close.
                if self.active().map_err(listen_error)?.is_some() {
                    return Ok(None);
                }
                // A new launch may already have reserved the name between
                // bind and listen. The kernel still decides which one wins.
                match UnixListener::bind_addr(&address) {
                    Ok(listener) => listener,
                    Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Ok(None),
                    Err(e) => return Err(listen_error(e)),
                }
            }
            Err(e) => return Err(listen_error(e)),
        };
        // An older player started without a runtime folder uses only its cache lock.
        if self.legacy_cache().map_err(listen_error)?.is_some() {
            return Ok(None);
        }
        Ok(Some(listener))
    }

    fn legacy_cache(&self) -> io::Result<Option<PathBuf>> {
        if let Some(cache) = &self.cache
            && held(&cache.join(LOCK_NAME))?
        {
            return Ok(Some(cache.join(SOCKET_NAME)));
        }
        Ok(None)
    }

    fn active(&self) -> io::Result<Option<Record>> {
        // A subprocess may inherit the listener between fork and exec. If
        // the player quits in that gap, the last close resets this probe.
        // No command has been sent yet. Still check the legacy lock.
        match UnixStream::connect_addr(&self.address()?) {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Ok(None),
            result => Self::read_record(result?),
        }
    }

    fn read_record(stream: UnixStream) -> io::Result<Option<Record>> {
        check_peer(&stream)?;
        stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
        let mut bytes = Vec::new();
        match stream.take(64 * 1024).read_to_end(&mut bytes) {
            Ok(0) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(None),
            Err(e) => Err(e),
            Ok(_) => serde_json::from_slice(&bytes).map(Some).map_err(io::Error::other),
        }
    }
}

fn uid() -> libc::uid_t {
    // SAFETY: geteuid has no arguments or preconditions.
    unsafe { libc::geteuid() }
}

fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "unexpected owner, permissions or type of the control files")
}

fn lock_options(options: &mut OpenOptions) -> &mut OpenOptions {
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
}

fn check_lock(file: &File) -> io::Result<()> {
    let m = file.metadata()?;
    if !m.is_file() || m.uid() != uid() || m.nlink() != 1 {
        return Err(denied());
    }
    Ok(())
}

pub(super) fn open_lock(parent: &Path) -> io::Result<(File, File)> {
    let dir = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(parent)?;
    let m = dir.metadata()?;
    if m.uid() != uid() || m.mode() & 0o002 != 0 {
        return Err(denied());
    }
    let lock = lock_options(&mut OpenOptions::new())
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(fd_path(&dir).join(LOCK_NAME))?;
    check_lock(&lock)?;
    Ok((dir, lock))
}

// A shared probe lets multiple clients check an unused lock without
// mistaking each other for an owner.
fn held(path: &Path) -> io::Result<bool> {
    let file = match lock_options(&mut OpenOptions::new()).read(true).open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    check_lock(&file)?;
    match file.try_lock_shared() {
        Ok(()) => file.unlock().map(|()| false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Record {
    path: Vec<u8>,
    device: u64,
    inode: u64,
}

impl Record {
    fn matches(&self, m: &Metadata) -> bool {
        m.file_type().is_socket() && m.uid() == uid() && self.device == m.dev() && self.inode == m.ino()
    }
}

// Discovery sends only the socket identity. All commands still go through
// the same listener, in order, and stop reaching it as soon as it is unlinked.
#[derive(Debug)]
struct Discovery {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Discovery {
    fn serve(listener: UnixListener, record: &Record) -> io::Result<Box<Self>> {
        let address = listener.local_addr()?;
        let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = thread::Builder::new().name("ha-discovery".into()).spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    thread::sleep(std::time::Duration::from_millis(50));
                    continue;
                };
                if check_peer(&stream).is_ok() && stream.set_write_timeout(Some(REQUEST_TIMEOUT)).is_ok() {
                    let _ = stream.write_all(&bytes);
                }
            }
        })?;
        Ok(Box::new(Self { address, stop, thread: Some(thread) }))
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wake accept and wait for the kernel to release the abstract address.
        if UnixStream::connect_addr(&self.address).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

// A short address even when the path does not fit in sockaddr_un. Keep the
// descriptor open so later operations use exactly the inode we checked.
fn fd_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn socket_file(path: &Path) -> io::Result<(File, Metadata)> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW).open(path)?;
    let m = file.metadata()?;
    if !m.file_type().is_socket() || m.uid() != uid() {
        return Err(denied());
    }
    Ok((file, m))
}

pub(super) fn connect_instance(path: &Path, profile: Option<&Profile>) -> io::Result<UnixStream> {
    if let Some(profile) = profile
        && let Some(record) = profile.active()?
    {
        let target = Path::new(std::ffi::OsStr::from_bytes(&record.path));
        if !target.is_absolute() || target.file_name() != Some(SOCKET_NAME.as_ref()) {
            return Err(denied());
        }
        return connect(target, Some(&record));
    }
    // Older versions have no profile record. Only contact a socket while its
    // matching lock is actually held.
    if held(&path.with_file_name(LOCK_NAME))? {
        return connect(path, None);
    }
    if let Some(profile) = profile
        && let Some(cache) = profile.legacy_cache()?
    {
        return connect(&cache, None);
    }
    Err(io::ErrorKind::NotFound.into())
}

fn connect(path: &Path, record: Option<&Record>) -> io::Result<UnixStream> {
    let (file, m) = socket_file(path)?;
    if record.is_some_and(|r| !r.matches(&m)) {
        return Err(denied());
    }
    let stream = UnixStream::connect(fd_path(&file))?;
    check_peer(&stream)?;
    Ok(stream)
}

pub(super) fn check_peer(stream: &UnixStream) -> io::Result<()> {
    let mut credentials = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the live stream owns the fd, and len describes the writable ucred.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credentials).cast(),
            &mut len,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if len as usize != size_of::<libc::ucred>() || credentials.uid != uid() {
        return Err(denied());
    }
    Ok(())
}

#[derive(Debug)]
pub(super) struct Socket {
    _profile: Option<Box<Discovery>>,
    _dir: File,
    name: PathBuf,
    record: Record,
}

impl Socket {
    pub(super) fn remove(&self) {
        if fs::symlink_metadata(&self.name).is_ok_and(|m| self.record.matches(&m)) {
            let _ = fs::remove_file(&self.name);
        }
    }
}

// Also clean up if the process gives up before starting the command thread.
impl Drop for Socket {
    fn drop(&mut self) {
        self.remove();
    }
}

pub(super) fn bind(path: &Path, dir: File, profile: Option<UnixListener>) -> io::Result<(UnixListener, Socket)> {
    let name = fd_path(&dir).join(SOCKET_NAME);
    // The usual name may have been replaced by a file, symlink or unrelated listener.
    if let Ok(m) = fs::symlink_metadata(&name) {
        if !m.file_type().is_socket() || m.uid() != uid() {
            return Err(denied());
        }
        match UnixStream::connect(&name) {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(&name)?,
            Err(e) => return Err(e),
            Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
        }
    }
    let listener = UnixListener::bind(&name)?;
    let (file, m) = socket_file(&name)?;
    fs::set_permissions(fd_path(&file), Permissions::from_mode(0o600))?;
    let record = Record { path: path.as_os_str().as_bytes().to_owned(), device: m.dev(), inode: m.ino() };
    let profile = profile.map(|listener| Discovery::serve(listener, &record)).transpose()?;
    Ok((listener, Socket { _profile: profile, _dir: dir, name, record }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::{Claim, Endpoint, Guard, Reply, Request, SendError};
    use std::os::unix::fs::symlink;

    fn endpoint(base: &Path, profile: &str, runtime: Option<&Path>) -> Endpoint {
        let data = base.join(profile);
        let cache = data.join("cache");
        let dir = runtime.unwrap_or(&cache).to_owned();
        let profile = Profile::new(&data, runtime.map(|_| cache));
        Endpoint { dir, profile: Some(profile) }
    }

    fn start(endpoint: &Endpoint, label: &'static str) -> Guard {
        let Claim::Primary(primary) = endpoint.claim().unwrap() else { panic!("already running") };
        primary.serve(move |request| Reply::Ok(Some(format!("{label}: {request}")))).unwrap()
    }

    #[test]
    fn the_desktop_and_terminal_share_a_player_in_either_launch_order() {
        let base = tempfile::tempdir().unwrap();
        let runtime = base.path().join("runtime");
        let desktop = endpoint(base.path(), "user", Some(&runtime));
        let terminal = endpoint(base.path(), "user", None);
        let other = endpoint(base.path(), "user", Some(&base.path().join("other")));
        for owner in [&desktop, &terminal, &other] {
            let guard = start(owner, "one");
            for client in [&desktop, &terminal, &other] {
                assert!(matches!(client.claim().unwrap(), Claim::Running));
                assert_eq!(client.send(&Request::Show).unwrap(), Reply::Ok(Some("one: show".into())));
                assert_eq!(client.send(&Request::Quit).unwrap(), Reply::Ok(Some("one: quit".into())));
            }
            guard.release();
            assert!(matches!(other.send(&Request::Show), Err(SendError::NotRunning)));
            assert!(matches!(terminal.claim().unwrap(), Claim::Running));
        }
    }

    #[test]
    fn equivalent_data_paths_find_a_player_without_creating_the_data_folder() {
        let base = tempfile::tempdir().unwrap();
        let player = endpoint(base.path(), "missing/honeyamp", Some(&base.path().join("run")));
        let client = endpoint(base.path(), "missing//./honeyamp", None);
        let _guard = start(&player, "demo");
        assert!(matches!(client.claim().unwrap(), Claim::Running));
        assert_eq!(client.send(&Request::Show).unwrap(), Reply::Ok(Some("demo: show".into())));
        assert!(!base.path().join("missing").exists());
    }

    #[test]
    fn a_data_folder_alias_still_matches_after_the_first_launch_creates_the_profile() {
        let base = tempfile::tempdir().unwrap();
        let data = base.path().join("data");
        fs::create_dir(&data).unwrap();
        symlink(&data, base.path().join("alias")).unwrap();
        let player = endpoint(base.path(), "alias/new/honeyamp", Some(&base.path().join("run")));
        let _guard = start(&player, "one");
        assert!(!data.join("new").exists());
        fs::create_dir_all(data.join("new/honeyamp")).unwrap();
        for path in ["data/new/honeyamp", "alias/../data/new/honeyamp"] {
            let client = endpoint(base.path(), path, None);
            assert_eq!(client.send(&Request::Show).unwrap(), Reply::Ok(Some("one: show".into())));
            assert!(matches!(client.claim().unwrap(), Claim::Running));
        }
    }

    #[test]
    fn simultaneous_starts_in_different_runtime_folders_have_one_winner() {
        let base = tempfile::tempdir().unwrap();
        let a = endpoint(base.path(), "user", Some(&base.path().join("run")));
        let b = endpoint(base.path(), "user", None);
        let barrier = std::sync::Barrier::new(2);
        let claim = |e: &Endpoint| {
            barrier.wait();
            e.claim().unwrap()
        };
        let pair = std::thread::scope(|scope| {
            let first = scope.spawn(|| claim(&a));
            let second = claim(&b);
            (first.join().unwrap(), second)
        });
        assert!(matches!(pair, (Claim::Primary(_), Claim::Running) | (Claim::Running, Claim::Primary(_))));
    }

    #[test]
    fn independent_profiles_share_neither_commands_nor_locks() {
        let base = tempfile::tempdir().unwrap();
        let a = endpoint(base.path(), "one", Some(&base.path().join("a")));
        let b = endpoint(base.path(), "two", Some(&base.path().join("b")));
        let _first = start(&a, "one");
        let _second = start(&b, "two");
        for label in ["one", "two"] {
            let client = endpoint(base.path(), label, None);
            assert_eq!(client.send(&Request::Show).unwrap(), Reply::Ok(Some(format!("{label}: show"))));
        }
    }

    #[test]
    fn older_instances_with_only_the_runtime_or_cache_lock_are_found() {
        let base = tempfile::tempdir().unwrap();
        let client = endpoint(base.path(), "user", Some(&base.path().join("run")));
        let cache = endpoint(base.path(), "user", None);
        for dir in [&client.dir, &cache.dir] {
            let _guard = start(&Endpoint::in_dir(dir), "older");
            assert!(matches!(client.claim().unwrap(), Claim::Running));
            assert_eq!(client.send(&Request::Show).unwrap(), Reply::Ok(Some("older: show".into())));
        }
    }

    #[test]
    fn a_long_non_utf8_socket_path_works_in_another_environment() {
        let base = tempfile::tempdir().unwrap();
        let long = base.path().join("x".repeat(140)).join(std::ffi::OsStr::from_bytes(b"\xff"));
        let player = endpoint(base.path(), "user", Some(&long));
        let _guard = start(&player, "long");
        let client = endpoint(base.path(), "user", None);
        assert_eq!(client.send(&Request::Show).unwrap(), Reply::Ok(Some("long: show".into())));
    }

    #[test]
    fn an_inherited_descriptor_does_not_keep_the_player_lock_after_shutdown() {
        let base = tempfile::tempdir().unwrap();
        let player = Endpoint::in_dir(base.path());
        let guard = start(&player, "old");
        let _inherited = guard._lock.0.try_clone().unwrap();
        assert!(matches!(player.claim().unwrap(), Claim::Running));
        drop(guard);
        let Claim::Primary(primary) = player.claim().unwrap() else { panic!("lock held after shutdown") };
        let _during_startup = primary.lock.0.try_clone().unwrap();
        let _during_bind = primary.listener.try_clone().unwrap();
        drop(primary);
        assert!(!player.socket_path().exists());
        assert!(matches!(player.claim().unwrap(), Claim::Primary(_)));
    }

    #[test]
    fn a_discovery_listener_closed_before_the_reply_is_not_a_command_failure() {
        let base = tempfile::tempdir().unwrap();
        let client = endpoint(base.path(), "user", None);
        let profile = client.profile.as_ref().unwrap();
        let listener = UnixListener::bind_addr(&profile.address().unwrap()).unwrap();
        // Keep a duplicate of the listener open, as a subprocess does until exec.
        let inherited = listener.try_clone().unwrap();
        drop(listener);
        let probe = UnixStream::connect_addr(&profile.address().unwrap()).unwrap();
        drop(inherited);
        assert!(Profile::read_record(probe).unwrap().is_none());
    }

    #[test]
    fn stale_or_replaced_sockets_receive_no_commands_and_survive_cleanup() {
        let base = tempfile::tempdir().unwrap();
        let player = endpoint(base.path(), "user", Some(&base.path().join("run")));
        let client = endpoint(base.path(), "user", None);
        let guard = start(&player, "old");
        let name = player.socket_path();
        fs::rename(&name, base.path().join("previous")).unwrap();
        let replacement = UnixListener::bind(&name).unwrap();
        replacement.set_nonblocking(true).unwrap();
        assert!(matches!(client.send(&Request::Show), Err(SendError::Io { .. })));
        drop(guard);
        assert!(name.exists());
        let reply = client.send(&Request::Show);
        assert!(matches!(reply, Err(SendError::NotRunning)), "{reply:?}");
        assert_eq!(replacement.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn regular_files_and_symlinks_are_never_overwritten() {
        let base = tempfile::tempdir().unwrap();
        let player = endpoint(base.path(), "user", Some(base.path()));
        let target = base.path().join("keep");
        fs::write(&target, b"keep").unwrap();
        fs::write(player.socket_path(), b"keep").unwrap();
        assert!(player.claim().is_err());
        assert_eq!(fs::read(player.socket_path()).unwrap(), b"keep");
        for path in [player.socket_path(), player.lock_path()] {
            fs::remove_file(&path).unwrap();
            symlink(&target, &path).unwrap();
            assert!(player.claim().is_err());
            assert!(path.is_symlink());
            fs::remove_file(&path).unwrap();
        }
        fs::hard_link(&target, player.lock_path()).unwrap();
        assert!(player.claim().is_err());
        assert_eq!(fs::read(target).unwrap(), b"keep");
    }

    #[test]
    fn lock_contents_never_block_a_restart_or_get_overwritten() {
        let base = tempfile::tempdir().unwrap();
        let player = endpoint(base.path(), "user", Some(base.path()));
        let partial = br#"{"path":[47,116"#;
        fs::write(player.lock_path(), partial).unwrap();
        let lock = File::open(player.lock_path()).unwrap();
        lock.try_lock().unwrap();
        assert!(matches!(player.claim().unwrap(), Claim::Running));
        lock.unlock().unwrap();
        drop(lock);
        let _guard = start(&player, "restarted");
        assert_eq!(player.send(&Request::Show).unwrap(), Reply::Ok(Some("restarted: show".into())));
        assert_eq!(fs::read(player.lock_path()).unwrap(), partial);
    }

    #[test]
    fn shared_or_symlinked_runtime_folders_receive_no_files() {
        let base = tempfile::tempdir().unwrap();
        let private = base.path().join("private");
        let link = base.path().join("redirect");
        fs::create_dir(&private).unwrap();
        symlink(&private, &link).unwrap();
        assert!(Endpoint::in_dir(&link).claim().is_err());
        fs::set_permissions(&private, Permissions::from_mode(0o777)).unwrap();
        assert!(Endpoint::in_dir(&private).claim().is_err());
        assert_eq!(fs::read_dir(private).unwrap().count(), 0);
    }
}
