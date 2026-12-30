//! The form belongs to the player. A guest cannot inspect its fields or supply initial values.

use super::{
    Action, Context, Dialog, Entity, Focusable, MainWindow, Prompt, Settings, TextInput, Window, plugins::SettingEdit,
};
use gpui::AppContext;
use honeyamp_core::net::account::SavedStatus;
use honeyamp_i18n::tr;
use honeyamp_plugins::{Manifest, Permission, manifest::SessionField};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LogoutMode {
    Choose,
    RemoveOnly,
    Expired,
}

pub(super) struct Logout {
    pub name: String,
    pub chip: u64,
    pub mode: LogoutMode,
    close_settings: bool,
    reply: Option<std::sync::mpsc::Sender<bool>>,
}

impl Logout {
    pub const CANCEL: usize = 0;
    pub const CONFIRM: usize = 1;
    pub const REMOVE: usize = 2;

    fn answer(&mut self, index: usize) {
        // Drop the sender on Cancel even while the dialog is still fading.
        let Some(reply) = self.reply.take() else { return };
        let keep = match (self.mode, index) {
            (LogoutMode::Choose, Self::CONFIRM) => true,
            (LogoutMode::Choose, Self::REMOVE) | (LogoutMode::RemoveOnly, Self::CONFIRM) => false,
            _ => return,
        };
        let _ = reply.send(keep);
    }
}

impl Dialog {
    fn expire_logout(&mut self, chip: u64) -> bool {
        let Prompt::Logout(logout) = &mut self.prompt else { return false };
        if logout.chip != chip || logout.reply.is_none() || logout.mode != LogoutMode::Choose {
            return false;
        }
        logout.mode = LogoutMode::Expired;
        self.index = Logout::CANCEL;
        self.reveal();
        true
    }
}

pub(super) struct Form {
    pub id: String,
    pub digest: [u8; 32],
    pub name: String,
    pub author: Option<String>,
    pub fields: Vec<(SessionField, Entity<TextInput>)>,
    pub read: bool,
    pub close_settings: bool,
}

impl Form {
    fn new(
        manifest: &Manifest,
        digest: [u8; 32],
        close_settings: bool,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> Option<Self> {
        let fields = manifest
            .session_fields()?
            .iter()
            .map(|field| {
                let input = cx.new(|cx| TextInput::new_web_secret(window, cx));
                cx.subscribe_in(&input, window, |main, input, event: &super::TextInputEvent, _, cx| {
                    if *event == super::TextInputEvent::Changed
                        && let Some(view) = &mut main.settings
                        && let Some(Dialog { prompt: Prompt::Session(form), .. }) = &view.dialog
                        && form.fields.iter().any(|(_, field)| field == input)
                    {
                        view.error = form
                            .fields
                            .iter()
                            .any(|(_, field)| field.read(cx).secret().is_none())
                            .then(|| tr("plugins-web-format").to_owned());
                        cx.notify();
                    }
                })
                .detach();
                (field.clone(), input)
            })
            .collect();
        Some(Self {
            id: manifest.id.clone(),
            digest,
            name: manifest.translated_name(honeyamp_i18n::locale()).to_owned(),
            author: manifest.author.clone(),
            fields,
            read: manifest.permissions.contains(&Permission::ReadSession),
            close_settings,
        })
    }

    pub(super) fn values(&self, cx: &gpui::App) -> Result<BTreeMap<String, String>, (usize, &'static str)> {
        let mut values = BTreeMap::new();
        for (i, (field, input)) in self.fields.iter().enumerate() {
            let value = input.read(cx).secret().ok_or((i, "plugins-web-format"))?.trim();
            if value.is_empty() && field.optional {
                continue;
            }
            if value.is_empty() {
                return Err((i, "plugins-web-required"));
            }
            values.insert(field.key.clone(), value.to_owned());
        }
        Ok(values)
    }
}

impl Settings {
    pub(super) fn finish_logout(&mut self, index: usize, cx: &gpui::App) {
        let Some(Dialog { prompt: Prompt::Logout(logout), .. }) = &mut self.dialog else { return };
        logout.answer(index);
        if logout.close_settings {
            self.closing = Some(super::Clock::global(cx).now());
        } else {
            self.dismiss_dialog();
            self.motion.jump();
        }
    }

    fn open_session(&mut self, form: Form, window: &mut Window, cx: &mut Context<MainWindow>) {
        self.error = None;
        window.focus(&form.fields[0].1.read(cx).focus_handle(cx), cx);
        self.prompt(Prompt::Session(Box::new(form)), 0);
        self.motion.jump();
    }

    pub(super) fn session_action(
        &mut self,
        id: String,
        sign_in: bool,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> Option<Action> {
        let entry = self.rows.page_entry(&self.section)?;
        let digest = entry.digest;
        if !sign_in {
            return Some(Action::PluginSetting(SettingEdit::Session { id, digest, values: None }));
        }
        let form = Form::new(&entry.manifest, digest, false, window, cx)?;
        self.open_session(form, window, cx);
        None
    }

    pub(super) fn finish_session(&mut self, id: &str, digest: [u8; 32], signed_in: bool, cx: &gpui::App) {
        if self.rows.installed.iter().any(|e| e.enabled && e.manifest.id == id && e.digest == digest) {
            self.rows
                .set_account(id.to_owned(), Ok(if signed_in { SavedStatus::SignedIn } else { SavedStatus::SignedOut }));
            self.refresh_steps();
        }
        if let Some(Dialog { prompt: Prompt::Session(form), .. }) = &self.dialog
            && form.id == id
            && form.digest == digest
        {
            if form.close_settings {
                self.closing = Some(super::Clock::global(cx).now());
            }
            self.dismiss_dialog();
            self.motion.jump();
        }
    }
}

impl MainWindow {
    fn account_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(&mut Settings, bool)> {
        let close_settings = self.settings.is_none();
        if close_settings {
            self.open_settings(window, cx);
        }
        let view = self.settings.as_mut()?;
        if (!close_settings && view.working.is_some())
            || view.closing.is_some()
            || view.dialog.is_some()
            || view.menu.is_some()
            || view.editing_text()
        {
            return None;
        }
        if close_settings {
            view.section = "plugins".into();
            view.update_list();
            view.sidebar.follow(view.section_index());
        }
        Some((view, close_settings))
    }

    pub(crate) fn expire_offline_logout(&mut self, chip: u64, cx: &mut Context<Self>) {
        if let Some(dialog) = self.settings.as_mut().and_then(|view| view.dialog.as_mut())
            && dialog.expire_logout(chip)
        {
            cx.notify();
        }
    }

    pub(crate) fn prompt_offline_logout(
        &mut self,
        name: String,
        chip: u64,
        from_settings: bool,
        choice: crate::api::offline::LogoutChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A slow cache read must not reopen a page the listener already left.
        if from_settings
            && !self.settings.as_ref().is_some_and(|view| {
                view.query.is_empty()
                    && view.section.strip_prefix("plugin:").and_then(|id| view.account_jobs.get(id)) == Some(&chip)
            })
        {
            return false;
        }
        let Some((view, close_settings)) = self.account_prompt(window, cx) else { return false };
        view.error = None;
        window.focus(&view.handle, cx);
        let mode = if choice.can_keep { LogoutMode::Choose } else { LogoutMode::RemoveOnly };
        view.prompt(
            Prompt::Logout(Logout { name, chip, mode, close_settings, reply: Some(choice.reply) }),
            Logout::CANCEL,
        );
        view.motion.jump();
        cx.notify();
        true
    }

    pub(crate) fn prompt_web_session(
        &mut self,
        manifest: &Manifest,
        digest: [u8; 32],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((view, close_settings)) = self.account_prompt(window, cx) else { return false };
        let Some(form) = Form::new(manifest, digest, close_settings, window, cx) else { return false };
        view.open_session(form, window, cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_logout_starts_on_cancel_and_answers_only_once() {
        for (index, mode, expired, expected) in [
            (Logout::CANCEL, LogoutMode::Choose, false, None),
            (Logout::CONFIRM, LogoutMode::Choose, false, Some(true)),
            (Logout::REMOVE, LogoutMode::Choose, false, Some(false)),
            (Logout::CONFIRM, LogoutMode::Choose, true, None),
            (Logout::REMOVE, LogoutMode::Choose, true, None),
            (Logout::CANCEL, LogoutMode::RemoveOnly, false, None),
            (Logout::CONFIRM, LogoutMode::RemoveOnly, false, Some(false)),
            (Logout::REMOVE, LogoutMode::RemoveOnly, false, None),
        ] {
            let (send, receive) = std::sync::mpsc::channel();
            let mut dialog = Dialog {
                feedback: Default::default(),
                missing_link: false,
                technical: false,
                technical_bounds: Default::default(),
                prompt: Prompt::Logout(Logout {
                    name: "Music".into(),
                    chip: 7,
                    mode,
                    close_settings: false,
                    reply: Some(send),
                }),
                index: Logout::CANCEL,
                scroll: Default::default(),
            };
            assert_eq!(dialog.cancel(), dialog.index);
            let count = if mode == LogoutMode::Choose { 3 } else { 2 };
            assert_eq!(dialog.button_count(), count);
            let step =
                |at, reverse| super::super::destination(at, dialog.button_count(), super::super::Key::Tab, reverse);
            assert_eq!(step(dialog.index, false), Logout::CONFIRM);
            assert_eq!(step(dialog.index, true), count - 1);
            if expired {
                dialog.index = index;
                assert!(!dialog.expire_logout(8));
                assert_eq!(dialog.index, index);
                assert!(dialog.expire_logout(7));
                assert_eq!(dialog.index, Logout::CANCEL);
                assert_eq!(dialog.button_count(), 1);
            }
            let Prompt::Logout(logout) = &mut dialog.prompt else { unreachable!() };
            logout.answer(index);
            logout.answer(Logout::REMOVE);
            assert_eq!(receive.try_recv().ok(), expected);
            assert_eq!(receive.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
        }
    }
}
