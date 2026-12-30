//! A controller can replace only the character it just entered in this field.
use super::{ActionStop, Worker, app, keystroke};
use gpui::{App, Focusable, KeyUpEvent, Keystroke, PlatformInput};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Session {
    controller_hints: bool,
    focus_id: Option<u64>,
    last: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    focus_id: u64,
    text: char,
    replace_id: Option<u64>,
}

impl Text {
    fn parse(params: Value) -> Result<Self, String> {
        // A malformed replacement must never become an insertion.
        if !params.is_object() || params.get("replace_id").is_some_and(Value::is_null) {
            return Err("invalid text input".into());
        }
        let edit: Self = serde_json::from_value(params).map_err(|_| "invalid text input")?;
        if edit.text.is_control() || matches!(edit.text, '\u{2028}' | '\u{2029}') {
            return Err("expected one printable character".into());
        }
        Ok(edit)
    }
}

impl Session {
    fn allows(&self, edit: &Text) -> bool {
        self.focus_id == Some(edit.focus_id) && (edit.replace_id.is_none() || edit.replace_id == self.last)
    }
}

enum Request {
    Focus,
    Key(Keystroke, Option<crate::controller::Buttons>),
    Controller(crate::controller::Buttons),
    Text(Text),
}

enum Reply {
    Navigation,
    Editing(u64),
    Inserted(u64),
    Accepted,
    Rejected,
}

impl Reply {
    fn context(&self) -> (Option<u64>, bool) {
        match self {
            Self::Editing(id) => (Some(*id), false),
            Self::Navigation => (None, false),
            _ => (None, true),
        }
    }
}

pub(crate) struct PluginInput {
    request: Request,
    stop: Arc<ActionStop>,
    deadline: Instant,
    reply: SyncSender<Reply>,
}

impl PluginInput {
    pub(crate) fn apply(self, cx: &mut App) {
        let result = if self.stop.cancelled() || Instant::now() >= self.deadline {
            None
        } else {
            self.request.apply(&self.stop, cx)
        };
        let _ = self.reply.send(result.unwrap_or(Reply::Rejected));
    }
}

impl Request {
    fn apply(self, owner: &Arc<ActionStop>, cx: &mut App) -> Option<Reply> {
        let main = app::main_window(cx)?;
        let view = main.read(cx).ok()?;
        if crate::panels::active(cx) || !view.accepts_plugin_input() {
            return None;
        }
        let active = cx.active_window()?;
        let field = if active.window_id() == main.window_id() {
            view.plugin_input(cx)
        } else if app::popup_window(cx) == Some(active) {
            app::popup_handle(cx)?.read(cx).ok()?.plugin_input(cx)
        } else if app::panel_window(cx) == Some(active) {
            None
        } else {
            return None;
        };
        active
            .update(cx, |_, window, cx| {
                if !window.is_window_active() {
                    return None;
                }
                // The filter exists even when the library has keyboard focus.
                // Only an active editor can suspend navigation during composition.
                let editor =
                    field.as_ref().map(|f| f.read(cx)).filter(|input| input.focus_handle(cx).is_focused(window));
                let focus = match editor {
                    Some(input) => Reply::Editing(input.editing_id(window)?),
                    None => Reply::Navigation,
                };
                match self {
                    Self::Focus => Some(focus),
                    Self::Text(edit) => field?.update(cx, |input, cx| {
                        input
                            .commit_character(edit.focus_id, edit.replace_id, edit.text, window, cx)
                            .map(Reply::Inserted)
                    }),
                    Self::Controller(buttons) => {
                        crate::controller::use_buttons(owner, buttons, cx);
                        Some(Reply::Accepted)
                    }
                    Self::Key(key, buttons) => {
                        if let Some(buttons) = buttons {
                            crate::controller::use_buttons(owner, buttons, cx);
                        }
                        let accepted =
                            crate::controller::dispatch(owner, cx, |cx| window.dispatch_keystroke(key.clone(), cx));
                        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: key }), cx);
                        accepted.then_some(Reply::Accepted)
                    }
                }
            })
            .ok()?
    }
}

impl Worker {
    fn request_input(&self, request: Request) -> Result<Reply, String> {
        if !self.focused.load(Ordering::Acquire) {
            return Ok(Reply::Rejected);
        }
        let (reply, rx) = mpsc::sync_channel(1);
        let timeout = Duration::from_secs(1);
        let input = PluginInput { request, stop: self.stop.clone(), deadline: Instant::now() + timeout, reply };
        self.player.events.try_send(app::AppEvent::PluginInput(input)).map_err(|_| "player unavailable")?;
        rx.recv_timeout(timeout).map_err(|_| "input timed out".into())
    }

    pub(super) fn input_context(&mut self, context: &mut Value) {
        self.input.controller_hints = true;
        context["controller_hints"] = true.into();
        context["controller_field_hints"] = true.into();
        let reply = self.request_input(Request::Focus).unwrap_or(Reply::Rejected);
        let (focus, blocked) = reply.context();
        context["input_blocked"] = blocked.into();
        if self.input.focus_id != focus {
            self.input.last = None;
            self.input.focus_id = focus;
        }
        context["editing"] = focus.is_some().into();
        context["focus_id"] = focus.unwrap_or_default().into();
    }

    pub(super) fn transport_hints(&self, params: &mut Value) {
        if self.input.controller_hints
            && let Some(map) = params.as_object_mut().and_then(|p| p.remove("controller"))
            && let Some(buttons) = crate::controller::Buttons::parse(&map)
        {
            let _ = self.request_input(Request::Controller(buttons));
        }
    }

    pub(super) fn send_input(&mut self, method: &str, mut params: Value) -> Result<Value, String> {
        let request = if method == "input.key" {
            let buttons = params
                .as_object_mut()
                .and_then(|p| p.remove("controller"))
                .as_ref()
                .and_then(crate::controller::Buttons::parse);
            Request::Key(keystroke(params)?, buttons)
        } else {
            let edit = Text::parse(params)?;
            if !self.input.allows(&edit) {
                return Ok(json!({"accepted":false}));
            }
            Request::Text(edit)
        };
        match self.request_input(request)? {
            Reply::Inserted(id) => {
                self.input.last = Some(id);
                Ok(json!({"accepted":true,"replace_id":id}))
            }
            Reply::Accepted => Ok(json!({"accepted":true})),
            _ => Ok(json!({"accepted":false})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controllers_can_distinguish_navigation_from_unavailable_input() {
        assert_eq!(Reply::Editing(7).context(), (Some(7), false));
        assert_eq!(Reply::Navigation.context(), (None, false));
        assert_eq!(Reply::Rejected.context(), (None, true));
    }

    #[test]
    fn text_requires_a_field_and_one_printable_character() {
        let typed = Text::parse(json!({"focus_id":3,"text":"🎵"})).unwrap();
        assert_eq!(typed.text, '🎵');
        assert_eq!(typed.replace_id, None);
        for invalid in [
            json!({"text":"x"}),
            json!({"focus_id":3,"text":"x","replace_id":null}),
            json!({"focus_id":3,"text":"x","replace":4}),
            json!({"focus_id":3,"text":"x","key":"enter"}),
            json!({"focus_id":3,"text":"ab"}),
            json!({"focus_id":3,"text":"\n"}),
            json!({"focus_id":3,"text":"\u{2028}"}),
            json!([3, "x", 4]),
        ] {
            assert!(Text::parse(invalid).is_err());
        }
    }

    #[test]
    fn replacement_is_scoped_to_the_worker_and_its_current_field() {
        let mut edit = Text { focus_id: 7, text: 'я', replace_id: None };
        let mut listener = Session { focus_id: Some(7), ..Default::default() };
        assert!(listener.allows(&edit));
        edit.replace_id = Some(3);
        assert!(!listener.allows(&edit));
        listener.last = Some(3);
        assert!(listener.allows(&edit));
        listener.focus_id = Some(8);
        assert!(!listener.allows(&edit));
        listener.focus_id = None;
        assert!(!listener.allows(&edit));
    }
}
