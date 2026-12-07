//! The control channel on Windows: a named pipe, `\\.\pipe\honeyamp-<hash of the
//! folder>`, open to this computer only.
//!
//! The instance keeps one instance of the pipe waiting for the next client. A client
//! that connects gets a thread of its own, which reads the request and writes the reply,
//! while a new instance of the pipe waits for the next client; a client that never sends
//! anything only holds up its own thread.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

/// How long a client waits while every instance of the pipe is busy.
const BUSY_WAIT: Duration = Duration::from_secs(2);
/// The pipe's buffers in each direction.
const BUFFER: u32 = 64 * 1024;

/// The name of the pipe of the endpoint in `dir`: per user, since the folder is.
pub(super) fn name(dir: &Path) -> PathBuf {
    // FNV-1a over the folder's UTF-16 units: short, and stable from one build to the next.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for unit in dir.as_os_str().encode_wide() {
        for byte in unit.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    PathBuf::from(format!(r"\\.\pipe\honeyamp-{hash:016x}"))
}

/// Connects to the pipe as a client. A pipe nobody serves is `NotFound`.
pub(super) fn connect(name: &Path) -> io::Result<File> {
    let started = Instant::now();
    loop {
        // Identification only: the instance cannot act as this client.
        let opened = OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION).open(name);
        match opened {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && started.elapsed() < BUSY_WAIT => {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

/// Creates an instance of the pipe; `first` fails when some other process has it already.
fn create(name: &Path, first: bool) -> io::Result<OwnedHandle> {
    let wide: Vec<u16> = OsStr::new(name).encode_wide().chain(Some(0)).collect();
    let mode = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    // SAFETY: the name ends in a zero; no security attributes (the default of the user's
    // token: only the user, the administrators and the system may write to it). The
    // handle is checked before it is owned.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            std::ptr::null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a valid handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Waits for a client on an instance of the pipe.
fn accept(pipe: &OwnedHandle) -> io::Result<()> {
    // SAFETY: a valid pipe handle, waited on synchronously.
    if unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) } != 0 {
        return Ok(());
    }
    // SAFETY: no arguments.
    match unsafe { GetLastError() } {
        // The client connected between the creation and the wait.
        ERROR_PIPE_CONNECTED => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// The first instance of the pipe, before anyone is answered.
#[derive(Debug)]
pub(super) struct Listener {
    name: PathBuf,
    first: OwnedHandle,
}

impl Listener {
    /// Takes the pipe's name.
    pub(super) fn bind(name: &Path) -> io::Result<Listener> {
        Ok(Listener { name: name.to_path_buf(), first: create(name, true)? })
    }

    /// Answers every client on a thread of its own with `answer` until stopped.
    pub(super) fn serve(self, answer: impl Fn(File) + Send + Sync + 'static) -> io::Result<Server> {
        let Listener { name, first } = self;
        let stop = Arc::new(AtomicBool::new(false));
        let answer = Arc::new(answer);
        let thread = {
            let (name, stop) = (name.clone(), stop.clone());
            std::thread::Builder::new().name("honeyamp-control".into()).spawn(move || {
                let mut waiting = Some(first);
                loop {
                    let pipe = match waiting.take() {
                        Some(pipe) => pipe,
                        None => match create(&name, false) {
                            Ok(pipe) => pipe,
                            // Out of handles and the like: wait instead of spinning.
                            Err(_) => {
                                std::thread::sleep(Duration::from_millis(50));
                                continue;
                            }
                        },
                    };
                    let connected = accept(&pipe);
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    if connected.is_err() {
                        // A client that left before it was seen.
                        continue;
                    }
                    // The next client finds an instance while this one is answered.
                    waiting = create(&name, false).ok();
                    let answer = answer.clone();
                    let stream = File::from(pipe);
                    let spawned = std::thread::Builder::new()
                        .name("honeyamp-control-client".into())
                        .spawn(move || answer(stream));
                    // Without a thread the client is dropped, and sees the pipe close.
                    drop(spawned);
                }
            })?
        };
        Ok(Server { name, stop, thread: Mutex::new(Some(thread)) })
    }
}

/// The thread that answers clients.
#[derive(Debug)]
pub(super) struct Server {
    name: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Server {
    /// Stops taking clients: once this returns, a client finds no pipe. Clients being
    /// answered are answered.
    pub(super) fn stop(&self) {
        let Some(thread) = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
        self.stop.store(true, Ordering::Release);
        // The thread waits for a client: be one, so that it sees the flag.
        if connect(&self.name).is_ok() {
            let _ = thread.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}
