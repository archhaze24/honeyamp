//! The Sound window stays open across track and output changes.

use super::{
    Sound, app,
    dialogs::{Edit, Editor},
    external,
    keys::WindowKeys,
    pages::{self, Control, Glyph},
    presets::Browser,
    scroll::PageScroll,
};
use crate::platform::media;
use crate::preferences::{self, DIM, INK};
use gpui::{
    ActivationPolicy, App, AppContext, Context, Div, FocusHandle, FontWeight, Render, Window,
    WindowBackgroundAppearance, WindowDecorations, WindowOptions, div, prelude::*, px, rgb, size,
};
use honeyamp_core::{
    command::sound::SoundPage,
    sound::{Preset, PresetScope, SoundSettings, autoeq::Model},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::{Kbd, Tooltip, button_surface, focus_fade, palette},
    icon::{Icon, icon},
    motion::{Clock, Motion, Tween},
    search_popup::FooterMeter,
    shell,
    theme::{Frame, Theme, radius},
    tint::mix,
};
use std::{sync::Arc, time::Duration};

pub(super) enum Show {
    Page(SoundPage),
    Browse,
    Name(PresetScope),
    Import,
    Export(PresetScope),
    Model(Model),
    AutoEq,
}

#[derive(Clone, Debug)]
pub(super) enum Modal {
    Kind,
    Save,
    Export,
    Delete(String),
    Preview(Box<Preset>),
}

/// Keep the graph and controls cached when only the footer meter moves.
pub(super) struct SoundRoot(pub(super) gpui::Entity<SoundWindow>);

impl Render for SoundRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Frame::begin(window, cx);
        let card = if window.scale_factor().fract() == 0.0 {
            shell::title_view(self.0.clone().into())
        } else {
            // A second layout root snaps fractional viewport edges twice.
            self.0.clone().into_any_element()
        };
        div()
            .size_full()
            .child(crate::profile::phase_marks())
            .child(crate::volume_buttons::listen(window, cx))
            .child(card)
            .child(self.0.read(cx).meter.overlay())
            .child(crate::profile::painted())
    }
}

pub(super) struct SoundWindow {
    meter: FooterMeter,
    pub(super) wash: super::wash::Wash,
    pub handle: FocusHandle,
    pub keys: WindowKeys,
    pub page: SoundPage,
    pub focus: Option<Control>,
    pub adjusting: bool,
    pub digits: String,
    pub comparing: bool,
    pub scroll: PageScroll,
    pub settings: SoundSettings,
    pub rate: u32,
    pub duration: Duration,
    pub waveform: Option<Arc<[f32]>>,
    pub selected: usize,
    pub preset: String,
    pub editor: Option<Editor>,
    pub browser: Option<Browser>,
    pub modal: Option<Modal>,
    pub index: usize,
    pub choice_cursor: honeyamp_ui::controls::Outline<usize>,
    info_return: Option<(Option<Control>, gpui::Point<gpui::Pixels>)>,
    pub message: Option<String>,
    pub download: Option<gpui::Task<()>>,
    pub output: Option<super::OutputInfo>,
    pub sheet: Tween,
    pub backdrop: Tween,
    pub dismissing: bool,
    previous: SoundPage,
    fade: Tween,
    pub(super) closing: Option<gpui::Task<()>>,
    transition: Tween,
}

pub(super) fn show(request: Show, cx: &mut App) {
    // Defer so a command from this window can address the same window.
    cx.defer(move |cx| {
        let sound = cx.global_mut::<Sound>();
        sound.pending = Some(request);
        if sound.opening {
            return;
        }
        if let Some(window) = sound.window
            && present(window, cx)
        {
            return;
        }
        cx.global_mut::<Sound>().opening = true;
        cx.set_activation_policy(ActivationPolicy::Regular);
        let mut options = WindowOptions {
            titlebar: None,
            app_owns_titlebar_drag: true,
            show: cfg!(target_os = "linux"),
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            is_resizable: true,
            app_id: Some(app::APP_ID.into()),
            ..WindowOptions::default()
        };
        super::placement::place(&mut options, cx);
        crate::platform::power::limit_frames(&mut options, cx);
        let opening = cx.open_window(options, |window, cx| {
            shell::enable_auxiliary_paint(window);
            cx.new(|cx| SoundRoot(cx.new(|cx| SoundWindow::new(window, cx))))
        });
        cx.spawn(async move |cx| {
            let opened = opening.await;
            cx.update(|cx| {
                let sound = cx.global_mut::<Sound>();
                sound.opening = false;
                match opened {
                    Ok(handle) => {
                        sound.window = Some(handle);
                        if !present(handle, cx) {
                            cx.global_mut::<Sound>().window = None;
                        }
                    }
                    Err(error) => {
                        sound.pending = None;
                        app::notify_main_window(error.to_string(), cx);
                    }
                }
            });
        })
        .detach();
    });
}

fn present(handle: gpui::WindowHandle<SoundRoot>, cx: &mut App) -> bool {
    let opened = handle
        .update(cx, |root, window, cx| {
            root.0.update(cx, |view, cx| {
                if view.closing.take().is_some() {
                    let clock = Clock::global(cx);
                    let now = clock.now();
                    view.fade = clock.tween_at(now, view.fade.value(now), 1., Motion::FADE);
                }
                window.activate_window();
                if let Some(request) = cx.global_mut::<Sound>().pending.take() {
                    view.present(request, window, cx);
                }
            })
        })
        .is_ok();
    if opened {
        cx.activate(true);
    }
    opened
}

/// Space within the floating window's shadow and one pixel border.
pub(super) fn card_size(window: &Window) -> gpui::Size<gpui::Pixels> {
    let edge = if window.is_maximized() || window.is_fullscreen() { 1. } else { 13. };
    let area = shell::content_size(window);
    size(area.width - px(2. * edge), area.height - px(2. * edge))
}

pub(super) fn sheet_size(window: &Window) -> gpui::Size<gpui::Pixels> {
    let card = card_size(window);
    size(card.width - px(28.), card.height - px(28.))
}

pub(super) fn page_width(window: &Window) -> f32 {
    f32::from(card_size(window).width) - 40.
}

pub(super) fn page_height(window: &Window) -> f32 {
    // Header, navigation, shortcut footer and page padding.
    f32::from(card_size(window).height) - 53. - 45. - 40. - 30.
}

pub(super) fn row(gap: f32) -> Div {
    div().flex().items_center().gap(px(gap))
}

pub(super) fn column(gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap))
}

fn tabs() -> [(SoundPage, &'static str); 3] {
    [
        (SoundPage::Equalizer, tr("sound-equalizer")),
        (SoundPage::Dynamics, tr("sound-dynamics")),
        (SoundPage::Speed, tr("sound-speed")),
    ]
}

impl SoundWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title(tr("sound-title"));
        let view = cx.entity().downgrade();
        window
            .on_window_should_close(cx, move |window, cx| view.update(cx, |view, cx| view.close(window, cx)).is_err());
        crate::platform::make_frameless(window, cx);
        honeyamp_ui::debug::name_window(window, cx, "sound");
        honeyamp_ui::spectrum::observe(cx);
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        cx.observe_global::<media::Media>(|view, cx| {
            if view.page == SoundPage::Speed {
                let next = media::visible_waveform(cx);
                if view.waveform.as_ref().map(Arc::as_ptr) != next.as_ref().map(Arc::as_ptr) {
                    view.waveform = next;
                    cx.notify();
                }
            }
        })
        .detach();
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        // The same handlers read the live control on press and release.
        // Adjusting a value should not force a draw just to route key-up.
        window.set_stable_key_target(|window, cx| {
            let root = window.root::<SoundRoot>()??;
            let view = &root.read(cx).0;
            let sound = view.read(cx);
            (sound.adjusting
                && sound.handle.is_focused(window)
                && !sound.has_sheet()
                && !sound.dismissing
                && sound.closing.is_none())
            .then(|| view.entity_id())
        });
        cx.observe_global::<app::AppState>(|view, _| view.keys = WindowKeys::default()).detach();
        cx.observe_window_activation(window, |view, _, _| view.keys = WindowKeys::default()).detach();
        cx.observe_global_in::<Sound>(window, |view, window, cx| {
            let stale = view.edit_interrupted(cx.global::<Sound>());
            view.sync(cx);
            if external(cx) {
                view.dismiss(window, cx);
            } else if stale {
                view.close_sheet(window, cx);
            } else {
                cx.notify();
            }
        })
        .detach();
        let mut view = Self {
            meter: FooterMeter::default(),
            wash: super::wash::Wash::default(),
            handle,
            keys: WindowKeys::default(),
            page: SoundPage::Equalizer,
            focus: None,
            adjusting: false,
            digits: String::new(),
            comparing: false,
            scroll: PageScroll::default(),
            settings: SoundSettings::default(),
            rate: 48000,
            duration: Duration::ZERO,
            waveform: None,
            selected: 0,
            preset: String::new(),
            editor: None,
            browser: None,
            modal: None,
            index: 0,
            choice_cursor: Default::default(),
            info_return: None,
            message: None,
            download: None,
            output: None,
            sheet: Tween::fixed(1.),
            backdrop: Tween::fixed(0.),
            dismissing: false,
            previous: SoundPage::Equalizer,
            transition: Tween::fixed(1.),
            closing: None,
            fade: Tween::window_fade(window, cx, Motion::FADE, |view| &mut view.fade),
        };
        view.sync(cx);
        view.focus = Some(view.keyboard_target());
        view
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        self.download = None;
        if !window.is_maximized() && !window.is_fullscreen() {
            // The compositor adds its resize margins again when reopening.
            let scale = honeyamp_ui::ui_scale();
            let content = shell::content_size(window).map(|size| size * scale);
            cx.global_mut::<Sound>().window_size = Some(content);
        }
        if cx.global_mut::<Sound>().session.clear_temporary() {
            super::send(cx);
            self.sync(cx);
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        let motion = Motion { seconds: 0.16, ..Motion::FADE };
        self.fade = clock.tween_at(now, self.fade.value(now), 0., motion);
        let delay = Duration::from_secs_f32(motion.seconds * clock.time_scale());
        self.closing = Some(cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(delay).await;
            cx.update(|window, _| window.remove_window()).ok();
        }));
        cx.notify();
    }

    pub fn confirming_delete(&self) -> bool {
        matches!(self.modal, Some(Modal::Delete(_))) && self.browser.is_some()
    }

    pub fn has_sheet(&self) -> bool {
        self.modal.is_some() || self.browser.is_some() || self.editor.is_some()
    }

    pub fn sync(&mut self, cx: &App) {
        let sound = cx.global::<Sound>();
        if sound.signal.device != self.output {
            self.output.clone_from(&sound.signal.device);
            self.download = None;
            self.message = None;
        }
        let previous = self.focus.as_ref().and_then(|f| pages::controls(self).iter().position(|c| c == f));
        let s = &sound.session;
        self.adjusting = s.previewing();
        self.comparing = s.comparing;
        if !self.adjusting {
            self.digits.clear();
        }
        self.settings.clone_from(&s.audible().settings);
        self.selected = s.audible().selected;
        self.rate = s.rate;
        self.duration = sound.signal.duration;
        self.preset = super::current(cx);
        if let Some(focus) = &self.focus {
            let controls = pages::controls(self);
            if matches!(focus, Control::Band(_)) {
                self.focus = Some(Control::Band(self.selected));
            } else if !controls.contains(focus) {
                self.focus = previous.and_then(|i| controls.get(i).cloned());
            }
        }
    }

    pub(super) fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.page(if self.page == SoundPage::Info { self.previous } else { SoundPage::Info }, cx);
    }

    pub fn page(&mut self, page: SoundPage, cx: &mut Context<Self>) {
        if self.page != page {
            self.download = None;
            self.finish_adjustment(false, cx);
            cx.global_mut::<Sound>().session.end_drag();
            let clock = Clock::global(cx);
            let now = clock.now();
            let start = if clock.reduce_motion() {
                1.
            } else if page == self.previous {
                1. - self.transition.value(now)
            } else {
                0.
            };
            self.transition = clock.tween_at(now, start, 1., Motion { seconds: 0.21, ..Motion::REFLOW });
            let returning = self.page == SoundPage::Info && self.previous == page;
            let saved = self.info_return.take();
            if page == SoundPage::Info {
                self.info_return = Some((self.focus.take(), self.scroll.handle.offset()));
            }
            self.previous = self.page;
            self.page = page;
            if page == SoundPage::Speed {
                self.waveform = media::visible_waveform(cx);
            }
            self.focus = None;
            self.scroll.reset();
            if returning && let Some((focus, offset)) = saved {
                self.focus = focus;
                self.sync(cx);
                self.scroll.handle.set_offset(offset);
            }
        }
        self.message = None;
        cx.notify();
    }

    fn header(&self, compare: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = palette(window, cx);
        let compact = page_width(window) < 565.;
        let title = preferences::title(tr("sound-title")).text_size(px(19.)).line_height(px(25.));
        let status = div()
            .min_w_0()
            .flex_1()
            .whitespace_normal()
            .line_clamp(2)
            .text_size(px(12.))
            .line_height(px(15.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.accent_soft)
            .child(tr("sound-dry"));
        // In a narrow window the comparison status takes the title's place.
        // Leave the device and its shortcuts in reach even with long translations.
        let width = 82. + compare * if compact { 56. } else { 158. };
        let heading = shell::drag_area().flex().items_center().flex_1().min_w(px(width)).overflow_hidden();
        let heading = if compact {
            if compare < 0.5 {
                heading.child(title.opacity(1. - 2. * compare))
            } else {
                heading.child(status.opacity(2. * compare - 1.))
            }
        } else {
            heading.gap(px(12.)).child(title.flex_none()).when(compare > 0., |d| d.child(status.opacity(compare)))
        };
        preferences::header()
            .h(px(53.))
            .pt(px(4.))
            .pl(px(20.))
            .border_color(p.white(0.))
            .pr(px(13.))
            .gap(px(4.))
            .child(heading)
            .when(!external(cx), |header| self.output_controls(header, window, cx))
            .child(
                button_surface("sound-close", p.white(0.), p.white(0.09), window, cx)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(29.))
                    .rounded(px(radius::ROW))
                    .cursor_pointer()
                    .child(icon(Icon::Close, 16., rgb(DIM)))
                    .when(!self.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("ui-close"), cx)))
                    .on_click(cx.listener(|view, _, window, cx| view.close(window, cx))),
            )
    }

    fn output_controls(&self, header: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = palette(window, cx);
        let sound = cx.global::<Sound>();
        let output = match &sound.signal.device {
            Some(device) if device.device_id.is_none() && device.name == "null" => tr("sound-info").to_owned(),
            _ => sound.signal.name().to_owned(),
        };
        let rate = sound.signal.device.as_ref().map(|d| khz(d.sample_rate));
        let matches = sound.catalogue.matched.clone();
        let assigned = sound.session.assigned();
        let can_assign = sound.session.output.is_some();
        let label = if assigned { "sound-unassign" } else { "sound-assign" };
        let device = button_surface("sound-device", p.white(0.), p.white(0.09), window, cx)
            .flex()
            .min_w_0()
            .max_w(px(280.))
            .items_center()
            .gap(px(7.))
            .h(px(29.))
            .px(px(8.))
            .rounded(px(radius::ROW))
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(rgb(DIM))
            .when(matches.is_some(), |d| d.child(Glyph::Headphones.draw(p.text_2)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text.opacity(0.86))
                    .child(output),
            )
            .when_some(rate, |d, rate| {
                d.child(div().flex_none().rounded_full().size(px(3.)).bg(p.text_3)).child(div().flex_none().child(rate))
            })
            .child(Kbd::new("i"))
            .child(icon(Icon::ChevronRight, 13., rgb(DIM)))
            .when(!self.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-info"), cx)))
            .on_click(cx.listener(|view, _, _, cx| view.toggle_info(cx)));
        header
            .when_some(matches, |d, model| {
                d.child(
                    button_surface("sound-match", p.accent_wash(0.14), p.accent_wash(0.25), window, cx)
                        .px(px(9.))
                        .py(px(5.))
                        .rounded(px(radius::ROW))
                        .text_color(p.accent_soft)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child("AutoEq")
                        .when_some(
                            crate::main_window::mouse::shortcut_hint(
                                cx,
                                honeyamp_core::keymap::Context::Global,
                                &honeyamp_core::command::Command::PREVIEW_AUTOEQ,
                            ),
                            |d, keys| d.child(Kbd::new(keys)),
                        )
                        .on_click(
                            cx.listener(move |view, _, window, cx| {
                                view.present(Show::Model(model.clone()), window, cx)
                            }),
                        ),
                )
            })
            .child(device)
            .when(can_assign, |d| {
                d.child(
                    button_surface("sound-assignment", p.white(0.06), p.white(0.13), window, cx)
                        .min_w_0()
                        .truncate()
                        .px(px(9.))
                        .py(px(5.))
                        .rounded(px(radius::ROW))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(div().truncate().child(tr(label)))
                        .child(Kbd::new("d"))
                        .when(!self.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-assign-info"), cx)))
                        .on_click(
                            cx.listener(move |v, _, _, cx| v.command(super::SoundCommand::Assign(!assigned), cx)),
                        ),
                )
            })
    }

    fn navigation(&self, on: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use honeyamp_ui::controls::label_width;
        let p = palette(window, cx);
        // Match the bracket hints in Settings. Leave space after the last tab for the speed dot.
        let bracket = 21.;
        let padding = if page_width(window) < 510. { 6. } else { 12. };
        let inset = bracket + padding;
        let available = page_width(window) - 2. * inset - 5.;
        // Keep the tabs still when undo and redo first become available.
        let measure = |font, window: &mut Window| {
            tabs().map(|(_, title)| label_width(&title.into(), FontWeight::SEMIBOLD, font, window, cx) + 1.)
        };
        let mut font = 13.;
        let mut widths = measure(font, window);
        let compact = widths.iter().sum::<f32>() + 132. > available;
        if compact {
            font = 12.;
            widths = measure(font, window);
        }
        let actions_width = if compact { 56. } else { 64. };
        let remaining = available - actions_width;
        // Reserve Compare even when both history buttons appear at maximum UI scale.
        let minimum = 40.;
        let gap = ((remaining - widths.iter().sum::<f32>() - minimum) / 2.).clamp(9., 23.);
        let space = (remaining - widths.iter().sum::<f32>() - gap * 2.).max(minimum);
        widths[2] = widths[2].min((remaining - space - gap * 2. - widths[0] - widths[1]).max(1.));
        let mut bar = row(0.).relative().h(px(45.)).flex_none().border_b_1().border_color(p.line);
        let mut labels = row(gap).h_full().flex_none();
        let mut left = inset;
        let mut selected = [0.; 2];
        for (i, (page, title)) in tabs().into_iter().enumerate() {
            let width = widths[i];
            let current = self.page == page;
            let active = focus_fade(("sound-active", i), current, window, cx);
            if current {
                selected = [left, width];
            }
            left += width + gap;
            labels = labels.child(
                button_surface(("sound-tab", i), p.white(0.), p.white(0.), window, cx)
                    .relative()
                    .h_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(px(width))
                    .cursor_pointer()
                    .text_color(mix(rgb(0xaaa7b0), p.accent_soft, active))
                    .hover(|style| style.text_color(p.text))
                    .text_size(px(font))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().min_w_0().line_height(px(15.)).line_clamp(2).child(title))
                    .when(page == SoundPage::Speed && self.settings.speed != Default::default(), |d| {
                        d.child(div().absolute().right(px(-9.)).size(px(5.)).rounded_full().bg(p.accent_soft))
                    })
                    .on_click(cx.listener(move |view, _, _, cx| view.page(page, cx))),
            );
        }
        bar = bar
            .child(preferences::key_hint("[").flex_none().mr(px(padding)))
            .child(labels)
            .child(preferences::key_hint("]").flex_none().ml(px(padding + 5.)));
        let [x, width] = super::plot::follow("sound-indicator", selected, window, cx);
        let line = div()
            .absolute()
            .bottom(px(-1.))
            .left(px(x))
            .w(px(width))
            .h(px(2.))
            .rounded_full()
            .bg(p.accent_soft)
            .shadow(honeyamp_ui::theme::glow(p.accent_wash(0.20), 8., 0.));
        let session = &cx.global::<Sound>().session;
        let (undo, redo) = (self.adjusting || session.can_undo(), !self.adjusting && session.can_redo());
        let compare = tr("sound-compare");
        let compare_width = label_width(&compare.into(), FontWeight::NORMAL, 12., window, cx);
        let show_label = space > compare_width + 92.;
        let show_switch = space > 78.;
        let show_keys = space > compare_width + 228.;
        let tooltip = if self.comparing { "sound-restore" } else { "sound-listen-dry" };
        let mut actions = row(3.).flex_none().child(
            button_surface("sound-compare", p.accent_wash(0.13 * on), p.accent_wash(0.13), window, cx)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(6.))
                .rounded(px(radius::ROW))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(mix(p.text_2, p.accent_soft, on))
                .when(show_label, |d| d.child(compare))
                .child(Kbd::new("B"))
                .when(show_switch, |d| d.child(preferences::toggle(div().id("sound-compare-state"), p, on)))
                .when(!self.has_sheet(), |d| d.tooltip(move |_, cx| Tooltip::view(tr(tooltip), cx)))
                .on_click(cx.listener(|view, _, _, cx| view.compare(cx))),
        );
        for (key, glyph, enabled, command) in
            [("sound-undo", "↶", undo, super::SoundCommand::Undo), ("sound-redo", "↷", redo, super::SoundCommand::Redo)]
        {
            if enabled {
                let caps = match (cfg!(target_os = "macos"), command == super::SoundCommand::Redo) {
                    (true, false) => &["⌘", "Z"][..],
                    (true, true) => &["⌘", "⇧", "Z"][..],
                    (false, false) => &["ctrl", "Z"][..],
                    (false, true) => &["ctrl", "Y"][..],
                };
                actions = actions.child(
                    button_surface(key, p.white(0.), p.white(0.075), window, cx)
                        .rounded(px(radius::ROW))
                        .text_color(p.text_2)
                        .text_size(px(18.))
                        .line_height(px(22.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .h(px(29.))
                        .child(glyph)
                        .when(show_keys, |d| d.gap(px(4.)).px(px(6.)).children(caps.iter().copied().map(Kbd::new)))
                        .when(!show_keys, |d| d.w(px(if compact { 25. } else { 29. })))
                        .when(!self.has_sheet(), |d| {
                            d.tooltip(move |_, cx| Tooltip::view(format!("{}  {}", tr(key), caps.join(" ")), cx))
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |v, _, _, cx| v.command(command.clone(), cx))),
                );
            }
        }
        bar.child(line).child(div().flex_1()).child(actions)
    }

    fn panel(&self, page: SoundPage, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if page == SoundPage::Info { self.info(window, cx) } else { pages::page(self, page, window, cx) }
    }

    fn panels(&self, frame: &Frame, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = self.transition.value(frame.now);
        let direction = if self.page as u8 > self.previous as u8 { 1. } else { -1. };
        let shift = direction * 13.;
        let mut panel = div().relative().w_full();
        if t < 1. && self.previous != self.page {
            panel = panel.child(
                div()
                    .absolute()
                    .left(px(-shift * t))
                    .w_full()
                    .opacity(1. - t)
                    .id("sound-previous-page")
                    .child(self.panel(self.previous, window, cx)),
            );
        }
        panel.child(
            div()
                .w_full()
                .relative()
                .left(px(shift * (1. - t)))
                .opacity(t)
                .block_mouse_except_scroll()
                .child(self.panel(self.page, window, cx)),
        )
    }

    fn info(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = palette(window, cx);
        let signal = &cx.global::<Sound>().signal;
        let name = signal.name().to_owned();
        let known = signal.device.as_ref();
        let eq_active = self.settings.eq_enabled && !self.comparing;
        let rows = [
            ("sound-source", signal.format.clone().unwrap_or_else(|| tr("ui-nothing-playing").into())),
            (
                "sound-equalizer",
                if eq_active {
                    format!("{} · {}", self.preset, pages::band_count(self.settings.eq().bands.len()))
                } else {
                    tr("sound-bypassed").into()
                },
            ),
            (
                "sound-preamp",
                if eq_active {
                    format!("{:+.1} dB", self.settings.eq().preamp_db)
                } else {
                    tr("sound-bypassed").into()
                },
            ),
            (
                "sound-compressor",
                if self.settings.compressor.enabled && !self.comparing {
                    format!("{} dB · {}∶1", self.settings.compressor.threshold_db, self.settings.compressor.ratio)
                } else {
                    tr("sound-bypassed").into()
                },
            ),
            (
                "sound-speed",
                format!("{:.2}× · {:+.2} st", self.settings.speed.tempo, self.settings.speed.pitch_semitones),
            ),
            ("sound-mono", tr(if self.settings.mono { "settings-option-on" } else { "settings-option-off" }).into()),
            ("sound-limiter", tr("settings-option-auto").into()),
            ("sound-output", name),
            (
                "sound-rate",
                known.map_or_else(String::new, |d| {
                    format!(
                        "{} · {}",
                        khz(d.sample_rate),
                        honeyamp_i18n::format("sound-channel-count", &[("count", d.channels.into())])
                    )
                }),
            ),
            ("sound-buffer", known.map_or_else(String::new, |_| format!("{} ms", signal.delay.as_millis()))),
        ];
        let mut panel = column(5.)
            .w_full()
            .child(div().font_weight(FontWeight::SEMIBOLD).mb(px(8.)).text_size(px(17.)).child(tr("sound-info")));
        for (key, value) in rows {
            panel = panel.child(
                row(14.)
                    .h(px(36.))
                    .border_b_1()
                    .border_color(p.line)
                    .child(
                        div()
                            .id(key)
                            .w(px(180.))
                            .text_color(p.text_2)
                            .child(tr(key))
                            .when(key == "sound-limiter" && !self.has_sheet(), |d| {
                                d.tooltip(|_, cx| Tooltip::view(tr("sound-limiter-info"), cx))
                            }),
                    )
                    .child(div().min_w_0().truncate().child(if value.is_empty() { "…".to_string() } else { value })),
            );
        }
        panel
    }

    fn footer(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = palette(window, cx);
        let message = self.message.as_ref().filter(|_| !self.has_sheet());
        // Keep the new row legible even on the first frame of a reversal.
        let active = message.is_some();
        let shown = focus_fade("sound-message", active, window, cx);
        let opacity = 1. - 0.45 * (f32::from(active) - shown).abs();
        if self.adjusting
            && let Some(Control::Field(parameter)) = self.focus
        {
            let note = message.cloned().unwrap_or_else(|| Edit::Exact(parameter).hint());
            let room = page_width(window);
            let keys = row(5.)
                .flex_none()
                .children(["h", "j", "k", "l"].map(Kbd::new))
                .when(room >= 600., |d| d.child(tr("sound-adjust")))
                .child(
                    row(5.).ml(px(8.)).child(Kbd::icon(Icon::Enter)).when(room >= 520., |d| d.child(tr("sound-apply"))),
                )
                .child(row(5.).ml(px(8.)).child(Kbd::new("esc")).when(room >= 440., |d| d.child(tr("ui-cancel"))));
            return honeyamp_ui::search_popup::message_footer(note, keys, p).opacity(opacity);
        }
        if let Some(message) = message {
            let action = if self.download.is_some() { tr("ui-cancel") } else { tr("card-dismiss") };
            let dismiss = button_surface("sound-dismiss", p.white(0.), p.white(0.08), window, cx)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .rounded(px(radius::ROW))
                .px(px(6.))
                .cursor_pointer()
                .text_color(p.text_2)
                .child(Kbd::new("esc"))
                .child(action)
                .on_click(cx.listener(|view, _, window, cx| view.dismiss(window, cx)));
            return honeyamp_ui::search_popup::message_footer(message.clone(), dismiss, p).opacity(opacity);
        }
        let mut alternate = None;
        let hints = if external(cx) {
            vec![(0, "escape", tr("ui-close"))]
        } else if self.page == SoundPage::Info {
            let mut hints = vec![(0, "escape", tr("platform-back"))];
            if page_height(window) < 374. {
                hints.push((1, "j k", tr("welcome-move")));
            }
            hints
        } else if self.adjusting {
            let mut hints = Vec::new();
            if matches!(self.focus, Some(Control::Band(_)))
                && self.settings.mode == honeyamp_core::sound::EqMode::Parametric
            {
                let compact = page_width(window) < 520.;
                hints.push((0, "h l", if compact { "Hz" } else { tr("sound-frequency") }));
                if self.settings.eq().bands[self.selected].kind.uses_gain() {
                    hints.push((0, "j k", if compact { "dB" } else { tr("sound-gain") }));
                }
                hints.push((0, "J K", "Q"));
            } else {
                hints.push((0, "j k", tr("sound-adjust")));
            }
            hints.extend([(1, "enter", tr("sound-apply")), (0, "escape", tr("ui-cancel"))]);
            hints
        } else {
            let compact = page_width(window) < 500.;
            let editing = matches!(self.keyboard_target(), Control::Field(_) | Control::Band(_));
            let (action, other) = if editing { ("settings-edit", "ui-select") } else { ("ui-select", "settings-edit") };
            alternate = Some(("enter", tr(other)));
            vec![
                (0, "h j k l", if compact { "" } else { tr("welcome-move") }),
                (0, "enter", tr(action)),
                (2, "escape", tr("ui-close")),
            ]
        };
        // Draw inline while the sheet shades the card or the footer fades.
        let now = Clock::global(cx).now();
        let overlay = !self.has_sheet() && self.fade.value(now) == 1. && opacity == 1.;
        honeyamp_ui::search_popup::shortcut_footer(&hints, alternate, &self.meter, overlay, p, window, cx)
            .opacity(opacity)
    }
}

fn khz(rate: u32) -> String {
    format!("{} kHz", f64::from(rate) / 1000.)
}

impl Render for SoundWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.meter.clear();
        let frame = Frame::begin(window, cx);
        let p = frame.palette;
        let [compare] = super::plot::follow("sound-comparing", [f32::from(self.comparing)], window, cx);
        let device = crate::api::external::provider(cx);
        let remote = device.is_some();
        if self.dismissing && self.sheet.done(frame.now) {
            self.finish_dismiss();
        }
        let modal = self.has_sheet();
        let body = if let Some((_, name)) = device {
            column(9.)
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w(px(390.))
                        .truncate()
                        .text_size(px(18.))
                        .line_height(px(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent_soft)
                        .child(name.to_owned()),
                )
                .child(div().max_w(px(365.)).text_center().text_color(p.text_2).child(tr("sound-external")))
        } else {
            let page = self.panels(&frame, window, cx);
            let fader = matches!(self.focus, Some(Control::Band(_)))
                && self.settings.mode == honeyamp_core::sound::EqMode::Graphic;
            let (radius, width, color) = if fader {
                (7., 1.5, p.accent)
            } else {
                (radius::ROW, 1., if self.adjusting { p.accent_soft } else { p.white(0.7) })
            };
            column(0.)
                .flex_1()
                .min_h_0()
                .w_full()
                .child(div().px(px(20.)).child(self.navigation(compare, window, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .id("sound-scroll")
                        .track_scroll(&self.scroll.handle)
                        .restrict_scroll_to_axis()
                        .overflow_y_scroll()
                        // Leave the slide and each panel's shadow inside the scroll viewport.
                        .child(div().py(px(15.)).px(px(20.)).w_full().child(page))
                        .when(!self.scroll.pointer, |d| {
                            d.child(self.scroll.cursor.overlay(self.focus.clone(), radius, width, color))
                        }),
                )
        };
        if !self.fade.done(frame.now)
            || !self.transition.done(frame.now)
            || (modal && (!self.sheet.done(frame.now) || !self.backdrop.done(frame.now)))
        {
            honeyamp_ui::debug::animate(window, cx, "sound window");
        }
        let connection = focus_fade("sound-external", remote, window, cx);
        let body = body.opacity(if remote { connection } else { 1. - connection });
        let content = column(0.)
            .size_full()
            .child(self.header(compare, window, cx))
            .child(row(0.).flex_1().min_h_0().items_stretch().justify_center().child(body))
            .when(cx.global::<Sound>().storage.error.is_some(), |d| {
                d.child(div().text_center().text_color(p.accent_soft).py(px(6.)).child(tr("sound-write-error")))
            })
            .child(self.footer(window, cx));
        let settled = self.fade.value(frame.now) == 1. && !Theme::global(cx).is_animating(frame.now);
        let overlay = modal.then(|| self.overlay(&frame, window, cx));
        let mut root = preferences::card()
            .bg(rgb(super::wash::BASE))
            .border_color(p.white(0.13))
            .shadow(honeyamp_ui::theme::drop_shadow(3., 8., 0., 0.62))
            .id("sound-root")
            .track_focus(&self.handle)
            .size_full()
            .opacity(self.fade.value(frame.now))
            .text_color(rgb(INK))
            .font_family(frame.font)
            .text_size(px(13.))
            .line_height(px(19.))
            .child(Self::cancel_shortcut_on_click(cx))
            .capture_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(|view, event: &gpui::KeyUpEvent, _, _| {
                view.keys.press.release(&event.keystroke.key);
            }))
            .child(self.wash.element(p.accent, settled, window, cx))
            .child(content)
            .children(overlay);
        if self.closing.is_some() {
            root = root.child(div().absolute().inset_0().occlude());
        }
        let stage = div()
            .size_full()
            .when(!window.is_maximized() && !window.is_fullscreen(), |d| d.p(px(12.)))
            .when_some(shell::popup_backing(window, cx), |d, color| d.bg(color))
            .child(root);
        shell::decorate(window, stage)
    }
}
