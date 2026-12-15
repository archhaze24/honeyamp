//! An interactive job owns one focus scope and at most one unacknowledged frame.
use crate::{app, player};
use gpui::{
    App, FocusHandle, Global, KeyDownEvent, KeyUpEvent, MouseButton, ObjectFit, RenderImage, div, img, prelude::*, px,
    rgb,
};
use honeyamp_core::audio::PanelAudio;
use honeyamp_ui::images::{ImageStore, render_image};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

pub(crate) struct AudioMode(pub bool);
impl Global for AudioMode {}

#[derive(Default)]
struct Input {
    keys: BTreeSet<String>,
    focused: bool,
    volume: f32,
}

struct Panel {
    id: u64,
    name: String,
    focus: FocusHandle,
    stop: Arc<AtomicBool>,
    input: Arc<Mutex<Input>>,
    image: Option<Arc<RenderImage>>,
}
#[derive(Default)]
struct Slot(Option<Panel>);
impl Global for Slot {}

pub(crate) fn active(cx: &App) -> bool {
    cx.try_global::<Slot>().is_some_and(|s| s.0.is_some())
}

pub(crate) struct Worker {
    id: u64,
    name: String,
    stop: Arc<AtomicBool>,
    input: Arc<Mutex<Input>>,
    size: Option<(u32, u32)>,
    null: bool,
    audio: Option<PanelAudio>,
}

fn dimensions(v: &Value) -> Result<(u32, u32), String> {
    let side = |key: &str| {
        v[key].as_u64().filter(|x| (1..=1024).contains(x)).map(|x| x as u32).ok_or("invalid panel dimension")
    };
    let size = (side("width")?, side("height")?);
    if size.0 * size.1 > 512 * 1024 {
        return Err("panel too large".into());
    }
    Ok(size)
}

fn decode(size: (u32, u32), bytes: &[u8]) -> Result<(Arc<RenderImage>, &[u8]), String> {
    let (video, audio) = bytes.split_at_checked((size.0 * size.1 * 2) as usize).ok_or("incomplete panel frame")?;
    if audio.len() > 17640 || !audio.len().is_multiple_of(4) {
        return Err("invalid panel audio".into());
    }
    let mut rgba = Vec::with_capacity(video.len() * 2);
    for pair in video.as_chunks::<2>().0 {
        let c = u16::from_le_bytes(*pair);
        let (r, g, b) = ((c >> 11) as u8, ((c >> 5) & 63) as u8, (c & 31) as u8);
        rgba.extend_from_slice(&[(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2), 255]);
    }
    Ok((render_image(size.0, size.1, rgba).ok_or("invalid panel pixels")?, audio))
}

impl Worker {
    pub fn new(id: u64, stop: Arc<AtomicBool>, name: &str, cx: &App) -> Self {
        Self {
            id,
            name: name.into(),
            stop,
            input: Default::default(),
            size: None,
            null: cx.try_global::<AudioMode>().is_none_or(|m| m.0),
            audio: None,
        }
    }

    pub fn active(&self) -> bool {
        self.size.is_some()
    }

    pub fn context(&mut self, context: &mut Value) {
        if self.active() {
            let input = self.input.lock().unwrap_or_else(|e| e.into_inner());
            context["panel"] = json!({"focused":input.focused,"keys":input.keys});
            if !input.focused
                && let Some(audio) = self.audio.as_mut()
            {
                audio.clear();
            }
        }
    }

    pub fn present(
        &mut self,
        reply: &Value,
        frame: Option<Vec<u8>>,
        allowed: bool,
        events: &async_channel::Sender<app::AppEvent>,
    ) -> Result<(), String> {
        let Some(panel) = reply.get("panel") else {
            if frame.is_some() {
                return Err("missing panel dimensions".into());
            }
            return Ok(());
        };
        if !allowed || self.stop.load(Ordering::Acquire) {
            return Err("panel unavailable".into());
        }
        let size = dimensions(panel)?;
        if self.size.is_some_and(|s| s != size) {
            return Err("panel size changed".into());
        }
        let (image, pcm) = match frame.as_ref() {
            Some(data) => {
                let (image, pcm) = decode(size, data)?;
                (Some(image), pcm)
            }
            None if self.active() => return Ok(()),
            None => (None, &[][..]),
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let update = Update {
            id: self.id,
            name: self.name.clone(),
            input: self.input.clone(),
            stop: self.stop.clone(),
            image,
            tx,
        };
        events.try_send(app::AppEvent::Panel(update)).map_err(|_| "player unavailable")?;
        if rx.recv_timeout(Duration::from_secs(2)) != Ok(true) {
            return Err("panel unavailable".into());
        }
        self.size = Some(size);
        let (focused, volume) = {
            let input = self.input.lock().map_err(|_| "panel unavailable")?;
            (input.focused, input.volume)
        };
        if focused && !pcm.is_empty() {
            if self.audio.is_none() {
                self.audio = Some(PanelAudio::new(self.null)?);
            }
            if let Some(audio) = self.audio.as_mut() {
                audio.set_volume(volume);
                audio.push(pcm)?;
            }
        }
        Ok(())
    }
}

pub(crate) struct Update {
    id: u64,
    name: String,
    input: Arc<Mutex<Input>>,
    stop: Arc<AtomicBool>,
    image: Option<Arc<RenderImage>>,
    tx: mpsc::SyncSender<bool>,
}
impl Update {
    pub fn apply(self, cx: &mut App) {
        let Some(main) = app::main_window(cx) else { return };
        let _ = main.update(cx, |view, window, cx| {
            if self.stop.load(Ordering::Acquire) || !view.panel_available() {
                return;
            }
            if !active(cx) {
                if !window.is_window_active() {
                    return;
                }
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                cx.default_global::<Slot>().0 = Some(Panel {
                    id: self.id,
                    name: self.name,
                    focus,
                    stop: self.stop,
                    input: self.input.clone(),
                    image: None,
                });
            }
            let Some(panel) = cx.global::<Slot>().0.as_ref().filter(|s| s.id == self.id) else { return };
            let focused = panel.focus.is_focused(window) && window.is_window_active();
            let volume = player::with(cx, |p, _| {
                p.snapshot().map_or(0.5, |s| if s.state.muted { 0.0 } else { f32::from(s.state.volume) / 100.0 })
            });
            if let Ok(mut input) = self.input.lock() {
                input.focused = focused;
                input.volume = volume;
                if !focused {
                    input.keys.clear();
                }
            }
            if let Some(image) = self.image {
                ImageStore::track(cx, &image);
                if let Some(p) = cx.global_mut::<Slot>().0.as_mut() {
                    p.image = Some(image);
                }
            }
            cx.notify();
            let _ = self.tx.send(true);
        });
    }
}

pub(crate) fn focus(active: bool, cx: &App) {
    if let Some(panel) = cx.try_global::<Slot>().and_then(|s| s.0.as_ref())
        && let Ok(mut input) = panel.input.lock()
    {
        input.focused = active;
        input.keys.clear();
    }
}

pub(crate) fn finish(id: u64, cx: &mut App) {
    if cx.try_global::<Slot>().and_then(|s| s.0.as_ref()).is_some_and(|p| p.id == id) {
        cx.global_mut::<Slot>().0 = None;
        if let Some(main) = app::main_window(cx) {
            let _ = main.update(cx, |view, w, cx| {
                view.restore_focus(w, cx);
                cx.notify();
            });
        }
    }
}

pub(crate) fn overlay(cx: &App) -> Option<impl IntoElement + use<>> {
    let panel = cx.try_global::<Slot>()?.0.as_ref()?;
    let input = panel.input.clone();
    let release = input.clone();
    let stop = panel.stop.clone();
    let close = stop.clone();
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgb(0x101014))
            .text_color(rgb(0xeeeeee))
            .flex()
            .flex_col()
            .track_focus(&panel.focus)
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                cx.stop_propagation();
                let key = event.keystroke.key.as_str();
                if key == "escape" {
                    stop.store(true, Ordering::Release);
                } else if !event.is_held
                    && key.len() <= 24
                    && let Ok(mut state) = input.lock()
                    && state.focused
                    && state.keys.len() < 32
                {
                    state.keys.insert(key.to_ascii_lowercase());
                }
            })
            .on_key_up(move |event: &KeyUpEvent, _, cx| {
                cx.stop_propagation();
                if let Ok(mut state) = release.lock() {
                    state.keys.remove(&event.keystroke.key.to_ascii_lowercase());
                }
            })
            .child(div().flex().justify_between().p(px(12.)).child(panel.name.clone()).child(
                div().cursor_pointer().child(honeyamp_i18n::tr("panel-close")).on_mouse_down(
                    MouseButton::Left,
                    move |_, _, cx| {
                        cx.stop_propagation();
                        close.store(true, Ordering::Release);
                    },
                ),
            ))
            .children(
                panel.image.clone().map(|image| img(image).w_full().flex_1().min_h_0().object_fit(ObjectFit::Contain)),
            ),
    )
}

/// Cover local controls while a service owns transport. Only confirmed state is shown.
pub(crate) fn transport(window: &mut gpui::Window, cx: &App) -> Option<impl IntoElement + use<>> {
    use crate::api::external;
    use honeyamp_core::command::Command;
    use honeyamp_ui::{
        icon::{Icon, icon},
        theme::size,
    };
    let state = external::snapshot(cx)?;
    let palette = honeyamp_ui::controls::palette(window, cx);
    let button = |glyph, command| {
        div()
            .size(px(34.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(move |s| s.bg(palette.white(0.1)))
            .child(icon(glyph, 18., palette.accent_soft))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                if let Err(message) = external::control(&command, 1, cx)
                    && let Some(main) = app::main_window(cx)
                {
                    main.update(cx, |view, _, cx| view.notify_error(message, cx)).ok();
                }
            })
    };
    let time = |ms: u64| format!("{}:{:02}", ms / 60000, ms / 1000 % 60);
    let position = state
        .duration_ms
        .map_or_else(|| time(state.position_ms), |length| format!("{} / {}", time(state.position_ms), time(length)));
    Some(
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(px(size::PLAYER_BAR + size::GAP))
            .occlude()
            .bg(palette.ground)
            .flex()
            .items_center()
            .px(px(14.))
            .gap(px(8.))
            .text_color(palette.white(0.92))
            .child(icon(Icon::Link, 16., palette.accent_soft))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(div().truncate().child(state.title.clone()))
                    .child(div().truncate().text_sm().text_color(palette.white(0.7)).child(state.artist.clone())),
            )
            .child(div().text_sm().child(position))
            .child(button(Icon::Previous, Command::Previous))
            .child(button(if state.playing { Icon::Pause } else { Icon::Play }, Command::PlayPause))
            .child(button(Icon::Next, Command::Next))
            .child(button(Icon::Close, Command::Stop)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_frame_and_audio() {
        for value in
            [json!({"width":0,"height":1}), json!({"width":1024,"height":1024}), json!({"width":-1,"height":2})]
        {
            assert!(dimensions(&value).is_err());
        }
        let size = dimensions(&json!({"width":320,"height":200})).unwrap();
        assert!(decode(size, &[0; 2]).is_err());
        assert!(decode(size, &vec![0; 128001]).is_err());
        assert!(decode(size, &vec![0; 128000 + 17644]).is_err());
        assert_eq!(decode(size, &vec![0; 128000 + 4]).unwrap().1.len(), 4);
    }
}
