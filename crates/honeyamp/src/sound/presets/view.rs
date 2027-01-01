use std::ops::Range;

use gpui::{
    Context, Div, ElementId, FontWeight, MouseButton, Stateful, Window, div, prelude::*, px, svg, uniform_list,
};
use honeyamp_core::sound::EqMode;
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::{Kbd, Tooltip, button_surface, focus_fade, palette},
    icon::{Icon, icon},
    motion::Clock,
    theme::{radius, tabular, text},
    tint::{Palette, mix},
};

use super::{Action, Browser, Data, Filter, Focus, Item, ROW, SoundWindow};
use crate::sound::plot;

const HEADPHONES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"
    stroke="white" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
    <path d="M3 16v-4a9 9 0 0 1 18 0v4M3 16a3 3 0 0 1 3-3h1v8H6a3 3 0 0 1-3-3Zm18 0a3 3 0 0 0-3-3h-1v8h1a3 3 0 0 0 3-3Z"/></svg>"#;
const DELETE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"
    stroke="white" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
    <path d="M3 6h18M9 3h6M6 6l1 15h10l1-15M10 10v7m4-7v7"/></svg>"#;

fn row(gap: f32) -> Div {
    div().flex().items_center().min_w_0().gap(px(gap))
}

impl Browser {
    pub(in crate::sound) fn render(
        &mut self,
        data: &Data<'_>,
        reserved: f32,
        window: &mut Window,
        cx: &mut Context<SoundWindow>,
    ) -> Div {
        let size = crate::sound::view::sheet_size(window);
        let gap = if size.height < px(388.) { 5. } else { 10. };
        // Leave the search, filters and file actions visible above and below whole results.
        let rows = (f32::from(size.height) - reserved - 36. - 128. - 4. * gap) / ROW;
        let height = rows.floor().clamp(1., 5.) * ROW;
        if self.results.sync(data) || self.height != height {
            self.height = height;
            self.reveal();
        }
        if self.focus == Focus::Fetch && !self.results.can_fetch()
            || self.focus == Focus::Delete && !matches!(self.results.selected(), Some(Item::Mine(_)))
            || self.focus == Focus::List && self.results.visible.is_empty()
        {
            self.focus(Focus::Search, window, cx);
        }
        let p = palette(window, cx);
        let count = self.results.visible.len();
        let header = row(9.)
            .h(px(30.))
            .child(
                div()
                    .text_size(px(text::TITLE.size))
                    .line_height(px(text::TITLE.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("sound-presets")),
            )
            .child(div().flex_1())
            .when(size.width >= px(336.), |header| {
                let mut keys = super::result_keys(&crate::app::state(cx).config.keymap).peekable();
                if keys.peek().is_none() {
                    return header;
                }
                header.child(
                    row(5.)
                        .flex_none()
                        .text_color(p.text_2)
                        .text_size(px(text::SMALL.size))
                        .children(keys.map(|key| Kbd::new(crate::main_window::key_sheet::chord_text(&key))))
                        .when(size.width >= px(400.), |r| r.child(tr("ui-select"))),
                )
            })
            .child(
                self.button("preset-close", Focus::Close, p, window, cx)
                    .w(px(29.))
                    .tooltip(|_, cx| Tooltip::view(tr("ui-close"), cx))
                    .child(icon(Icon::Close, 16., p.text_2)),
            );
        let mut filters = row(5.).h(px(29.));
        for (index, filter) in Filter::ALL.into_iter().enumerate() {
            filters = filters.child(
                self.button(("preset-filter", index), Focus::Filter(filter), p, window, cx)
                    .px(px(9.))
                    .child(div().min_w_0().truncate().child(filter.label())),
            );
        }
        let mut list = div().w_full().h(px(height)).overflow_hidden().rounded(px(radius::ROW));
        if count == 0 {
            let label = if data.loading {
                tr("ui-searching")
            } else if self.results.filter == Filter::AutoEq && self.results.can_fetch() {
                tr("sound-search")
            } else {
                tr("sound-no-match")
            };
            list = list.flex().items_center().justify_center().text_color(p.text_2).child(label);
        } else {
            let clock = Clock::global(cx);
            let slide = self.motion.sample(clock, clock.now(), window.scale_factor());
            if slide.is_some() {
                honeyamp_ui::debug::animate(window, cx, "preset list");
            }
            // Keep one highlight in the viewport even when the new row is still
            // outside the range mounted by the virtual list.
            let cursor = self.results.selected as f32 * ROW + slide.unwrap_or_default();
            let y = cursor + f32::from(self.motion.handle.offset().y);
            let highlight = div()
                .absolute()
                .top(px(y + 1.))
                .w_full()
                .h(px(ROW - 2.))
                .rounded(px(radius::ROW))
                .bg(p.accent_wash(0.12))
                // The layout rounds the inset before the outline expands it.
                // Keep both sides inside the list's clip at fractional scales.
                .border(px(2.))
                .border_color(p.white(0.))
                .when(self.focus == Focus::List, |d| d.child(self.cursor.marker()));
            let wheel = self.motion.clone();
            list = list.relative().child(highlight).child(
                uniform_list(
                    "preset-results",
                    count,
                    cx.processor(move |view, range: Range<usize>, window, cx| {
                        let Some(browser) = &view.browser else { return Vec::new() };
                        range.filter_map(|index| browser.result(index, cursor, view.rate, p, window, cx)).collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .on_scroll(move |_, _, _| wheel.stop())
                .size_full(),
            );
        }
        div()
            .track_focus(&self.handle)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(gap))
            .text_color(p.text)
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .font_features(tabular())
            .child(header)
            .child(self.search_box(p, cx))
            .child(filters)
            .child(list)
            .child(self.footer(p, window, cx))
            .child(self.cursor.overlay(
                (self.focus, (self.focus == Focus::Delete).then_some(self.results.selected)),
                if self.focus == Focus::Search { radius::COVER_SMALL } else { radius::ROW },
                1.5,
                p.accent,
            ))
    }

    fn search_box(&self, p: Palette, cx: &mut Context<SoundWindow>) -> Stateful<Div> {
        row(9.)
            .id("preset-search")
            .h(px(38.))
            .px(px(11.))
            .bg(p.black(0.23))
            .rounded(px(radius::COVER_SMALL))
            .border(px(1.5))
            .border_color(p.line)
            .when(self.focus == Focus::Search, |d| d.child(self.cursor.marker()))
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .child(icon(Icon::Search, 16., p.text_2))
            .child(div().flex_1().min_w_0().child(self.input.clone()))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| {
                    if let Some(browser) = &mut view.browser {
                        browser.focus(Focus::Search, window, cx);
                    }
                }),
            )
            .when(!self.input.read(cx).text().is_empty(), |field| {
                field.child(
                    div()
                        .id("preset-clear")
                        .cursor_pointer()
                        .tooltip(|_, cx| Tooltip::view(tr("ui-clear-filter"), cx))
                        .child(icon(Icon::Close, 14., p.text_2))
                        .on_click(cx.listener(|view, _, window, cx| {
                            if let Some(browser) = &mut view.browser {
                                browser.input.update(cx, |input, cx| input.set_text("", window, cx));
                                browser.search(cx);
                                browser.focus(Focus::Search, window, cx);
                            }
                        })),
                )
            })
    }

    fn footer(&self, p: Palette, window: &mut Window, cx: &mut Context<SoundWindow>) -> Div {
        let mut bar = row(6.).h(px(31.));
        for (id, focus) in [("sound-import", Focus::Import), ("sound-export", Focus::Export)] {
            bar = bar.child(
                self.button(id, focus, p, window, cx).px(px(10.)).child(div().min_w_0().truncate().child(tr(id))),
            );
        }
        if self.results.can_fetch() {
            bar = bar.child(div().flex_1());
            bar = bar.child(
                self.button("preset-fetch", Focus::Fetch, p, window, cx)
                    .px(px(10.))
                    .text_color(p.accent_soft)
                    .child(div().min_w_0().truncate().child(tr("sound-directory"))),
            );
        } else {
            let label = if self.results.loading { tr("ui-searching").to_owned() } else { self.results.device.clone() };
            bar = bar.child(div().flex_1().min_w_0().truncate().text_right().text_color(p.text_2).child(label));
        }
        bar
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        focus: Focus,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<SoundWindow>,
    ) -> Stateful<Div> {
        let id = id.into();
        let selected = focus == Focus::Filter(self.results.filter);
        let amount = focus_fade(id.clone(), selected, window, cx);
        let fill = mix(p.white(0.045), p.accent_wash(0.16), amount);
        button_surface(id, fill, mix(p.white(0.1), p.accent_wash(0.24), amount), window, cx)
            .flex()
            .items_center()
            .justify_center()
            .h(px(29.))
            .min_w_0()
            .rounded(px(radius::ROW))
            .border(px(1.5))
            .border_color(p.white(0.))
            .when(self.focus == focus, |d| d.child(self.cursor.marker()))
            .text_color(mix(p.text_2, p.accent_soft, amount))
            .whitespace_nowrap()
            .on_click(cx.listener(move |view, _, window, cx| {
                let Some(browser) = &mut view.browser else { return };
                let action = browser.activate(focus, window, cx);
                view.browser_action(action, window, cx);
            }))
    }

    fn result(
        &self,
        index: usize,
        cursor: f32,
        rate: u32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<SoundWindow>,
    ) -> Option<Div> {
        let results = &self.results;
        let item = *results.visible.get(index)?;
        let selected = index == results.selected;
        let distance = (cursor - index as f32 * ROW).abs();
        let amount = (1. - distance / ROW).max(0.);
        let title_color = mix(p.text, p.accent_soft, amount);
        let preview = |preset: &super::Preset, source: Filter| {
            let mode = if preset.mode == EqMode::Graphic { tr("sound-graphic") } else { tr("sound-parametric") };
            let mut info = format!("{} · {mode}", source.label());
            if preset.chain.is_some() {
                info.push_str(" · ");
                info.push_str(tr("sound-chain"));
            }
            (preset.name.clone(), info, plot::preview(&preset.eq.bands, rate, p).into_any_element())
        };
        let (title, subtitle, image) = match item {
            Item::Model(i) => {
                let model = &results.models[i];
                let color = if results.recognized[i] { p.accent } else { p.text_2 };
                let icon = svg().data(HEADPHONES).size(px(19.)).text_color(color);
                (model.name.clone(), format!("AutoEq · {}", model.source), icon.into_any_element())
            }
            Item::Mine(i) => preview(&results.mine[i], Filter::Mine),
            Item::BuiltIn(i) => preview(&results.built_in[i], Filter::BuiltIn),
        };
        let remote = matches!(item, Item::Model(_));
        let active = !remote && title == results.current;
        let disabled = remote && results.loading;
        let detail = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .flex_1()
            .min_w_0()
            .child(div().truncate().text_size(px(text::BODY.size)).font_weight(FontWeight::MEDIUM).child(title))
            .child(div().truncate().text_color(p.text_2).text_size(px(11.5)).child(subtitle));
        let mine = matches!(item, Item::Mine(_));
        let show_delete_key =
            mine && amount > 0. && super::delete_shortcut(self.focus, &crate::app::state(cx).config.keymap).is_some();
        let delete_key = || {
            div()
                .flex_none()
                .opacity(amount)
                .child(Kbd::new(crate::main_window::key_sheet::chord_text(&super::DELETE_PRESET)))
        };
        let choice = button_surface(("preset-choice", index), p.white(0.), p.white(0.055), window, cx)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h_full()
            .gap(px(10.))
            .px(px(9.))
            .rounded(px(radius::ROW))
            .text_color(title_color)
            .child(row(0.).flex_none().w(px(42.)).justify_center().child(image))
            .child(detail)
            .when(active, |row| row.child(div().text_color(p.accent).child("✓")))
            // Keep the title and checkmark still. Only the visible key expands the bin's click target.
            .when(mine && !show_delete_key, |row| row.child(delete_key().invisible()))
            .when(remote, |row| row.child(icon(Icon::ArrowDown, 14., p.text_3)))
            .when(matches!(item, Item::Model(i) if results.recognized[i]), |row| {
                row.tooltip(|_, cx| Tooltip::view(tr("sound-model"), cx))
            })
            .when(disabled, |row| row.opacity(0.45))
            .when(!disabled, |row| {
                row.on_click(cx.listener(move |view, _, window, cx| {
                    let Some(browser) = &mut view.browser else { return };
                    if browser.results.visible.get(index) != Some(&item) {
                        return;
                    }
                    browser.motion.stop();
                    browser.results.select(index);
                    let action = browser.results.choose();
                    view.browser_action(action, window, cx);
                }))
            });
        let mut result =
            row(3.).w_full().h_full().rounded(px(radius::ROW)).border(px(1.5)).border_color(p.white(0.)).child(choice);
        if let Item::Mine(i) = item {
            let name = results.mine[i].name.clone();
            result = result.child(
                button_surface(("preset-delete", index), p.white(0.), p.white(0.1), window, cx)
                    .h(px(30.))
                    .px(px(6.))
                    .gap(px(10.))
                    .mr(px(6.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::ROW))
                    .border(px(1.5))
                    .border_color(p.white(0.))
                    .when(selected && self.focus == Focus::Delete, |d| d.child(self.cursor.marker()))
                    .tooltip(|_, cx| Tooltip::view(tr("sound-delete"), cx))
                    .when(show_delete_key, |d| d.child(delete_key()))
                    .child(svg().data(DELETE).size(px(15.)).text_color(p.text_2))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.browser_action(Action::Delete(name.clone()), window, cx);
                    })),
            );
        }
        Some(div().h(px(ROW)).py(px(1.)).child(result))
    }
}
