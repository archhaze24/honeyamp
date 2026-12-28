//! Source forms use the same text fields as the rest of the window.
use super::*;
use honeyamp_plugins::source::Form;
use honeyamp_ui::text_input::{TextInput, TextInputEvent};
use honeyamp_ui::tint::mix;

pub(super) fn inputs(form: &Form, window: &mut Window, cx: &mut Context<MainWindow>) -> Vec<Entity<TextInput>> {
    form.fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let input = cx.new(|cx| TextInput::new(f.label.clone(), window, cx));
            cx.subscribe_in(&input, window, move |main, input, event: &TextInputEvent, window, cx| {
                let Some(loc) = main
                    .source
                    .current
                    .as_mut()
                    .filter(|loc| main.source.active && loc.native.fields.get(i) == Some(input))
                else {
                    return;
                };
                loc.cursor = i;
                match event {
                    TextInputEvent::Submitted => {
                        if let Some(next) = loc.native.fields.get(i + 1) {
                            loc.cursor += 1;
                            window.focus(&next.read(cx).focus_handle(cx), cx);
                        } else {
                            main.submit_form(window, cx);
                        }
                    }
                    TextInputEvent::Cancelled => main.focus_grid(window, cx),
                    _ => {}
                }
                main.center.update(cx, |_, cx| cx.notify());
            })
            .detach();
            input
        })
        .collect()
}

impl MainWindow {
    pub(in crate::main_window) fn source_field_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(loc) = self.source.current.as_mut().filter(|_| self.source.active) else { return false };
        let Some(i) = loc.native.fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window)) else {
            return false;
        };
        if let Some((stroke, _)) = crate::keyseq::read(key, crate::keyseq::layout(cx), true)
            && let Some(cmd) = crate::keyseq::source_tab_key(
                &app::state(cx).config.keymap,
                honeyamp_core::keymap::Context::Filter,
                stroke,
            )
        {
            use crate::dispatch::{self, Action, Origin};
            if self.source_shortcut_allowed(honeyamp_core::keymap::Context::Grid, &cmd, cx) {
                dispatch::post(Action::Command(cmd), Origin::Keymap, cx);
            }
            cx.stop_propagation();
        } else if key.key == "escape" {
            loc.cursor = i;
            self.focus_grid(window, cx);
            self.center.update(cx, |_, cx| cx.notify());
            cx.stop_propagation();
        } else if key.key == "enter" && i + 1 == loc.native.fields.len() {
            self.submit_form(window, cx);
            cx.stop_propagation();
        } else if key.key == "tab" || key.key == "enter" {
            let count = loc.native.fields.len() + 1;
            loc.cursor = if key.modifiers.shift { (i + count - 1) % count } else { i + 1 };
            if let Some(field) = loc.native.fields.get(loc.cursor) {
                window.focus(&field.read(cx).focus_handle(cx), cx);
            } else {
                self.focus_grid(window, cx);
            }
            self.center.update(cx, |_, cx| cx.notify());
            cx.stop_propagation();
        }
        true
    }

    pub(super) fn form_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(loc) = self.source.current.as_mut().filter(|loc| loc.page.form.is_some()) else { return false };
        let last = loc.native.fields.len();
        match cmd {
            Command::Move(Direction::Down | Direction::Right) => loc.cursor = (loc.cursor + 1).min(last),
            Command::Move(Direction::Up | Direction::Left) => loc.cursor = loc.cursor.saturating_sub(1),
            Command::Top => loc.cursor = 0,
            Command::Bottom => loc.cursor = last,
            Command::Activate | Command::Open => {
                if let Some(field) = loc.native.fields.get(loc.cursor) {
                    window.focus(&field.read(cx).focus_handle(cx), cx);
                } else {
                    self.submit_form(window, cx);
                }
            }
            _ => return false,
        }
        self.center.update(cx, |_, cx| cx.notify());
        true
    }

    fn submit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(loc) = self.source.current.as_ref().filter(|_| self.source.in_flight.is_none()) else { return };
        let Some(form) = &loc.page.form else { return };
        let fields = form
            .fields
            .iter()
            .zip(&loc.native.fields)
            .map(|(f, input)| (f.id.clone(), input.read(cx).text().trim().to_owned()))
            .collect();
        let request = Request::Submit { id: form.id.clone(), fields, cursor: None };
        self.focus_grid(window, cx);
        self.fetch_source(request, cx);
    }
}

pub(super) fn render(
    owner: Entity<MainWindow>,
    form: &Form,
    loc: &Location,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let p = Frame::begin(window, cx).palette;
    let mut body = div()
        .max_w(px(520.))
        .w_full()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .child(div().text_size(px(text::TITLE.size)).child(form.title.clone()));
    for (i, (field, input)) in form.fields.iter().zip(&loc.native.fields).enumerate() {
        let focus = focus_fade(("source-field", i), loc.cursor == i, window, cx);
        let owner = owner.clone();
        let target = input.clone();
        body = body.child(div().text_color(p.text_2).child(field.label.clone())).child(
            div()
                .h(px(36.))
                .line_height(px(34.))
                .w_full()
                .flex_none()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(mix(p.white(0.1), p.accent, focus))
                .cursor(CursorStyle::IBeam)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    owner.update(cx, |main, cx| {
                        if let Some(loc) = main.source.current.as_mut()
                            && main.source.active
                            && loc.native.fields.get(i) == Some(&target)
                        {
                            loc.cursor = i;
                            window.focus(&target.read(cx).focus_handle(cx), cx);
                            main.center.update(cx, |_, cx| cx.notify());
                        }
                    });
                })
                .child(input.clone()),
        );
    }
    let focus = focus_fade("source-submit", loc.cursor == loc.native.fields.len(), window, cx);
    let submit = button_surface("source-submit", p.white(0.08), p.white(0.16), window, cx)
        .cursor_pointer()
        .rounded_md()
        .p_2()
        .border_1()
        .border_color(mix(p.white(0.1), p.accent, focus))
        .child(form.submit.clone())
        .on_click(move |_, w, cx| owner.update(cx, |m, cx| m.submit_form(w, cx)));
    div().id("source-form").size_full().overflow_y_scroll().child(body.child(submit)).into_any_element()
}
