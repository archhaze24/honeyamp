//! The Sound window stays open across track and output changes.

use super::{
    Sound, app,
    dialogs::Editor,
    external,
    keys::WindowKeys,
    pages::{self, Control, Glyph},
    presets::Browser,
    scroll::PageScroll,
};
use crate::preferences::{self, DIM, INK};
use gpui::{
    ActivationPolicy, App, AppContext, Bounds, Context, Div, FocusHandle, FontWeight, MouseButton, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, div, prelude::*, px, rgb, size,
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
    shell,
    theme::{Frame, radius},
    tint::mix,
};
use std::time::Duration;

pub(super) enum Show {
    Page(SoundPage),
    Browse,
    Name(PresetScope),
    Import,
    Export(PresetScope),
    Model(Model),
}

#[derive(Clone, Debug)]
pub(super) enum Modal {
    Help,
    Kind,
    Save,
    Export,
    Delete(String),
    Preview(Box<Preset>),
}

pub(super) struct SoundWindow {
    pub handle: FocusHandle,
    pub keys: WindowKeys,
    pub page: SoundPage,
    pub focus: Option<Control>,
    pub scroll: PageScroll,
    pub help: gpui::ScrollHandle,
    pub settings: SoundSettings,
    pub rate: u32,
    pub duration: Duration,
    pub selected: usize,
    pub preset: String,
    pub editor: Option<Editor>,
    pub browser: Option<Browser>,
    pub modal: Option<Modal>,
    pub index: usize,
    pub message: Option<String>,
    pub download: Option<gpui::Task<()>>,
    pub output: Option<super::OutputInfo>,
    pub sheet: Tween,
    pub dismissing: bool,
    previous: SoundPage,
    fade: Tween,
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
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(766.), px(618.)), cx))),
            titlebar: None,
            app_owns_titlebar_drag: true,
            show: cfg!(target_os = "linux"),
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            window_min_size: Some(size(px(680.), px(600.))),
            app_id: Some(app::APP_ID.into()),
            ..WindowOptions::default()
        };
        crate::platform::power::limit_frames(&mut options, cx);
        let opening = cx.open_window(options, |window, cx| cx.new(|cx| SoundWindow::new(window, cx)));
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

fn present(handle: gpui::WindowHandle<SoundWindow>, cx: &mut App) -> bool {
    let opened = handle
        .update(cx, |view, window, cx| {
            window.activate_window();
            if let Some(request) = cx.global_mut::<Sound>().pending.take() {
                view.present(request, window, cx);
            }
        })
        .is_ok();
    if opened {
        cx.activate(true);
    }
    opened
}

/// Space within the floating window's shadow and one pixel border.
fn card_size(window: &Window) -> gpui::Size<gpui::Pixels> {
    let edge = if window.is_maximized() || window.is_fullscreen() { 1. } else { 13. };
    let area = shell::content_size(window);
    size(area.width - px(2. * edge), area.height - px(2. * edge))
}

pub(super) fn sheet_size(window: &Window) -> gpui::Size<gpui::Pixels> {
    let card = card_size(window);
    size(card.width - px(28.), card.height - px(28.))
}

pub(super) fn page_width(window: &Window) -> f32 {
    f32::from(card_size(window).width).min(1030.) - 40.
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
        crate::platform::make_frameless(window, cx);
        honeyamp_ui::debug::name_window(window, cx, "sound");
        honeyamp_ui::spectrum::observe(cx);
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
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
            handle,
            keys: WindowKeys::default(),
            page: SoundPage::Equalizer,
            focus: None,
            scroll: PageScroll::default(),
            help: gpui::ScrollHandle::new(),
            settings: SoundSettings::default(),
            rate: 48000,
            duration: Duration::ZERO,
            selected: 0,
            preset: String::new(),
            editor: None,
            browser: None,
            modal: None,
            index: 0,
            message: None,
            download: None,
            output: None,
            sheet: Tween::fixed(1.),
            dismissing: false,
            previous: SoundPage::Equalizer,
            transition: Tween::fixed(1.),
            fade: Tween::window_fade(window, cx, Motion::FADE, |view| &mut view.fade),
        };
        view.sync(cx);
        view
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
        self.settings.clone_from(&s.now.settings);
        self.selected = s.now.selected;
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

    pub fn page(&mut self, page: SoundPage, cx: &mut Context<Self>) {
        if self.page != page {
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
            self.previous = self.page;
            self.page = page;
            self.focus = None;
            self.scroll.reset();
        }
        self.message = None;
        cx.notify();
    }

    fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = palette(window, cx);
        preferences::header()
            .h(px(53.))
            .pt(px(4.))
            .pl(px(20.))
            .border_color(p.white(0.))
            .pr(px(13.))
            .gap(px(4.))
            .child(
                shell::drag_area()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w(px(82.))
                    .child(preferences::title(tr("sound-title")).text_size(px(19.)).line_height(px(25.))),
            )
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
                    .on_click(|_, window, _| window.remove_window()),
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
            .child(icon(Icon::ChevronRight, 13., rgb(DIM)))
            .when(!self.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-info"), cx)))
            .on_click(cx.listener(|view, _, _, cx| view.page(SoundPage::Info, cx)));
        header
            .when_some(matches, |d, model| {
                d.child(
                    button_surface("sound-match", p.accent_wash(0.14), p.accent_wash(0.25), window, cx)
                        .px(px(9.))
                        .py(px(5.))
                        .rounded(px(radius::ROW))
                        .text_color(p.accent_soft)
                        .cursor_pointer()
                        .child("AutoEq")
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
                        .child(tr(label))
                        .when(!self.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-assign-info"), cx)))
                        .on_click(
                            cx.listener(move |v, _, _, cx| v.command(super::SoundCommand::Assign(!assigned), cx)),
                        ),
                )
            })
            .child(
                button_surface("sound-help", p.white(0.), p.white(0.09), window, cx)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(29.))
                    .rounded(px(radius::ROW))
                    .text_color(rgb(DIM))
                    .cursor_pointer()
                    .child(Glyph::Keyboard.draw(p.text_2).size(px(19.)))
                    .when(!self.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-help"), cx)))
                    .on_click(cx.listener(|view, _, window, cx| view.modal(Modal::Help, window, cx))),
            )
    }

    fn navigation(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use honeyamp_ui::controls::label_width;
        let p = palette(window, cx);
        let available = page_width(window);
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
        let actions_width = if compact { 90. } else { 100. };
        let room = available - widths.iter().sum::<f32>() - actions_width;
        let gap = (room / 2.).clamp(9., 23.);
        let mut bar = row(0.).relative().h(px(45.)).flex_none().border_b_1().border_color(p.line);
        let mut labels = row(gap).h_full().flex_none();
        let mut left = 0.;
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
                    .child(title)
                    .when(page == SoundPage::Speed && self.settings.speed != Default::default(), |d| {
                        d.child(div().absolute().right(px(-9.)).size(px(5.)).rounded_full().bg(p.accent_soft))
                    })
                    .on_click(cx.listener(move |view, _, _, cx| view.page(page, cx))),
            );
        }
        bar = bar.child(labels);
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
        let (undo, redo) = (session.can_undo(), session.can_redo());
        let mut actions = row(3.).flex_none();
        for (key, glyph, enabled, command) in
            [("sound-undo", "↶", undo, super::SoundCommand::Undo), ("sound-redo", "↷", redo, super::SoundCommand::Redo)]
        {
            if enabled {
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
                        .size(px(if compact { 25. } else { 29. }))
                        .child(glyph)
                        .when(!self.has_sheet(), |d| d.tooltip(move |_, cx| Tooltip::view(tr(key), cx)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |v, _, _, cx| v.command(command.clone(), cx))),
                );
            }
        }
        let title = tr("sound-commands");
        let title_width = label_width(&title.into(), FontWeight::NORMAL, 11.5, window, cx);
        let command = button_surface("sound-colon", p.white(0.), p.white(0.07), window, cx)
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(6.))
            .h(px(29.))
            .cursor_pointer()
            .text_size(px(11.5))
            .rounded(px(radius::ROW))
            .text_color(rgb(DIM))
            .child(Kbd::new(":"))
            .when(available - left >= actions_width + title_width + 6., |d| d.child(title))
            .when(!self.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-commands"), cx)))
            .on_click(cx.listener(|view, _, window, cx| view.commands(window, cx)));
        bar.child(line).child(div().flex_1()).child(actions.child(command))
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
        let rows = [
            ("sound-source", signal.format.clone()),
            (
                "sound-equalizer",
                if self.settings.eq_enabled {
                    format!("{} · {} {}", self.preset, self.settings.eq().bands.len(), tr("sound-bands"))
                } else {
                    tr("sound-bypassed").into()
                },
            ),
            ("sound-preamp", format!("{:+.1} dB", self.settings.eq().preamp_db)),
            (
                "sound-compressor",
                if self.settings.compressor.enabled {
                    format!("{} dB · {}∶1", self.settings.compressor.threshold_db, self.settings.compressor.ratio)
                } else {
                    tr("sound-bypassed").into()
                },
            ),
            (
                "sound-speed",
                format!("{:.2}× · {:+.2} st", self.settings.speed.tempo, self.settings.speed.pitch_semitones),
            ),
            ("sound-output", name),
            (
                "sound-rate",
                known.map_or_else(String::new, |d| {
                    format!("{} · {} {}", khz(d.sample_rate), d.channels, tr("sound-channels"))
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
                    .child(div().w(px(180.)).text_color(p.text_2).child(tr(key)))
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
        let hints = if external(cx) {
            vec![(0, "escape", tr("ui-close"))]
        } else if self.page == SoundPage::Info {
            let mut hints = vec![(0, "escape", tr("platform-back"))];
            if page_height(window) < 374. {
                hints.push((1, "j k", tr("welcome-move")));
            }
            hints.push((2, "p", tr("sound-presets")));
            hints
        } else {
            let mut hints = vec![(2, "tab", tr("welcome-move"))];
            if self.page == SoundPage::Equalizer {
                hints.push((3, "h l", tr("sound-bands")));
            }
            hints.extend([
                (1, "j k", pages::label(self.default_field())),
                (
                    0,
                    "enter",
                    tr(if matches!(self.focus, None | Some(Control::Field(_) | Control::Band(_))) {
                        "settings-edit"
                    } else {
                        "ui-select"
                    }),
                ),
                (4, "p", tr("sound-presets")),
                (5, "s", tr("sound-save")),
                (1, "escape", tr("ui-close")),
            ]);
            hints
        };
        honeyamp_ui::search_popup::shortcut_footer(&hints, p, window, cx).opacity(opacity)
    }
}

fn khz(rate: u32) -> String {
    format!("{} kHz", f64::from(rate) / 1000.)
}

impl Render for SoundWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let p = frame.palette;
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
            column(0.)
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w(px(1030.))
                .px(px(20.))
                .child(self.navigation(window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .id("sound-scroll")
                        .track_scroll(&self.scroll.handle)
                        .restrict_scroll_to_axis()
                        .overflow_y_scroll()
                        .child(div().py(px(15.)).w_full().child(page)),
                )
        };
        if !self.fade.done(frame.now) || !self.transition.done(frame.now) || (modal && !self.sheet.done(frame.now)) {
            honeyamp_ui::debug::animate(window, cx, "sound window");
        }
        let connection = focus_fade("sound-external", remote, window, cx);
        let body = body.opacity(if remote { connection } else { 1. - connection });
        let content = column(0.)
            .size_full()
            .child(self.header(window, cx))
            .child(row(0.).flex_1().min_h_0().items_stretch().justify_center().child(body))
            .when(cx.global::<Sound>().storage.error.is_some(), |d| {
                d.child(div().text_center().text_color(p.accent_soft).py(px(6.)).child(tr("sound-write-error")))
            })
            .child(self.footer(window, cx));
        let wash = |angle, alpha, stop| {
            div().absolute().inset_0().rounded(px(radius::CARD - 1.)).bg(gpui::linear_gradient(
                angle,
                gpui::linear_color_stop(p.accent_wash(alpha), 0.),
                gpui::linear_color_stop(p.accent_wash(0.), stop),
            ))
        };
        let mut root = preferences::card()
            .bg(rgb(0x19191d))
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
            .child(wash(150., 0.092, 0.44))
            .child(wash(325., 0.037, 0.33))
            .child(content);
        if modal {
            let (width, body) = self.overlay(window, cx);
            let amount = self.sheet.value(frame.now);
            let lift = if Clock::global(cx).reduce_motion() { 0. } else { (1. - amount) * 7. };
            let size = sheet_size(window);
            let sheet = div()
                .w(px(width).min(size.width))
                .max_h(size.height)
                .rounded(px(18.))
                .bg(rgb(preferences::DIALOG))
                .border_1()
                .border_color(p.white(0.11))
                .shadow_lg()
                .p(px(17.))
                .relative()
                .top(px(lift))
                .child(body)
                .when_some(self.message.clone(), |d, message| {
                    d.child(
                        div()
                            .pt(px(9.))
                            .text_size(px(12.))
                            .text_color(p.accent_soft)
                            .when(self.browser.is_some(), |d| d.truncate())
                            .child(message),
                    )
                });
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(radius::CARD - 1.))
                            .bg(p.black(0.58))
                            .opacity(amount)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|v, _, window, cx| {
                                    cx.stop_propagation();
                                    v.close_sheet(window, cx);
                                }),
                            ),
                    )
                    .child(sheet.occlude().opacity(amount))
                    .when(self.dismissing, |d| d.child(div().absolute().inset_0().occlude())),
            );
        }
        let stage = div()
            .size_full()
            .when(!window.is_maximized() && !window.is_fullscreen(), |d| d.p(px(12.)))
            .when_some(shell::popup_backing(window, cx), |d, color| d.bg(color))
            .child(root);
        shell::decorate(window, stage)
    }
}
