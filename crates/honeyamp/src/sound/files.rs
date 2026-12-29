//! File dialogs and model requests do not change playback until the user applies a preset.

use super::{SoundWindow, external, view::Modal};
use gpui::{Context, PathPromptOptions};
use honeyamp_core::{
    net, paths,
    sound::{Preset, PresetScope, autoeq::Model},
};
use honeyamp_i18n::tr;

impl SoundWindow {
    fn preview(&mut self, result: Result<Preset, String>, cx: &mut Context<Self>) {
        self.download = None;
        self.message = None;
        if external(cx) {
            cx.notify();
            return;
        }
        match result {
            Ok(preset) => {
                self.modal = Some(Modal::Preview(Box::new(preset)));
                self.index = 0;
                self.enter(cx);
            }
            Err(error) => self.message = Some(error),
        }
        cx.notify();
    }

    pub fn download(&mut self, model: Model, cx: &mut Context<Self>) {
        let Some(dir) = paths::cache_dir().map(|dir| dir.join("autoeq")) else {
            self.message = Some(tr("app-unavailable").into());
            return;
        };
        let online = crate::main_window::setup::plugin_network(cx);
        self.message = Some(format!("AutoEq · {}…", model.name));
        self.download = Some(cx.spawn(async move |view, cx| {
            let access = online.clone();
            let result = cx
                .background_executor()
                .spawn(async move { model.load(&dir, net::default_client().as_ref(), &|| access.allowed()) })
                .await;
            let result =
                if result.is_err() && !online.allowed() { Err(tr("sound-offline").to_owned()) } else { result };
            let _ = view.update(cx, |v, cx| v.preview(result, cx));
        }));
    }

    pub fn import(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("sound-import").into()),
        });
        self.download = Some(cx.spawn(async move |view, cx| {
            let result = match picked.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    cx.background_executor().spawn(async move { Preset::read(&paths[0]) }).await
                }
                Ok(Ok(_)) => {
                    let _ = view.update(cx, |v, _| v.download = None);
                    return;
                }
                _ => Err(tr("app-unavailable").to_owned()),
            };
            let _ = view.update(cx, |v, cx| v.preview(result, cx));
        }));
    }

    pub fn export(&mut self, scope: PresetScope, cx: &mut Context<Self>) {
        let preset = Preset::capture(&self.preset, &self.settings, scope);
        let Some(dir) = std::env::home_dir() else {
            self.message = Some(tr("app-unavailable").into());
            return;
        };
        let suggested = match scope {
            PresetScope::Chain => "honeyamp-dsp.json",
            PresetScope::Eq => "honeyamp-eq.json",
        };
        let picked = cx.prompt_for_new_path(&dir, Some(suggested));
        cx.spawn(async move |view, cx| {
            let result = match picked.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move {
                            preset.export(&path)?;
                            Ok(paths::display(&path))
                        })
                        .await
                }
                Ok(Ok(None)) => return,
                _ => Err(tr("app-unavailable").to_owned()),
            };
            let _ = view.update(cx, |v, cx| {
                v.message = Some(result.unwrap_or_else(|e| e));
                cx.notify();
            });
        })
        .detach();
    }
}
