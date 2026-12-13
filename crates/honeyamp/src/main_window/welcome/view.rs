//! Rendering and pointer input for the setup card.

use std::sync::Arc;

use gpui::{
    Context, Div, Entity, FontWeight, MouseButton, RenderImage, Rgba, SharedString, Stateful, Window, div, img,
    prelude::*, px, rgb,
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Motion},
    scrollbar,
    theme::{self, Frame},
    tint::mix,
};

use super::{Control, MainWindow, Page, Picker, Welcome};
use crate::main_window::about::{about_icon, opening_flare};

const GOLD: u32 = 0xf4b84a;
const INK: u32 = 0xfbf7f4;
const DIM: u32 = 0xb8b5b1;
const DARK: u32 = 0x211708;

fn white(a: f32) -> Rgba {
    Rgba { a, ..rgb(0xffffff) }
}

fn warm(a: f32) -> Rgba {
    Rgba { a, ..rgb(0xfadfa8) }
}

fn row() -> Div {
    div().flex().items_center()
}

fn column() -> Div {
    div().flex().flex_col()
}

fn group() -> Div {
    column().flex_none().rounded(px(14.0)).border_1().border_color(white(0.09)).bg(white(0.043)).overflow_hidden()
}

fn small() -> Div {
    div().text_size(px(12.0)).line_height(px(17.0)).text_color(rgb(DIM))
}

fn keycap(text: impl Into<SharedString>) -> Div {
    row()
        .flex_none()
        .justify_center()
        .h(px(20.0))
        .min_w(px(19.0))
        .px(px(5.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(white(0.13))
        .bg(white(0.055))
        .text_size(px(11.0))
        .line_height(px(15.0))
        .text_color(rgb(0xfff4db))
        .child(text.into())
}

fn movement() -> Div {
    row().gap(px(4.0)).children(["h", "j", "k", "l"].map(keycap))
}

fn search_keys(chord: &str) -> Div {
    let mut keys = row().gap(px(4.0));
    let mut rest = chord;
    for (symbol, label) in [("⌃", "⌃"), ("⌥", "⌥ Option"), ("⇧", "⇧"), ("⌘", "⌘")] {
        if let Some(tail) = rest.strip_prefix(symbol) {
            keys = keys.child(keycap(label));
            rest = if tail == "+" { tail } else { tail.strip_prefix('+').unwrap_or(tail) };
        }
    }
    while let Some((modifier, tail)) = rest.split_once('+') {
        if modifier.is_empty() {
            break;
        }
        keys = keys.child(keycap(modifier.to_owned()));
        rest = tail;
    }
    keys.child(keycap(if rest == "space" { "Space".to_owned() } else { rest.to_owned() }))
}

fn help() -> Div {
    small()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .flex_none()
        .pb(px(15.0))
        .text_size(px(11.0))
        .child(movement())
        .child(tr("welcome-move"))
        .child(keycap("Enter").ml(px(6.0)))
        .child(tr("ui-select"))
}

struct Card<'a> {
    state: &'a Welcome,
    entity: Entity<MainWindow>,
    image: Option<Arc<RenderImage>>,
    display_font: SharedString,
    narrow: bool,
}

impl Card<'_> {
    fn focused(&self, control: Control) -> bool {
        !self.state.mouse && self.state.picker.is_none() && self.state.cursor == control
    }

    fn button(&self, control: Control) -> Stateful<Div> {
        let entity = self.entity.clone();
        let active = self.focused(control);
        let primary = control == Control::Primary;
        let outlined = active && !primary;
        let hover = if primary { rgb(0xffcb6a) } else { white(0.095) };
        row()
            .id(SharedString::from(format!("setup-{control:?}")))
            .cursor_pointer()
            .gap(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(white(0.0))
            .when(outlined, |button| button.relative().child(self.state.motion.marker()))
            .when(self.state.mouse, |button| button.hover(move |style| style.bg(hover)))
            .on_click(move |_, _, cx| {
                entity.update(cx, |this, cx| {
                    if let Some(state) = this.welcome.as_mut() {
                        state.mouse = true;
                        if let Some(action) = state.activate(control) {
                            this.welcome_action(action, cx);
                        }
                        cx.notify();
                    }
                });
            })
    }

    fn logo(&self, side: f32, flare: f32) -> Div {
        row()
            .relative()
            .flex_none()
            .size(px(side))
            .justify_center()
            .when(side > 40.0, |logo| {
                logo.child(div().absolute().size(px(side * 0.79)).rounded(px(side * 0.19)).shadow(theme::glow(
                    warm(0.36 + 0.48 * flare),
                    side * (0.23 + 0.13 * flare),
                    1.0 + side * 0.14 * flare,
                )))
            })
            .when_some(self.image.clone(), |logo, image| logo.child(img(image).size(px(side))))
    }

    fn title(&self, key: &'static str, size: f32) -> Div {
        let size = if self.narrow { size.min(23.0) } else { size };
        div()
            .font_family(self.display_font.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(size))
            .line_height(px(size * 1.23))
            .child(tr(key))
    }

    fn language(&self) -> Div {
        let hero = self.state.page == Page::Start;
        let bounds = self.state.language_bounds.clone();
        let menu = self.state.picker.is_some();
        let button = self
            .button(Control::Language)
            .px(px(if hero { 14.0 } else { 8.0 }))
            .h(px(if hero { 42.0 } else { 34.0 }))
            .when(hero, |button| {
                // A globe with one meridian and the equator.
                let globe = row()
                    .size(px(16.0))
                    .relative()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(GOLD))
                    .child(div().absolute().w(px(7.0)).h(px(14.0)).rounded_full().border_1().border_color(rgb(GOLD)))
                    .child(div().w_full().h(px(1.0)).bg(rgb(GOLD)));
                button
                    .bg(white(0.045))
                    .text_size(px(14.0))
                    .when(!self.focused(Control::Language), |button| button.border_color(white(0.125)))
                    .child(globe)
                    .child(format!("{} · {}", tr("platform-language"), self.state.language.name()))
            })
            .when(!hero, |button| button.text_color(rgb(DIM)).child(self.state.language.name()))
            .child(keycap("g"))
            .when(hero, |button| button.child(icon(Icon::ChevronDown, 14.0, rgb(DIM))));
        row()
            .on_children_prepainted(move |children, window, _| {
                if let Some(&next) = children.first()
                    && bounds.replace(next) != next
                    && menu
                {
                    window.refresh();
                }
            })
            .child(button)
    }

    fn header(&self) -> Div {
        let brand = matches!(self.state.page, Page::Library | Page::Network);
        let dots = row().justify_center().gap(px(6.0)).children(
            [Page::Start, Page::Library, Page::Network, Page::Ready].map(|page| {
                let active = self.state.motion.value(format!("step-{page:?}"), page == self.state.page);
                div().rounded_full().w(px(5.0 + 13.0 * active)).h(px(5.0)).bg(mix(white(0.25), rgb(GOLD), active))
            }),
        );
        row()
            .h(px(53.0))
            .flex_none()
            .px(px(if self.narrow { 10.0 } else { 19.0 }))
            .when(brand, |header| {
                header.child(
                    row()
                        .flex_1()
                        .gap(px(6.0))
                        .text_size(px(if self.narrow { 13.0 } else { 15.0 }))
                        .child(self.logo(if self.narrow { 29.0 } else { 37.0 }, 0.0))
                        .child("honeyamp"),
                )
            })
            .when(!brand, |header| header.justify_center())
            .when(!brand || !self.narrow, |header| header.child(dots))
            .when(brand, |header| header.child(row().flex_1().justify_end().child(self.language())))
    }

    fn start(&self, flare: f32) -> Div {
        column()
            .items_center()
            .child(self.logo(120.0, flare))
            .child(self.title("welcome-title", 34.0).text_center().mt(px(9.0)).mb(px(26.0)))
            .child(self.language())
    }

    fn intro(&self, title: &'static str, subtitle: &'static str) -> Div {
        column()
            .child(self.title(title, 26.0))
            .child(div().mt(px(10.0)).mb(px(13.0)).text_color(rgb(DIM)).child(tr(subtitle)))
    }

    fn library(&self) -> Div {
        let state = self.state;
        let empty = state.folders.is_empty();
        let add = self
            .button(Control::Add)
            .bg(white(0.055))
            .when(!self.focused(Control::Add), |button| button.border_color(white(0.09)))
            .px(px(if empty { 20.0 } else { 11.0 }))
            .h(px(if empty { 43.0 } else { 35.0 }))
            .child(icon(Icon::Add, 13.0, rgb(INK)))
            .child(tr(if empty { "welcome-add" } else { "welcome-another" }));
        let content = if empty {
            group().child(row().justify_center().py(px(56.0)).child(add))
        } else {
            let rows = state.folders.iter().enumerate().map(|(index, path)| {
                let remove = Control::Remove(index);
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                row()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .h(px(62.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(white(0.0))
                    .child(icon(Icon::Folder, 20.0, rgb(GOLD)))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                            .child(small().truncate().child(path.display().to_string())),
                    )
                    .child(
                        self.button(remove)
                            .size(px(32.0))
                            .justify_center()
                            .bg(white(0.05))
                            .border_color(white(0.09))
                            .child(icon(Icon::Close, 14.0, rgb(INK))),
                    )
            });
            column()
                .child(
                    group().child(
                        div()
                            .id("setup-folders")
                            .max_h(px(186.0))
                            .overflow_y_scroll()
                            .track_scroll(&state.folders_scroll)
                            .children(rows),
                    ),
                )
                .child(row().mt(px(12.0)).child(add))
        };
        self.intro("welcome-library", "welcome-folders")
            .child(content)
            .child(small().mt(px(14.0)).child(tr("welcome-order")))
    }

    fn permission(&self, control: Control, title: &'static str, info: &'static str, indicator: Div) -> Div {
        let enabled = control == Control::Network || self.state.network;
        let label = column()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(small().mt(px(3.0)).child(tr(info)));
        let children = if control == Control::Network { [label, indicator] } else { [indicator, label] };
        let mut line = div().when(control != Control::Network, |line| line.border_t_1().border_color(white(0.085)));
        if control != Control::Network {
            line = line.opacity(0.64 + 0.36 * self.state.motion.value("network", enabled));
        }
        if enabled {
            line = line.child(
                self.button(control)
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .gap(px(12.0))
                    .when(self.focused(control), |button| button.bg(white(0.02)))
                    .children(children),
            );
        } else {
            line = line.child(row().px(px(13.0)).py(px(11.0)).gap(px(12.0)).children(children));
        }
        line
    }

    fn network(&self) -> Div {
        let online = self.state.network;
        let amount = self.state.motion.value("network", online);
        let switch = row()
            .flex_none()
            .w(px(34.0))
            .h(px(20.0))
            .px(px(2.0))
            .rounded_full()
            .bg(mix(rgb(0x555459), rgb(GOLD), amount))
            .child(div().relative().left(px(14.0 * amount)).size(px(16.0)).rounded_full().bg(mix(
                rgb(0xffffff),
                rgb(DARK),
                amount,
            )));
        let mut permissions =
            group().child(self.permission(Control::Network, tr("welcome-allow"), "welcome-updates", switch));
        for (index, (name, description)) in
            [("LRCLIB", "welcome-lyrics"), ("Artist Pictures", "welcome-pictures")].into_iter().enumerate()
        {
            let checked = online && self.state.grants[index];
            let amount = self.state.motion.value(format!("grant-{index}"), checked);
            let checkbox = row()
                .flex_none()
                .justify_center()
                .size(px(17.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(mix(white(0.42), rgb(GOLD), amount))
                .bg(mix(white(0.06), rgb(GOLD), amount))
                .text_color(rgb(DARK))
                .child(div().opacity(amount).relative().top(px(3.0 * (1.0 - amount))).child("✓"));
            permissions = permissions.child(self.permission(Control::Plugin(index), name, description, checkbox));
        }
        let bounds = self.state.permissions.clone();
        self.intro("welcome-network", "welcome-network-info")
            .child(permissions.on_children_prepainted(move |children, _, _| {
                if let Ok(rows) = children.try_into() {
                    bounds.set(rows);
                }
            }))
            .child(small().mt(px(14.0)).child(tr("welcome-revoke")))
    }

    fn ready(&self) -> Div {
        let mut keys = group().w_full().max_w(px(410.0));
        let mut first = true;
        for (label, caps) in [
            ("welcome-search", self.state.search.as_deref().map(search_keys)),
            ("welcome-command", Some(keycap(":"))),
            ("welcome-shortcut", Some(keycap("?"))),
            ("welcome-cursor", Some(movement())),
        ] {
            let Some(caps) = caps else { continue };
            keys = keys.child(
                row()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .when(!first, |line| line.border_t_1().border_color(white(0.09)))
                    .child(div().flex_1().min_w_0().child(tr(label)))
                    .child(caps),
            );
            first = false;
        }
        column()
            .items_center()
            .child(self.logo(72.0, 0.0))
            .child(self.title("welcome-ready", 28.0).text_center().mt(px(2.0)).mb(px(7.0)))
            .child(div().text_center().text_color(rgb(DIM)).mb(px(15.0)).child(tr("welcome-try")))
            .child(keys)
            .when(self.state.search.is_some(), |body| {
                body.child(small().mt(px(14.0)).text_center().child(tr("welcome-tip")))
            })
    }

    fn footer(&self, window: &Window, family: SharedString) -> Div {
        let state = self.state;
        let active = self.focused(Control::Primary);
        let gold = active || state.mouse;
        let amount = state.motion.value("primary", gold);
        let next = match state.page {
            Page::Ready => "welcome-open",
            Page::Network if state.network => "welcome-confirm",
            _ => "welcome-continue",
        };
        let size = if self.narrow { 11.0 } else { 13.0 };
        let mut font = gpui::font(family);
        font.weight = FontWeight::SEMIBOLD;
        let run = gpui::TextRun {
            len: tr(next).len(),
            font,
            color: rgb(INK).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text_width = window.text_system().shape_line(tr(next).into(), px(size), &[run], None).width;
        let padding = if self.narrow { 9.0 } else { 18.0 };
        let enter = state.page == Page::Ready && gold;
        let icon_amount = state.motion.dimension("primary-enter".into(), f32::from(enter));
        let width = f32::from(text_width).ceil() + 2.0 * (padding + 1.0) + if enter { 21.0 } else { 0.0 };
        let mut primary = self
            .button(Control::Primary)
            .relative()
            .overflow_hidden()
            .w(px(state.motion.dimension("primary-width".into(), width)))
            .h(px(37.0))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(mix(rgb(0x2b2b2e), rgb(GOLD), amount))
            .text_color(mix(rgb(INK), rgb(DARK), amount));
        for key in ["welcome-continue", "welcome-confirm", "welcome-open"] {
            let alpha = state.motion.dimension(key.into(), f32::from(next == key));
            if alpha > 0.5 {
                primary = primary.child(
                    row()
                        .absolute()
                        .inset_0()
                        .justify_center()
                        .whitespace_nowrap()
                        .opacity(2.0 * alpha - 1.0)
                        .child(tr(key))
                        .when(key == "welcome-open" && icon_amount > 0.0, |label| {
                            let glyph = icon(Icon::Enter, 13.0, rgb(DARK));
                            label.child(row().justify_end().w(px(21.0 * icon_amount)).opacity(icon_amount).child(glyph))
                        }),
                );
            }
        }
        let quiet = |control, label| {
            self.button(control)
                .h(px(37.0))
                .px(px(if self.narrow { 4.0 } else { 7.0 }))
                .gap(px(5.0))
                .text_color(rgb(DIM))
                .child(tr(label))
                .when(control == Control::Back, |button| button.child(keycap("Esc")))
        };
        row()
            .flex_none()
            .gap(px(5.0))
            .flex_wrap()
            .justify_end()
            .border_t_1()
            .border_color(white(0.09))
            .py(px(11.0))
            .px(px(if self.narrow { 7.0 } else { 16.0 }))
            .text_size(px(size))
            .when(state.back().is_some(), |footer| footer.child(quiet(Control::Back, "platform-back")))
            .child(div().flex_1())
            .when(state.page != Page::Ready, |footer| footer.child(quiet(Control::Skip, "welcome-skip")))
            .child(
                div()
                    .p(px(3.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(white(0.0))
                    .when(active, |button| button.relative().child(state.motion.marker()))
                    .child(primary),
            )
    }

    fn picker(&self, picker: &Picker, viewport: (f32, f32)) -> Div {
        let anchor = self.state.language_bounds.get();
        let width = f32::from(anchor.size.width).max(190.0).min((viewport.0 - 16.0).max(1.0));
        let left = (f32::from(anchor.right()) - width).min(viewport.0 - width - 8.0).max(8.0);
        let above = f32::from(anchor.top()) - 12.0;
        let below = viewport.1 - f32::from(anchor.bottom()) - 12.0;
        let up = below < 248.0 && above > below;
        let available = (if up { above } else { below }).clamp(80.0, 248.0);
        let content = 48.0 + picker.choices.len().max(1) as f32 * 30.0;
        let height = self.state.motion.dimension("language-height".into(), content.min(available)).min(available);
        let top = if up { f32::from(anchor.top()) - height - 4.0 } else { f32::from(anchor.bottom()) + 4.0 };
        let entity = self.entity.clone();
        let active = picker.editor.is_some();
        let amount = self.state.motion.value("language-search", active);
        let search = row()
            .relative()
            .h(px(32.0))
            .px(px(8.0))
            .mb(px(4.0))
            .rounded(px(7.0))
            .bg(white(0.05 + 0.04 * amount))
            .when_some(picker.editor.as_ref(), |field, (input, _)| {
                field.child(input.clone()).child(self.state.motion.marker())
            })
            .when(!active, |field| {
                let label = if picker.query.is_empty() { tr("ui-search") } else { &picker.query };
                field
                    .cursor_text()
                    .text_color(rgb(DIM))
                    .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
                    .child("/")
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        entity.update(cx, |this, cx| this.search_languages(window, cx));
                    })
            });
        let choices = picker.choices.iter().copied().enumerate().map(|(index, language)| {
            let entity = self.entity.clone();
            row()
                .id(("setup-language", index))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .when((active || !self.state.mouse) && index == picker.index, |item| {
                    item.relative().bg(white(0.08)).when(!active, |item| item.child(self.state.motion.marker()))
                })
                .when(self.state.mouse, |item| item.hover(|style| style.bg(white(0.07))))
                .child(language.name())
                .child(div().flex_1())
                .when(language == self.state.language, |item| item.text_color(rgb(GOLD)).child("✓"))
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(state) = this.welcome.as_mut() {
                            if let Some(picker) = &mut state.picker {
                                picker.blur(window, cx);
                            }
                            let action = state.choose(language);
                            this.welcome_action(action, cx);
                            cx.notify();
                        }
                    });
                })
        });
        let entity = self.entity.clone();
        let list_height = height - 48.0;
        let thumb =
            scrollbar::thumb(list_height, picker.choices.len() as f32 * 30.0, -f32::from(picker.scroll.offset().y));
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    if let Some(state) = this.welcome.as_mut() {
                        if let Some(mut picker) = state.picker.take() {
                            picker.blur(window, cx);
                        }
                        cx.notify();
                    }
                });
            }))
            .child(
                div()
                    .occlude()
                    .absolute()
                    .opacity(self.state.motion.value("menu", true))
                    .top(px(top + (if up { 4.0 } else { -4.0 }) * (1.0 - self.state.motion.value("menu", true))))
                    .left(px(left))
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(white(0.14))
                    .bg(rgb(0x262527))
                    .shadow(theme::drop_shadow(6.0, 24.0, 0.0, 0.54))
                    .p(px(5.0))
                    .child(search)
                    .child(
                        div()
                            .relative()
                            .h(px(list_height))
                            .child(
                                div()
                                    .id("setup-language-list")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&picker.scroll)
                                    .when(picker.choices.is_empty(), |list| {
                                        list.child(
                                            small()
                                                .size_full()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(tr("app-empty")),
                                        )
                                    })
                                    .children(choices),
                            )
                            .when_some(thumb, |menu, thumb| menu.child(scrollbar::bar(thumb, white(0.28)))),
                    ),
            )
    }
}

impl MainWindow {
    pub(in crate::main_window) fn welcome_element(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let scan = self.scan_bar(window, cx);
        let Some(state) = self.welcome.as_mut() else { return div() };
        state.motion.begin(window, cx);
        state.motion.layer(u8::from(state.picker.is_some()));
        let menu = state.motion.value("menu", state.picker.is_some());
        let frame = Frame::begin(window, cx);
        let image = about_icon(cx);
        ImageStore::track_option(cx, image.as_ref());
        let clock = Clock::global(cx);
        let opened = *state.opened.get_or_insert(frame.now);
        let entered = *state.entered.get_or_insert(frame.now);
        let opening = clock.tween_at(opened, 0.0, 1.0, Motion::REFLOW);
        let shown = if let Some(start) = state.closing {
            let fade = clock.tween_at(start, opening.value(start), 0.0, Motion { seconds: 0.15, ..Motion::REFLOW });
            let alpha = fade.value(frame.now);
            if alpha <= 0.0 {
                self.welcome = None;
                return div();
            }
            alpha
        } else {
            opening.value(frame.now)
        };
        let progress = clock.tween_at(entered, 0.0, 1.0, Motion { seconds: 0.2, ..Motion::REFLOW }).value(frame.now);
        state.motion.opacity(if state.picker.is_some() { menu } else { shown });
        state.motion.align_while_sliding(shown < 1.0 || progress < 1.0 || (state.picker.is_some() && menu < 1.0));
        let flare = if state.page == Page::Start && opened == entered {
            opening_flare(frame.now.since(opened), clock.reduce_motion())
        } else {
            None
        };
        let breathing = state.page == Page::Start && !clock.reduce_motion() && !honeyamp_ui::power::still(cx);
        let breath = if breathing {
            let phase = frame.now.since(entered) * std::f32::consts::TAU / 8.0;
            0.45 * (1.0 - phase.cos())
        } else {
            0.0
        };
        if state.closing.is_some() || shown < 1.0 || progress < 1.0 || flare.is_some() {
            honeyamp_ui::debug::animate(window, cx, "setup");
        } else if breathing {
            honeyamp_ui::debug::animate_at(window, cx, "setup glow", honeyamp_ui::power::Pace::Visual);
        }
        let slide = if opened == entered {
            0.0
        } else if state.backwards {
            -12.0
        } else {
            12.0
        };
        let size = window.viewport_size();
        let viewport = (f32::from(size.width), f32::from(size.height));
        let width = (viewport.0 - 20.0).clamp(1.0, 615.0);
        let height = (viewport.1 - 20.0).clamp(1.0, 600.0);
        let card = Card { state, entity: cx.entity(), image, display_font: frame.display_font, narrow: width < 500.0 };
        let hero = matches!(state.page, Page::Start | Page::Ready);
        let mut shadow = theme::drop_shadow(12.0, 50.0, 0.0, 0.72);
        if hero {
            shadow.extend(theme::glow(warm(0.10), 19.0, 0.0));
        }
        let body = match state.page {
            Page::Start => card.start(breath + (1.0 - breath) * flare.unwrap_or_default()),
            Page::Library => card.library(),
            Page::Network => card.network(),
            Page::Ready => card.ready(),
        };
        // Keep the logo glow and step dots in the same clip on the first page.
        let start = state.page == Page::Start;
        let content = column()
            .min_h(gpui::relative(1.0))
            .relative()
            .when(start, |content| content.child(card.header().absolute().top_0().left_0().w_full()))
            .justify_center()
            .px(px(width * 0.05))
            .pt(px(if start { 65.0 } else { 12.0 }))
            .pb(px(22.0))
            .child(body.relative().left(px(slide * (1.0 - progress))).opacity(progress));
        let popup = column()
            .w(px(width))
            .h(px(height))
            .relative()
            .top(px(9.0 * (1.0 - shown)))
            .opacity(shown)
            .rounded(px(18.0))
            .border_1()
            .border_color(white(0.19))
            .shadow(shadow)
            .bg(rgb(if hero { 0x171719 } else { 0x1b1b1d }))
            .when(!start, |popup| popup.child(card.header()))
            .child(
                div()
                    .id("setup-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&state.body_scroll)
                    .child(content),
            )
            .when_some(state.error.clone(), |popup, error| {
                popup.child(small().text_center().text_color(rgb(GOLD)).px(px(14.0)).pb(px(6.0)).child(error))
            })
            .child(div().flex_none().h(px(32.0)).px(px(width * 0.05)).children(scan))
            .child(help())
            .child(card.footer(window, frame.font.clone()));
        row()
            .absolute()
            .inset_0()
            .occlude()
            .justify_center()
            .bg(Rgba { a: 0.48 * shown, ..rgb(0) })
            .font_family(frame.font)
            .text_color(rgb(INK))
            .text_size(px(13.0))
            .line_height(px(19.0))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.welcome.as_mut().is_some_and(|state| state.pointer(event.position, false)) {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    window.prevent_default();
                    if this.welcome.as_mut().is_some_and(|state| state.pointer(event.position, true)) {
                        cx.notify();
                    }
                }),
            )
            .child(popup)
            .when_some(state.picker.as_ref(), |overlay, picker| overlay.child(card.picker(picker, viewport)))
            .child(state.motion.overlay())
    }
}
