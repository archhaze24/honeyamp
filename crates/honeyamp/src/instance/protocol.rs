//! The line protocol between a `honeyamp` command and the running instance.
//!
//! The client writes one request line and the instance answers with one reply, then
//! closes the connection. A request is one of
//!
//! ```text
//! show
//! toggle-popup
//! toggle-popup-with-token <XDG activation token>
//! quit
//! cmd <command text>
//! cmd-show <command text>
//! api <JSON request>
//! ```
//!
//! where `cmd-show` brings the main window forward (opening it) before the command.
//!
//! and a reply is `ok`, `ok <message>` or `error <message>`. The message runs to the
//! end of the connection, so it may span several lines (help text, for one).

use std::fmt;

pub(super) const TOGGLE_WITH_TOKEN: &str = "toggle-popup-with-token";

pub(crate) fn valid_activation_token(token: &str) -> bool {
    !token.is_empty() && !token.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// What a client asks the running instance to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Bring the main window to the front, opening it if it is closed.
    Show,
    /// Show the search popup, or hide it if it is shown.
    TogglePopup,
    /// Toggle the search popup with a Wayland activation token from the launcher.
    TogglePopupWithToken(String),
    /// Quit.
    Quit,
    /// Run a command as typed on the `:` command line, such as `seek +10`.
    Command(String),
    /// Bring the main window to the front, opening it if it is closed, then run a
    /// command as [`Request::Command`] does: a command of the window works even
    /// while it is closed.
    ShowAndCommand(String),
    /// A single JSON request. The reply carries a JSON result or error.
    Api(String),
}

/// The answer to a [`Request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Done, with an optional note for the user.
    Ok(Option<String>),
    /// Not done, and why.
    Error(String),
}

/// A request or reply that does not follow the protocol.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    /// An empty request line.
    #[error("empty request")]
    EmptyRequest,
    /// A request that is none of the known ones.
    #[error("unknown request `{0}`")]
    UnknownRequest(String),
    /// `cmd` or `cmd-show` without a command after it.
    #[error("`cmd` needs a command after it")]
    MissingCommand,
    /// Missing or multiline JSON payload.
    #[error("expected one JSON request after `api`")]
    InvalidApi,
    /// The activation token is missing or cannot fit on a request line.
    #[error("invalid activation token")]
    InvalidActivationToken,
    /// A reply that starts with neither `ok` nor `error`.
    #[error("unexpected reply {0:?}")]
    UnknownReply(String),
}

impl Request {
    /// Reads a request line, without its line break.
    ///
    /// ```
    /// use honeyamp::instance::Request;
    ///
    /// let request = Request::Command("seek +10".into());
    /// assert_eq!(request.to_string(), "cmd seek +10");
    /// assert_eq!(Request::decode("cmd seek +10"), Ok(request));
    /// ```
    pub fn decode(line: &str) -> Result<Request, ProtocolError> {
        let line = line.trim();
        let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match verb {
            "" => Err(ProtocolError::EmptyRequest),
            "show" | "toggle-popup" | "quit" if !rest.is_empty() => {
                Err(ProtocolError::UnknownRequest(line.to_string()))
            }
            "show" => Ok(Request::Show),
            "toggle-popup" => Ok(Request::TogglePopup),
            TOGGLE_WITH_TOKEN => {
                if valid_activation_token(rest) {
                    Ok(Request::TogglePopupWithToken(rest.to_string()))
                } else {
                    Err(ProtocolError::InvalidActivationToken)
                }
            }
            "quit" => Ok(Request::Quit),
            "cmd" | "cmd-show" if rest.is_empty() => Err(ProtocolError::MissingCommand),
            "cmd" => Ok(Request::Command(rest.to_string())),
            "cmd-show" => Ok(Request::ShowAndCommand(rest.to_string())),
            "api" if rest.is_empty() || line.contains(['\n', '\r']) => Err(ProtocolError::InvalidApi),
            "api" => Ok(Request::Api(rest.to_string())),
            other => Err(ProtocolError::UnknownRequest(other.to_string())),
        }
    }
}

impl fmt::Display for Request {
    /// Writes the request line, without its line break. Line breaks inside a command
    /// become spaces, so that the request stays one line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Request::Show => f.write_str("show"),
            Request::TogglePopup => f.write_str("toggle-popup"),
            Request::TogglePopupWithToken(token) if valid_activation_token(token) => {
                write!(f, "{TOGGLE_WITH_TOKEN} {token}")
            }
            Request::TogglePopupWithToken(_) => f.write_str(TOGGLE_WITH_TOKEN),
            Request::Quit => f.write_str("quit"),
            Request::Command(text) => write!(f, "cmd {}", text.replace(['\n', '\r'], " ")),
            Request::ShowAndCommand(text) => write!(f, "cmd-show {}", text.replace(['\n', '\r'], " ")),
            Request::Api(text) if text.contains(['\n', '\r']) => f.write_str("api"),
            Request::Api(text) => write!(f, "api {text}"),
        }
    }
}

impl Reply {
    /// Reads a reply, everything the instance wrote before closing the connection.
    pub fn decode(text: &str) -> Result<Reply, ProtocolError> {
        let text = text.trim_end_matches(['\n', '\r']);
        let (status, message) = match text.split_once(' ') {
            Some((status, message)) => (status, Some(message.to_string())),
            None => (text, None),
        };
        match status {
            "ok" => Ok(Reply::Ok(message)),
            "error" => Ok(Reply::Error(message.unwrap_or_default())),
            _ => Err(ProtocolError::UnknownReply(text.chars().take(80).collect())),
        }
    }
}

impl fmt::Display for Reply {
    /// Writes the reply, without a final line break.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reply::Ok(None) => f.write_str("ok"),
            Reply::Ok(Some(message)) => write!(f, "ok {message}"),
            Reply::Error(message) => write!(f, "error {message}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        for request in [
            Request::Show,
            Request::TogglePopup,
            Request::TogglePopupWithToken("example-token".into()),
            Request::Quit,
            Request::Command("seek +10".into()),
            Request::Command("view Recently added".into()),
            Request::ShowAndCommand("goto-playing".into()),
            Request::ShowAndCommand("view Recently added".into()),
            Request::Api(r#"{"api":1,"id":1,"method":"player.state","params":{}}"#.into()),
        ] {
            assert_eq!(Request::decode(&request.to_string()), Ok(request));
        }
        assert_eq!(Request::ShowAndCommand("gp\nnow".into()).to_string(), "cmd-show gp now");
        assert_eq!(Request::decode("cmd-show"), Err(ProtocolError::MissingCommand));
    }

    #[test]
    fn api_payloads_cannot_add_requests() {
        for text in ["{}\nquit", "{}\rcmd next", ""] {
            let line = Request::Api(text.into()).to_string();
            assert!(!line.contains(['\n', '\r']));
            assert_eq!(Request::decode(&line), Err(ProtocolError::InvalidApi));
        }
        assert_eq!(Request::decode("api\nquit"), Err(ProtocolError::InvalidApi));
        assert_eq!(Request::decode("api {}\rquit"), Err(ProtocolError::InvalidApi));
    }

    #[test]
    fn activation_tokens_cannot_add_requests() {
        let line = Request::TogglePopupWithToken("token\nquit".into()).to_string();
        assert_eq!(Request::decode(&line), Err(ProtocolError::InvalidActivationToken));
        assert!(!line.contains('\n'));
    }

    #[test]
    fn a_command_stays_on_one_line() {
        let line = Request::Command("search a\nb".into()).to_string();
        assert!(!line.contains('\n'));
        assert_eq!(Request::decode(&line), Ok(Request::Command("search a b".into())));
    }

    #[test]
    fn bad_requests_are_named() {
        assert_eq!(Request::decode("  "), Err(ProtocolError::EmptyRequest));
        assert_eq!(Request::decode("cmd"), Err(ProtocolError::MissingCommand));
        assert_eq!(Request::decode("cmd   "), Err(ProtocolError::MissingCommand));
        assert_eq!(Request::decode("dance"), Err(ProtocolError::UnknownRequest("dance".into())));
        assert_eq!(Request::decode("show now"), Err(ProtocolError::UnknownRequest("show now".into())));
    }

    #[test]
    fn replies_round_trip() {
        for reply in [
            Reply::Ok(None),
            Reply::Ok(Some("popup shown".into())),
            Reply::Ok(Some("Playback\n  play-pause".into())),
            Reply::Error("unknown command `dance`".into()),
        ] {
            assert_eq!(Reply::decode(&format!("{reply}\n")), Ok(reply));
        }
        assert!(matches!(Reply::decode("maybe"), Err(ProtocolError::UnknownReply(_))));
        assert!(matches!(Reply::decode(""), Err(ProtocolError::UnknownReply(_))));
    }
}
