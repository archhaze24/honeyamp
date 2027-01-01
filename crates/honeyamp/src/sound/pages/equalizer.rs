use honeyamp_ui::icon::{Icon, icon};

use super::*;
use SoundCommand::{Add, Band, Eq, Flatten, Graphic, Parametric, Remove};

const TOOLBAR: f32 = 34.;
const BAND_ROW: f32 = 31.;
const GAP: f32 = 13.;

fn plot_height(height: f32, mode: EqMode, width: f32) -> f32 {
    match mode {
        EqMode::Graphic => 114. + (height - graphic_height(width)).max(0.) * 0.4,
        EqMode::Parametric => {
            // Picking up a different filter must not move the graph under the pointer.
            let fields = if width < FIELD_ROW_WIDTH { 132. } else { 62. };
            let preamp = if width < PREAMP_ROW_WIDTH { 66. } else { 33. };
            (height - TOOLBAR - BAND_ROW - 4. * GAP - fields - preamp).max(114.)
        }
    }
}

fn graphic_height(width: f32) -> f32 {
    if width < PREAMP_ROW_WIDTH { 446. } else { 414. }
}

impl Page<'_, '_> {
    pub(super) fn equalizer(&mut self) -> Div {
        let settings = &self.view.settings;
        let toolbar = self.eq_toolbar();
        let available = super::super::view::page_height(self.window);
        let width = super::super::view::page_width(self.window);
        let height = plot_height(available, settings.mode, width);
        let response = plot::equalizer(self.view, self.selected, height, self.window, self.cx);
        let body = self.body(GAP).child(toolbar).child(response);
        let body = if settings.mode == EqMode::Graphic {
            let focus =
                (self.current && matches!(self.view.focus, Some(Control::Band(_)))).then_some(&self.view.scroll);
            let faders = plot::graphic(settings, self.selected, focus, self.window, self.cx);
            let height = available.max(graphic_height(width));
            body.h(px(height)).child(self.graphic_toolbar()).child(faders)
        } else {
            let fields = self.parametric_fields();
            body.child(self.chips()).child(fields)
        };
        body.child(self.preamp(width))
    }

    fn eq_toolbar(&mut self) -> Div {
        let settings = &self.view.settings;
        let p = self.palette;
        let name = self.view.preset.clone();
        let narrow = self.narrow();
        let compact = super::super::view::page_width(self.window) < 510.;
        let presets = self
            .button("eq-presets", Control::Presets, false)
            .min_w_0()
            .max_w(px(232.))
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .px(px(8.))
            .gap(px(if narrow { 5. } else { 9. }))
            .when(!narrow, |d| d.child(plot::preview(&settings.eq().bands, self.view.rate, p)))
            .child(div().min_w_0().truncate().child(name.clone()))
            .when(!compact, |d| d.child(icon(Icon::ChevronDown, 13., p.text_2)))
            .child(Kbd::new("p"))
            .when(!self.view.has_sheet(), |d| d.tooltip(move |_, cx| Tooltip::view(name.clone(), cx)));
        let save = self.icon_button("eq-save", Control::Save, Glyph::Save, tr("sound-save"), false);
        let mut mode = self.segment().flex_none();
        let graphic = settings.mode == EqMode::Graphic;
        for (id, command, label, glyph, active) in [
            ("eq-parametric", Parametric, tr("sound-parametric"), Glyph::Curve, !graphic),
            ("eq-graphic", Graphic(None), tr("sound-graphic"), Glyph::Sliders, graphic),
        ] {
            mode = mode.child(
                self.button(id, Command(command), active)
                    .h(px(27.))
                    .px(px(if narrow { 7. } else { 10. }))
                    .rounded(px(6.))
                    .when(!narrow || compact && !active, |d| {
                        d.child(glyph.draw(if active { p.text } else { p.text_2 }))
                    })
                    .when(!compact || active, |d| d.child(label))
                    .when(compact && !active && !self.view.has_sheet(), |d| {
                        d.tooltip(move |_, cx| Tooltip::view(label, cx))
                    }),
            );
        }
        row(9.)
            .h(px(TOOLBAR))
            .flex_none()
            .justify_between()
            .child(row(7.).min_w_0().child(presets).child(save))
            .child(row(7.).flex_none().child(Kbd::new("m")).child(mode))
    }

    fn band_switch(&mut self) -> Stateful<Div> {
        let enabled = self.view.settings.eq().bands[self.selected].enabled;
        let hint = if enabled { tr("sound-disable-band") } else { tr("sound-enable-band") };
        self.icon_button("band-power", Command(Band(!enabled)), Glyph::Power, hint, enabled)
    }

    fn graphic_toolbar(&mut self) -> Div {
        let p = self.palette;
        let band = self.view.settings.graphic.bands[self.selected];
        let count = self
            .button("graphic-count", Control::Count, false)
            .px(px(9.))
            .child(tr("sound-bands"))
            .child(self.view.settings.graphic.bands.len().to_string())
            .child(icon(Icon::ChevronDown, 13., p.text_2));
        let gain = self
            .button("graphic-gain", Field(Parameter::Gain), false)
            .px(px(10.))
            .when(!self.narrow(), |d| d.child(self.note(label(Parameter::Gain))))
            .child(self.number(Parameter::Gain));
        row(8.)
            .flex_none()
            .h(px(BAND_ROW))
            .child(count)
            .child(div().flex_1())
            .child(div().text_color(p.text_2).child(format!("{} Hz", band.frequency_hz)))
            .child(gain)
            .child(self.band_switch())
    }

    fn chips(&mut self) -> Div {
        let p = self.palette;
        let bands = &self.view.settings.parametric.bands;
        let scroll = plot::band_scroll("eq-chip-scroll", self.selected, bands.len(), self.window, self.cx);
        if self.current && matches!(self.view.focus, Some(Control::Band(_))) {
            self.view.scroll.follow_band(&scroll, self.selected);
        }
        let mut chips = row(5.)
            .id("eq-chips")
            .h_full()
            .track_scroll(&scroll)
            .overflow_x_scroll()
            .when(super::super::scroll::short_window(self.window), |d| d.restrict_scroll_to_axis());
        for (index, band) in bands.iter().enumerate() {
            let color = plot::band_color(index, p);
            let dot =
                div().size(px(6.)).rounded_full().border_1().border_color(color).when(band.enabled, |d| d.bg(color));
            let hint = format!("{} · {} Hz", kind(band.kind), band.frequency_hz);
            chips = chips.child(
                self.button(("eq-chip", index), Control::Band(index), index == self.selected)
                    .w(px(36.))
                    .h(px(27.))
                    .flex_none()
                    .gap(px(4.))
                    .child(dot)
                    .child(div().when(!band.enabled, |d| d.opacity(0.55)).child((index + 1).to_string()))
                    .when(!self.view.has_sheet(), |d| d.tooltip(move |_, cx| Tooltip::view(hint.clone(), cx))),
            );
        }
        let add = self
            .button("band-add", Command(Add(None)), false)
            .px(px(6.))
            .flex_none()
            .child(icon(Icon::Add, 13., p.text))
            .child(Kbd::new("a"))
            .when(!self.view.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-add-band"), cx)));
        let delete = self.icon_button("band-remove", Command(Remove), Glyph::Delete, tr("sound-remove-band"), false);
        row(6.)
            .h(px(BAND_ROW))
            .flex_none()
            .child(chips)
            .child(add)
            .child(div().flex_1())
            .child(self.band_switch())
            .child(div().w(px(1.)).h(px(15.)).bg(p.line))
            .child(delete)
    }

    fn parametric_fields(&mut self) -> Div {
        let band = self.view.settings.parametric.bands[self.selected];
        let filter = self
            .button("filter-kind", Control::Kind, false)
            .flex_1()
            .flex_col()
            .min_w_0()
            .items_start()
            .h(px(62.))
            .gap(px(5.))
            .px(px(11.))
            .child(row(4.).w_full().justify_between().child(self.note(tr("sound-filter"))).child(Kbd::new("f")))
            .child(
                row(5.)
                    .w_full()
                    .text_size(px(14.))
                    .line_height(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().truncate().child(kind(band.kind)))
                    .child(icon(Icon::ChevronDown, 13., self.palette.text_2)),
            );
        let first = row(8.).child(filter).child(self.field(Parameter::Frequency));
        if self.narrow() {
            let second = row(8.)
                .when(band.kind.uses_gain(), |d| d.child(self.field(Parameter::Gain)))
                .child(self.field(Parameter::Q));
            column(8.).child(first).child(second)
        } else {
            first.when(band.kind.uses_gain(), |d| d.child(self.field(Parameter::Gain))).child(self.field(Parameter::Q))
        }
    }

    fn preamp(&mut self, width: f32) -> Div {
        let settings = &self.view.settings;
        let slider = plot::slider(settings, self.selected, Parameter::Preamp, self.window, self.cx);
        let value = self
            .button("eq-preamp", Field(Parameter::Preamp), false)
            .px(px(4.))
            .min_w(px(62.))
            .text_color(self.palette.accent_soft)
            .child(format!("{} dB", self.display_value(Parameter::Preamp)));
        let key = crate::preferences::key_hint("A").size(px(16.)).text_size(px(10.)).line_height(px(12.));
        let auto = self
            .toggle(
                "eq-auto",
                Command(preamp_toggle(settings)),
                tr("settings-option-auto"),
                key,
                settings.eq().auto_preamp,
            )
            .h(px(31.))
            .gap(px(6.))
            .when(!self.view.has_sheet(), |d| d.tooltip(|_, cx| Tooltip::view(tr("sound-auto-info"), cx)));
        let reset = self.icon_button("eq-flat", Command(Flatten), Glyph::Reset, tr("platform-reset"), false);
        let power = self.power(Command(Eq(!settings.eq_enabled)), settings.eq_enabled, true);
        if width < PREAMP_ROW_WIDTH {
            let levels = row(8.).child(tr("sound-preamp")).child(div().flex_1()).child(value).child(auto);
            return column(3.).flex_none().child(levels).child(row(9.).child(slider).child(reset).child(power));
        }
        row(9.)
            .h(px(33.))
            .flex_none()
            .child(tr("sound-preamp"))
            .child(slider)
            .child(value)
            .child(auto)
            .child(div().flex_1().max_w(px(164.)))
            .child(reset)
            .child(power)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_windows_fit_presets_and_bands_around_the_curve() {
        // At 150% scale the smallest window leaves 206 logical pixels
        // inside the page padding. A band focus must not hide the presets.
        let controls = TOOLBAR + BAND_ROW + 2. * GAP;
        for height in [206., 218., 286., 406.] {
            assert!(plot_height(height, EqMode::Parametric, 480.) + controls <= height);
        }
        assert_eq!(plot_height(406., EqMode::Graphic, 700.), 114.);
    }

    #[test]
    fn wider_windows_give_space_to_curves_and_faders() {
        let chart = |h, mode| plot_height(h, mode, 700.);
        let extra = 460.;
        assert_eq!(chart(430. + extra, EqMode::Parametric) - chart(430., EqMode::Parametric), extra);
        let increase = chart(430. + extra, EqMode::Graphic) - chart(430., EqMode::Graphic);
        assert!(increase > 0. && increase < extra);
    }
}
