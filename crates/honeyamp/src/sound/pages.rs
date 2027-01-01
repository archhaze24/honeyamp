//! Controls shared by the pointer, keyboard focus and the exact value editor.

mod equalizer;
mod glyph;
mod speed;

use gpui::{Context, Div, ElementId, FontWeight, MouseButton, Stateful, Window, div, prelude::*, px};
use honeyamp_core::{
    audio::dsp::{FilterKind, MAX_BANDS},
    command::{
        Switch,
        sound::{Parameter, SoundCommand, SoundPage},
    },
    sound::{EqMode, SoundSettings},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::{Kbd, Tooltip, button_surface, focus_fade, palette},
    theme::{radius, tabular, text},
    tint::{Palette, mix},
};

use super::{SoundWindow, plot};
pub(super) use glyph::Glyph;
use honeyamp_core::keys::Key;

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
}

use Control::{Command, Field};

const DYNAMICS: [Parameter; 5] =
    [Parameter::Threshold, Parameter::Ratio, Parameter::Attack, Parameter::Release, Parameter::Makeup];

pub(super) fn band_count(count: usize) -> String {
    honeyamp_i18n::format("sound-band-count", &[("count", count.into())])
}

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

pub(super) fn value(parameter: Parameter, number: f32) -> String {
    match parameter {
        Parameter::Pitch if number > 0. => format!("+{number:.2}"),
        Parameter::Pitch | Parameter::Tempo | Parameter::Rate | Parameter::Q => format!("{number:.2}"),
        Parameter::Gain | Parameter::Makeup | Parameter::Preamp if number > 0. => format!("+{number:.1}"),
        Parameter::Gain | Parameter::Makeup | Parameter::Preamp => format!("{number:.1}"),
        _ if number.fract() == 0. => number.to_string(),
        _ => format!("{number:.1}"),
    }
}

pub(super) fn preamp_toggle(settings: &SoundSettings) -> SoundCommand {
    let eq = settings.eq();
    if eq.auto_preamp {
        Parameter::Preamp.set(eq.preamp_db).expect("validated preamp")
    } else {
        SoundCommand::AutoPreamp
    }
}

fn tempo(settings: &SoundSettings) -> Parameter {
    if settings.linked { Parameter::Rate } else { Parameter::Tempo }
}

pub(super) fn controls(view: &SoundWindow) -> Vec<Control> {
    order(&view.settings, view.selected, view.page)
}

fn order(settings: &SoundSettings, selected: usize, page: SoundPage) -> Vec<Control> {
    rows(settings, selected, page, f32::INFINITY).into_iter().flatten().collect()
}

const FIELD_ROW_WIDTH: f32 = 540.;
// Leave room for the translated preamp label, Auto switch and EQ button.
const PREAMP_ROW_WIDTH: f32 = 600.;

// The band strip is one stop when entering a row. Horizontal navigation
// traverses its individual points before continuing to the adjacent buttons.
fn rows(settings: &SoundSettings, selected: usize, page: SoundPage, width: f32) -> Vec<Vec<Control>> {
    use SoundCommand::*;
    match page {
        SoundPage::Equalizer => {
            let bands = &settings.eq().bands;
            let index = selected.min(bands.len() - 1);
            let band = bands[index];
            let mut rows = vec![vec![Control::Presets, Control::Save, Command(Parametric), Command(Graphic(None))]];
            if settings.mode == EqMode::Graphic {
                rows.push(vec![Control::Count, Field(Parameter::Gain), Command(Band(!band.enabled))]);
                rows.push(vec![Control::Band(index)]);
            } else {
                let mut strip = vec![Control::Band(index)];
                if bands.len() < MAX_BANDS {
                    strip.push(Command(Add(None)));
                }
                strip.push(Command(Band(!band.enabled)));
                if bands.len() > 1 {
                    strip.push(Command(Remove));
                }
                rows.push(strip);
                let mut fields = vec![Control::Kind, Field(Parameter::Frequency)];
                if width < FIELD_ROW_WIDTH {
                    rows.push(std::mem::take(&mut fields));
                }
                if band.kind.uses_gain() {
                    fields.push(Field(Parameter::Gain));
                }
                fields.push(Field(Parameter::Q));
                rows.push(fields);
            }
            let mut levels = vec![Field(Parameter::Preamp), Command(preamp_toggle(settings))];
            if width < PREAMP_ROW_WIDTH {
                rows.push(std::mem::take(&mut levels));
            }
            levels.extend([Command(Flatten), Command(Eq(!settings.eq_enabled))]);
            rows.push(levels);
            rows
        }
        SoundPage::Dynamics => {
            let mut rows = vec![vec![Control::ResetDynamics, Command(Compressor(!settings.compressor.enabled))]];
            let fields = DYNAMICS.map(Field);
            if width < 590. {
                rows.push(fields[..2].to_vec());
                rows.push(fields[2..].to_vec());
            } else {
                rows.push(fields.into());
            }
            rows.push(vec![Command(Mono(Switch::Toggle))]);
            rows
        }
        SoundPage::Speed => {
            let mut modes = vec![Command(Link(false)), Command(Link(true))];
            let mut rows = Vec::new();
            if width < 560. {
                rows.push(std::mem::take(&mut modes));
            }
            modes.extend([Command(Nightcore), Command(Daycore), Command(ResetSpeed)]);
            rows.push(modes);
            rows.push(vec![Field(tempo(settings)), Field(Parameter::Pitch)]);
            rows.push(vec![Command(Remember(!settings.remember_speed))]);
            rows
        }
        SoundPage::Info => Vec::new(),
    }
}

impl SoundWindow {
    pub(super) fn keyboard_target(&self) -> Control {
        self.focus.clone().unwrap_or_else(|| match self.page {
            SoundPage::Equalizer => Control::Band(self.selected),
            _ => Field(self.default_field()),
        })
    }

    pub(super) fn navigate(&mut self, key: Key, window: &Window, cx: &mut Context<Self>) {
        let grid = rows(&self.settings, self.selected, self.page, super::view::page_width(window));
        let target = self.keyboard_target();
        let count = self.settings.eq().bands.len();
        if let Some(next) = neighbor(&grid, &target, key, count) {
            self.scroll.follow();
            if let Control::Band(index) = &next
                && *index != self.selected
            {
                self.command(SoundCommand::Select(*index), cx);
            }
            self.focus = Some(next);
        }
    }
}

fn neighbor(grid: &[Vec<Control>], focus: &Control, key: Key, count: usize) -> Option<Control> {
    let (row, col) = grid.iter().enumerate().find_map(|(i, r)| r.iter().position(|c| c == focus).map(|j| (i, j)))?;
    let line = &grid[row];
    let last = line.len() - 1;
    let left = matches!(key, Key::Left | Key::Char('h'));
    let right = matches!(key, Key::Right | Key::Char('l'));
    if let Control::Band(index) = focus {
        match key {
            Key::Home => return Some(Control::Band(0)),
            Key::End => return Some(Control::Band(count - 1)),
            _ if left && *index > 0 => return Some(Control::Band(index - 1)),
            _ if right && index + 1 < count => return Some(Control::Band(index + 1)),
            _ => {}
        }
    }
    let next = match key {
        Key::Home => &line[0],
        Key::End => &line[last],
        _ if left => &line[col.saturating_sub(1)],
        _ if right => &line[(col + 1).min(last)],
        _ => {
            let up = matches!(key, Key::Up | Key::Char('k'));
            let next = &grid[if up { row.saturating_sub(1) } else { (row + 1).min(grid.len() - 1) }];
            // Vertical entry keeps the same band. A one-item row starts at the first control.
            let index = if line.len() == 1 || matches!(next[0], Control::Band(_)) {
                0
            } else {
                ((2 * col + 1) * next.len()) / (2 * line.len())
            };
            &next[index]
        }
    };
    Some(next.clone())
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
        super::view::page_width(self.window) < FIELD_ROW_WIDTH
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
            .border_color(edge)
            .when(focused && self.view.adjusting, |d| d.bg(p.accent_wash(0.14)))
            .text_color(ink)
            .whitespace_nowrap()
            .when(focused && self.current, |d| {
                d.child(self.view.scroll.cursor.marker())
                    .child(self.view.scroll.marker(matches!(control, Control::Band(_))))
            });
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
        let key = match &control {
            Control::Save => "s",
            Command(SoundCommand::Band(_)) => "t",
            Command(SoundCommand::Remove) => "del",
            _ => "R",
        };
        self.button(id, control, active)
            .px(px(5.))
            .flex_none()
            .when(!self.view.has_sheet(), |d| d.tooltip(move |_, cx| Tooltip::view(hint, cx)))
            .child(glyph.draw(if active { self.filter_color() } else { p.text_2 }))
            .child(Kbd::new(key))
    }

    fn toggle(
        &mut self,
        id: &'static str,
        control: Control,
        label: &'static str,
        key: impl IntoElement,
        on: bool,
    ) -> Stateful<Div> {
        let p = self.palette;
        let focused = self.view.focus.as_ref() == Some(&control);
        let [amount] = plot::follow(id, [f32::from(on)], self.window, self.cx);
        button_surface(id, p.white(0.), p.white(0.06), self.window, self.cx)
            .flex()
            .items_center()
            .gap(px(9.))
            .flex_none()
            .h(px(32.))
            .px(px(6.))
            .rounded(px(radius::ROW))
            .border_1()
            .border_color(p.white(0.))
            .cursor_pointer()
            .when(focused && self.current, |d| {
                d.child(self.view.scroll.cursor.marker()).child(self.view.scroll.marker(false))
            })
            .child(label)
            .child(key)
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
            .child(Kbd::new(if eq { "b" } else { "c" }))
    }

    fn display_value(&self, parameter: Parameter) -> String {
        if self.view.focus == Some(Field(parameter)) && !self.view.digits.is_empty() {
            return self.view.digits.clone();
        }
        value(parameter, parameter.value(&self.view.settings, self.selected))
    }

    fn number(&self, parameter: Parameter) -> Div {
        row(5.)
            .text_size(px(15.))
            .line_height(px(19.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(parameter == Parameter::Gain, |n| n.text_color(self.filter_color()))
            .when(matches!(parameter, Parameter::Tempo | Parameter::Pitch | Parameter::Rate), |n| {
                n.text_color(self.palette.accent_soft)
            })
            .child(self.display_value(parameter))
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
        let reset =
            self.icon_button("reset-compressor", Control::ResetDynamics, Glyph::Reset, tr("platform-reset"), false);
        let toolbar = row(8.)
            .h(px(34.))
            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_size(px(17.)).child(tr("sound-compressor")))
            .child(reset)
            .child(self.power(Command(SoundCommand::Compressor(!enabled)), enabled, false));
        let graph = plot::dynamics(self.view, self.window, self.cx);
        let wrap = super::view::page_width(self.window) < 590.;
        let mut fields = |parameters: &[Parameter]| row(8.).children(parameters.iter().map(|&p| self.field(p)));
        let fields = if wrap {
            column(8.).child(fields(&DYNAMICS[..2])).child(fields(&DYNAMICS[2..]))
        } else {
            fields(&DYNAMICS)
        };
        let mono = self.view.settings.mono;
        let output = row(0.).justify_end().child(self.toggle(
            "sound-mono",
            Command(SoundCommand::Mono(Switch::Toggle)),
            tr("sound-mono"),
            Kbd::new("o"),
            mono,
        ));
        self.body(17.).child(toolbar).child(graph).child(fields).child(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_visits_the_selected_band_once_and_skips_unavailable_edits() {
        let mut settings = SoundSettings { mode: EqMode::Graphic, ..Default::default() };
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
        let narrow = rows(&settings, 0, SoundPage::Equalizer, 480.);
        assert_eq!(neighbor(&narrow, &Field(Parameter::Frequency), Key::Down, 1), Some(Field(Parameter::Q)));
        assert!(!last.contains(&Command(SoundCommand::Remove)));
        settings.parametric.bands.resize(MAX_BANDS, Default::default());
        let full = order(&settings, MAX_BANDS - 1, SoundPage::Equalizer);
        assert!(full.contains(&Field(Parameter::Gain)));
        assert!(!full.contains(&Command(SoundCommand::Add(None))));
    }

    #[test]
    fn auto_and_reset_wrap_before_the_filter_fields_in_both_modes() {
        for mode in [EqMode::Parametric, EqMode::Graphic] {
            let settings = SoundSettings { mode, ..Default::default() };
            let auto = Command(preamp_toggle(&settings));
            let reset = Command(SoundCommand::Flatten);
            let wide = rows(&settings, 0, SoundPage::Equalizer, PREAMP_ROW_WIDTH);
            let stacked = rows(&settings, 0, SoundPage::Equalizer, FIELD_ROW_WIDTH);
            assert_eq!(stacked.len(), wide.len() + 1);
            assert_eq!(neighbor(&wide, &auto, Key::Right, 5), Some(reset.clone()));
            assert_eq!(neighbor(&stacked, &Field(Parameter::Preamp), Key::Down, 5), Some(reset));
            assert_eq!(neighbor(&stacked, &Field(Parameter::Preamp), Key::Right, 5), Some(auto));
        }
    }

    #[test]
    fn spatial_navigation_visits_all_compressor_fields_and_tracks_the_wrapped_layout() {
        let settings = SoundSettings::default();
        for width in [700., 480.] {
            let grid = rows(&settings, 0, SoundPage::Dynamics, width);
            let mut current = Field(Parameter::Threshold);
            for (index, p) in DYNAMICS.iter().enumerate().skip(1) {
                if width < 590. && index == 2 {
                    current = neighbor(&grid, &current, Key::Char('h'), 10).unwrap();
                    current = neighbor(&grid, &current, Key::Char('j'), 10).unwrap();
                } else {
                    current = neighbor(&grid, &current, Key::Char('l'), 10).unwrap();
                }
                assert_eq!(current, Field(*p));
            }
            assert_eq!(neighbor(&grid, &current, Key::Down, 10), Some(Command(SoundCommand::Mono(Switch::Toggle))));
        }
    }

    #[test]
    fn the_mode_switch_follows_the_visual_order() {
        let grid = rows(&SoundSettings::default(), 0, SoundPage::Equalizer, 700.);
        let parametric = Command(SoundCommand::Parametric);
        let graphic = Command(SoundCommand::Graphic(None));
        assert_eq!(neighbor(&grid, &Control::Save, Key::Right, 5), Some(parametric.clone()));
        assert_eq!(neighbor(&grid, &graphic, Key::Left, 5), Some(parametric));
    }

    #[test]
    fn reentering_the_band_strip_keeps_the_selected_filter() {
        let settings = SoundSettings { mode: EqMode::Parametric, ..Default::default() };
        let grid = rows(&settings, 2, SoundPage::Equalizer, 700.);
        assert_eq!(neighbor(&grid, &Control::Band(2), Key::Right, 5), Some(Control::Band(3)));
        assert_eq!(neighbor(&grid, &Field(Parameter::Q), Key::Up, 5), Some(Control::Band(2)));
        assert_eq!(neighbor(&grid, &Control::Band(2), Key::End, 5), Some(Control::Band(4)));
    }

    #[test]
    fn switching_to_manual_preamp_keeps_the_estimated_gain() {
        let mut settings = SoundSettings { mode: EqMode::Graphic, ..Default::default() };
        settings.graphic.auto_preamp = true;
        settings.graphic.bands[3].gain_db = 4.;
        settings.update_preamp(48_000).unwrap();
        let before = settings.graphic.preamp_db;
        assert!(before < -3.9);
        let manual = preamp_toggle(&settings);
        manual.edit(&mut settings, &mut 0).unwrap();
        assert_eq!(settings.graphic.preamp_db, before);
        assert!(!settings.graphic.auto_preamp);
        assert_eq!(preamp_toggle(&settings), SoundCommand::AutoPreamp);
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
