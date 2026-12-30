//! Controls shared by the pointer, keyboard focus and the exact value editor.

mod equalizer;
mod glyph;
mod speed;

use gpui::{Context, Div, ElementId, FontWeight, MouseButton, Stateful, Window, div, prelude::*, px};
use honeyamp_core::{
    audio::dsp::{FilterKind, MAX_BANDS},
    command::sound::{Parameter, SoundCommand, SoundPage},
    sound::{EqMode, SoundSettings},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::{Tooltip, button_surface, focus_fade, palette},
    theme::{radius, tabular, text},
    tint::{Palette, mix},
};

use super::{SoundWindow, plot};
pub(super) use glyph::Glyph;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Field(Parameter),
    Command(SoundCommand),
    Band(usize),
    Presets,
    Save,
    Kind,
    Count,
    ResetDynamics,
    Nightcore,
}

use Control::{Command, Field};

const DYNAMICS: [Parameter; 5] =
    [Parameter::Threshold, Parameter::Ratio, Parameter::Attack, Parameter::Release, Parameter::Makeup];

pub(super) fn label(parameter: Parameter) -> &'static str {
    match parameter {
        Parameter::Preamp => tr("sound-preamp"),
        Parameter::Gain => tr("sound-gain"),
        Parameter::Frequency => tr("sound-frequency"),
        Parameter::Q => "Q",
        Parameter::Threshold => tr("sound-threshold"),
        Parameter::Ratio => tr("sound-ratio"),
        Parameter::Attack => tr("sound-attack"),
        Parameter::Release => tr("sound-release"),
        Parameter::Makeup => tr("sound-makeup"),
        Parameter::Tempo | Parameter::Rate => tr("sound-tempo"),
        Parameter::Pitch => tr("sound-pitch"),
    }
}

pub(super) fn kind(filter: FilterKind) -> &'static str {
    match filter {
        FilterKind::Peak => tr("sound-peak"),
        FilterKind::LowShelf => tr("sound-low-shelf"),
        FilterKind::HighShelf => tr("sound-high-shelf"),
        FilterKind::LowCut => tr("sound-low-cut"),
        FilterKind::HighCut => tr("sound-high-cut"),
        FilterKind::Notch => tr("sound-notch"),
    }
}

pub(super) fn unit(parameter: Parameter) -> &'static str {
    match parameter {
        Parameter::Preamp | Parameter::Gain | Parameter::Threshold | Parameter::Makeup => "dB",
        Parameter::Frequency => "Hz",
        Parameter::Q => "",
        Parameter::Ratio => ": 1",
        Parameter::Attack | Parameter::Release => "ms",
        Parameter::Tempo | Parameter::Rate => "×",
        Parameter::Pitch => "st",
    }
}

fn value(parameter: Parameter, number: f32) -> String {
    match parameter {
        Parameter::Pitch if number > 0. => format!("+{number:.2}"),
        Parameter::Pitch | Parameter::Tempo | Parameter::Rate | Parameter::Q => format!("{number:.2}"),
        Parameter::Gain | Parameter::Makeup | Parameter::Preamp if number > 0. => format!("+{number:.1}"),
        Parameter::Gain | Parameter::Makeup | Parameter::Preamp => format!("{number:.1}"),
        _ if number.fract() == 0. => number.to_string(),
        _ => format!("{number:.1}"),
    }
}

fn preamp_toggle(settings: &SoundSettings) -> Control {
    let eq = settings.eq();
    if eq.auto_preamp {
        Command(Parameter::Preamp.set(eq.preamp_db).expect("validated preamp"))
    } else {
        Command(SoundCommand::AutoPreamp)
    }
}

fn tempo(settings: &SoundSettings) -> Parameter {
    if settings.linked { Parameter::Rate } else { Parameter::Tempo }
}

pub(super) fn controls(view: &SoundWindow) -> Vec<Control> {
    order(&view.settings, view.selected, view.page)
}

fn order(settings: &SoundSettings, selected: usize, page: SoundPage) -> Vec<Control> {
    use SoundCommand::*;
    match page {
        SoundPage::Equalizer => {
            let bands = &settings.eq().bands;
            let index = selected.min(bands.len() - 1);
            let band = bands[index];
            // The whole bank is one Tab stop. Left and Right move within it.
            let mut list = vec![Control::Presets, Control::Save, Command(Graphic(None)), Command(Parametric)];
            if settings.mode == EqMode::Graphic {
                list.extend([
                    Control::Count,
                    Field(Parameter::Gain),
                    Command(Band(!band.enabled)),
                    Control::Band(index),
                ]);
            } else {
                list.push(Control::Band(index));
                if bands.len() < MAX_BANDS {
                    list.push(Command(Add(None)));
                }
                list.push(Command(Band(!band.enabled)));
                if bands.len() > 1 {
                    list.push(Command(Remove));
                }
                list.extend([Control::Kind, Field(Parameter::Frequency)]);
                if band.kind.uses_gain() {
                    list.push(Field(Parameter::Gain));
                }
                list.push(Field(Parameter::Q));
            }
            list.extend([
                Field(Parameter::Preamp),
                preamp_toggle(settings),
                Command(Flatten),
                Command(Eq(!settings.eq_enabled)),
            ]);
            list
        }
        SoundPage::Dynamics => {
            let mut list = vec![Control::ResetDynamics, Command(Compressor(!settings.compressor.enabled))];
            list.extend(DYNAMICS.map(Field));
            list
        }
        SoundPage::Speed => vec![
            Command(Link(false)),
            Command(Link(true)),
            Control::Nightcore,
            Command(ResetSpeed),
            Field(tempo(settings)),
            Field(Parameter::Pitch),
            Command(Remember(!settings.remember_speed)),
        ],
        SoundPage::Info => Vec::new(),
    }
}

pub(super) fn page(view: &SoundWindow, current: SoundPage, window: &mut Window, cx: &mut Context<SoundWindow>) -> Div {
    let mut page = Page {
        view,
        current: view.page == current,
        selected: view.selected.min(view.settings.eq().bands.len() - 1),
        enabled: order(&view.settings, view.selected, current),
        palette: palette(window, cx),
        window,
        cx,
    };
    match current {
        SoundPage::Equalizer => page.equalizer(),
        SoundPage::Dynamics => page.dynamics(),
        SoundPage::Speed => page.speed(),
        SoundPage::Info => div(),
    }
}

struct Page<'a, 'cx> {
    view: &'a SoundWindow,
    current: bool,
    selected: usize,
    enabled: Vec<Control>,
    palette: Palette,
    window: &'a mut Window,
    cx: &'a mut Context<'cx, SoundWindow>,
}

fn column(gap: f32) -> Div {
    div().flex().flex_col().min_w_0().gap(px(gap))
}

fn row(gap: f32) -> Div {
    div().flex().items_center().min_w_0().gap(px(gap))
}

impl Page<'_, '_> {
    fn narrow(&self) -> bool {
        super::view::page_width(self.window) < 540.
    }

    fn body(&self, gap: f32) -> Div {
        column(gap)
            .w_full()
            .flex_none()
            .text_color(self.palette.text)
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .font_features(tabular())
    }

    fn note(&self, label: &'static str) -> Div {
        div().min_w_0().text_size(px(11.5)).text_color(self.palette.text_2).child(label)
    }

    fn filter_color(&self) -> gpui::Rgba {
        if self.view.settings.mode == EqMode::Parametric {
            plot::band_color(self.selected, self.palette)
        } else {
            self.palette.accent_soft
        }
    }

    fn segment(&self) -> Div {
        row(0.).p(px(2.)).rounded(px(9.)).border_1().border_color(self.palette.white(0.05)).bg(self.palette.black(0.36))
    }

    fn button(&mut self, id: impl Into<ElementId>, control: Control, active: bool) -> Stateful<Div> {
        let id = id.into();
        let p = self.palette;
        let enabled = matches!(control, Control::Band(_)) || self.enabled.contains(&control);
        let focused = self.view.focus.as_ref() == Some(&control);
        let selected = focus_fade(id.clone(), active, self.window, self.cx);
        let (rest, hover, edge, ink) = match &control {
            Control::Band(index) => {
                let color = plot::band_color(*index, p);
                (
                    mix(p.white(0.022), color.opacity(0.12), selected),
                    mix(p.white(0.09), color.opacity(0.22), selected),
                    mix(p.white(0.052), color.opacity(0.56), selected),
                    mix(p.text.opacity(0.78), color, selected),
                )
            }
            Command(SoundCommand::Graphic(_) | SoundCommand::Parametric | SoundCommand::Link(_)) => (
                p.white(0.15 * selected),
                p.white(0.07 + 0.13 * selected),
                p.white(0.045 * selected),
                mix(p.text_2, p.text, selected),
            ),
            Control::Save
            | Control::ResetDynamics
            | Command(
                SoundCommand::Band(_)
                | SoundCommand::Flatten
                | SoundCommand::Add(_)
                | SoundCommand::Remove
                | SoundCommand::ResetSpeed,
            )
            | Field(Parameter::Preamp) => (p.white(0.), p.white(0.065), p.white(0.), p.text_2),
            Control::Presets | Control::Kind | Control::Count | Field(_) => {
                (p.white(0.043), p.white(0.075), p.white(0.06), p.text)
            }
            _ => (
                mix(p.white(0.03), p.accent_wash(0.105), selected),
                mix(p.white(0.09), p.accent_wash(0.19), selected),
                p.white(0.),
                mix(p.text_2, p.accent_soft, selected),
            ),
        };
        let button = if enabled {
            button_surface(id, rest, hover, self.window, self.cx)
        } else {
            div().id(id).bg(rest).opacity(0.38)
        };
        let button = button
            .flex()
            .items_center()
            .justify_center()
            .h(px(31.))
            .gap(px(6.))
            .rounded(px(radius::ROW))
            .border_1()
            .border_color(if focused { p.white(0.7) } else { edge })
            .text_color(ink)
            .whitespace_nowrap()
            .when(focused && self.current, |d| d.child(self.view.scroll.marker(matches!(control, Control::Band(_)))));
        if !enabled {
            return button;
        }
        if matches!(control, Field(_)) {
            button.cursor_text().on_mouse_down(
                MouseButton::Left,
                self.cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    view.activate(control.clone(), window, cx);
                }),
            )
        } else {
            button
                .cursor_pointer()
                .on_click(self.cx.listener(move |view, _, window, cx| view.activate(control.clone(), window, cx)))
        }
    }

    fn icon_button(
        &mut self,
        id: &'static str,
        control: Control,
        glyph: Glyph,
        hint: &'static str,
        active: bool,
    ) -> Stateful<Div> {
        let p = self.palette;
        self.button(id, control, active)
            .w(px(31.))
            .flex_none()
            .when(!self.view.has_sheet(), |d| d.tooltip(move |_, cx| Tooltip::view(hint, cx)))
            .child(glyph.draw(if active { self.filter_color() } else { p.text_2 }))
    }

    fn toggle(&mut self, id: &'static str, control: Control, label: &'static str, on: bool) -> Stateful<Div> {
        let p = self.palette;
        let focused = self.view.focus.as_ref() == Some(&control);
        let amount = focus_fade(id, on, self.window, self.cx);
        button_surface(id, p.white(0.), p.white(0.06), self.window, self.cx)
            .flex()
            .items_center()
            .gap(px(9.))
            .flex_none()
            .h(px(32.))
            .px(px(6.))
            .rounded(px(radius::ROW))
            .border_1()
            .border_color(p.white(if focused { 0.72 } else { 0. }))
            .cursor_pointer()
            .when(focused && self.current, |d| d.child(self.view.scroll.marker(false)))
            .child(label)
            .child(crate::preferences::toggle(div().id("sound-switch"), p, amount))
            .on_click(self.cx.listener(move |view, _, window, cx| view.activate(control.clone(), window, cx)))
    }

    fn power(&mut self, control: Control, enabled: bool, eq: bool) -> Stateful<Div> {
        let p = self.palette;
        let state = tr(if enabled { "settings-option-on" } else { "settings-option-off" });
        self.button("sound-power", control, enabled)
            .px(px(11.))
            .flex_none()
            .font_weight(FontWeight::SEMIBOLD)
            .child(Glyph::Power.draw(if enabled { p.accent_soft } else { p.text_2 }))
            .child(if eq { format!("EQ {state}") } else { state.to_owned() })
    }

    fn number(&self, parameter: Parameter) -> Div {
        let number = parameter.value(&self.view.settings, self.selected);
        row(5.)
            .text_size(px(15.))
            .line_height(px(19.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(parameter == Parameter::Gain, |n| n.text_color(self.filter_color()))
            .when(matches!(parameter, Parameter::Tempo | Parameter::Pitch | Parameter::Rate), |n| {
                n.text_color(self.palette.accent_soft)
            })
            .child(value(parameter, number))
            .when(!unit(parameter).is_empty(), |n| n.child(self.note(unit(parameter)).font_weight(FontWeight::NORMAL)))
    }

    fn field(&mut self, parameter: Parameter) -> Stateful<Div> {
        self.button(parameter.key(), Field(parameter), false)
            .flex_col()
            .items_start()
            .flex_1()
            .min_w_0()
            .h(px(62.))
            .px(px(11.))
            .gap(px(5.))
            .child(self.note(label(parameter)).w_full().truncate())
            .child(self.number(parameter).w_full().when(parameter != Parameter::Ratio, |d| d.justify_between()))
    }

    fn dynamics(&mut self) -> Div {
        let enabled = self.view.settings.compressor.enabled;
        let p = self.palette;
        let reset =
            self.icon_button("reset-compressor", Control::ResetDynamics, Glyph::Reset, tr("platform-reset"), false);
        let toolbar = row(8.)
            .h(px(34.))
            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_size(px(17.)).child(tr("sound-compressor")))
            .child(reset)
            .child(self.power(Command(SoundCommand::Compressor(!enabled)), enabled, false));
        let graph = plot::dynamics(&self.view.settings, self.window, self.cx);
        let wrap = super::view::page_width(self.window) < 590.;
        let mut fields = |parameters: &[Parameter]| row(8.).children(parameters.iter().map(|&p| self.field(p)));
        let fields = if wrap {
            column(8.).child(fields(&DYNAMICS[..2])).child(fields(&DYNAMICS[2..]))
        } else {
            fields(&DYNAMICS)
        };
        let limiter = row(10.)
            .child(Glyph::Shield.draw(p.accent))
            .child(
                column(3.)
                    .flex_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("sound-limiter")))
                    .child(self.note(tr("sound-limiter-info"))),
            )
            .child(div().text_color(p.accent_soft).child(tr("settings-option-auto")));
        self.body(17.).child(toolbar).child(graph).child(fields).child(limiter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_visits_the_selected_band_once_and_skips_unavailable_edits() {
        let mut settings = SoundSettings::default();
        settings.resize_graphic(MAX_BANDS).unwrap();
        let graphic = order(&settings, 31, SoundPage::Equalizer);
        assert!(graphic.contains(&Control::Count));
        assert!(graphic.contains(&Control::Band(31)));
        assert_eq!(graphic.iter().filter(|c| matches!(c, Control::Band(_))).count(), 1);
        assert!(!graphic.contains(&Field(Parameter::Frequency)));

        settings.mode = EqMode::Parametric;
        settings.parametric.bands.truncate(1);
        settings.parametric.bands[0].kind = FilterKind::Notch;
        let last = order(&settings, 0, SoundPage::Equalizer);
        assert!(last.contains(&Control::Kind));
        assert!(last.contains(&Field(Parameter::Frequency)));
        assert!(!last.contains(&Field(Parameter::Gain)));
        assert!(!last.contains(&Command(SoundCommand::Remove)));
        settings.parametric.bands.resize(MAX_BANDS, Default::default());
        let full = order(&settings, MAX_BANDS - 1, SoundPage::Equalizer);
        assert!(full.contains(&Field(Parameter::Gain)));
        assert!(!full.contains(&Command(SoundCommand::Add(None))));
    }

    #[test]
    fn switching_to_manual_preamp_keeps_the_estimated_gain() {
        let mut settings = SoundSettings::default();
        settings.graphic.bands[3].gain_db = 4.;
        settings.update_preamp(48_000).unwrap();
        let before = settings.graphic.preamp_db;
        let Command(manual) = preamp_toggle(&settings) else { panic!("missing preamp toggle") };
        manual.edit(&mut settings, &mut 0).unwrap();
        assert_eq!(settings.graphic.preamp_db, before);
        assert!(!settings.graphic.auto_preamp);
        assert_eq!(preamp_toggle(&settings), Command(SoundCommand::AutoPreamp));
    }

    #[test]
    fn linked_speed_focus_edits_rate_instead_of_unlinking_the_controls() {
        for linked in [false, true] {
            let settings = SoundSettings { linked, ..Default::default() };
            let speed = order(&settings, 0, SoundPage::Speed);
            assert_eq!(speed.contains(&Field(Parameter::Rate)), linked);
            assert_eq!(speed.contains(&Field(Parameter::Tempo)), !linked);
            assert!(speed.contains(&Field(Parameter::Pitch)));
            assert!(speed.contains(&Command(SoundCommand::Remember(true))));
        }
    }
}
