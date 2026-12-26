//! The form belongs to the player. A guest cannot inspect its fields or supply initial values.

use super::{
    Action, Context, Dialog, Entity, Focusable, MainWindow, Prompt, Settings, TextInput, Window, plugins::SettingEdit,
};
use gpui::AppContext;
use honeyamp_i18n::tr;
use honeyamp_plugins::{Manifest, Permission, manifest::SessionField};
use std::collections::BTreeMap;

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
    fn open_session(&mut self, form: Form, window: &mut Window, cx: &mut Context<MainWindow>) {
        let previous = self.dialog.take().map(Box::new);
        self.error = None;
        window.focus(&form.fields[0].1.read(cx).focus_handle(cx), cx);
        self.prompt(Prompt::Session(Box::new(form)), 0);
        if let Some(dialog) = &mut self.dialog {
            dialog.previous = previous;
        }
        self.motion.jump();
    }

    pub(super) fn session_action(&mut self, window: &mut Window, cx: &mut Context<MainWindow>) -> Option<Action> {
        let dialog = self.dialog.as_ref()?;
        let Prompt::Plugin(review) = &dialog.prompt else { return None };
        let id = &review.manifest.id;
        let digest = review.digest;
        if !self.rows.installed.iter().any(|entry| entry.manifest.id == *id && entry.enabled && entry.digest == digest)
        {
            self.error = Some(tr("plugins-stream-unavailable").into());
            return None;
        }
        match self.web_sessions.get(id) {
            Some(Ok(true)) => {
                self.error = None;
                return Some(Action::PluginSetting(SettingEdit::Session { id: id.clone(), digest, values: None }));
            }
            Some(Ok(false)) => {
                let form = Form::new(&review.manifest, digest, false, window, cx)?;
                self.open_session(form, window, cx);
            }
            Some(Err(_)) => {
                self.web_sessions.remove(id);
                return Some(Action::ReloadPlugins);
            }
            None => {}
        }
        None
    }

    pub(super) fn finish_session(&mut self, id: &str, digest: [u8; 32], signed_in: bool, cx: &gpui::App) {
        self.web_sessions.insert(id.to_owned(), Ok(signed_in));
        if let Some(Dialog { prompt: Prompt::Session(form), .. }) = &self.dialog
            && form.id == id
            && form.digest == digest
        {
            if form.close_settings {
                self.closing = Some(super::Clock::global(cx).now());
            }
            self.dismiss_dialog();
            self.dialog = self.fading_dialog.as_mut().and_then(|d| d.previous.take().map(|d| *d));
            self.motion.jump();
        }
    }
}

impl MainWindow {
    pub(crate) fn prompt_web_session(
        &mut self,
        manifest: &Manifest,
        digest: [u8; 32],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let close_settings = self.settings.is_none();
        if close_settings {
            self.open_settings(window, cx);
        }
        let Some(view) = self.settings.as_mut() else { return false };
        if (!close_settings && view.working.is_some())
            || view.closing.is_some()
            || view.dialog.is_some()
            || view.menu.is_some()
            || view.editing_text()
        {
            return false;
        }
        let Some(form) = Form::new(manifest, digest, close_settings, window, cx) else { return false };
        if close_settings {
            view.section = "plugins".into();
            view.update_list();
            view.sidebar.follow(view.section_index());
        }
        view.open_session(form, window, cx);
        cx.notify();
        true
    }
}
