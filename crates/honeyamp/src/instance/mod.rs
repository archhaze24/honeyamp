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
//! folder of [`honeyamp_core::paths`].

pub mod protocol;

use std::ffi::OsString;
use std::fs::{DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use protocol::{ProtocolError, Reply, Request};

const SOCKET_NAME: &str = "honeyamp.sock";
const LOCK_NAME: &str = "honeyamp.lock";
/// How long the instance waits for a client to send its request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a client waits for the reply.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest request line read; anything longer is cut off.
const MAX_REQUEST: u64 = 64 * 1024;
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
/// macOS `$TMPDIR` if it is one, else `cache`.
fn runtime_dir(xdg_runtime_dir: Option<OsString>, tmpdir: Option<OsString>, cache: Option<PathBuf>) -> Option<PathBuf> {
    let absolute = |value: Option<OsString>| value.map(PathBuf::from).filter(|path| path.is_absolute());
    // On Linux `$TMPDIR` is usually the shared /tmp, no place for a per-user socket.
    let tmpdir = if cfg!(target_os = "macos") { absolute(tmpdir) } else { None };
    absolute(xdg_runtime_dir).or(tmpdir).or(cache)
}

/// Where the socket and the lock file of an instance are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    dir: PathBuf,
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
        Ok(Endpoint { dir })
    }

    /// An endpoint in the given folder.
    pub fn in_dir(dir: impl Into<PathBuf>) -> Endpoint {
        Endpoint { dir: dir.into() }
    }

    /// The socket file.
    pub fn socket_path(&self) -> PathBuf {
        self.dir.join(SOCKET_NAME)
    }

    fn lock_path(&self) -> PathBuf {
        self.dir.join(LOCK_NAME)
    }

    /// Sends a request to the running instance and waits for its reply.
    pub fn send(&self, request: &Request) -> Result<Reply, SendError> {
        let path = self.socket_path();
        let stream = match UnixStream::connect(&path) {
            Ok(stream) => stream,
            // No socket, or a socket nobody listens on any more.
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
                return Err(SendError::NotRunning);
            }
            Err(source) => return Err(SendError::Io { path, source }),
        };
        let exchange = || -> io::Result<String> {
            stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
            stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
            writeln!(&stream, "{request}")?;
            stream.shutdown(Shutdown::Write)?;
            let mut reply = String::new();
            (&stream).take(MAX_REPLY).read_to_string(&mut reply)?;
            Ok(reply)
        };
        let reply = exchange().map_err(|source| SendError::Io { path: path.clone(), source })?;
        Ok(Reply::decode(&reply)?)
    }

    /// Becomes the instance if no other process is, taking the lock and the socket.
    pub fn claim(&self) -> Result<Claim, InstanceError> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|source| InstanceError::CreateDir { path: self.dir.clone(), source })?;
        let lock_path = self.lock_path();
        let lock_error = |source| InstanceError::Lock { path: lock_path.clone(), source };
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path);
        let lock = lock.map_err(lock_error)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(Claim::Running),
            Err(TryLockError::Error(source)) => return Err(lock_error(source)),
        }

        let socket = self.socket_path();
        let listen_error = |source| InstanceError::Listen { path: socket.clone(), source };
        // Holding the lock, any socket file is a leftover of an instance that is gone.
        match std::fs::remove_file(&socket) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(listen_error(error)),
        }
        let listener = UnixListener::bind(&socket).map_err(listen_error)?;
        std::fs::set_permissions(&socket, Permissions::from_mode(0o600)).map_err(listen_error)?;
        Ok(Claim::Primary(Primary { listener, lock, socket }))
    }
}

/// The lock and the socket of the instance, not answering yet.
#[derive(Debug)]
pub struct Primary {
    listener: UnixListener,
    lock: File,
    socket: PathBuf,
}

impl Primary {
    /// Answers every request with `handler` on a thread of its own, one connection
    /// at a time, until the process ends.
    pub fn serve(self, handler: impl Fn(Request) -> Reply + Send + 'static) -> Result<Guard, InstanceError> {
        let Primary { listener, lock, socket } = self;
        std::thread::Builder::new()
            .name("honeyamp-control".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    match stream {
                        // A client that misbehaves only loses its own connection.
                        Ok(stream) => {
                            let _ = answer(&stream, &handler);
                        }
                        // Out of file descriptors and the like: wait instead of spinning.
                        Err(_) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
            })
            .map_err(InstanceError::Thread)?;
        Ok(Guard { _lock: lock, socket })
    }
}

/// Reads one request from a client and writes the reply.
fn answer(stream: &UnixStream, handler: &impl Fn(Request) -> Reply) -> io::Result<()> {
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_REQUEST)).read_line(&mut line)?;
    let reply = match Request::decode(&line) {
        Ok(request) => handler(request),
        Err(error) => Reply::Error(error.to_string()),
    };
    writeln!(&*stream, "{reply}")
}

/// Keeps this process the instance: holds the lock while it lives and removes the
/// socket file when it is released or dropped.
#[derive(Debug)]
pub struct Guard {
    _lock: File,
    socket: PathBuf,
}

impl Guard {
    /// Removes the socket file, so that no new client connects. The lock stays until
    /// the guard is dropped or the process ends.
    pub fn release(&self) {
        remove_socket(&self.socket);
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        remove_socket(&self.socket);
    }
}

fn remove_socket(path: &Path) {
    // Already gone is as good as removed.
    let _ = std::fs::remove_file(path);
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
    fn a_request_reaches_the_instance_and_its_reply_comes_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        assert!(matches!(endpoint.send(&Request::Show), Err(SendError::NotRunning)));

        let guard = primary(&endpoint).serve(echo).expect("serve");
        let reply = endpoint.send(&Request::Command("seek +10".into())).expect("send");
        assert_eq!(reply, Reply::Ok(Some("seek +10".into())));
        assert_eq!(endpoint.send(&Request::TogglePopup).expect("send"), Reply::Ok(Some("toggle-popup".into())));
        assert_eq!(endpoint.send(&Request::Quit).expect("send"), Reply::Error("not now".into()));

        // A second process finds the instance.
        assert!(matches!(endpoint.claim().expect("claim"), Claim::Running));

        drop(guard);
        assert!(!endpoint.socket_path().exists(), "the socket is removed with the guard");
        assert!(matches!(endpoint.send(&Request::Show), Err(SendError::NotRunning)));
        // The lock went with the guard: the next process becomes the instance.
        assert!(matches!(endpoint.claim().expect("claim"), Claim::Primary(_)));
    }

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
    fn a_bad_request_gets_an_error_reply() {
        let dir = tempfile::tempdir().expect("temp dir");
        let endpoint = Endpoint::in_dir(dir.path());
        let _guard = primary(&endpoint).serve(echo).expect("serve");
        let stream = UnixStream::connect(endpoint.socket_path()).expect("connect");
        writeln!(&stream, "dance").expect("write");
        let mut reply = String::new();
        (&stream).read_to_string(&mut reply).expect("read");
        assert_eq!(Reply::decode(&reply), Ok(Reply::Error("unknown request `dance`".into())));
    }

    #[test]
    fn runtime_folder_choice() {
        let cache = Some(PathBuf::from("/home/me/.cache/honeyamp"));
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
