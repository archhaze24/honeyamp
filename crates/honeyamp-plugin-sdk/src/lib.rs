//! Rust entry points for Honeyamp plugins.

pub mod offline;
pub mod page;
pub mod search_actions;
pub mod source;

use serde::{Deserialize, Serialize};
pub use serde_json::Value;

const LIMIT: usize = 1024 * 1024;

pub struct Request {
    pub method: String,
    pub params: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    api: u32,
    method: String,
    params: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Response {
    Result(Value),
    Error(String),
}

pub type Handler = fn(Request) -> Result<Value, String>;

fn dispatch(input: &[u8], handle: impl FnOnce(Request) -> Result<Value, String>) -> Result<Value, String> {
    if input.len() > LIMIT {
        return Err("request exceeds 1 MiB".into());
    }
    // Serde also accepts positional arrays for structs. The wire format requires named fields.
    if !input.trim_ascii_start().starts_with(b"{") {
        return Err("expected a request object".into());
    }
    let Envelope { api, method, params } = serde_json::from_slice(input).map_err(|error| error.to_string())?;
    if api != 1 {
        return Err("unsupported plugin API version".into());
    }
    if method.trim().is_empty() || !params.is_object() {
        return Err("expected a method name and a params object".into());
    }
    handle(Request { method, params })
}

/// Run one protocol step for a statically linked plugin.
pub fn invoke(input: &[u8], handle: Handler) -> Vec<u8> {
    reply(input, handle)
}

fn reply(input: &[u8], handle: impl FnOnce(Request) -> Result<Value, String>) -> Vec<u8> {
    let response = match dispatch(input, handle) {
        Ok(value) => Response::Result(value),
        Err(message) => Response::Error(message),
    };
    match serde_json::to_vec(&response) {
        Ok(bytes) if bytes.len() <= LIMIT => bytes,
        _ => br#"{"error":"response exceeds 1 MiB"}"#.to_vec(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub fn run(handle: Handler) -> std::io::Result<()> {
    use std::io::{Read, Write};

    let mut input = Vec::new();
    std::io::stdin().lock().take(LIMIT as u64 + 1).read_to_end(&mut input)?;
    std::io::stdout().lock().write_all(&invoke(&input, handle))
}

/// Write the binary prefix of a panel reply from a native session handler.
/// Pass little-endian RGB565 pixels and optional stereo i16le audio at 44100 Hz.
/// Call once, immediately before returning the matching panel dimensions.
#[cfg(not(target_arch = "wasm32"))]
pub fn panel_frame(rgb565: &[u8], pcm: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if rgb565.is_empty()
        || !rgb565.len().is_multiple_of(2)
        || !pcm.len().is_multiple_of(4)
        || pcm.len() > 17640
        || rgb565.len().saturating_add(pcm.len()) > LIMIT
    {
        return Err("invalid panel frame".into());
    }
    let mut out = std::io::stdout().lock();
    writeln!(out, "@panel {}", rgb565.len() + pcm.len())
        .and_then(|_| out.write_all(rgb565))
        .and_then(|_| out.write_all(pcm))
        .map_err(|e| e.to_string())
}

/// Handle one JSON request per line until the host closes stdin or sends action.cancel.
/// On cancellation, finish cleanup within 150 ms. The host ignores this last reply.
/// The handler can keep state between requests. Reserve stdout for replies.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_session(handle: impl FnMut(Request) -> Result<Value, String>) -> std::io::Result<()> {
    session(std::io::stdin().lock(), std::io::stdout().lock(), handle)
}

#[cfg(not(target_arch = "wasm32"))]
fn session(
    mut input: impl std::io::BufRead,
    mut output: impl std::io::Write,
    mut handle: impl FnMut(Request) -> Result<Value, String>,
) -> std::io::Result<()> {
    use std::io::{BufRead, Error, ErrorKind, Read};

    let mut line = Vec::new();
    loop {
        line.clear();
        if input.by_ref().take(LIMIT as u64 + 1).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        // A plugin can also provide short actions. Their original protocol
        // uses EOF as the delimiter and permits the full 1 MiB payload.
        if !line.ends_with(b"\n") {
            if line.len() > LIMIT || serde_json::from_slice::<Envelope>(&line).is_err() {
                return Err(Error::new(ErrorKind::InvalidData, "oversized or incomplete request"));
            }
            return output.write_all(&reply(&line, handle));
        }
        line.pop();
        let mut cancelled = false;
        output.write_all(&reply(&line, |request| {
            cancelled = request.method == "action.cancel";
            handle(request)
        }))?;
        output.write_all(b"\n")?;
        output.flush()?;
        if cancelled {
            return Ok(());
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[doc(hidden)]
pub mod wasm {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        // A fresh instance handles one invocation. Keep the reply alive until the host reads it.
        static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    pub fn alloc(len: i32) -> i32 {
        if !(1..=LIMIT as i32).contains(&len) {
            return 0;
        }
        BUFFER.with_borrow_mut(|bytes| {
            bytes.resize(len as usize, 0);
            bytes.as_mut_ptr() as i32
        })
    }

    pub fn call(ptr: i32, len: i32, handle: Handler) -> i64 {
        BUFFER.with_borrow_mut(|bytes| {
            if bytes.is_empty() || ptr != bytes.as_ptr() as i32 || len != bytes.len() as i32 {
                return 0;
            }
            *bytes = invoke(bytes, handle);
            ((bytes.as_ptr() as i64) << 32) | bytes.len() as i64
        })
    }

    #[test]
    fn call_checks_the_allocation_and_packs_the_reply() {
        let input = br#"{"api":1,"method":"echo","params":{"id":7}}"#;
        let len = input.len() as i32;
        assert_eq!(alloc(-1), 0);
        assert_eq!(alloc(LIMIT as i32 + 1), 0);
        let ptr = alloc(len);
        BUFFER.with_borrow_mut(|bytes| bytes.copy_from_slice(input));
        assert_eq!(call(ptr ^ 1, len, |_| unreachable!()), 0);
        assert_eq!(call(ptr, len - 1, |_| unreachable!()), 0);
        let reply = call(ptr, len, |request| Ok(request.params));
        BUFFER.with_borrow(|bytes| {
            assert_eq!((reply >> 32) as i32, bytes.as_ptr() as i32);
            assert_eq!(reply as u32, bytes.len() as u32);
            assert_eq!(bytes, br#"{"result":{"id":7}}"#);
        });
    }
}

/// Define the plugin entry points once at the crate root.
#[macro_export]
macro_rules! export {
    ($handle:path) => {
        #[cfg(not(target_arch = "wasm32"))]
        fn main() -> std::io::Result<()> {
            $crate::run($handle)
        }

        #[cfg(target_arch = "wasm32")]
        #[allow(dead_code)]
        fn main() {}

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn honeyamp_alloc(len: i32) -> i32 {
            $crate::wasm::alloc(len)
        }

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn honeyamp_call(ptr: i32, len: i32) -> i64 {
            $crate::wasm::call(ptr, len, $handle)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn session_keeps_state_and_replies_to_each_line() {
        let request = "{\"api\":1,\"method\":\"count\",\"params\":{}}\n";
        let input = format!("{request}{{}}\n{request}");
        let mut output = Vec::new();
        let mut calls = 0;
        session(input.as_bytes(), &mut output, |_| {
            calls += 1;
            Ok(Value::from(calls))
        })
        .unwrap();
        let lines: Vec<_> = output.split_inclusive(|&byte| byte == b'\n').collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], b"{\"result\":1}\n");
        assert!(lines[1].starts_with(br#"{"error":"#));
        assert_eq!(lines[2], b"{\"result\":2}\n");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cancellation_finishes_the_session_after_cleanup() {
        let request = "{\"api\":1,\"method\":\"action.cancel\",\"params\":{}}\n";
        let mut output = Vec::new();
        let mut cleaned = false;
        session(request.repeat(2).as_bytes(), &mut output, |request| {
            assert_eq!(request.method, "action.cancel");
            assert!(!cleaned);
            cleaned = true;
            Ok(Value::Null)
        })
        .unwrap();
        assert!(cleaned);
        assert_eq!(output, b"{\"result\":null}\n");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_session_handler_also_serves_short_actions() {
        let mut input = br#"{"api":1,"method":"action.run","params":{}}"#.to_vec();
        input.resize(LIMIT, b' ');
        let mut output = Vec::new();
        session(input.as_slice(), &mut output, |_| Ok(Value::Null)).unwrap();
        assert_eq!(output, br#"{"result":null}"#);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn session_rejects_incomplete_or_oversized_lines() {
        for line in [b"{}".to_vec(), vec![b' '; LIMIT + 1]] {
            let err = session(line.as_slice(), std::io::sink(), |_| unreachable!()).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn results_and_errors_use_distinct_envelopes() {
        let input = br#"{"api":1,"method":"echo","params":{}}"#;
        let success = invoke(input, |request| {
            assert_eq!(request.method, "echo");
            Ok(Value::Null)
        });
        assert_eq!(success, br#"{"result":null}"#);
        assert_eq!(invoke(input, |_| Err("bad input".into())), br#"{"error":"bad input"}"#);
        let oversized = invoke(input, |_| Ok(Value::String("x".repeat(LIMIT))));
        assert_eq!(oversized, br#"{"error":"response exceeds 1 MiB"}"#);
    }

    #[test]
    fn malformed_requests_never_reach_the_handler() {
        for input in [
            r#"[1,"echo",{}]"#,
            r#"{"api":2,"method":"echo","params":{}}"#,
            r#"{"api":1,"method":" ","params":{}}"#,
            r#"{"api":1,"method":"echo","params":[]}"#,
            r#"{"api":1,"method":"echo"}"#,
            r#"{"api":1,"method":"echo","params":{},"extra":1}"#,
            r#"{"api":1,"method":"echo","params":{},"params":{}}"#,
            r#"{"api":1,"method":"echo","params":{}} {}"#,
        ] {
            assert!(dispatch(input.as_bytes(), |_| unreachable!()).is_err());
        }
        let mut input = br#"{"api":1,"method":"echo","params":{}}"#.to_vec();
        input.resize(LIMIT, b' ');
        assert!(dispatch(&input, |request| Ok(request.params)).is_ok());
        input.push(b' ');
        assert!(dispatch(&input, |_| unreachable!()).is_err());
    }
}
