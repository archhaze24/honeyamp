//! Bridge blocking account workers to the desktop credential store.
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use gpui::{App, Global};
use honeyamp_core::net::account::Credential;

use super::AppEvent;

const UNAVAILABLE: &str = "Player unavailable.";
const TIMED_OUT: &str = "Credential store timed out.";
const QUEUE_LIMIT: Duration = Duration::from_secs(5);
const PROMPT_LIMIT: Duration = Duration::from_secs(120);
type Answer = Result<Option<Vec<u8>>, String>;

struct Operation {
    address: String,
    credential: Credential,
}

pub(crate) struct Request {
    pending: Arc<Mutex<Option<Operation>>>,
    reply: mpsc::SyncSender<Answer>,
}

pub(super) fn install(events: async_channel::Sender<AppEvent>) {
    honeyamp_core::net::account::install(move |address, credential| {
        request(address, credential, QUEUE_LIMIT, |job| {
            events.try_send(AppEvent::Credential(job)).map_err(|_| UNAVAILABLE.to_owned())
        })
    });
}

fn request(
    address: String,
    credential: Credential,
    queue_limit: Duration,
    submit: impl FnOnce(Request) -> Result<(), String>,
) -> Answer {
    let wait = match credential {
        Credential::ReadForRequest(end) => queue_limit.min(end.saturating_duration_since(Instant::now())),
        _ => queue_limit,
    };
    let mutation = matches!(credential, Credential::Write(_) | Credential::Delete);
    let interactive = matches!(credential, Credential::Read);
    let (reply, result) = mpsc::sync_channel(1);
    let pending = Arc::new(Mutex::new(Some(Operation { address, credential })));
    submit(Request { pending: pending.clone(), reply })?;
    match result.recv_timeout(wait) {
        Ok(answer) => answer,
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(UNAVAILABLE.into()),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            // Either the worker takes back the unstarted operation, or the desktop
            // owns it. A cancelled write must never run when the queue drains.
            if pending.lock().unwrap().take().is_some() {
                return Err(TIMED_OUT.into());
            }
            if mutation {
                // A submitted write or deletion cannot be cancelled. Keep its account
                // lock until the OS reports the outcome, even across a password prompt.
                result.recv().map_err(|_| UNAVAILABLE)?
            } else if interactive {
                result.recv_timeout(PROMPT_LIMIT).map_err(|e| match e {
                    mpsc::RecvTimeoutError::Timeout => TIMED_OUT,
                    mpsc::RecvTimeoutError::Disconnected => UNAVAILABLE,
                })?
            } else {
                Err(TIMED_OUT.into())
            }
        }
    }
}

#[derive(Default)]
struct Queue(Option<async_channel::Receiver<()>>);
impl Global for Queue {}

impl Request {
    pub(super) fn enqueue(self, cx: &mut App) {
        let (done, next) = async_channel::bounded(1);
        let previous = cx.default_global::<Queue>().0.replace(next);
        cx.spawn(async move |cx| {
            if let Some(wait) = previous {
                let _ = wait.recv().await;
            }
            let Some(Operation { address, credential }) = self.pending.lock().unwrap().take() else {
                return;
            };
            let action = match &credential {
                Credential::Read | Credential::ReadForRequest(_) => "read",
                Credential::Write(_) => "save",
                Credential::Delete => "remove",
            };
            let result = match credential {
                Credential::ReadForRequest(end) if Instant::now() >= end => {
                    let _ = self.reply.send(Err(TIMED_OUT.into()));
                    return;
                }
                Credential::Read | Credential::ReadForRequest(_) => {
                    cx.update(|cx| cx.read_credentials(&address)).await.map(|row| row.map(|(_, v)| v))
                }
                Credential::Write(bytes) => {
                    cx.update(|cx| cx.write_credentials(&address, "honeyamp", &bytes)).await.map(|_| None)
                }
                Credential::Delete => cx.update(|cx| cx.delete_credentials(&address)).await.map(|_| None),
            };
            let _ = self.reply.send(result.map_err(|_| {
                let hint = if cfg!(target_os = "linux") {
                    "Check that Secret Service is running and the keyring is unlocked."
                } else {
                    "Check access to the system credential store."
                };
                format!("Could not {action} the plugin session. {hint}")
            }));
            drop(done);
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_operations_leave_nothing_for_the_desktop_to_run() {
        for credential in [Credential::Read, Credential::Write(vec![1]), Credential::Delete] {
            let mut queue = None;
            let response = request(String::new(), credential, Duration::ZERO, |request| {
                queue = Some(request);
                Ok(())
            });
            assert_eq!(response.unwrap_err(), TIMED_OUT);
            assert!(queue.unwrap().pending.lock().unwrap().is_none());
        }
    }

    #[test]
    fn an_interactive_operation_in_progress_waits_for_the_system_reply() {
        for credential in [Credential::Read, Credential::Write(vec![1]), Credential::Delete] {
            let (started, ready) = mpsc::channel();
            let (done, result) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let response = request(String::new(), credential, Duration::ZERO, |request| {
                    let _operation = request.pending.lock().unwrap().take().unwrap();
                    started.send(request.reply).unwrap();
                    Ok(())
                });
                done.send(response).unwrap();
            });
            let reply = ready.recv().unwrap();
            assert!(matches!(result.recv_timeout(Duration::from_millis(10)), Err(mpsc::RecvTimeoutError::Timeout)));
            reply.send(Err("User declined.".to_owned())).unwrap();
            assert_eq!(result.recv().unwrap().unwrap_err(), "User declined.");
            worker.join().unwrap();
        }
    }

    #[test]
    fn a_service_call_does_not_get_extra_time_for_a_system_prompt() {
        let mut late = None;
        let response = request(String::new(), Credential::ReadForRequest(Instant::now()), QUEUE_LIMIT, |request| {
            let _operation = request.pending.lock().unwrap().take().unwrap();
            late = Some(request.reply);
            Ok(())
        });
        assert_eq!(response.unwrap_err(), TIMED_OUT);
        assert!(late.unwrap().send(Ok(None)).is_err());
    }

    #[test]
    fn shutting_down_while_saving_releases_the_worker() {
        let response = request(String::new(), Credential::Write(vec![]), QUEUE_LIMIT, |request| {
            let _operation = request.pending.lock().unwrap().take().unwrap();
            Ok(())
        });
        assert_eq!(response.unwrap_err(), UNAVAILABLE);
    }
}
