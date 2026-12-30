//! An interactive job owns one focus scope and at most one unacknowledged frame.
use crate::{app, player};
use gpui::{App, FocusHandle, Global, KeyDownEvent, KeyUpEvent, ObjectFit, RenderImage, div, img, prelude::*, px};
use honeyamp_core::audio::PanelAudio;
use honeyamp_plugins::native::ActionStop;
use honeyamp_ui::{
    images::{ImageStore, render_image},
    motion::{Clock, Motion, Tween},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

pub(crate) struct AudioMode(pub bool);
impl Global for AudioMode {}

#[derive(Default)]
struct Input {
    keys: BTreeMap<String, VecDeque<bool>>,
    focused: bool,
    volume: f32,
}

impl Input {
    // Preserve taps that begin and end between two ticks. Keep the final physical
    // state, but drop the oldest pair of edges if a slow job falls behind.
    fn key(&mut self, key: &str, down: bool) {
        if !self.focused || key.len() > 24 {
            return;
        }
        let name = key.to_ascii_lowercase();
        if let Some(edges) = self.keys.get_mut(&name) {
            if edges.back().copied().unwrap_or(true) != down {
                if edges.len() == 4 {
                    edges.drain(..2);
                }
                edges.push_back(down);
            }
        } else if down && self.keys.len() < 32 {
            self.keys.insert(name, VecDeque::from([true]));
        }
    }

    fn snapshot(&mut self) -> Value {
        let mut keys = Vec::new();
        self.keys.retain(|name, edges| {
            let down = edges.pop_front().unwrap_or(true);
            if down {
                keys.push(name.clone());
            }
            down || !edges.is_empty()
        });
        json!({"focused":self.focused,"keys":keys})
    }
}

struct Panel {
    id: u64,
    size: (u32, u32),
    name: String,
    focus: FocusHandle,
    stop: Arc<ActionStop>,
    input: Arc<Mutex<Input>>,
    image: Option<Arc<RenderImage>>,
    shown: Tween,
}

impl Panel {
    fn open(&self) -> bool {
        self.shown.target() == 1.
    }
}

#[derive(Default)]
struct Slot(Option<Panel>);
impl Global for Slot {}

pub(crate) fn active(cx: &App) -> bool {
    cx.try_global::<Slot>().is_some_and(|s| s.0.as_ref().is_some_and(Panel::open))
}

pub(crate) struct Worker {
    id: u64,
    name: String,
    stop: Arc<ActionStop>,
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
    pub fn new(id: u64, stop: Arc<ActionStop>, name: &str, cx: &App) -> Self {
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
            let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
            context["panel"] = input.snapshot();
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
        if !allowed || self.stop.cancelled() {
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
            size,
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
    size: (u32, u32),
    name: String,
    input: Arc<Mutex<Input>>,
    stop: Arc<ActionStop>,
    image: Option<Arc<RenderImage>>,
    tx: mpsc::SyncSender<bool>,
}
impl Update {
    pub fn apply(self, cx: &mut App) {
        let Some(main) = app::main_window(cx) else { return };
        let _ = main.update(cx, |view, window, cx| {
            if self.stop.cancelled() || !view.panel_available() {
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
                    size: self.size,
                    name: self.name,
                    focus,
                    stop: self.stop,
                    input: self.input.clone(),
                    image: None,
                    shown: Clock::global(cx).tween(0., 1., Motion::POPUP_SHOW),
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
    if let Some(panel) = cx.try_global::<Slot>().and_then(|s| s.0.as_ref()).filter(|p| p.open())
        && let Ok(mut input) = panel.input.lock()
    {
        input.focused = active;
        input.keys.clear();
    }
}

pub(crate) fn finish(id: u64, cx: &mut App) {
    if !active(cx) {
        return;
    }
    let closing = cx.update_global::<Slot, _>(|slot, cx| {
        let Some(panel) = slot.0.as_mut().filter(|p| p.id == id) else { return false };
        // Release input before fading out. A new job can replace this frame immediately.
        let clock = Clock::global(cx);
        let now = clock.now();
        panel.shown = clock.tween_at(now, panel.shown.value(now), 0., Motion::POPUP_HIDE);
        true
    });
    if closing && let Some(main) = app::main_window(cx) {
        let _ = main.update(cx, |view, w, cx| {
            view.restore_focus(w, cx);
            cx.notify();
        });
    }
}

const HEADER: f32 = 44.;
const INSET: f32 = 10.;
const BORDER: f32 = 1.;

struct Layout {
    width: f32,
    frame_width: f32,
    frame_height: f32,
}

fn layout(width: f32, height: f32, (w, h): (u32, u32)) -> Layout {
    let margin = honeyamp_ui::theme::size::TITLE_BAR.max(height * 0.1);
    let max_height = (height - margin * 2. - HEADER - INSET - BORDER * 2.).clamp(1., 640.);
    let max_width = (width * 0.84 - 2. * (INSET + BORDER)).clamp(1., 960.);
    let scale = (max_width / w as f32).min(max_height / h as f32);
    let frame_width = w as f32 * scale;
    let frame_height = h as f32 * scale;
    // The title may need more room than a portrait frame. Never stretch the
    // image to fill that extra space: GPUI would also grow its intrinsic height.
    let width = (frame_width + 2. * (INSET + BORDER)).max(320.).min(width * 0.9);
    Layout { width, frame_width, frame_height }
}

fn capture_input(panel: &Panel) -> gpui::Div {
    let input = panel.input.clone();
    let release = input.clone();
    let stop = panel.stop.clone();
    div()
        .occlude()
        .track_focus(&panel.focus)
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if crate::keyseq::native_close_key(&event.keystroke) {
                return;
            }
            cx.stop_propagation();
            let key = event.keystroke.key.as_str();
            if key == "escape" {
                stop.cancel();
            } else if !event.is_held
                && let Ok(mut state) = input.lock()
            {
                state.key(key, true);
            }
        })
        .on_key_up(move |event: &KeyUpEvent, _, cx| {
            cx.stop_propagation();
            if let Ok(mut state) = release.lock() {
                state.key(&event.keystroke.key, false);
            }
        })
}

pub(crate) fn overlay(window: &mut gpui::Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let panel = cx.try_global::<Slot>()?.0.as_ref()?;
    let clock = Clock::global(cx);
    let now = clock.now();
    let open = panel.open();
    if !open && panel.shown.done(now) {
        cx.global_mut::<Slot>().0 = None;
        return None;
    }
    if !panel.shown.done(now) {
        honeyamp_ui::debug::animate(window, cx, "plugin panel");
    }
    let shown = panel.shown.value(now);
    let rise = if clock.reduce_motion() { 0. } else { (1. - shown) * 8. };
    let palette = honeyamp_ui::controls::palette(window, cx);
    let viewport = window.viewport_size();
    let Layout { width, frame_width, frame_height } = layout(viewport.width.into(), viewport.height.into(), panel.size);
    let image = panel.image.clone();
    let name = panel.name.clone();
    let surface = if open { capture_input(panel) } else { div() };
    let close = if open {
        let stop = panel.stop.clone();
        honeyamp_ui::controls::button_surface(
            ("plugin-panel-close", panel.id),
            palette.white(0.),
            palette.white(0.1),
            window,
            cx,
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            stop.cancel();
        })
    } else {
        div().id("plugin-panel-closing")
    };
    Some(
        surface
            .absolute()
            .inset_0()
            .opacity(shown)
            .bg(palette.black(0.48))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .relative()
                    .top(px(rise))
                    .flex()
                    .flex_col()
                    .items_center()
                    .flex_none()
                    .w(px(width))
                    .pb(px(INSET))
                    .rounded(px(14.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(palette.line)
                    .shadow_lg()
                    .bg(honeyamp_ui::tint::over(palette.overlay, palette.ground))
                    .text_color(palette.white(0.95))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(HEADER))
                            .w_full()
                            .px(px(12.))
                            .gap(px(10.))
                            .child(div().flex_1().min_w_0().truncate().child(name))
                            .child(
                                close
                                    .flex_none()
                                    .rounded(px(7.))
                                    .px(px(8.))
                                    .py(px(5.))
                                    .text_sm()
                                    .text_color(palette.white(0.8))
                                    .child(honeyamp_i18n::tr("panel-close")),
                            ),
                    )
                    .child(div().flex_none().w(px(frame_width)).h(px(frame_height)).children(image.map(|image| {
                        img(image).flex_none().w(px(frame_width)).h(px(frame_height)).object_fit(ObjectFit::Contain)
                    }))),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_fits_below_the_title_bar_and_preserves_frame_shape() {
        for (width, height) in
            [(280., 260.), (320., 260.), (400., 320.), (640., 400.), (1000., 615.), (1280., 800.), (2560., 1440.)]
        {
            for size in [(320, 200), (240, 480), (1024, 256), (1, 1024), (1024, 1)] {
                let Layout { width: dialog, frame_width: w, frame_height: h } = layout(width, height, size);
                assert!(dialog <= width * 0.9 && w <= 960.);
                assert!(w + 2. * (BORDER + INSET) <= dialog + 0.001);
                assert!(h + HEADER + INSET + BORDER * 2. <= height - 2. * honeyamp_ui::theme::size::TITLE_BAR);
                assert!((w / h - size.0 as f32 / size.1 as f32).abs() < 0.001);
            }
        }
    }

    #[test]
    fn short_taps_survive_between_frames_and_held_keys_release_immediately() {
        let mut input = Input { focused: true, ..Default::default() };
        input.key("tab", true);
        input.key("tab", false);
        input.key("tab", true);
        input.key("tab", false);
        for expected in [json!(["tab"]), json!([]), json!(["tab"]), json!([])] {
            assert_eq!(input.snapshot()["keys"], expected);
        }
        input.key("w", true);
        assert_eq!(input.snapshot()["keys"], json!(["w"]));
        input.key("w", false);
        assert_eq!(input.snapshot()["keys"], json!([]));
    }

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
