//! Only the login worker can show a user code. The private polling code stays in core.
use super::{Directory, Ordering, Running};
use gpui::{prelude::*, *};
use honeyamp_i18n::tr;

pub(super) struct Code {
    value: String,
    plugin: String,
    copied: bool,
}

impl Code {
    pub(super) fn new(value: String, plugin: String) -> Self {
        Self { value, plugin, copied: false }
    }
}

fn active(cx: &App) -> Option<(&Running, &Code)> {
    cx.try_global::<Directory>()?
        .background
        .running
        .values()
        .filter(|run| !run.stop.load(Ordering::Acquire))
        .filter_map(|run| Some((run, run.device.as_ref()?)))
        .max_by_key(|(run, _)| run.chip)
}

fn act(chip: u64, cancel: bool, cx: &mut App) {
    let Some(run) = cx
        .default_global::<Directory>()
        .background
        .running
        .values_mut()
        .find(|r| r.chip == chip && !r.stop.load(Ordering::Acquire))
    else {
        return;
    };
    let Some(code) = &mut run.device else { return };
    if cancel {
        run.stop.store(true, Ordering::Release);
        run.device = None;
    } else {
        code.copied = true;
        let text = code.value.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    cx.defer(super::refresh);
}

// Intercept before the focused input. Leaving focus in place also restores it on expiry.
pub(crate) fn key(key: &Keystroke, cx: &mut App) -> bool {
    let Some((run, _)) = active(cx) else { return false };
    let chip = run.chip;
    match key.key.as_str() {
        "escape" => act(chip, true, cx),
        "enter" | "space" | "c" => act(chip, false, cx),
        _ => {}
    }
    true
}

pub(crate) fn overlay(cx: &App) -> Option<Div> {
    let (run, code) = active(cx)?;
    let chip = run.chip;
    let copy = div()
        .id("device-copy")
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .rounded(px(10.))
        .p(px(14.))
        .bg(rgb(0x393631))
        .hover(|el| el.bg(rgb(0x49453f)))
        .on_click(move |_, _, cx| act(chip, false, cx))
        .child(
            div()
                .text_size(px(if code.value.len() > 12 { 24. } else { 32. }))
                .font_weight(FontWeight::BOLD)
                .child(code.value.clone()),
        )
        .child(if code.copied { tr("card-clipboard").to_owned() } else { format!("{} · Enter", tr("platform-copy")) });
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(Rgba { a: 0.6, ..rgb(0) })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.))
                    .p(px(24.))
                    .rounded(px(16.))
                    .bg(rgb(0x242321))
                    .text_color(rgb(0xfaf8f5))
                    .text_size(px(14.))
                    .child(format!("{} · {}", code.plugin, tr("plugins-device-code")))
                    .child(copy)
                    .child(
                        div()
                            .id("device-cancel")
                            .cursor_pointer()
                            .rounded(px(6.))
                            .p(px(8.))
                            .hover(|el| el.bg(rgb(0x393631)))
                            .on_click(move |_, _, cx| act(chip, true, cx))
                            .child(format!("{} · Esc", tr("ui-cancel"))),
                    ),
            ),
    )
}
