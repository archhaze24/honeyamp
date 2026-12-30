//! Native plugins run with the user's full privileges.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::MAX_MESSAGE;

pub(crate) mod platform;

/// Run a trusted executable and return its bounded stdout for protocol decoding.
pub fn invoke(executable: &Path, request: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    if request.len() > MAX_MESSAGE {
        return Err("native plugin request too large".into());
    }
    let start = Instant::now();
    let mut child = spawn(executable)?;
    let result = exchange(&mut child, request.to_vec(), start, timeout);
    if result.is_err() {
        stop(&mut child)?;
    }
    result
}

fn plugin_command(executable: &Path) -> Result<Command, String> {
    if !executable.is_absolute() {
        return Err("native plugin path must be absolute".into());
    }
    // Windows can implicitly launch batch files through cmd.exe.
    #[cfg(windows)]
    if !executable.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(std::ffi::OsStr::new("exe"))) {
        return Err("native plugin must be an .exe file".into());
    }
    let mut command = Command::new(executable);
    command.env_clear();
    #[cfg(unix)]
    if let Some(paths) = std::env::var_os("PATH")
        && let Ok(search) = std::env::join_paths(std::env::split_paths(&paths).filter(|path| path.is_absolute()))
    {
        // Give native integrations a search list without changing implicit command lookup.
        command.env("HONEYAMP_EXEC_PATH", search);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    Ok(command)
}

fn spawn(executable: &Path) -> Result<Child, String> {
    let mut command = plugin_command(executable)?;
    // A concurrent fork can briefly hold the package writer until exec.
    // ETXTBSY means no guest started. Never retry a running guest's failure.
    let mut delays = [1, 2, 4, 8, 16, 32].into_iter();
    loop {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) => {
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && let Some(ms) = delays.next()
                {
                    thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                // Windows leaves the executable placeholder in these messages.
                #[cfg(windows)]
                if matches!(error.raw_os_error(), Some(193 | 216)) {
                    return Err(platform::required_build());
                }
                return Err(format!("cannot start native plugin: {error}"));
            }
        }
    }
}

fn stop(child: &mut Child) -> Result<(), String> {
    // The process may already have exited or been reaped by try_wait.
    let _ = child.kill();
    child.wait().map_err(|e| format!("cannot reap native plugin: {e}"))?;
    Ok(())
}

/// Shared by the worker and the independent cancellation watcher of one action.
#[derive(Default)]
pub struct ActionStop {
    state: Mutex<StopState>,
    changed: Condvar,
}

#[derive(Default)]
struct StopState {
    cancelled: bool,
    dropped: bool,
    tick: bool,
}

impl ActionStop {
    pub fn cancelled(&self) -> bool {
        self.state.lock().expect("action stop").cancelled
    }

    pub fn cancel(&self) {
        self.state.lock().expect("action stop").cancelled = true;
        self.changed.notify_all();
    }

    /// Deliver an external stop command on the next tick without killing the guest.
    pub fn request_tick(&self) {
        self.state.lock().expect("action stop").tick = true;
        self.changed.notify_all();
    }

    pub fn wait_until(&self, until: Instant) -> Result<(), String> {
        let state = self.state.lock().expect("action stop");
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, until.saturating_duration_since(Instant::now()), |s| !s.cancelled && !s.tick)
            .expect("action stop");
        state.tick = false;
        if state.cancelled {
            return Err("Action stopped.".into());
        }
        Ok(())
    }

    fn wait_for_cancel(&self) -> bool {
        let state = self.state.lock().expect("action stop");
        self.changed.wait_while(state, |s| !s.cancelled && !s.dropped).expect("action stop").cancelled
    }

    fn process_dropped(&self) {
        self.state.lock().expect("action stop").dropped = true;
        self.changed.notify_all();
    }
}

/// A resident native plugin with one request in flight at a time.
pub struct Process {
    pub(crate) frame: Arc<Mutex<Option<Vec<u8>>>>,
    state: Arc<Mutex<State>>,
    cancellation: Option<Arc<ActionStop>>,
    events: Receiver<Result<Vec<u8>, String>>,
}

enum WriteStatus {
    Complete,
    Stopped,
}

struct State {
    child: Child,
    executable: Option<tempfile::TempPath>,
    busy: bool,
    write: Sender<Vec<u8>>,
    read: Sender<()>,
    write_status: Sender<WriteStatus>,
}

impl State {
    fn shutdown(&mut self, cancelled: bool) -> Result<(), String> {
        // Never mix a final notification with an outstanding request. No host
        // effects can run during shutdown, even if the guest replies with one.
        if cancelled
            && !self.busy
            && matches!(self.child.try_wait(), Ok(None))
            && self.read.send(()).is_ok()
            && self.write.send(b"{\"api\":1,\"method\":\"action.cancel\",\"params\":{}}\n".to_vec()).is_ok()
        {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(150) && matches!(self.child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(5));
            }
        }
        // A descendant can keep stdin open after an early reply. Free the
        // reader (and stdout) even if the writer never completes its turn.
        let _ = self.write_status.send(WriteStatus::Stopped);
        stop(&mut self.child)?;
        self.executable = None;
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let cancelled = self.cancellation.as_ref().is_some_and(|stop| stop.cancelled());
        let _ = self.state.lock().unwrap_or_else(|e| e.into_inner()).shutdown(cancelled);
        if let Some(stop) = &self.cancellation {
            stop.process_dropped();
        }
    }
}

impl Process {
    pub fn start(executable: &Path) -> Result<Self, String> {
        let (write, requests) = mpsc::channel::<Vec<u8>>();
        let (read, reads) = mpsc::channel();
        let (written, writes) = mpsc::channel();
        let (sent, events) = mpsc::channel();
        let mut child = spawn(executable)?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        let state = State { child, write, read, write_status: written.clone(), busy: false, executable: None };
        let frame = Arc::new(Mutex::new(None));
        let process = Self { frame: frame.clone(), state: Arc::new(Mutex::new(state)), cancellation: None, events };
        // Keep both pipes moving even when a reply fills stdout before the write finishes.
        // A descendant can inherit the pipes, so never block shutdown on joining workers.
        // Join successful writes with replies on the reader. A write failure must still
        // wake the host immediately, even when the reader is blocked on stdout.
        let received = sent.clone();
        thread::Builder::new()
            .name("ha-plugin-write".into())
            .spawn(move || {
                for request in requests {
                    if let Err(e) = stdin.write_all(&request) {
                        let _ = sent.send(Err(format!("cannot write native plugin request: {e}")));
                        break;
                    }
                    if written.send(WriteStatus::Complete).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        thread::Builder::new()
            .name("ha-plugin-read".into())
            .spawn(move || {
                for () in reads {
                    let reply = read_turn(&mut stdout, &frame);
                    if reply.is_ok() && !matches!(writes.recv(), Ok(WriteStatus::Complete)) {
                        break;
                    }
                    if received.send(reply).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(process)
    }

    /// Reap the guest and release its executable even when the host worker is
    /// blocked on a network call or a system credential prompt.
    pub fn watch_cancel(&mut self, stop: Arc<ActionStop>, executable: tempfile::TempPath) -> Result<(), String> {
        if self.cancellation.is_some() {
            return Err("native plugin already has a cancellation watcher".into());
        }
        self.state.lock().unwrap_or_else(|e| e.into_inner()).executable = Some(executable);
        let state = Arc::downgrade(&self.state);
        self.cancellation = Some(stop.clone());
        thread::Builder::new()
            .name("ha-plugin-stop".into())
            .spawn(move || {
                if stop.wait_for_cancel()
                    && let Some(state) = state.upgrade()
                {
                    let _ = state.lock().unwrap_or_else(|e| e.into_inner()).shutdown(true);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Send a single JSON line. Any failure ends the session.
    pub fn exchange(
        &mut self,
        request: &[u8],
        timeout: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        let stopping = || self.cancellation.as_ref().is_some_and(|stop| stop.cancelled());
        let result = self.request(request, timeout, || stopping() || cancelled());
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if result.is_err() {
            state.shutdown(stopping())?;
        }
        state.busy = false;
        result
    }

    fn request(&self, request: &[u8], timeout: Duration, cancelled: impl Fn() -> bool) -> Result<Vec<u8>, String> {
        let start = Instant::now();
        if request.len() > MAX_MESSAGE {
            return Err("native plugin request too large".into());
        }
        if request.contains(&b'\n') {
            return Err("expected one native plugin request".into());
        }
        if cancelled() {
            return Err("native plugin cancelled".into());
        }
        let mut line = request.to_vec();
        line.push(b'\n');
        if start.elapsed() >= timeout {
            return Err("native plugin timed out".into());
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(status) = state.child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!("native plugin exited: {status}"));
            }
            state.busy = true;
            state.read.send(()).map_err(|_| "native plugin reader stopped")?;
            state.write.send(line).map_err(|_| "native plugin writer stopped")?;
        }
        loop {
            if cancelled() {
                return Err("native plugin cancelled".into());
            }
            let remaining = timeout.checked_sub(start.elapsed()).ok_or("native plugin timed out")?;
            match self.events.recv_timeout(remaining.min(Duration::from_millis(5))) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("native plugin workers stopped".into()),
            }
        }
    }
}

// One bounded binary attachment can precede a resident JSON reply.
fn read_turn(stdout: &mut impl BufRead, frame: &Mutex<Option<Vec<u8>>>) -> Result<Vec<u8>, String> {
    let header = read_reply(stdout)?;
    let Some(count) = header.strip_prefix(b"@panel ") else { return Ok(header) };
    let len = std::str::from_utf8(count)
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (2..=MAX_MESSAGE).contains(n))
        .ok_or("invalid panel size")?;
    let mut bytes = vec![0; len];
    stdout.read_exact(&mut bytes).map_err(|_| "incomplete panel frame")?;
    let line = read_reply(stdout)?;
    let mut slot = frame.lock().map_err(|_| "panel unavailable")?;
    if slot.is_some() {
        return Err("unexpected extra panel frame".into());
    }
    *slot = Some(bytes);
    Ok(line)
}

#[test]
fn binary_turn_preserves_newlines_and_bounds() {
    let slot = Mutex::new(None);
    assert_eq!(read_turn(&mut &b"@panel 3\na\nb{}\n"[..], &slot).unwrap(), b"{}");
    assert_eq!(slot.lock().unwrap().take().unwrap(), b"a\nb");
    for bad in [b"@panel 1048577\n".as_slice(), b"@panel 20\nx", b"@panel 0\n"] {
        assert!(read_turn(&mut &bad[..], &slot).is_err());
    }
}

fn read_reply(stdout: &mut impl BufRead) -> Result<Vec<u8>, String> {
    let mut line = Vec::new();
    stdout
        .take(MAX_MESSAGE as u64 + 1)
        .read_until(b'\n', &mut line)
        .map_err(|e| format!("cannot read native plugin response: {e}"))?;
    if line.last() != Some(&b'\n') {
        return Err(if line.len() > MAX_MESSAGE {
            "native plugin response too large".into()
        } else {
            "native plugin closed stdout without a complete reply".into()
        });
    }
    line.pop();
    Ok(line)
}

fn exchange(child: &mut Child, request: Vec<u8>, start: Instant, timeout: Duration) -> Result<Vec<u8>, String> {
    // Either pipe can fill first. A descendant can also hold a pipe open after
    // the plugin exits, so only join workers that have finished.
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let writer = thread::Builder::new()
        .name("ha-plugin-write".into())
        .spawn(move || stdin.write_all(&request))
        .map_err(|e| e.to_string())?;
    let reader = thread::Builder::new()
        .name("ha-plugin-read".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.by_ref().take(MAX_MESSAGE as u64 + 1).read_to_end(&mut bytes);
            // Closing the pipe here can make a noisy child exit with SIGPIPE
            // before the polling thread sees why we stopped reading.
            (stdout, read.map(|_| bytes))
        })
        .map_err(|e| e.to_string())?;

    let mut reader = Some(reader);
    let mut response = None;
    loop {
        if reader.as_ref().is_some_and(thread::JoinHandle::is_finished) {
            let (_pipe, result) = reader.take().unwrap().join().map_err(|_| "native plugin reader panicked")?;
            let bytes = result.map_err(|e| format!("cannot read native plugin response: {e}"))?;
            if bytes.len() > MAX_MESSAGE {
                return Err("native plugin response too large".into());
            }
            response = Some(bytes);
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                return Err(format!("native plugin failed: {status}"));
            }
            if writer.is_finished()
                && let Some(bytes) = response
            {
                writer
                    .join()
                    .map_err(|_| "native plugin writer panicked")?
                    .map_err(|e| format!("cannot write native plugin request: {e}"))?;
                return Ok(bytes);
            }
        }
        let remaining = timeout.checked_sub(start.elapsed()).ok_or("native plugin timed out")?;
        thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

#[cfg(windows)]
#[test]
fn plugin_uses_pipes_without_a_visible_console() {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleWindow() -> *mut c_void;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsWindowVisible(window: *mut c_void) -> i32;
    }

    const PARENT: &str = "HONEYAMP_TEST_PARENT_CONSOLE";
    // A terminal can have a hidden window. Check both inheritance and visibility.
    // SAFETY: GetConsoleWindow takes no arguments and returns a borrowed handle.
    let window = unsafe { GetConsoleWindow() };
    if let Ok(parent) = std::env::var(PARENT) {
        if !window.is_null() {
            assert_ne!(format!("{window:p}"), parent);
            // SAFETY: The handle belongs to this process's console.
            assert_eq!(unsafe { IsWindowVisible(window) }, 0);
        }
        let mut request = Vec::new();
        std::io::stdin().read_to_end(&mut request).unwrap();
        assert_eq!(request, b"request");
        return;
    }

    let mut child = plugin_command(&std::env::current_exe().unwrap())
        .unwrap()
        .args(["--exact", "native::plugin_uses_pipes_without_a_visible_console"])
        .env(PARENT, format!("{window:p}"))
        .spawn()
        .unwrap();
    assert!(child.stderr.is_none());
    let reply = exchange(&mut child, b"request".to_vec(), Instant::now(), Duration::from_secs(10)).unwrap();
    assert!(String::from_utf8_lossy(&reply).contains("1 passed"));
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    #[test]
    #[cfg(target_os = "linux")]
    fn launch_survives_a_transient_writer_on_the_executable() {
        use std::os::unix::fs::PermissionsExt;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "#!/bin/sh\nexit 0").unwrap();
        file.as_file().set_permissions(std::fs::Permissions::from_mode(0o700)).unwrap();
        let writer = file.as_file().try_clone().unwrap();
        let executable = file.into_temp_path();
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(12));
            drop(writer);
        });
        let mut child = spawn(&executable).unwrap();
        assert!(child.wait().unwrap().success());
        release.join().unwrap();
    }

    #[test]
    fn watcher_cleans_up_while_host_is_blocked_and_forces_unresponsive_guests_to_exit() {
        use std::os::unix::fs::PermissionsExt;
        for (command, expected) in [
            ("IFS= read -r line; case \"$line\" in *action.cancel*) exit 42 ;; *) exit 1 ;; esac", Some(42)),
            ("while :; do :; done", None),
        ] {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            writeln!(file, "#!/bin/sh\nIFS= read -r line\necho ready\n{command}").unwrap();
            file.as_file().set_permissions(std::fs::Permissions::from_mode(0o700)).unwrap();
            let executable = file.into_temp_path();
            let path = executable.to_path_buf();
            let mut process = Process::start(&path).unwrap();
            let cancelled = Arc::new(ActionStop::default());
            process.watch_cancel(cancelled.clone(), executable).unwrap();
            assert_eq!(process.exchange(b"start", TIMEOUT, || false).unwrap(), b"ready");
            cancelled.cancel();
            // Hold the Process without calling exchange or drop, as a blocked host would.
            let start = Instant::now();
            while path.exists() && start.elapsed() < TIMEOUT {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(!path.exists());
            let status = process.state.lock().unwrap().child.try_wait().unwrap().unwrap();
            assert_eq!(status.code(), expected);
        }
    }

    #[test]
    fn dropping_a_finished_process_releases_the_watcher_without_cancelling() {
        let mut process = Process::start(Path::new("/bin/cat")).unwrap();
        let stop = Arc::new(ActionStop::default());
        let file = tempfile::NamedTempFile::new().unwrap().into_temp_path();
        process.watch_cancel(stop.clone(), file).unwrap();
        drop(process);
        let deadline = Instant::now() + TIMEOUT;
        while Arc::strong_count(&stop) > 1 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(Arc::strong_count(&stop), 1);
        assert!(!stop.cancelled());
    }

    #[test]
    fn cancellation_interrupts_the_tick_delay_and_persists() {
        let stop = Arc::new(ActionStop::default());
        let worker = stop.clone();
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + TIMEOUT;
        let waiting = thread::spawn(move || {
            tx.send(()).unwrap();
            worker.wait_until(deadline)
        });
        rx.recv().unwrap();
        stop.cancel();
        assert!(waiting.join().unwrap().is_err());
        assert!(stop.wait_until(deadline).is_err());
        assert!(Instant::now() < deadline);
    }

    #[test]
    fn dropping_a_cancelled_process_waits_for_guest_cleanup() {
        let mut process = Process::start(Path::new("/bin/sh")).unwrap();
        let token = Arc::new(ActionStop::default());
        let file = tempfile::NamedTempFile::new().unwrap().into_temp_path();
        process.watch_cancel(token.clone(), file).unwrap();
        let script = b"echo ready; IFS= read -r line; case \"$line\" in *action.cancel*) exit 42 ;; *) exit 1 ;; esac";
        assert_eq!(process.exchange(script, TIMEOUT, || false).unwrap(), b"ready");
        let state = process.state.clone();
        token.cancel();
        drop(process);
        assert_eq!(state.lock().unwrap().child.try_wait().unwrap().unwrap().code(), Some(42));
    }

    #[test]
    fn an_early_reply_cannot_complete_a_stalled_write() {
        let mut process = Process::start(Path::new("/bin/sh")).unwrap();
        // Keep a copy of the input pipe open in a descendant beyond the timeout.
        let script = b"echo ready; echo early; /bin/sleep 2; exit 0";
        let reader = Arc::downgrade(&process.frame);
        assert_eq!(process.exchange(script, TIMEOUT, || false).unwrap(), b"ready");
        let err = process.exchange(&vec![b'x'; MAX_MESSAGE], Duration::from_millis(100), || false).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        drop(process);
        let start = Instant::now();
        while reader.upgrade().is_some() && start.elapsed() < Duration::from_secs(1) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(reader.upgrade().is_none(), "reader still waiting for a stalled writer");
    }

    #[test]
    fn closing_stdin_wakes_the_caller_while_stdout_is_still_open() {
        let mut process = Process::start(Path::new("/bin/sh")).unwrap();
        let script = b"exec 0<&-; echo ready; while :; do :; done";
        assert_eq!(process.exchange(script, TIMEOUT, || false).unwrap(), b"ready");
        let err = process.exchange(b"next", TIMEOUT, || false).unwrap_err();
        assert!(err.contains("cannot write native plugin request"), "{err}");
    }

    #[test]
    fn session_handles_multiple_full_size_frames_without_closing_stdin() {
        let mut process = Process::start(Path::new("/bin/cat")).unwrap();
        for &byte in b"ab" {
            let input = vec![byte; MAX_MESSAGE];
            assert_eq!(process.exchange(&input, TIMEOUT, || false).unwrap(), input);
        }
    }

    #[test]
    fn session_rejects_multiple_requests_and_incomplete_replies() {
        let mut process = Process::start(Path::new("/bin/cat")).unwrap();
        assert!(process.exchange(b"{}\n{}", TIMEOUT, || false).is_err());
        assert!(process.state.lock().unwrap().child.try_wait().unwrap().is_some());
        let mut process = Process::start(Path::new("/bin/sh")).unwrap();
        let err = process.exchange(b"printf partial; exit", TIMEOUT, || false).unwrap_err();
        assert!(err.contains("complete reply"), "{err}");
        let line = vec![b'x'; MAX_MESSAGE + 1];
        assert!(read_reply(&mut line.as_slice()).unwrap_err().contains("too large"));
    }

    #[test]
    fn cancellation_and_timeout_end_a_blocked_session() {
        for cancel in [true, false] {
            let mut process = Process::start(Path::new("/bin/sh")).unwrap();
            let start = Instant::now();
            let timeout = if cancel { TIMEOUT } else { Duration::from_millis(100) };
            let err = process
                .exchange(b"while :; do :; done", timeout, || cancel && start.elapsed() >= Duration::from_millis(50))
                .unwrap_err();
            assert!(err.contains(if cancel { "cancelled" } else { "timed out" }), "{err}");
            assert!(process.state.lock().unwrap().child.try_wait().unwrap().is_some());
            assert!(process.exchange(b"echo stale", TIMEOUT, || false).is_err());
        }
    }

    #[test]
    fn streams_both_pipes_and_closes_stdin() {
        let bytes = vec![b'x'; MAX_MESSAGE];
        let reply = invoke(Path::new("/bin/cat"), &bytes, TIMEOUT).unwrap();
        assert_eq!(reply, bytes);
    }

    #[test]
    fn rejects_relative_paths_and_oversized_requests_before_spawn() {
        assert!(invoke(Path::new("cat"), b"", TIMEOUT).is_err());
        let err = invoke(Path::new("/missing"), &vec![0; MAX_MESSAGE + 1], TIMEOUT).unwrap_err();
        assert!(err.contains("request too large"));
    }

    #[test]
    fn stops_unbounded_output() {
        let err = invoke(Path::new("/usr/bin/yes"), b"", TIMEOUT).unwrap_err();
        assert!(err.contains("response too large"), "{err}");
    }

    #[test]
    fn rejects_failed_process() {
        let err = invoke(Path::new("/usr/bin/false"), b"", TIMEOUT).unwrap_err();
        assert!(err.contains("failed"), "{err}");
    }

    #[test]
    fn times_out_even_with_blocked_input() {
        let mut input = b"while :; do :; done\n".to_vec();
        input.resize(MAX_MESSAGE, b' ');
        let err = invoke(Path::new("/bin/sh"), &input, Duration::from_millis(100)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }

    #[test]
    fn times_out_if_a_descendant_holds_stdout_open() {
        let err = invoke(Path::new("/bin/sh"), b"/bin/sleep 1 &\nexit 0", Duration::from_millis(100)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }
}
