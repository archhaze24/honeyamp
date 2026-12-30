//! Single field prompts. Keyboard and pointer submissions share the window's validation.

use gpui::{App, Context, Div, Entity, Focusable, FontWeight, Window, div, prelude::*, px};
use honeyamp_core::{
    audio::dsp::MAX_BANDS,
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
    Commands,
}

impl Edit {
    pub(super) fn interrupted(self, old: &SoundSettings, new: &SoundSettings, band_changed: bool) -> bool {
        let eq_changed = || old.mode != new.mode || old.eq() != new.eq() || old.preset_name != new.preset_name;
        match self {
            Self::Commands => false,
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
            Edit::Commands => ":rate 1.25",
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
            Edit::Count => (tr("sound-bands"), format!("3 … {MAX_BANDS}"), ""),
            Edit::Exact(parameter) => {
                let (low, high) = parameter.range();
                (pages::label(parameter), format!("{low} … {high}"), pages::unit(parameter))
            }
            Edit::Commands => (tr("sound-commands"), String::new(), ""),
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
            .when(self.mode == Edit::Commands, |panel| panel.child(commands(window, cx)))
            .child(div().flex().gap(px(8.)).items_center().justify_end().child(cancel).child(apply))
    }
}

fn commands(window: &mut Window, cx: &mut Context<SoundWindow>) -> Div {
    let p = palette(window, cx);
    let examples = [
        (":rate 1.25", "Nightcore"),
        (":tempo 0.75", tr("sound-tempo")),
        (":pitch +2", tr("sound-pitch")),
        (":eq preamp auto", tr("sound-preamp")),
        (":compressor on", tr("sound-compressor")),
        (":speed reset", tr("sound-reset")),
    ];
    let mut list = div().flex().flex_col().gap(px(3.));
    for (command, label) in examples {
        list = list.child(
            button_surface(command, p.white(0.035), p.accent_wash(0.14), window, cx)
                .flex()
                .items_center()
                .h(px(32.))
                .px(px(10.))
                .rounded(px(radius::ROW))
                .gap(px(10.))
                .child(div().text_color(p.accent_soft).flex_none().child(command))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .flex_1()
                        .text_size(px(text::SMALL.size))
                        .text_color(p.text_2)
                        .child(label),
                )
                .child(icon(Icon::Enter, 13., p.text_3))
                .on_click(cx.listener(move |view, _, window, cx| view.submit(Some(command.to_owned()), window, cx))),
        );
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_entry_depends_only_on_the_values_it_would_edit() {
        let old = SoundSettings::default();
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
        assert!(!Edit::Commands.interrupted(&old, &changed, false));
    }
}
