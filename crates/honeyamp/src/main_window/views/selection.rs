//! The action bar below a visual selection. Its height comes out of the grid's
//! viewport so even the last track can scroll clear of the buttons.

use gpui::{App, Div, Entity, FontWeight, SharedString, Window, div, prelude::*, px};
use honeyamp_core::{command::Command, keymap::Context};
use honeyamp_ui::album_grid::{AlbumGrid, VisualCount};
use honeyamp_ui::controls::{Kbd, Tooltip, button_surface};
use honeyamp_ui::icon::{Icon, icon};
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::sized::sized;
use honeyamp_ui::theme::{Frame, radius, tabular, text};

use super::super::mouse::shortcut_hint;
use crate::dispatch::{self, Action, Origin};

const HEIGHT: f32 = 40.0;
const COUNT_FADE: Motion = Motion { seconds: 0.09, ..Motion::FADE };

pub(super) struct SelectionBar {
    /// Keep the last label in place while the bar slides out.
    last: Option<VisualCount>,
    outgoing: Option<(VisualCount, Tween)>,
    shown: Tween,
}

impl SelectionBar {
    pub(super) fn new() -> Self {
        Self { last: None, outgoing: None, shown: Tween::fixed(0.0) }
    }

    pub(super) fn height(&self, now: Time) -> f32 {
        HEIGHT * self.shown.value(now)
    }

    fn change_count(&mut self, next: VisualCount, now: Time, clock: &Clock) -> Option<(VisualCount, f32)> {
        let last = self.last.replace(next);
        if clock.reduce_motion() {
            self.outgoing = None;
            return None;
        }
        if self.outgoing.is_some_and(|(_, fade)| fade.done(now)) {
            self.outgoing = None;
        }
        if let Some(last) = last.filter(|last| *last != next) {
            // A reversal starts from the opacity already on screen. During key
            // repeat keep at most two labels and never queue intermediate counts.
            let opacity = self.outgoing.map_or(1.0, |(_, fade)| 1.0 - fade.value(now));
            self.outgoing = (opacity > 0.0).then(|| (last, clock.tween_at(now, opacity, 0.0, COUNT_FADE)));
        }
        self.outgoing.map(|(count, fade)| (count, fade.value(now)))
    }

    pub(super) fn render(&mut self, grid: &Entity<AlbumGrid>, frame: &Frame, window: &Window, cx: &App) -> Option<Div> {
        let current = grid.read(cx).visual_count();
        let target = if current.is_some() { 1.0 } else { 0.0 };
        let now = frame.now;
        if self.shown.target() != target {
            let motion = if current.is_some() { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
            self.shown =
                Clock::global(cx).tween_at(now, self.shown.value(now), target, Motion { moves: true, ..motion });
        }
        if self.shown.done(now) && current.is_none() {
            self.last = None;
            self.outgoing = None;
        }
        let selection = current.or(self.last)?;
        let outgoing = self.change_count(selection, now, Clock::global(cx));
        if !self.shown.done(now) || outgoing.is_some() {
            honeyamp_ui::debug::animate(window, cx, "selection bar");
        }
        let shown = self.shown.value(now);
        let grid = grid.clone();
        let palette = frame.palette;
        let font = gpui::font(frame.font.clone());
        let bar = sized(move |bounds, window, cx| {
            let width = f32::from(bounds.size.width);
            let context = if selection.tracks { Context::Album } else { Context::Grid };
            let play = if selection.tracks { Command::PlayAlbum } else { Command::PlaySelection };
            let actions = [
                ("selection-play", "Play", play, Some(Icon::Play)),
                ("selection-next", "Play next", Command::PlayNext, Some(Icon::Next)),
                ("selection-add", "Add to queue", Command::QueueAdd, None),
                ("selection-cancel", "Cancel selection", Command::Close, Some(Icon::Close)),
            ]
            .map(|(id, label, command, glyph)| {
                let hint = shortcut_hint(cx, context, &command);
                (id, label, command, glyph, hint)
            });
            // Reserve room for all shortcuts together. Long custom sequences
            // remain available in the tooltips at every width.
            let hint_room: f32 = actions
                .iter()
                .filter_map(|(_, _, _, _, hint)| hint.as_ref())
                .map(|hint| {
                    let run = gpui::TextRun {
                        len: hint.len(),
                        font: font.clone(),
                        color: palette.text_3.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(hint.clone(), px(text::TINY.size), &[run], None);
                    6.0 + f32::from(line.width).ceil()
                })
                .sum();
            let compact = width < 365.0;
            let hints = width >= 440.0 + hint_room;
            let mut row = div()
                .w(bounds.size.width)
                .h(px(HEIGHT))
                .flex()
                .items_center()
                .gap(px(4.0))
                .pl(px(if compact { 8.0 } else { 12.0 }))
                .pr(px(5.0))
                .rounded(px(radius::COVER))
                .border_1()
                .border_color(palette.line)
                .bg(palette.glass_dense)
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .child(summary(selection, outgoing, width >= 440.0).text_color(palette.accent_soft));
            for (id, label, command, glyph, hint) in actions {
                let tooltip =
                    SharedString::from(hint.as_ref().map_or_else(|| label.to_owned(), |key| format!("{label}  {key}")));
                let grid = grid.clone();
                let close = command == Command::Close;
                let rest = if glyph == Some(Icon::Play) { 0.12 } else { 0.0 };
                let color = if close { palette.text_2 } else { palette.text };
                let button = button_surface(id, palette.white(rest), palette.white(rest + 0.1), window, cx)
                    .h(px(28.0))
                    .min_w(px(28.0))
                    .px(px(if compact || close { 6.0 } else { 9.0 }))
                    .flex_none()
                    .flex()
                    .gap(px(6.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::ROW))
                    .text_color(color)
                    .tooltip(move |_, cx| Tooltip::view(tooltip.clone(), cx))
                    .on_click(move |_, _, cx| {
                        // The fading bar must never act on the ordinary grid cursor.
                        if current.is_some() && grid.read(cx).visual_count() == Some(selection) {
                            dispatch::post(Action::Command(command.clone()), Origin::Window, cx);
                        }
                    });
                let button = if compact || close {
                    match glyph {
                        Some(glyph) => button.child(icon(glyph, 14.0, color)),
                        None => button.text_size(px(18.0)).child("+"),
                    }
                } else {
                    button.child(label)
                };
                row = row
                    .child(button.when_some(hint.filter(|_| hints), |button, key| button.child(Kbd::new(key).bare())));
            }
            row.into_any_element()
        });
        Some(div().flex_none().w_full().h(px(self.height(now))).overflow_hidden().opacity(shown).child(bar))
    }
}

fn summary(current: VisualCount, outgoing: Option<(VisualCount, f32)>, wide: bool) -> Div {
    // Tabular digits let the words stay put unless their position or spelling changes.
    let fixed = outgoing.is_none_or(|(old, _)| {
        old.extending == current.extending
            && old.tracks == current.tracks
            && (old.count == 1) == (current.count == 1)
            && old.count.checked_ilog10() == current.count.checked_ilog10()
    });
    let label = |selection: VisualCount, opacity: f32, incoming: bool| {
        let unit = if selection.tracks { "track" } else { "album" };
        let plural = if selection.count == 1 { "" } else { "s" };
        let selected = if selection.extending {
            " · Range"
        } else if wide {
            " selected"
        } else {
            ""
        };
        let digits = div().flex_none().opacity(opacity).child(selection.count.to_string());
        div().flex().gap(px(3.0)).child(digits).when(incoming || !fixed, |row| {
            row.child(
                div()
                    .min_w_0()
                    .truncate()
                    .opacity(if fixed { 1.0 } else { opacity })
                    .child(format!("{unit}{plural}{selected}")),
            )
        })
    };
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular())
        .when_some(outgoing, |row, (old, alpha)| row.child(label(old, alpha, false).absolute().inset_0()))
        .child(label(current, outgoing.map_or(1.0, |(_, alpha)| 1.0 - alpha), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_reversal_preserves_opacity_and_reduced_motion_settles_at_once() {
        let mut clock = Clock::new();
        let mut bar = SelectionBar::new();
        let one = VisualCount { extending: false, tracks: false, count: 1 };
        let two = VisualCount { count: 2, ..one };
        let start = Time(0.0);
        assert_eq!(bar.change_count(one, start, &clock), None);
        assert_eq!(bar.change_count(two, start, &clock), Some((one, 1.0)));
        let now = start.after(0.02);
        let (_, opacity) = bar.change_count(two, now, &clock).unwrap();
        assert!(opacity > 0.0 && opacity < 1.0);
        assert_eq!(bar.change_count(one, now, &clock), Some((two, 1.0 - opacity)));
        assert_eq!(bar.change_count(one, now.after(COUNT_FADE.seconds), &clock), None);
        clock.set_reduce_motion(true);
        assert_eq!(bar.change_count(two, now.after(1.0), &clock), None);
    }
}
