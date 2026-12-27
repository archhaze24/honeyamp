//! One honeyamp per user, controlled from the command line.
//!
//! The first process to start takes a lock file and listens on a Unix domain socket
//! next to it; every later `honeyamp` connects to that socket, sends one [`Request`]
//! and prints the [`Reply`] (see [`protocol`]). The lock decides who is first: the
//! kernel releases it when the process ends, however it ends, so a socket file left
//! behind by a crash is recognised as stale and replaced.
//!
//! Both files live in the per-user runtime folder: `$XDG_RUNTIME_DIR` when it is set
//! (Linux), else `$TMPDIR` on macOS (a private per-user folder there), else the cache
//! folder of [`honeyamp_core::paths`]. On Linux an abstract socket for the user's
//! data folder identifies the player across different runtime folders.
//!
//! Windows has no socket file: the lock file is in the cache folder, and the instance
//! listens on a named pipe whose name follows from that folder (`pipe`).

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod pipe;
pub mod protocol;

use std::ffi::OsString;
#[cfg(not(target_os = "linux"))]
use std::fs::OpenOptions;
#[cfg(all(unix, not(target_os = "linux")))]
use std::fs::Permissions;
use std::fs::{DirBuilder, File, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
#[cfg(all(unix, not(target_os = "linux")))]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::net::UnixListener;
#[cfg(all(unix, any(test, not(target_os = "linux"))))]
use std::os::unix::net::UnixStream;
#[cfg(all(unix, any(test, not(target_os = "linux"))))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::time::Duration;

#[cfg(target_os = "linux")]
use linux::Socket;
#[cfg(not(target_os = "linux"))]
type Socket = PathBuf;

pub use protocol::{ProtocolError, Reply, Request};

#[cfg(unix)]
const SOCKET_NAME: &str = "honeyamp.sock";
const LOCK_NAME: &str = "honeyamp.lock";
/// How long the instance waits for a client to send its request.
#[cfg(unix)]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a client waits for the reply.
#[cfg(unix)]
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum wire size including the terminating newline.
pub(crate) const MAX_REQUEST: u64 = 64 * 1024;
const REQUEST_TOO_LONG: &str = "Command not run. Shorten it so the entire request fits in 64 KiB.";
const REPLY_TOO_LONG: &str =
    "Reply exceeds 1 MiB. The command may have run. Retry only if the expected change is missing in the player.";
/// The longest reply read.
const MAX_REPLY: u64 = 1024 * 1024;

/// Why this process can become neither the instance nor a client of it.
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    /// No folder to put the socket in.
    #[error("cannot find a folder for the control socket: neither $XDG_RUNTIME_DIR nor a home folder is known")]
    NoRuntimeDir,
    /// The folder of the socket cannot be created.
    #[error("cannot create {path}: {source}")]
    CreateDir {
        /// The folder.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
    /// The lock file cannot be opened or locked.
    #[error("cannot lock {path}: {source}")]
    Lock {
        /// The lock file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
    /// The socket cannot be created.
    #[error("cannot listen on {path}: {source}")]
    Listen {
        /// The socket file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
    /// The thread that answers clients cannot be started.
    #[error("cannot start the thread that answers commands: {0}")]
    Thread(#[source] io::Error),
}

/// Why a request did not reach the running instance or got no proper reply.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    /// No instance listens on the socket.
    #[error("honeyamp is not running")]
    NotRunning,
    /// The connection failed midway.
    #[error("cannot talk to the running honeyamp over {path}: {source}")]
    Io {
        /// The socket file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
    /// The reply does not follow the protocol.
    #[error("the running honeyamp answered with something unexpected: {0}")]
    Protocol(#[from] ProtocolError),
}

/// The per-user runtime folder: `$XDG_RUNTIME_DIR` if it is an absolute path, else on
/// macOS `$TMPDIR` if it is one, else `cache`. Always `cache` on Windows.
fn runtime_dir(xdg_runtime_dir: Option<OsString>, tmpdir: Option<OsString>, cache: Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(windows) {
        return cache;
    }
    let absolute = |value: Option<OsString>| value.map(PathBuf::from).filter(|path| path.is_absolute());
    // On Linux `$TMPDIR` is usually the shared /tmp, no place for a per-user socket.
    let tmpdir = if cfg!(target_os = "macos") { absolute(tmpdir) } else { None };
    absolute(xdg_runtime_dir).or(tmpdir).or(cache)
}

/// Where the socket and the lock file of an instance are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    dir: PathBuf,
    #[cfg(target_os = "linux")]
    profile: Option<linux::Profile>,
}

/// The outcome of [`Endpoint::claim`].
#[derive(Debug)]
pub enum Claim {
    /// This process is the instance: serve the socket with [`Primary::serve`].
    Primary(Primary),
    /// Another process is the instance.
    Running,
}

impl Endpoint {
    /// The endpoint in the per-user runtime folder (see the [module documentation](self)).
    pub fn locate() -> Result<Endpoint, InstanceError> {
        let dir = runtime_dir(
            std::env::var_os("XDG_RUNTIME_DIR"),
            std::env::var_os("TMPDIR"),
            honeyamp_core::paths::cache_dir(),
        )
        .ok_or(InstanceError::NoRuntimeDir)?;
        Ok(Endpoint {
            #[cfg(target_os = "linux")]
            profile: linux::Profile::locate(&dir),
            dir,
        })
    }

    /// An endpoint in the given folder.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Endpoint {
        Endpoint {
            dir: dir.into(),
            #[cfg(target_os = "linux")]
            profile: None,
        }
    }

    /// The socket file (on Windows, the name of the pipe).
    pub fn socket_path(&self) -> PathBuf {
        #[cfg(windows)]
        {
            pipe::name(&self.dir)
        }
        #[cfg(unix)]
        {
            self.dir.join(SOCKET_NAME)
        }
    }

    fn lock_path(&self) -> PathBuf {
        self.dir.join(LOCK_NAME)
    }

    /// Sends a request to the running instance and waits for its reply.
    pub fn send(&self, request: &Request) -> Result<Reply, SendError> {
        let reply = self.exchange(request)?;
        // An older instance rejects the new verb before toggling anything. Retry
        // only that explicit rejection, since toggling twice would undo the user's action.
        if matches!(request, Request::TogglePopupWithToken(_))
            && matches!(&reply, Reply::Error(message) if message == &format!("unknown request `{}`", protocol::TOGGLE_WITH_TOKEN))
        {
            return self.exchange(&Request::TogglePopup);
        }
        Ok(reply)
    }

    fn exchange(&self, request: &Request) -> Result<Reply, SendError> {
        let line = format!("{request}\n");
        if line.len() as u64 > MAX_REQUEST {
            return Ok(Reply::Error(REQUEST_TOO_LONG.into()));
        }
        let path = self.socket_path();
        #[cfg(target_os = "linux")]
        let connection = linux::connect_instance(&path, self.profile.as_ref());
        #[cfg(not(target_os = "linux"))]
        let connection = connect(&path);
        let stream = match connection {
            Ok(stream) => stream,
            // No socket, or a socket nobody listens on any more.
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
                return Err(SendError::NotRunning);
            }
            Err(source) => return Err(SendError::Io { path, source }),
        };
        let exchange = || -> io::Result<String> {
            #[cfg(unix)]
            {
                stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
                stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
            }
            // The newline completes the request. A fast peer may already
            // have answered and closed by the time shutdown(Write) runs,
            // which can discard a perfectly good reply on macOS.
            (&stream).write_all(line.as_bytes())?;
            let mut reply = String::new();
            (&stream).take(MAX_REPLY + 1).read_to_string(&mut reply)?;
            Ok(reply)
        };
        let reply = exchange().map_err(|source| SendError::Io { path: path.clone(), source })?;
        if reply.len() as u64 > MAX_REPLY {
            return Ok(Reply::Error(REPLY_TOO_LONG.into()));
        }
        Ok(Reply::decode(&reply)?)
    }

    /// Becomes the instance if no other process is, taking the lock and the socket.
    pub fn claim(&self) -> Result<Claim, InstanceError> {
        #[cfg(target_os = "linux")]
        let profile_lock = if let Some(profile) = &self.profile {
            let Some(lock) = profile.claim()? else { return Ok(Claim::Running) };
            Some(lock)
        } else {
            None
        };
        let mut folder = DirBuilder::new();
        folder.recursive(true);
        #[cfg(unix)]
        folder.mode(0o700);
        folder.create(&self.dir).map_err(|source| InstanceError::CreateDir { path: self.dir.clone(), source })?;
        let lock_path = self.lock_path();
        let lock_error = |source| InstanceError::Lock { path: lock_path.clone(), source };
        #[cfg(target_os = "linux")]
        let (directory, lock) = linux::open_lock(&self.dir).map_err(lock_error)?;
        #[cfg(not(target_os = "linux"))]
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path);
        #[cfg(not(target_os = "linux"))]
        let lock = lock.map_err(lock_error)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(Claim::Running),
            Err(TryLockError::Error(source)) => return Err(lock_error(source)),
        }

        let lock = InstanceLock(lock);
        let socket = self.socket_path();
        let listen_error = |source| InstanceError::Listen { path: socket.clone(), source };
        #[cfg(windows)]
        let listener = pipe::Listener::bind(&socket).map_err(listen_error)?;
        #[cfg(target_os = "linux")]
        let (listener, socket) = linux::bind(&socket, directory, profile_lock).map_err(listen_error)?;
        #[cfg(all(unix, not(target_os = "linux")))]
        let listener = {
            // Holding the lock, any socket file is a leftover of an instance that is gone.
            match std::fs::remove_file(&socket) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(listen_error(error)),
            }
            let listener = UnixListener::bind(&socket).map_err(listen_error)?;
            std::fs::set_permissions(&socket, Permissions::from_mode(0o600)).map_err(listen_error)?;
            listener
        };
        Ok(Claim::Primary(Primary { listener, lock, socket }))
    }
}

/// A connection to the instance: the socket, or the pipe on Windows.
#[cfg(all(unix, any(test, not(target_os = "linux"))))]
fn connect(path: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

#[cfg(windows)]
use pipe::connect;

/// A subprocess can inherit the descriptor between fork and exec. Closing
/// our copy alone can keep the lock alive even after a failed startup.
#[derive(Debug)]
struct InstanceLock(File);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// The lock and the socket of the instance, not answering yet.
#[derive(Debug)]
pub struct Primary {
    #[cfg(unix)]
    listener: UnixListener,
    #[cfg(windows)]
    listener: pipe::Listener,
    #[cfg_attr(windows, allow(dead_code, reason = "a pipe is no file to remove"))]
    socket: Socket,
    // Release the endpoint before another process can take its lock.
    lock: InstanceLock,
}

impl Primary {
    /// Answers every request with `handler` on a thread of its own, one connection
    /// at a time, until the process ends.
    #[cfg(unix)]
    pub fn serve(self, handler: impl Fn(Request) -> Reply + Send + 'static) -> Result<Guard, InstanceError> {
        let Primary { listener, lock, socket } = self;
        std::thread::Builder::new()
            .name("ha-ipc".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    match stream {
                        // A client that misbehaves only loses its own connection.
                        Ok(stream) => {
                            #[cfg(target_os = "linux")]
                            if linux::check_peer(&stream).is_err() {
                                continue;
                            }
                            let timeouts = stream
                                .set_read_timeout(Some(REQUEST_TIMEOUT))
                                .and_then(|()| stream.set_write_timeout(Some(REQUEST_TIMEOUT)));
                            if timeouts.is_ok() {
                                let _ = answer(&stream, &handler);
                            }
                        }
                        // Out of file descriptors and the like: wait instead of spinning.
                        Err(_) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
            })
            .map_err(InstanceError::Thread)?;
        Ok(Guard { _lock: lock, socket })
    }

    /// Answers every request with `handler`, one at a time, until the guard is
    /// released. Each client is read on a thread of its own.
    #[cfg(windows)]
    pub fn serve(self, handler: impl Fn(Request) -> Reply + Send + 'static) -> Result<Guard, InstanceError> {
        let Primary { listener, lock, .. } = self;
        let handler = std::sync::Mutex::new(handler);
        let server = listener
            .serve(move |stream| {
                let _ = answer(&stream, |request| {
                    let handler = handler.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    handler(request)
                });
            })
            .map_err(InstanceError::Thread)?;
        Ok(Guard { server, _lock: lock })
    }
}

/// Reads one request from a client and writes the reply.
fn answer<S>(stream: S, handler: impl FnOnce(Request) -> Reply) -> io::Result<()>
where
    S: Read + Write,
{
    let mut stream = stream;
    let mut line = String::new();
    BufReader::new((&mut stream).take(MAX_REQUEST + 1)).read_line(&mut line)?;
    if line.len() as u64 > MAX_REQUEST {
        return writeln!(stream, "error {REQUEST_TOO_LONG}");
    }
    let reply = match Request::decode(&line) {
        Ok(request) => handler(request),
        Err(error) => Reply::Error(error.to_string()),
    };
    let response = format!("{reply}\n");
    if response.len() as u64 > MAX_REPLY {
        return writeln!(stream, "error {REPLY_TOO_LONG}");
    }
    stream.write_all(response.as_bytes())
}

/// Keeps this process the instance: holds the lock while it lives and removes the
/// socket file when it is released or dropped.
#[derive(Debug)]
pub struct Guard {
    /// Stops before the lock goes.
    #[cfg(windows)]
    server: pipe::Server,
    #[cfg(unix)]
    socket: Socket,
    _lock: InstanceLock,
}

impl Guard {
    /// Removes the socket file, so that no new client connects. The lock stays until
    /// the guard is dropped or the process ends.
    pub fn release(&self) {
        #[cfg(unix)]
        remove_socket(&self.socket);
        #[cfg(windows)]
        self.server.stop();
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
impl Drop for Guard {
    fn drop(&mut self) {
        remove_socket(&self.socket);
    }
}

#[cfg(unix)]
fn remove_socket(socket: &Socket) {
    // Already gone is as good as removed.
    #[cfg(target_os = "linux")]
    socket.remove();
    #[cfg(not(target_os = "linux"))]
    let _ = std::fs::remove_file(socket);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo(request: Request) -> Reply {
        match request {
            Request::Command(text) => Reply::Ok(Some(text)),
            Request::Quit => Reply::Error("not now".into()),
            other => Reply::Ok(Some(other.to_string())),
        }
    }

    fn primary(endpoint: &Endpoint) -> Primary {
        match endpoint.claim().expect("claim") {
            Claim::Primary(primary) => primary,
            Claim::Running => panic!("expected to become the instance"),
        }
    }

    #[test]
    fn api_reaches_the_running_instance_as_one_request() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        let _guard = primary(&endpoint)
            .serve(|request| match request {
                Request::Api(text) => Reply::Ok(Some(text)),
                _ => Reply::Error("unexpected command".into()),
            })
            .unwrap();
        let body = r#"{"api":1,"id":"line\nbreak","method":"player.state"}"#;
        assert_eq!(endpoint.send(&Request::Api(body.into())).unwrap(), Reply::Ok(Some(body.into())));
        let fits = "x".repeat(MAX_REQUEST as usize - "api \n".len());
        assert_eq!(endpoint.send(&Request::Api(fits.clone())).unwrap(), Reply::Ok(Some(fits.clone())));
        assert_eq!(endpoint.send(&Request::Api(format!("{fits}x"))).unwrap(), Reply::Error(REQUEST_TOO_LONG.into()));
    }

    #[test]
    fn a_request_reaches_the_instance_and_its_reply_comes_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        assert!(matches!(endpoint.send(&Request::Show), Err(SendError::NotRunning)));

        let guard = primary(&endpoint).serve(echo).expect("serve");
        let reply = endpoint.send(&Request::Command("seek +10".into())).expect("send");
        assert_eq!(reply, Reply::Ok(Some("seek +10".into())));
        assert_eq!(endpoint.send(&Request::TogglePopup).expect("send"), Reply::Ok(Some("toggle-popup".into())));
        assert_eq!(
            endpoint.send(&Request::TogglePopupWithToken("example-token".into())).expect("send"),
            Reply::Ok(Some("toggle-popup-with-token example-token".into()))
        );
        assert_eq!(endpoint.send(&Request::Quit).expect("send"), Reply::Error("not now".into()));

        // A second process finds the instance.
        assert!(matches!(endpoint.claim().expect("claim"), Claim::Running));

        drop(guard);
        // Looking at a pipe's name would connect to it.
        #[cfg(unix)]
        assert!(!endpoint.socket_path().exists(), "the socket is removed with the guard");
        assert!(matches!(endpoint.send(&Request::Show), Err(SendError::NotRunning)));
        // The lock went with the guard: the next process becomes the instance.
        assert!(matches!(endpoint.claim().expect("claim"), Claim::Primary(_)));
    }

    #[test]
    fn a_token_request_falls_back_when_an_older_instance_rejects_the_verb() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        let _guard = primary(&endpoint)
            .serve(|request| match request {
                Request::TogglePopupWithToken(_) => Reply::Error("unknown request `toggle-popup-with-token`".into()),
                Request::TogglePopup => Reply::Ok(Some("popup shown".into())),
                _ => panic!("unexpected request"),
            })
            .expect("serve");
        assert_eq!(
            endpoint.send(&Request::TogglePopupWithToken("example-token".into())).expect("send"),
            Reply::Ok(Some("popup shown".into()))
        );
    }

    #[test]
    fn a_failed_token_request_is_not_replayed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        let _guard = primary(&endpoint)
            .serve(|request| match request {
                Request::TogglePopupWithToken(_) => Reply::Error("honeyamp did not answer in time".into()),
                _ => Reply::Ok(None),
            })
            .expect("serve");
        assert_eq!(
            endpoint.send(&Request::TogglePopupWithToken("example-token".into())).expect("send"),
            Reply::Error("honeyamp did not answer in time".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_socket_is_replaced() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        // A socket file whose listener is gone, as a crashed instance leaves it.
        drop(UnixListener::bind(endpoint.socket_path()).expect("bind"));
        assert!(endpoint.socket_path().exists());
        assert!(matches!(endpoint.send(&Request::Show), Err(SendError::NotRunning)));

        let _guard = primary(&endpoint).serve(echo).expect("serve");
        assert_eq!(endpoint.send(&Request::Show).expect("send"), Reply::Ok(Some("show".into())));
    }

    #[test]
    fn released_guard_stops_new_clients_but_keeps_the_lock() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path().join("nested"));
        let guard = primary(&endpoint).serve(echo).expect("serve");
        guard.release();
        assert!(matches!(endpoint.send(&Request::Show), Err(SendError::NotRunning)));
        assert!(matches!(endpoint.claim().expect("claim"), Claim::Running));
    }

    #[test]
    fn oversized_requests_never_run_as_partial_commands() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_dir(dir.path());
        let _guard = primary(&endpoint).serve(echo).unwrap();
        let fits = "x".repeat(MAX_REQUEST as usize - "cmd \n".len());
        assert_eq!(endpoint.send(&Request::Command(fits.clone())).unwrap(), Reply::Ok(Some(fits.clone())));
        let oversized = Request::Command(format!("{fits}y"));
        assert!(matches!(endpoint.send(&oversized), Ok(Reply::Error(_))));
        // The server also rejects a line from a client without a size check.
        let stream = connect(&endpoint.socket_path()).unwrap();
        writeln!(&stream, "{oversized}").unwrap();
        let mut reply = String::new();
        (&stream).read_to_string(&mut reply).unwrap();
        assert!(matches!(Reply::decode(&reply), Ok(Reply::Error(_))));
    }

    #[test]
    fn oversized_replies_are_not_reported_as_success() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_dir(dir.path());
        let _guard = primary(&endpoint).serve(|_| Reply::Ok(Some("x".repeat(MAX_REPLY as usize)))).unwrap();
        assert_eq!(endpoint.send(&Request::Show).unwrap(), Reply::Error(REPLY_TOO_LONG.into()));
    }

    #[cfg(unix)]
    #[test]
    fn quick_replies_are_delivered_once_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::in_dir(dir.path());
        let index = std::cell::Cell::new(0);
        let _guard = primary(&endpoint)
            .serve(move |_| {
                let count = index.get() + 1;
                index.set(count);
                Reply::Ok(Some(count.to_string()))
            })
            .unwrap();
        for count in 1..=128 {
            assert_eq!(endpoint.send(&Request::Show).unwrap(), Reply::Ok(Some(count.to_string())));
        }
    }

    #[test]
    fn a_bad_request_gets_an_error_reply() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        let _guard = primary(&endpoint).serve(echo).expect("serve");
        let stream = connect(&endpoint.socket_path()).expect("connect");
        writeln!(&stream, "dance").expect("write");
        let mut reply = String::new();
        (&stream).read_to_string(&mut reply).expect("read");
        assert_eq!(Reply::decode(&reply), Ok(Reply::Error("unknown request `dance`".into())));
    }

    #[test]
    fn runtime_folder_choice() {
        let cache = Some(PathBuf::from("/home/me/.cache/honeyamp"));
        if cfg!(windows) {
            assert_eq!(runtime_dir(Some("C:\\run".into()), Some("C:\\tmp".into()), cache.clone()), cache);
            return;
        }
        let run =
            |xdg: Option<&str>, tmp: Option<&str>| runtime_dir(xdg.map(Into::into), tmp.map(Into::into), cache.clone());
        assert_eq!(run(Some("/run/user/1000"), Some("/tmp")), Some(PathBuf::from("/run/user/1000")));
        // A relative value is not trusted.
        assert_eq!(run(Some("run"), None), cache);
        let expected_without_xdg =
            if cfg!(target_os = "macos") { Some(PathBuf::from("/var/folders/x/T")) } else { cache.clone() };
        assert_eq!(run(None, Some("/var/folders/x/T")), expected_without_xdg);
        assert_eq!(runtime_dir(None, None, None), None);
    }
}
