//! Source forms use the same text fields as the rest of the window.
use super::super::settings::Pane;
use super::*;
use honeyamp_core::keys::Key;
use honeyamp_plugins::source::Form;
use honeyamp_ui::controls::Outline;
use honeyamp_ui::keyboard_cursor;
use honeyamp_ui::text_input::{TextInput, TextInputEvent};

#[derive(Default)]
pub(super) struct Inputs {
    fields: Vec<Entity<TextInput>>,
    pub(super) scroll: Pane,
    outline: Outline<usize>,
}

pub(super) fn inputs(form: &Form, window: &mut Window, cx: &mut Context<MainWindow>) -> Inputs {
    let fields = form
        .fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let input = cx.new(|cx| TextInput::new(f.label.clone(), window, cx));
            cx.subscribe_in(&input, window, move |main, input, event: &TextInputEvent, window, cx| {
                let Some(loc) = main.source.current.as_mut().filter(|loc| {
                    main.source.active && loc.native.form.as_ref().and_then(|f| f.fields.get(i)) == Some(input)
                }) else {
                    return;
                };
                loc.cursor = i;
                match event {
                    TextInputEvent::Submitted => main.form_field(Key::Enter, false, i, window, cx),
                    TextInputEvent::Cancelled => main.form_field(Key::Escape, false, i, window, cx),
                    TextInputEvent::Changed | TextInputEvent::CompletionAccepted => {
                        if let Some(inputs) = &loc.native.form {
                            inputs.scroll.reveal_hidden(i);
                        }
                    }
                }
                main.center.update(cx, |_, cx| cx.notify());
            })
            .detach();
            input
        })
        .collect();
    Inputs { fields, ..Default::default() }
}

impl MainWindow {
    pub(in crate::main_window) fn source_field_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(loc) = self.source.current.as_mut().filter(|_| self.source.active) else { return false };
        let Some(inputs) = &loc.native.form else { return false };
        let Some(i) = inputs.fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window)) else {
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
                self.resume_navigation(&cmd, window, cx);
                dispatch::post(Action::Command(cmd), Origin::Keymap, cx);
            }
            cx.stop_propagation();
        } else {
            let action = match key.key.as_str() {
                "escape" => Key::Escape,
                "tab" => Key::Tab,
                "enter" => Key::Enter,
                _ => return true,
            };
            self.form_field(action, key.modifiers.shift, i, window, cx);
            cx.stop_propagation();
        }
        true
    }

    fn form_field(&mut self, action: Key, shift: bool, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(loc) = self.source.current.as_mut() else { return };
        let Some(inputs) = &loc.native.form else { return };
        keyboard_cursor::show(window, cx);
        let last = inputs.fields.len();
        if action == Key::Enter {
            if inputs.scroll.reveal_hidden(i) {
                self.center.update(cx, |_, cx| cx.notify());
                return;
            }
            if i + 1 == last {
                self.submit_form(window, cx);
                return;
            }
        }
        loc.cursor = match action {
            Key::Escape => i,
            _ if shift => i.checked_sub(1).unwrap_or(last),
            _ => i + 1,
        };
        inputs.scroll.follow(loc.cursor);
        if action != Key::Escape
            && let Some(field) = inputs.fields.get(loc.cursor)
        {
            window.focus(&field.read(cx).focus_handle(cx), cx);
        } else {
            self.focus_grid(window, cx);
        }
        self.center.update(cx, |_, cx| cx.notify());
    }

    pub(super) fn form_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(loc) = self.source.current.as_mut().filter(|loc| loc.page.form.is_some()) else { return false };
        let Some(inputs) = &loc.native.form else { return false };
        let last = inputs.fields.len();
        match cmd {
            Command::Move(Direction::Down | Direction::Right) => loc.cursor = (loc.cursor + 1).min(last),
            Command::Move(Direction::Up | Direction::Left) => loc.cursor = loc.cursor.saturating_sub(1),
            Command::Top => loc.cursor = 0,
            Command::Bottom => loc.cursor = last,
            Command::Activate | Command::Open => {
                if let Some(field) = inputs.fields.get(loc.cursor) {
                    window.focus(&field.read(cx).focus_handle(cx), cx);
                } else {
                    self.submit_form(window, cx);
                    return true;
                }
            }
            _ => return false,
        }
        inputs.scroll.follow(loc.cursor);
        self.center.update(cx, |_, cx| cx.notify());
        true
    }

    fn submit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(loc) = self.source.current.as_ref().filter(|_| self.source.in_flight.is_none()) else { return };
        let (Some(form), Some(inputs)) = (&loc.page.form, &loc.native.form) else { return };
        let fields = form
            .fields
            .iter()
            .zip(&inputs.fields)
            .map(|(f, input)| (f.id.clone(), input.read(cx).text().trim().to_owned()))
            .collect();
        let request = Request::Submit { id: form.id.clone(), fields, cursor: None };
        self.focus_grid(window, cx);
        self.fetch_source(request, cx);
    }
}

impl Inputs {
    pub(super) fn render(
        &self,
        owner: Entity<MainWindow>,
        form: &Form,
        cursor: usize,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> AnyElement {
        let p = frame.palette;
        let visible = keyboard_cursor::visible(window, cx);
        if !visible {
            self.outline.reset();
        }
        if self.scroll.advance(Clock::global(cx), frame.now, None) {
            honeyamp_ui::debug::animate(window, cx, "source form");
        }
        let mut body = div()
            .flex_none()
            .max_w(px(520.))
            .w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_size(px(text::TITLE.size)).child(form.title.clone()));
        for (i, (field, input)) in form.fields.iter().zip(&self.fields).enumerate() {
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
                    .border_color(p.white(0.1))
                    .child(self.scroll.control(i))
                    .when(visible && cursor == i, |el| el.child(self.outline.marker()))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        owner.update(cx, |main, cx| {
                            if let Some(loc) = main.source.current.as_mut()
                                && main.source.active
                                && let Some(inputs) = &loc.native.form
                                && inputs.fields.get(i) == Some(&target)
                            {
                                inputs.scroll.manual();
                                loc.cursor = i;
                                window.focus(&target.read(cx).focus_handle(cx), cx);
                                main.center.update(cx, |_, cx| cx.notify());
                            }
                        });
                    })
                    .child(input.clone()),
            );
        }
        let last = self.fields.len();
        let submit = button_surface("source-submit", p.white(0.08), p.white(0.16), window, cx)
            .cursor_pointer()
            .rounded_md()
            .p_2()
            .border_1()
            .border_color(p.white(0.1))
            .child(self.scroll.control(last))
            .when(visible && cursor == last, |el| el.child(self.outline.marker()))
            .child(form.submit.clone())
            .on_click(move |_, w, cx| owner.update(cx, |m, cx| m.submit_form(w, cx)));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .id("source-form")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll.handle)
                    .on_scroll(self.scroll.wheel())
                    .child(body.child(submit)),
            )
            .when(visible, |el| el.child(self.outline.overlay(cursor, 6., 1., p.accent)))
            .into_any_element()
    }
}
