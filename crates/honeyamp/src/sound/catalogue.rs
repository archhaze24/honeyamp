//! Fetch one public index. Device names are used only for the local match.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{AnyElement, App, FontWeight, Rgba, Task, Window, div, prelude::*, px};
use honeyamp_core::{
    audio::output::OutputInfo,
    net, paths,
    sound::autoeq::{Model, catalogue},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::{Kbd, button_surface, palette},
    icon::{Icon, icon},
    motion::{Clock, Motion, Time, Tween},
    theme, tint,
};

use super::{Sound, view};
use crate::{
    app,
    main_window::setup::{Online, plugin_network},
};

const LIFETIME: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Catalogue {
    pub models: Arc<[Model]>,
    pub matched: Option<Model>,
    pub loading: bool,
    pub error: Option<String>,
    matched_output: Option<OutputInfo>,
    matching: Option<Task<()>>,
    offer: Option<Arc<Offer>>,
    timeout: Option<Task<()>>,
    seen: HashSet<String>,
}

struct Offer {
    output: OutputInfo,
    model: Model,
}

// Sample rate and channel changes can reopen the same endpoint.
fn same_output(device: &OutputInfo, other: Option<&OutputInfo>) -> bool {
    other.is_some_and(|new| device.device_id == new.device_id && device.name == new.name)
}

impl Catalogue {
    pub fn dismiss(&mut self) {
        self.offer = None;
        self.timeout = None;
    }
}

fn hardware(cx: &App) -> Option<&OutputInfo> {
    let device = cx.try_global::<Sound>()?.signal.device.as_ref()?;
    if device.name.trim().is_empty() {
        return None;
    }
    // A generic system route, the test sink and the WAV writer report no model.
    if device.device_id.is_none()
        && (matches!(device.name.as_str(), "null" | "Default Audio Device") || device.name.ends_with(".wav"))
    {
        return None;
    }
    Some(device)
}

fn eligible(cx: &App) -> Option<&OutputInfo> {
    hardware(cx).filter(|_| !cx.global::<Sound>().session.assigned() && !super::external(cx))
}

pub(super) fn current_match(cx: &App) -> Option<Model> {
    let index = &cx.global::<Sound>().catalogue;
    if same_output(index.matched_output.as_ref()?, hardware(cx)) { index.matched.clone() } else { None }
}

pub(super) fn output_changed(cx: &mut App) {
    let device = hardware(cx).cloned();
    let index = &mut cx.global_mut::<Sound>().catalogue;
    if index.matched_output.as_ref().is_some_and(|matched| same_output(matched, device.as_ref())) {
        return;
    }
    index.matching = None;
    index.matched = None;
    index.matched_output = None;
    index.dismiss();
    let Some(device) = device else { return };
    if index.models.is_empty() {
        load(true, cx);
        return;
    }
    let models = index.models.clone();
    let task = cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let model = recognize(&models, &device.name)?;
                Some((Offer { output: device, model: model.clone() }, already_offered(&model.name)))
            })
            .await;
        if let Some((offer, seen)) = result {
            cx.update(|cx| {
                if !same_output(&offer.output, hardware(cx)) {
                    return;
                }
                let suggest = !seen && eligible(cx).is_some();
                let index = &mut cx.global_mut::<Sound>().catalogue;
                index.matched_output = Some(offer.output.clone());
                index.matched = Some(offer.model.clone());
                if suggest && !index.seen.contains(&offer.model.name) {
                    index.offer = Some(Arc::new(offer));
                }
            });
        }
    });
    cx.global_mut::<Sound>().catalogue.matching = Some(task);
}

// Keep the first measurement in AutoEq order, but don't guess the manufacturer
// if the device reports a model number shared by two different headphones.
fn recognize<'a>(models: &'a [Model], name: &str) -> Option<&'a Model> {
    let mut matches = models.iter().filter(|model| model.recognizes(name));
    let first = matches.next()?;
    matches.all(|model| model.name == first.name).then_some(first)
}

pub(super) fn fetch(cx: &mut App) {
    load(false, cx);
}

fn load(automatic: bool, cx: &mut App) {
    let index = &mut cx.global_mut::<Sound>().catalogue;
    if index.loading || !index.models.is_empty() {
        return;
    }
    let Some(dir) = paths::cache_dir().map(|dir| dir.join("autoeq")) else {
        if !automatic {
            index.error = Some(tr("platform-home-unknown").into());
        }
        return;
    };
    index.loading = true;
    index.error = None;
    let online = plugin_network(cx);
    // A user search can fetch the index under Data Saver. Background work loses
    // permission as soon as the policy changes, even during a redirect.
    let permitted = Arc::new(AtomicBool::new(true));
    let policy = automatic.then(|| {
        let check = {
            let permitted = permitted.clone();
            move |cx: &mut App| {
                if app::state(cx).config.network.data_saver || eligible(cx).is_none() {
                    permitted.store(false, Ordering::Release);
                }
            }
        };
        check(cx);
        (cx.observe_global::<app::AppState>(check.clone()), cx.observe_global::<Sound>(check))
    });
    cx.spawn(async move |cx| {
        let read = |gate: Online| {
            let permitted = permitted.clone();
            let dir = dir.clone();
            cx.background_executor().spawn(async move {
                let allowed = || gate.allowed() && permitted.load(Ordering::Acquire);
                catalogue(&dir, net::default_client().as_ref(), &allowed).map(Arc::<[Model]>::from)
            })
        };
        let allowed = || online.allowed() && permitted.load(Ordering::Acquire);
        let started_online = allowed();
        let mut result = read(online.clone()).await;
        // Consent can expire after the worker finishes but before its reply
        // reaches the window. Only a local result can still be used.
        if started_online && !allowed() {
            result = read(Online::default()).await;
        }
        drop(policy);
        cx.update(|cx| {
            let index = &mut cx.global_mut::<Sound>().catalogue;
            index.loading = false;
            match result {
                Ok(models) => {
                    index.models = models;
                    // The index is shared. Match the output connected now, even
                    // when another device started the download.
                    output_changed(cx);
                }
                Err(error) if !automatic => {
                    index.error = Some(if online.allowed() { error } else { tr("sound-offline").into() });
                }
                Err(_) => {}
            }
        });
    })
    .detach();
}

// Remember only the public catalogue label, never a device ID or Bluetooth name.
fn already_offered(name: &str) -> bool {
    let Some(dir) = paths::cache_dir() else { return false };
    let mut labels = String::new();
    std::fs::File::open(dir.join("autoeq/offered.txt"))
        .and_then(|file| file.take(64 * 1024).read_to_string(&mut labels))
        .is_ok()
        && labels.lines().any(|label| label == name)
}

fn start_timer(offer: &Offer, cx: &mut App) {
    let name = offer.model.name.clone();
    cx.global_mut::<Sound>().catalogue.seen.insert(name.clone());
    cx.background_executor()
        .spawn(async move {
            if let Some(dir) = paths::cache_dir() {
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("autoeq/offered.txt"))
                    .and_then(|mut file| writeln!(file, "{name}"));
            }
        })
        .detach();
    let timer = cx.spawn(async move |cx| {
        cx.background_executor().timer(LIFETIME).await;
        cx.update(|cx| cx.global_mut::<Sound>().catalogue.dismiss());
    });
    cx.global_mut::<Sound>().catalogue.timeout = Some(timer);
}

pub(crate) fn dismiss_suggestion(cx: &mut App) -> bool {
    let Some(sound) = cx.try_global::<Sound>() else { return false };
    let Some(offer) = &sound.catalogue.offer else { return false };
    if sound.catalogue.timeout.is_none() || !same_output(&offer.output, eligible(cx)) {
        return false;
    }
    cx.global_mut::<Sound>().catalogue.dismiss();
    true
}

fn progress(fade: &mut Tween, active: bool, clock: &Clock, now: Time) -> (f32, f32) {
    let target = f32::from(active);
    if fade.target() != target {
        let motion = if active { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
        *fade = clock.tween_at(now, fade.value(now), target, motion);
    }
    let shown = fade.value(now);
    let lift = if clock.reduce_motion() { 0. } else { (1. - shown) * 8. };
    (shown, lift)
}

pub(crate) fn suggestion(
    bottom: f32,
    context: honeyamp_core::keymap::Context,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let index = &cx.try_global::<Sound>()?.catalogue;
    let offer = index.offer.clone().filter(|offer| same_output(&offer.output, eligible(cx)));
    // Modals may delay the first paint. Start the countdown only here.
    if let Some(offer) = &offer
        && index.timeout.is_none()
    {
        start_timer(offer, cx);
    }
    let state = window.use_keyed_state("autoeq-offer", cx, |_, _| (None, Tween::fixed(0.)));
    let active = offer.is_some();
    let (offer, shown, lift) = state.update(cx, |(visible, fade), cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        if active {
            *visible = offer;
        }
        let (shown, lift) = progress(fade, active, clock, now);
        if !fade.done(now) {
            honeyamp_ui::debug::animate(window, cx, "AutoEq suggestion");
        } else if !active {
            *visible = None;
        }
        (visible.clone(), shown, lift)
    });
    let offer = offer?;
    let hint = crate::main_window::mouse::shortcut_hint(cx, context, &honeyamp_core::command::Command::PREVIEW_AUTOEQ);
    let p = palette(window, cx);
    let fill = Rgba { a: 0.97, ..p.overlay };
    let card = button_surface("autoeq-preview", fill, tint::mix(fill, p.accent, 0.12), window, cx)
        .min_w_0()
        .max_w(px(520.))
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(15.))
        .py(px(8.))
        .rounded(px(18.))
        .border_1()
        .border_color(p.accent_wash(0.32))
        .shadow(theme::drop_shadow(14., 30., -10., 0.7))
        .text_size(px(theme::text::SMALL.size))
        .line_height(px(theme::text::SMALL.line))
        .child(icon(Icon::Sound, 21., p.accent))
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().truncate().text_color(p.text_2).child(format!("AutoEq · {}", tr("sound-model"))))
                .child(
                    div()
                        .truncate()
                        .text_color(p.text)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(offer.model.name.clone()),
                ),
        )
        .child(div().flex_none().text_color(p.accent_soft).child(tr("sound-preview")))
        .when_some(hint, |d, keys| d.child(Kbd::new(keys)))
        .child(icon(Icon::ChevronRight, 15., p.accent_soft))
        .when(active && shown > 0., |card| {
            card.occlude().on_click(move |_, _, cx| {
                cx.stop_propagation();
                if cx.global::<Sound>().catalogue.offer.as_ref().is_some_and(|current| Arc::ptr_eq(current, &offer))
                    && dismiss_suggestion(cx)
                {
                    view::show(view::Show::Model(offer.model.clone()), cx);
                }
            })
        });
    Some(
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(bottom - lift))
            .px(px(12.))
            .flex()
            .justify_center()
            .opacity(shown)
            .child(card)
            .into_any_element(),
    )
}

pub(crate) fn has_suggestion(cx: &App) -> bool {
    cx.try_global::<Sound>().is_some_and(|sound| sound.catalogue.offer.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> Vec<Model> {
        let dir = tempfile::tempdir().unwrap();
        let rows = "- [Example HX-400](./A/ear/HX-400) by First\n\
                    - [Example HX-400](./B/ear/HX-400) by Second\n\
                    - [Another HX-400](./C/ear/HX-400) by Third";
        std::fs::write(dir.path().join("INDEX.md"), rows).unwrap();
        catalogue(dir.path(), net::default_client().as_ref(), &|| false).unwrap()
    }

    #[test]
    fn a_shared_model_number_needs_a_manufacturer_but_duplicate_sources_are_fine() {
        let models = models();
        assert_eq!(recognize(&models[..2], "Headset HX400"), Some(&models[0]));
        assert_eq!(recognize(&models, "Headset HX400"), None);
        assert_eq!(recognize(&models, "Another HX-400 Stereo"), Some(&models[2]));
    }

    #[test]
    fn a_late_match_requires_the_same_endpoint_even_if_the_names_agree() {
        let mut output = OutputInfo {
            name: "Example HX-400".into(),
            device_id: Some("left".into()),
            sample_rate: 44100,
            channels: 2,
        };
        let previous = output.clone();
        output.sample_rate = 48000;
        assert!(same_output(&previous, Some(&output)));
        output.device_id = Some("right".into());
        assert!(!same_output(&previous, Some(&output)));
        assert!(!same_output(&previous, None));
    }

    #[test]
    fn dismissing_the_suggestion_keeps_the_match_for_the_sound_window() {
        let output = OutputInfo { name: "Example HX-400".into(), device_id: None, sample_rate: 48000, channels: 2 };
        let model = models().remove(0);
        let mut index = Catalogue {
            matched: Some(model.clone()),
            matched_output: Some(output.clone()),
            offer: Some(Arc::new(Offer { output: output.clone(), model: model.clone() })),
            ..Default::default()
        };
        index.dismiss();
        assert!(index.offer.is_none());
        assert_eq!(index.matched, Some(model));
        assert_eq!(index.matched_output, Some(output));
    }

    #[test]
    fn escape_reverses_the_entrance_and_reduced_motion_only_fades() {
        let mut clock = Clock::new();
        let mut fade = Tween::fixed(0.);
        let start = Time(0.);
        assert_eq!(progress(&mut fade, true, &clock, start), (0., 8.));
        let now = start.after(Motion::POPUP_SHOW.seconds / 2.);
        let halfway = progress(&mut fade, true, &clock, now);
        assert!(halfway.0 > 0. && halfway.0 < 1.);
        assert_eq!(progress(&mut fade, false, &clock, now), halfway);
        clock.set_reduce_motion(true);
        assert_eq!(progress(&mut fade, false, &clock, now), (halfway.0, 0.));
        assert_eq!(progress(&mut fade, false, &clock, now.after(1.)), (0., 0.));
    }
}
