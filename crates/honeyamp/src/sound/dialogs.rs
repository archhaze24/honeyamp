//! Single field prompts. Keyboard and pointer submissions share the window's validation.

use gpui::{App, Context, Div, Entity, Focusable, FontWeight, Window, div, prelude::*, px};
use honeyamp_core::{
    audio::dsp::{MAX_BANDS, MIN_GRAPHIC_BANDS},
    command::sound::{Parameter, SoundPage},
    sound::{PresetScope, SoundSettings},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::{Button, button_surface, palette},
    icon::{Icon, icon},
    text_input::TextInput,
    theme::{radius, tabular, text},
};

use super::{SoundWindow, pages};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edit {
    Name(PresetScope),
    Count,
    Exact(Parameter),
}

impl Edit {
    /// Show the same endpoints for direct typing, the mouse editor and validation.
    pub(super) fn limits(self) -> (String, String) {
        let p = match self {
            Self::Count => return (MIN_GRAPHIC_BANDS.to_string(), MAX_BANDS.to_string()),
            Self::Exact(parameter) => parameter,
            Self::Name(_) => unreachable!("a name is not a numeric field"),
        };
        let (low, high) = p.range();
        let endpoint = |n: f32| {
            let number = if low < 0. && n > 0. { format!("+{n}") } else { n.to_string() };
            match pages::unit(p) {
                "" => number,
                ": 1" => format!("{number}:1"),
                "×" => format!("{number}×"),
                unit => format!("{number} {unit}"),
            }
        };
        (endpoint(low), endpoint(high))
    }

    pub(super) fn hint(self) -> String {
        let (low, high) = self.limits();
        format!("{low} … {high}")
    }

    pub(super) fn range_error(self) -> String {
        let (low, high) = self.limits();
        honeyamp_i18n::format("sound-range-error", &[("min", low.into()), ("max", high.into())])
    }

    pub(super) fn interrupted(self, old: &SoundSettings, new: &SoundSettings, band_changed: bool) -> bool {
        let eq_changed = || old.mode != new.mode || old.eq() != new.eq() || old.preset_name != new.preset_name;
        match self {
            Self::Name(PresetScope::Chain) => old != new,
            Self::Name(PresetScope::Eq) | Self::Count => eq_changed(),
            Self::Exact(parameter) => match parameter.page() {
                SoundPage::Equalizer => eq_changed() || (band_changed && parameter != Parameter::Preamp),
                SoundPage::Dynamics => old.compressor != new.compressor,
                SoundPage::Speed => old.speed != new.speed || old.linked != new.linked,
                SoundPage::Info => false,
            },
        }
    }
}

pub(super) struct Editor {
    pub(super) mode: Edit,
    input: Entity<TextInput>,
}

impl Editor {
    pub(super) fn new(mode: Edit, text: &str, window: &mut Window, cx: &mut Context<SoundWindow>) -> Self {
        let placeholder = match mode {
            Edit::Name(_) => tr("sound-name"),
            _ => "",
        };
        let input = cx.new(|cx| TextInput::new(placeholder, window, cx));
        input.update(cx, |input, cx| {
            if matches!(mode, Edit::Count | Edit::Exact(_)) {
                input.set_selected_text(text, window, cx);
            } else {
                input.set_text(text, window, cx);
            }
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        Self { mode, input }
    }

    pub(super) fn typed_count(first: char, window: &mut Window, cx: &mut Context<SoundWindow>) -> Self {
        let editor = Self::new(Edit::Count, "", window, cx);
        editor.input.update(cx, |input, cx| input.set_text(&first.to_string(), window, cx));
        editor
    }

    pub(super) fn text(&self, cx: &App) -> String {
        self.input.read(cx).text().to_owned()
    }

    pub(super) fn render(&self, window: &mut Window, cx: &mut Context<SoundWindow>) -> Div {
        let p = palette(window, cx);
        let (title, hint, unit) = match self.mode {
            Edit::Name(scope) => {
                let scope = if scope == PresetScope::Eq { tr("sound-eq-only") } else { tr("sound-chain") };
                (tr("sound-save"), scope.to_owned(), "")
            }
            Edit::Count => (tr("sound-bands"), self.mode.hint(), ""),
            Edit::Exact(parameter) => (pages::label(parameter), self.mode.hint(), pages::unit(parameter)),
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(text::TITLE.size))
                    .line_height(px(text::TITLE.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().min_w_0().truncate().text_size(px(text::SMALL.size)).text_color(p.text_2).child(hint));
        let field = div()
            .flex()
            .items_center()
            .gap(px(9.))
            .h(px(42.))
            .px(px(12.))
            .bg(p.black(0.25))
            .rounded(px(radius::COVER_SMALL))
            .border(px(1.5))
            .border_color(p.accent)
            .text_size(px(15.))
            .line_height(px(21.))
            .child(div().flex_1().min_w_0().child(self.input.clone()))
            .when(!unit.is_empty(), |row| {
                row.child(div().text_size(px(text::BODY.size)).text_color(p.text_2).child(unit))
            });
        let cancel = Button::new("sound-cancel", tr("ui-cancel"))
            .shortcut(Some("Esc".into()))
            .on_click(cx.listener(|view, _, window, cx| view.submit(None, window, cx)));
        let label = if matches!(self.mode, Edit::Name(_)) { tr("sound-save") } else { tr("sound-apply") };
        let apply = button_surface("sound-apply", p.accent, p.accent_soft, window, cx)
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(29.))
            .px(px(13.))
            .rounded_full()
            .text_color(p.ink)
            .text_size(px(text::SMALL.size))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
            .child(icon(Icon::Enter, 13., p.ink))
            .on_click(cx.listener(|view, _, window, cx| {
                if let Some(editor) = &view.editor {
                    view.submit(Some(editor.text(cx)), window, cx);
                }
            }));
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(15.))
            .text_color(p.text)
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .font_features(tabular())
            .child(header)
            .child(field)
            .child(div().flex().gap(px(8.)).items_center().justify_end().child(cancel).child(apply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_prompts_show_the_limits_in_the_fields_units() {
        use Parameter::*;
        assert_eq!(Edit::Exact(Gain).hint(), "-12 dB … +12 dB");
        assert_eq!(Edit::Exact(Frequency).hint(), "20 Hz … 20000 Hz");
        assert_eq!(Edit::Exact(Q).hint(), "0.1 … 12");
        assert_eq!(Edit::Exact(Threshold).hint(), "-48 dB … 0 dB");
        assert_eq!(Edit::Exact(Attack).hint(), "0.1 ms … 200 ms");
        assert_eq!(Edit::Exact(Ratio).hint(), "1:1 … 20:1");
        assert_eq!(Edit::Exact(Tempo).hint(), "0.5× … 2×");
        assert_eq!(Edit::Exact(Rate).hint(), Edit::Exact(Tempo).hint());
        assert_eq!(Edit::Exact(Pitch).hint(), "-12 st … +12 st");
        assert_eq!(Edit::Count.hint(), format!("3 … {MAX_BANDS}"));
        for edit in [Edit::Count, Edit::Exact(Gain), Edit::Exact(Preamp), Edit::Exact(Release)] {
            let (lo, hi) = edit.limits();
            let error = edit.range_error();
            assert!(error.contains(&lo) && error.contains(&hi), "{error}");
        }
    }

    #[test]
    fn exact_entry_depends_only_on_the_values_it_would_edit() {
        let old = SoundSettings { mode: honeyamp_core::sound::EqMode::Graphic, ..Default::default() };
        let mut changed = old.clone();
        let gain = Edit::Exact(Parameter::Gain);
        let tempo = Edit::Exact(Parameter::Tempo);
        let ratio = Edit::Exact(Parameter::Ratio);
        assert!(gain.interrupted(&old, &old, true));
        assert!(!Edit::Exact(Parameter::Preamp).interrupted(&old, &old, true));
        changed.speed.tempo = 1.5;
        assert!(!gain.interrupted(&old, &changed, false));
        assert!(tempo.interrupted(&old, &changed, false));
        assert!(!Edit::Name(PresetScope::Eq).interrupted(&old, &changed, false));
        assert!(Edit::Name(PresetScope::Chain).interrupted(&old, &changed, false));
        changed.reset_speed();
        changed.compressor.ratio = 7.;
        assert!(ratio.interrupted(&old, &changed, false));
        assert!(!tempo.interrupted(&old, &changed, false));
        changed.resize_graphic(3).unwrap();
        assert!(gain.interrupted(&old, &changed, false));
        assert!(Edit::Count.interrupted(&old, &changed, false));
        assert!(Edit::Name(PresetScope::Eq).interrupted(&old, &changed, false));
    }
}
