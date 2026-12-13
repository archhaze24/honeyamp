//! One request per process. Native plugins run with the user's full privileges.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::MAX_MESSAGE;

/// Run a trusted executable and return its bounded stdout for protocol decoding.
pub fn invoke(executable: &Path, request: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    if !executable.is_absolute() {
        return Err("native plugin path must be absolute".into());
    }
    // Windows can implicitly launch batch files through cmd.exe.
    #[cfg(windows)]
    if !executable.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(std::ffi::OsStr::new("exe"))) {
        return Err("native plugin must be an .exe file".into());
    }
    if request.len() > MAX_MESSAGE {
        return Err("native plugin request too large".into());
    }

    let mut command = Command::new(executable);
    command.env_clear();
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    let start = Instant::now();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start native plugin: {e}"))?;

    let result = exchange(&mut child, request.to_vec(), start, timeout);
    if result.is_err() {
        // The process may already have exited or been reaped by try_wait.
        let _ = child.kill();
        child.wait().map_err(|e| format!("cannot reap native plugin: {e}"))?;
    }
    result
}

fn exchange(child: &mut Child, mut request: Vec<u8>, start: Instant, timeout: Duration) -> Result<Vec<u8>, String> {
    // Either pipe can fill first. A descendant can also hold a pipe open after
    // the plugin exits, so only join workers that have finished.
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    request.push(b'\n');
    let writer = thread::Builder::new().spawn(move || stdin.write_all(&request)).map_err(|e| e.to_string())?;
    let reader = thread::Builder::new()
        .spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .take(MAX_MESSAGE as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("cannot read native plugin response: {e}"))?;
            if bytes.len() > MAX_MESSAGE {
                return Err("native plugin response too large".to_owned());
            }
            Ok(bytes)
        })
        .map_err(|e| e.to_string())?;

    let mut reader = Some(reader);
    let mut response = None;
    loop {
        if reader.as_ref().is_some_and(thread::JoinHandle::is_finished) {
            response = Some(reader.take().unwrap().join().map_err(|_| "native plugin reader panicked")??);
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    #[test]
    fn streams_both_pipes_and_closes_stdin() {
        let mut bytes = vec![b'x'; MAX_MESSAGE - 1];
        let reply = invoke(Path::new("/bin/cat"), &bytes, TIMEOUT).unwrap();
        bytes.push(b'\n');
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
