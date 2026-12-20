//! Only the login worker can show a user code. The private polling code stays in core.
use super::{Directory, Running};
use gpui::{prelude::*, *};
use honeyamp_i18n::tr;

pub(super) struct Code {
    value: String,
    plugin: String,
    copied: bool,
    url: String,
    focus: Choice,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Copy,
    Open,
    Cancel,
}

impl Code {
    pub(super) fn new(value: String, plugin: String, url: String) -> Self {
        Self { value, plugin, url, copied: false, focus: Choice::Copy }
    }

    fn advance(&mut self, forward: bool) {
        use Choice::*;
        self.focus = match (self.focus, forward) {
            (Copy, true) | (Cancel, false) => Open,
            (Open, true) | (Copy, false) => Cancel,
            (Cancel, true) | (Open, false) => Copy,
        };
    }

    fn copied(&mut self) {
        self.copied = true;
        self.focus = Choice::Open;
    }
}

fn active(cx: &App) -> Option<(&Running, &Code)> {
    cx.try_global::<Directory>()?
        .background
        .running
        .values()
        .filter(|run| !run.stop.cancelled())
        .filter_map(|run| Some((run, run.device.as_ref()?)))
        .max_by_key(|(run, _)| run.chip)
}

fn act(chip: u64, choice: Choice, cx: &mut App) {
    let Some(run) = cx
        .default_global::<Directory>()
        .background
        .running
        .values_mut()
        .find(|r| r.chip == chip && !r.stop.cancelled())
    else {
        return;
    };
    let Some(code) = &mut run.device else { return };
    if choice == Choice::Cancel {
        run.stop.cancel();
        run.device = None;
    } else if choice == Choice::Open {
        let url = code.url.clone();
        if url.starts_with("https://") {
            cx.open_url(&url);
        }
    } else {
        code.copied();
        let text = code.value.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    cx.defer(super::refresh);
}

// Intercept before the focused input. Leaving focus in place also restores it on expiry.
pub(crate) fn key(key: &Keystroke, cx: &mut App) -> bool {
    let Some((run, code)) = active(cx) else { return false };
    let chip = run.chip;
    match key.key.as_str() {
        "escape" => act(chip, Choice::Cancel, cx),
        "enter" => act(chip, code.focus, cx),
        "space" | "c" => act(chip, Choice::Copy, cx),
        "tab" | "down" | "up" | "j" | "k" | "left" | "right" | "h" | "l" => {
            let forward = !matches!(key.key.as_str(), "up" | "k" | "left" | "h") && !key.modifiers.shift;
            if let Some(code) = cx
                .default_global::<Directory>()
                .background
                .running
                .values_mut()
                .find(|r| r.chip == chip)
                .and_then(|r| r.device.as_mut())
            {
                code.advance(forward);
                cx.defer(super::refresh);
            }
        }
        _ => {}
    }
    true
}

pub(crate) fn overlay(cx: &App) -> Option<Div> {
    let (run, code) = active(cx)?;
    let chip = run.chip;
    let copy = div()
        .id("device-copy")
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .cursor_pointer()
        .rounded(px(10.))
        .px(px(16.))
        .py(px(20.))
        .bg(rgb(0x393631))
        .hover(|el| el.bg(rgb(0x49453f)))
        .border_1()
        .border_color(rgb(if code.focus == Choice::Copy { 0xffcc66 } else { 0x393631 }))
        .on_click(move |_, _, cx| act(chip, Choice::Copy, cx))
        .child(
            div()
                .text_size(px(if code.value.len() > 12 { 24. } else { 32. }))
                .line_height(px(40.))
                .whitespace_nowrap()
                .font_weight(FontWeight::BOLD)
                .child(code.value.clone()),
        )
        .child(if code.focus == Choice::Copy {
            format!("{} · Enter", tr("platform-copy"))
        } else if code.copied {
            tr("card-clipboard").to_owned()
        } else {
            format!("{} · C", tr("platform-copy"))
        });
    Some(
        div()
            .absolute()
            .inset_0()
            .p(px(16.))
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(Rgba { a: 0.6, ..rgb(0) })
            .child(
                div()
                    .w(px(480.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(20.))
                    .p(px(28.))
                    .rounded(px(16.))
                    .bg(rgb(0x242321))
                    .text_color(rgb(0xfaf8f5))
                    .text_size(px(14.))
                    .line_height(px(21.))
                    .text_center()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().w_full().truncate().child(code.plugin.clone()))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(tr("plugins-device-code")),
                            ),
                    )
                    .child(copy)
                    .child(
                        div()
                            .id("device-open")
                            .cursor_pointer()
                            .rounded(px(8.))
                            .px(px(18.))
                            .py(px(10.))
                            .bg(rgb(if code.focus == Choice::Open { 0xffcc66 } else { 0x393631 }))
                            .text_color(rgb(if code.focus == Choice::Open { 0x211c14 } else { 0xfaf8f5 }))
                            .hover(|el| el.opacity(0.85))
                            .on_click(move |_, _, cx| act(chip, Choice::Open, cx))
                            .child(format!(
                                "{}{}",
                                tr("plugins-device-open"),
                                if code.focus == Choice::Open { " · Enter" } else { "" }
                            )),
                    )
                    .child(
                        div()
                            .id("device-cancel")
                            .cursor_pointer()
                            .rounded(px(6.))
                            .p(px(8.))
                            .hover(|el| el.bg(rgb(0x393631)))
                            .when(code.focus == Choice::Cancel, |el| el.bg(rgb(0x49453f)))
                            .on_click(move |_, _, cx| act(chip, Choice::Cancel, cx))
                            .child(format!("{} · Esc", tr("ui-cancel"))),
                    ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::{Choice, Code};

    #[test]
    fn enter_copies_then_focuses_the_browser_and_allows_copying_again() {
        let mut code = Code::new(String::new(), String::new(), String::new());
        assert_eq!(code.focus, Choice::Copy);
        code.copied();
        assert_eq!(code.focus, Choice::Open);
        code.advance(true);
        assert_eq!(code.focus, Choice::Cancel);
        code.advance(true);
        assert_eq!(code.focus, Choice::Copy);
        code.advance(false);
        assert_eq!(code.focus, Choice::Cancel);
    }
}
