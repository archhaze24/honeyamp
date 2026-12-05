//! Single instance and command line control over a Unix domain socket.
//!
//! The first process binds the socket and serves it from a plain thread; a
//! later launch connects, writes one command line, prints the answer and
//! exits. The protocol is one request line and a free-form reply ended by
//! closing the connection.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use crate::ShellEvent;

const SOCKET_NAME: &str = "honeyamp-ui-shell-spike.sock";
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// Where the socket lives: the per-user runtime directory on Linux, the
/// per-user temporary directory on macOS (`$TMPDIR`).
pub fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir).join(SOCKET_NAME);
    }
    std::env::temp_dir().join(SOCKET_NAME)
}

/// Sends one command to the running instance and returns its reply.
/// Fails with `ConnectionRefused` or `NotFound` when no instance is running.
pub fn send(command: &str) -> io::Result<String> {
    let mut stream = UnixStream::connect(socket_path())?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT + Duration::from_secs(1)))?;
    stream.write_all(command.as_bytes())?;
    stream.write_all(b"\n")?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply)
}

/// Whether an instance answers on the socket.
pub fn instance_running() -> bool {
    UnixStream::connect(socket_path()).is_ok()
}

/// Binds the socket and serves it on a background thread. Every request
/// becomes a [`ShellEvent::Ipc`] for the UI thread, which answers through the
/// channel inside the event.
///
/// Call only after [`instance_running`] returned `false`: a leftover socket
/// file of a dead instance is removed here.
pub fn listen(events: async_channel::Sender<ShellEvent>) -> io::Result<PathBuf> {
    let path = socket_path();
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(&path)?;

    std::thread::Builder::new().name("ipc-listener".into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            if serve(stream, &events).is_err() {
                // A broken client connection must not stop the listener.
                continue;
            }
        }
    })?;

    Ok(path)
}

fn serve(stream: UnixStream, events: &async_channel::Sender<ShellEvent>) -> io::Result<()> {
    stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let command = line.trim().to_string();
    if command.is_empty() {
        // A bare connection is the "is anyone there" probe.
        return Ok(());
    }

    let (reply_sender, reply_receiver) = mpsc::channel();
    let reply = if events.send_blocking(ShellEvent::Ipc { command, reply: reply_sender }).is_err() {
        "error: the application is shutting down\n".to_string()
    } else {
        reply_receiver
            .recv_timeout(REPLY_TIMEOUT)
            .unwrap_or_else(|_| "error: no reply from the UI thread\n".to_string())
    };

    let mut stream = stream;
    stream.write_all(reply.as_bytes())?;
    if !reply.ends_with('\n') {
        stream.write_all(b"\n")?;
    }
    Ok(())
}

/// Removes the socket file; called on quit.
pub fn cleanup() {
    let _ = std::fs::remove_file(socket_path());
}
