//! Rendering and pointer input for the setup card.

use std::{cell::Cell, collections::HashMap, path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    Context, Div, Entity, FontWeight, MouseButton, RenderImage, Rgba, SharedString, Stateful, Window, div, img,
    prelude::*, px, rgb,
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Easing, Motion, Time, Tween, after_first_frame},
    scrollbar,
    theme::{self, Frame},
    tint::mix,
};

use super::{Control, Entrance, MainWindow, Page, Picker, Welcome};
use crate::main_window::{
    about::{about_icon, opening_flare},
    settings::section_icon,
};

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

/// Track the actual focused row, including clipping by the outer page and
/// the folder list. A wheel gesture may scroll it away until the next key.
#[derive(Default)]
pub(super) struct Focus {
    hovered: Cell<Option<Hover>>,
    follow: Cell<bool>,
    measured: Cell<Option<(Control, gpui::Size<gpui::Pixels>)>>,
    hidden: Cell<Option<Control>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hover {
    Button(Control),
    Language(honeyamp_i18n::Language),
}

impl Focus {
    pub(super) fn follow(&self) {
        self.follow.set(true);
    }

    pub(super) fn hidden(&self, control: Control) -> bool {
        self.hidden.get() == Some(control)
    }

    fn marker(self: &Rc<Self>, state: &Welcome, control: Control) -> gpui::Canvas<()> {
        let focus = self.clone();
        let motion = state.motion.clone();
        let body = state.body_scroll[state.page as usize].clone();
        let list = matches!(control, Control::Remove(_)).then(|| state.folders_scroll.clone());
        gpui::canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                let info = Some((control, window.viewport_size()));
                let moved = focus.measured.replace(info) != info;
                let visible = bounds.top() >= clip.top() - px(0.5)
                    && bounds.bottom().min(bounds.top() + body.bounds().size.height) <= clip.bottom() + px(0.5);
                focus.hidden.set((!visible).then_some(control));
                if focus.follow.replace(false) || moved {
                    let margin = if list.is_some() { px(15.0) } else { px(2.0) };
                    let mut top = bounds.top() - margin;
                    let mut bottom = bounds.bottom() + margin;
                    for view in list.iter().chain([&body]) {
                        let pane = view.bounds();
                        let delta = if top < pane.top() || bottom - top > pane.size.height {
                            pane.top() - top
                        } else {
                            (pane.bottom() - bottom).min(px(0.0))
                        };
                        let at = view.offset();
                        let y = (at.y + delta).clamp(-view.max_offset().y, px(0.0));
                        if (y - at.y).abs() > px(0.5) {
                            view.set_offset(gpui::point(at.x, y));
                            top += y - at.y;
                            bottom += y - at.y;
                            // A fully clipped destination may have no animation
                            // to drive the next frame after this prepaint pass.
                            motion.keep_target();
                            window.request_animation_frame();
                        }
                    }
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

struct FolderRow {
    path: PathBuf,
    index: usize,
    size: Tween,
}

/// A removed folder keeps its space while the gap closes. It has no live button.
#[derive(Default)]
pub(super) struct FolderRows(Vec<FolderRow>);

impl FolderRows {
    pub(super) fn item(&self, index: usize) -> usize {
        self.0.iter().position(|row| row.index == index && row.size.target() > 0.0).unwrap_or(index)
    }

    fn sync(&mut self, paths: &[PathBuf], now: Time, clock: &Clock) -> bool {
        if paths.is_empty() {
            self.0.clear();
            return false;
        }
        self.0.retain(|row| row.size.target() > 0.0 || !row.size.done(now));
        if !self.0.iter().filter(|row| row.size.target() > 0.0).map(|row| &row.path).eq(paths) {
            // The first list appears as a whole in place of the two choices.
            let initial = self.0.is_empty();
            let previous = std::mem::take(&mut self.0);
            let mut sizes = previous.iter().map(|row| (&row.path, row.size)).collect::<HashMap<_, _>>();
            for (index, path) in paths.iter().enumerate() {
                let size = match sizes.remove(path) {
                    Some(size) if size.target() > 0.0 => size,
                    Some(size) => clock.tween_at(now, size.value(now), 1.0, Motion::SIDEBAR),
                    None if initial => Tween::fixed(1.0),
                    None => clock.tween_at(now, 0.0, 1.0, Motion::SIDEBAR),
                };
                self.0.push(FolderRow { path: path.clone(), index, size });
            }
            // Keep consecutive removals in their old order, including ones
            // that were still shrinking when a neighbouring row disappeared.
            let mut index = 0;
            for row in &previous {
                let Some(&size) = sizes.get(&row.path) else {
                    index += 1;
                    continue;
                };
                let size = if size.target() == 0.0 {
                    size
                } else {
                    clock.tween_at(now, size.value(now), 0.0, Motion::SIDEBAR)
                };
                if !size.done(now) {
                    self.0.push(FolderRow { path: row.path.clone(), index, size });
                }
            }
            self.0.sort_by_key(|row| (row.index, row.size.target() > 0.0));
        }
        self.0.iter().any(|row| !row.size.done(now))
    }
}

type LogoPosition = Rc<Cell<Option<(gpui::Bounds<gpui::Pixels>, f32)>>>;

struct Card<'a> {
    state: &'a Welcome,
    entity: Entity<MainWindow>,
    image: Option<Arc<RenderImage>>,
    halo: LogoPosition,
    display_font: SharedString,
    narrow: bool,
    compact: bool,
    compact_permissions: bool,
    short: bool,
    choices: bool,
    now: Time,
}

impl Card<'_> {
    // Hover never changes what Enter will activate. A parked pointer stops
    // tinting rows as soon as the user resumes keyboard navigation.
    fn tint(&self, item: Stateful<Div>, target: Hover, enabled: bool, rest: Rgba, hover: Rgba) -> Stateful<Div> {
        let focus = self.state.focus.clone();
        let active = enabled && self.state.mouse && focus.hovered.get() == Some(target);
        let amount = self.state.motion.value(format!("hover-{target:?}"), active);
        item.bg(mix(rest, hover, amount)).when(enabled, |item| {
            item.on_hover(move |inside, window, _| {
                let next = inside.then_some(target);
                if (*inside || focus.hovered.get() == Some(target)) && focus.hovered.replace(next) != next {
                    window.refresh();
                }
            })
        })
    }

    fn button(&self, control: Control, rest: Rgba) -> Stateful<Div> {
        let entity = self.entity.clone();
        let active = self.state.focused(control);
        let primary = control == Control::Primary;
        let scrolling = matches!(
            control,
            Control::Remove(_)
                | Control::Network
                | Control::Plugin(_)
                | Control::CheckForUpdates
                | Control::Services
                | Control::AutomaticCaches
                | Control::Add
                | Control::CustomCatalog
        );
        let enabled = self.state.control_enabled(control);
        let hover = if primary { rgb(0xffcb6a) } else { white(0.095) };
        let page = self.state.page;
        let folder = match control {
            Control::Remove(index) => self.state.folders.get(index).cloned(),
            _ => None,
        };
        let radius = match control {
            Control::Add | Control::Services if self.choices => 13.0,
            Control::Network | Control::Plugin(_) | Control::CheckForUpdates => 10.0,
            _ => 8.0,
        };
        let button = row().id(SharedString::from(format!("setup-{control:?}")));
        self.tint(button, Hover::Button(control), enabled, rest, hover)
            .gap(px(8.0))
            .rounded(px(radius))
            .border_1()
            .border_color(white(0.0))
            .when(active && !primary, |button| {
                button.relative().child(self.state.motion.marker_in_pane(px(radius), scrolling))
            })
            .when(scrolling && enabled && self.state.cursor == control, |button| {
                button.relative().child(self.state.focus.marker(self.state, control))
            })
            .when(enabled, |button| button.cursor_pointer())
            .when(enabled, |button| {
                button.on_click(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(state) = this.welcome.as_mut() {
                            if state.page != page || state.closing.is_some() || state.picker.is_some() {
                                return;
                            }
                            if let Control::Remove(index) = control
                                && (folder.is_none() || state.folders.get(index) != folder.as_ref())
                            {
                                return;
                            }
                            state.mouse = true;
                            if let Some(action) = state.activate(control) {
                                this.welcome_action(action, cx);
                            }
                            cx.notify();
                        }
                    });
                })
            })
    }

    fn logo(&self, side: f32) -> Div {
        let halo = self.halo.clone();
        row()
            .relative()
            .flex_none()
            .size(px(side))
            .justify_center()
            .when(side > 40.0, |logo| {
                logo.child(
                    gpui::canvas(
                        move |bounds, window, _| {
                            let pane = window.content_mask().bounds;
                            let visible = bounds.bottom().min(pane.bottom()) - bounds.top().max(pane.top());
                            halo.set(Some((bounds, (visible / bounds.size.height).clamp(0.0, 1.0))));
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size(px(side * 0.79)),
                )
            })
            .when_some(self.image.clone(), |logo, image| logo.child(img(image).size(px(side))))
    }

    /// The pane clips scrolling controls. Paint the glow at card level using this frame's logo bounds.
    fn glow(&self, flare: f32, opacity: f32) -> impl IntoElement + use<> {
        let halo = self.halo.clone();
        gpui::canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let Some((bounds, visible)) = halo.get() else { return };
                let side = f32::from(bounds.size.width) / 0.79;
                let shadows = theme::glow(
                    warm((0.36 + 0.48 * flare) * opacity * visible),
                    side * (0.16 + 0.09 * flare),
                    1.0 + side * 0.08 * flare,
                );
                window.paint_drop_shadows(bounds, gpui::Corners::all(px(side * 0.19)), &shadows);
            },
        )
        .absolute()
        .size_full()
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
        let bounds = self.state.language_bounds.clone();
        let menu = self.state.picker.is_some();
        let button = self
            .button(Control::Language, white(0.0))
            .h(px(34.0))
            .px(px(9.0))
            .text_color(rgb(INK))
            .when(!self.narrow, |button| button.child(section_icon("network", rgb(DIM))))
            .child(if self.narrow {
                self.state.language.name().to_owned()
            } else {
                format!("{} · {}", tr("platform-language"), self.state.language.name())
            })
            .when(!self.narrow, |button| button.child(keycap("g")))
            .child(icon(Icon::ChevronDown, 13.0, rgb(DIM)));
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

    fn header(&self, step: f32) -> Div {
        let dots = row().justify_center().gap(px(6.0)).children([1.0 - step, step].map(|active| {
            div().rounded_full().w(px(6.0 + 16.0 * active)).h(px(6.0)).bg(mix(white(0.25), rgb(GOLD), active))
        }));
        row()
            .h(px(if self.compact { 46.0 } else { 58.0 }))
            .flex_none()
            .justify_between()
            .px(px(if self.narrow { 12.0 } else { 21.0 }))
            .child(
                row()
                    .gap(px(9.0))
                    .when(self.short && !self.state.permissions_only, |header| header.child(self.logo(33.0)))
                    .when(!self.state.permissions_only, |header| header.child(dots)),
            )
            .child(self.language())
    }

    fn choice(&self, control: Control, glyph: gpui::Svg, title: &'static str, detail: &'static str) -> Stateful<Div> {
        let local = control == Control::Add;
        self.button(control, if local { warm(0.078) } else { white(0.04) })
            .w_full()
            .px(px(if self.narrow { 12.0 } else { 17.0 }))
            .py(px(if self.compact { 9.0 } else { 15.0 }))
            .gap(px(if self.narrow { 9.0 } else { 14.0 }))
            .border_color(if local { warm(0.25) } else { white(0.10) })
            .child(
                row()
                    .flex_none()
                    .size(px(37.0))
                    .rounded(px(10.0))
                    .justify_center()
                    .bg(if local { warm(0.11) } else { white(0.06) })
                    .child(glyph),
            )
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(15.0)).child(tr(title)))
                    .when(!self.short, |label| label.child(small().child(tr(detail)))),
            )
            .child(icon(Icon::ChevronRight, 16.0, if local { rgb(GOLD) } else { rgb(DIM) }))
    }

    fn intro(&self, title: &'static str, subtitle: &'static str) -> Div {
        column()
            .child(self.title(title, 26.0))
            .child(div().mt(px(10.0)).mb(px(13.0)).text_color(rgb(DIM)).child(tr(subtitle)))
    }

    fn checkbox(amount: f32) -> Div {
        row()
            .flex_none()
            .justify_center()
            .size(px(17.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(mix(white(0.42), rgb(GOLD), amount))
            .bg(mix(white(0.06), rgb(GOLD), amount))
            .text_color(rgb(DARK))
            .child(div().opacity(amount).relative().top(px(3.0 * (1.0 - amount))).child("✓"))
    }

    fn automatic_caches(&self) -> impl IntoElement + use<> {
        let amount = self.state.motion.value("automatic-caches", self.state.automatic_caches);
        self.button(Control::AutomaticCaches, white(0.0))
            .w_full()
            .mt(px(7.0))
            .px(px(11.0))
            .py(px(8.0))
            .gap(px(10.0))
            .child(Self::checkbox(amount))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("settings-build-caches-automatically")))
                    .child(small().mt(px(2.0)).child(tr("settings-build-caches-automatically-info"))),
            )
    }

    fn library(&self) -> Div {
        let state = self.state;
        if self.choices {
            return column()
                .items_center()
                .when(!self.short, |body| {
                    body.child(self.logo(if self.compact { 56.0 } else { 89.0 })).child(
                        self.title("welcome-title", 29.0).text_center().mt(px(6.0)).mb(px(if self.compact {
                            15.0
                        } else {
                            26.0
                        })),
                    )
                })
                .child(self.choice(Control::Add, icon(Icon::Folder, 22.0, rgb(GOLD)), "welcome-add", "welcome-folders"))
                .child(
                    self.choice(
                        Control::Services,
                        section_icon("radio", rgb(INK)).size(px(23.0)),
                        "welcome-services",
                        "welcome-services-info",
                    )
                    .mt(px(10.0)),
                )
                .child(self.automatic_caches());
        }
        let rows = state.folder_rows.0.iter().enumerate().map(|(slot, item)| {
            let path = &item.path;
            let size = item.size.value(self.now);
            let close = if item.size.target() > 0.0 && state.folders.get(item.index) == Some(path) {
                self.button(Control::Remove(item.index), white(0.05))
            } else {
                row().id(("leaving-folder", slot)).rounded(px(8.0)).border_1().bg(white(0.05))
            };
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            row()
                .gap(px(12.0))
                .px(px(12.0))
                .h(px(62.0 * size))
                .opacity(size)
                .overflow_hidden()
                .rounded(px(10.0))
                .border_1()
                .border_color(white(0.0))
                .child(icon(Icon::Folder, 20.0, rgb(GOLD)))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(small().truncate().child(honeyamp_core::paths::display(path))),
                )
                .child(close.size(px(32.0)).justify_center().border_color(white(0.09)).child(icon(
                    Icon::Close,
                    14.0,
                    rgb(INK),
                )))
        });
        self.intro("welcome-library", "welcome-order")
            .child(
                group().child(
                    div()
                        .id("setup-folders")
                        .max_h(px(if self.short {
                            62.0
                        } else if self.compact {
                            124.0
                        } else {
                            186.0
                        }))
                        .overflow_y_scroll()
                        .track_scroll(&state.folders_scroll)
                        .children(rows),
                ),
            )
            .child(
                row()
                    .flex_wrap()
                    .mt(px(12.0))
                    .gap(px(8.0))
                    .child(
                        self.button(Control::Add, white(0.055))
                            .border_color(white(0.09))
                            .px(px(11.0))
                            .h(px(36.0))
                            .child(icon(Icon::Add, 13.0, rgb(INK)))
                            .child(tr("welcome-another")),
                    )
                    .child(
                        self.button(Control::Services, white(0.0))
                            .px(px(11.0))
                            .h(px(36.0))
                            .child(section_icon("radio", rgb(DIM)))
                            .child(tr("welcome-services"))
                            .child(icon(Icon::ChevronRight, 14.0, rgb(DIM))),
                    ),
            )
            .child(self.automatic_caches())
    }

    fn permission(&self, control: Control, title: &'static str, info: &'static str, indicator: Div) -> Div {
        let label = column()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(small().mt(px(3.0)).child(tr(info)));
        let children = if control == Control::Network { [label, indicator] } else { [indicator, label] };
        let focus = self.state.motion.value(format!("permission-{control:?}"), self.state.focused(control));
        div()
            .when(control != Control::Network, |line| {
                line.border_t_1()
                    .border_color(white(0.085))
                    .opacity(0.64 + 0.36 * self.state.motion.value("network", self.state.network))
            })
            .child(
                self.button(control, white(0.02 * focus))
                    .rounded(px(0.0))
                    .when(control == Control::Network, |row| row.rounded_t(px(13.0)))
                    .when(control == Control::Plugin(self.state.grants.len() - 1), |row| row.rounded_b(px(13.0)))
                    .w_full()
                    .px(px(12.0))
                    .py(px(if self.compact_permissions { 5.0 } else { 7.0 }))
                    .gap(px(12.0))
                    .children(children),
            )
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
        let updates = self.state.motion.value("settings-check-for-updates", self.state.updates_checked());
        permissions = permissions.child(self.permission(
            Control::CheckForUpdates,
            tr("settings-check-for-updates"),
            "settings-check-for-updates-info",
            Self::checkbox(updates),
        ));
        for (index, (name, description)) in
            [("LRCLIB", "welcome-lyrics"), ("Artist Pictures", "welcome-pictures")].into_iter().enumerate()
        {
            let checked = online && self.state.grants[index];
            let amount = self.state.motion.value(format!("grant-{index}"), checked);
            let checkbox = Self::checkbox(amount);
            permissions = permissions.child(self.permission(Control::Plugin(index), name, description, checkbox));
        }
        let intro = if self.state.services {
            self.intro("welcome-services", "welcome-catalog-info")
        } else if self.compact_permissions {
            column().child(self.title("welcome-network", 24.0).mb(px(10.0)))
        } else {
            self.intro("welcome-network", "welcome-network-info")
        };
        let body = intro.child(permissions);
        if self.state.services {
            body.child(
                self.button(Control::CustomCatalog, white(0.0))
                    .mt(px(10.0))
                    .px(px(11.0))
                    .h(px(36.0))
                    .text_color(rgb(INK))
                    .opacity(0.55 + 0.45 * amount)
                    .child(tr("welcome-other-catalog"))
                    .child(icon(Icon::ChevronRight, 14.0, rgb(DIM))),
            )
        } else {
            body.child(small().mt(px(9.0)).child(tr("welcome-revoke")))
        }
    }

    fn tips(&self) -> Div {
        let labels = ["welcome-search", "welcome-command", "welcome-shortcut"];
        let tips = self.state.shortcuts.hints.iter().zip(labels).filter_map(|(keys, label)| {
            let keys = keys.as_ref()?;
            Some(row().gap(px(6.0)).child(search_keys(keys)).child(tr(label)))
        });
        small().flex().flex_wrap().justify_center().items_center().gap(px(14.0)).px(px(12.0)).children(tips)
    }

    fn footer(&self, window: &Window, family: SharedString) -> Div {
        let state = self.state;
        let active = self.state.focused(Control::Primary);
        let gold = state.can_continue() && (active || state.mouse);
        let amount = state.motion.value("primary", gold);
        let next = match state.page {
            Page::Library => "welcome-continue",
            Page::Network if state.services => "welcome-catalog",
            Page::Network => "welcome-open",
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
        let width = f32::from(text_width).ceil() + 2.0 * (padding + 1.0);
        let mut primary = self
            .button(Control::Primary, mix(rgb(0x2b2b2e), rgb(GOLD), amount))
            .relative()
            .overflow_hidden()
            .w(px(state.motion.dimension("primary-width".into(), width)))
            .opacity(0.45 + 0.55 * state.motion.value("available", state.can_continue()))
            .h(px(37.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(mix(rgb(INK), rgb(DARK), amount));
        for key in ["welcome-continue", "welcome-catalog", "welcome-open"] {
            let alpha = state.motion.dimension(key.into(), f32::from(next == key));
            if alpha > 0.0 {
                let direction = if key == "welcome-continue" { -1.0 } else { 1.0 };
                primary = primary.child(
                    row()
                        .absolute()
                        .inset_0()
                        .justify_center()
                        .whitespace_nowrap()
                        .opacity(alpha)
                        .child(div().relative().top(px(direction * 19.0 * (1.0 - alpha))).child(tr(key))),
                );
            }
        }
        let quiet = |control, label| {
            self.button(control, white(0.0))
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
            .child(quiet(
                Control::Skip,
                if matches!(state.entrance, Entrance::Reopen(_)) { "ui-close" } else { "welcome-skip" },
            ))
            .child(
                div()
                    .p(px(3.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(white(0.0))
                    .when(active, |button| button.relative().child(state.motion.marker_with_radius(px(12.0))))
                    .child(primary),
            )
    }

    fn picker(&self, picker: &Picker, viewport: (f32, f32), alpha: f32) -> Div {
        let open = self.state.picker.is_some();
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
                    .when(open, |field| {
                        field.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            entity.update(cx, |this, cx| this.search_languages(window, cx));
                        })
                    })
            });
        let choices = picker.choices.iter().copied().enumerate().map(|(index, language)| {
            let entity = self.entity.clone();
            let chosen = open && index == picker.index;
            let focus = self.state.motion.value(format!("language-{language:?}"), chosen);
            let item = row().id(("setup-language", index));
            self.tint(item, Hover::Language(language), open, white(0.08 * focus), white(0.1))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .when(chosen && !active, |item| item.relative().child(self.state.motion.marker()))
                .child(language.name())
                .child(div().flex_1())
                .when(language == self.state.language, |item| item.text_color(rgb(GOLD)).child("✓"))
                .when(open, |item| {
                    item.on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            if let Some(state) = this.welcome.as_mut()
                                && state.picker.as_ref().and_then(|picker| picker.choices.get(index)) == Some(&language)
                            {
                                if let Some(picker) = &mut state.picker {
                                    picker.blur(window, cx);
                                }
                                let action = state.choose(language);
                                this.welcome_action(action, cx);
                                cx.notify();
                            }
                        });
                    })
                })
        });
        let entity = self.entity.clone();
        let list_height = height - 48.0;
        let thumb =
            scrollbar::thumb(list_height, picker.choices.len() as f32 * 30.0, -f32::from(picker.scroll.offset().y));
        div()
            .absolute()
            .inset_0()
            .when(open, |overlay| {
                overlay.child(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            if let Some(state) = this.welcome.as_mut() {
                                if let Some(picker) = &mut state.picker {
                                    picker.blur(window, cx);
                                }
                                state.close_picker();
                                cx.notify();
                            }
                        });
                    },
                ))
            })
            .child(
                div()
                    .when(open, |card| card.occlude())
                    .absolute()
                    .opacity(alpha)
                    .top(px(top + (if up { 4.0 } else { -4.0 }) * (1.0 - alpha)))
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

impl Entrance {
    fn sample(self, closing: Option<Time>, now: Time, clock: &Clock) -> (f32, f32, f32) {
        let opened = match self {
            Self::First(start) | Self::Reopen(start) => start,
            _ => now,
        };
        let amount = clock.tween_at(opened, 0.0, 1.0, Motion::REFLOW).value(closing.unwrap_or(now));
        let (shown, backdrop) = match self {
            // Let the outgoing settings text disappear before the new labels come into view.
            Self::Reopen(_) => ((amount * 2.0 - 1.0).max(0.0), 0.87 * (amount * 1.25).min(1.0)),
            _ => (amount, 1.0 - 0.13 * amount),
        };
        let (shown, backdrop) = if let Some(start) = closing {
            // Let the labels fade before revealing any text under the card.
            let fade = clock.tween_at(start, 1.0, 0.0, Motion { seconds: 0.15, ..Motion::REFLOW });
            (shown * fade.value(now), backdrop * (1.0 - Easing::InOutCubic.apply(fade.progress(now))))
        } else {
            (shown, backdrop)
        };
        (shown, backdrop, now.since(opened))
    }
}

impl MainWindow {
    pub(in crate::main_window) fn welcome_element(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let scan = self.scan_bar(window, cx);
        let Some(state) = self.welcome.as_mut() else { return div() };
        state.motion.begin(window, cx);
        let menu = state.motion.value("menu", state.picker.is_some());
        let frame = Frame::begin(window, cx);
        let image = about_icon(cx);
        ImageStore::track_option(cx, image.as_ref());
        let clock = Clock::global(cx);
        if matches!(state.entrance, Entrance::New) {
            state.entrance = Entrance::Warming;
            after_first_frame(window, cx, |this, cx| {
                if let Some(state) = &mut this.welcome
                    && matches!(state.entrance, Entrance::Warming)
                {
                    state.entrance = Entrance::First(Clock::global(cx).now());
                    cx.notify();
                }
            });
        }
        let (shown, backdrop, age) = state.entrance.sample(state.closing, frame.now, clock);
        if state.closing.is_some() && backdrop <= 0.0 {
            let entity = cx.entity();
            window.defer(cx, move |_, cx| entity.update(cx, |this, cx| this.finish_welcome_close(cx)));
            return div();
        }
        if menu == 0.0 {
            state.leaving_picker = None;
        }
        let step = state.motion.dimension("step".into(), f32::from(state.page == Page::Network));
        let list = state.motion.dimension("with-folders".into(), f32::from(!state.folders.is_empty()));
        let choices = list < 0.5;
        let folder_change =
            (!state.folders.is_empty() || choices) && state.folder_rows.sync(&state.folders, frame.now, clock);
        let active = if state.page == Page::Library { 1.0 - step } else { step };
        let content_alpha = |amount: f32| (amount * 2.0 - 1.0).clamp(0.0, 1.0);
        let library_alpha = (list * 2.0 - 1.0).abs();
        // The destination pane may not be laid out on the first frame of a
        // step. Keep one continuous outline across page and folder transitions.
        if active < 1.0 || library_alpha < 1.0 || folder_change || (state.picker.is_some() && menu < 1.0) {
            state.motion.keep_target();
        }
        state.motion.opacity(shown);
        state.motion.align_while_sliding(shown < 1.0);
        let size = window.viewport_size();
        let viewport = (f32::from(size.width), f32::from(size.height));
        let width = (viewport.0 - 20.0).clamp(1.0, 615.0);
        let height = (viewport.1 - 20.0).clamp(1.0, 600.0);
        let short = height < 405.0;
        let hero = step < 1.0 && choices && !short;
        let flare = if hero { opening_flare(age, clock.reduce_motion()) } else { None };
        let breathing = hero && !clock.reduce_motion() && !honeyamp_ui::power::still(cx);
        let breath = if breathing {
            let phase = age * std::f32::consts::TAU / 8.0;
            0.45 * (1.0 - phase.cos())
        } else {
            0.0
        };
        if state.closing.is_some() || shown < 1.0 || flare.is_some() || folder_change {
            honeyamp_ui::debug::animate(window, cx, "setup");
        } else if breathing {
            honeyamp_ui::debug::animate_at(window, cx, "setup glow", honeyamp_ui::power::Pace::Visual);
        }
        let card = Card {
            state,
            entity: cx.entity(),
            image,
            halo: Rc::default(),
            display_font: frame.display_font,
            narrow: width < 500.0,
            compact: height < 540.0,
            compact_permissions: height < 590.0 || width < 565.0,
            short,
            choices,
            now: frame.now,
        };
        let mut body = div().relative().flex_1().min_h_0().overflow_hidden();
        // Keep both pages in their own scroll panes while sliding. A reversal
        // changes the target of the same motion and never starts at a blank frame.
        for (page, amount, direction) in [(Page::Library, 1.0 - step, -1.0), (Page::Network, step, 1.0)] {
            if amount <= 0.0 {
                continue;
            }
            let content = match page {
                Page::Library => card.library(),
                Page::Network => card.network(),
            };
            let pane =
                div()
                    .id(("setup-body", page as usize))
                    .absolute()
                    .inset_0()
                    .overflow_y_scroll()
                    .track_scroll(&state.body_scroll[page as usize])
                    .child(
                        column()
                            .min_h(gpui::relative(1.0))
                            .justify_center()
                            .px(px(width * 0.055))
                            .py(px(if card.compact || page == Page::Network { 8.0 } else { 14.0 }))
                            .child(content.relative().left(px(direction * 28.0 * (1.0 - amount))).opacity(
                                content_alpha(amount) * if page == Page::Library { library_alpha } else { 1.0 },
                            )),
                    );
            body = body.child(pane);
        }
        // Keep the controls in place when the scan finishes or starts again.
        let tips = !card.compact && !state.permissions_only && state.shortcuts.hints.iter().any(Option::is_some);
        let show_status = tips || !choices || state.permissions_only && scan.is_some();
        let scanning = scan.is_some();
        let tips_alpha = state.motion.value("setup-tips", !scanning) * (1.0 - step);
        // The second page has no shortcut tips. Give idle space back to the permission rows.
        let status_space =
            state.motion.dimension("status-space".into(), f32::from(scanning || state.page == Page::Library));
        let status = row()
            .flex_none()
            .h(px(status_space * if tips && card.narrow { 56.0 } else { 34.0 }))
            .overflow_hidden()
            .justify_center()
            .when_some(scan, |bar, scan| bar.px(px(width * 0.05)).child(scan))
            .when(tips && tips_alpha > 0.0 && !scanning, |bar| bar.child(card.tips().opacity(tips_alpha)));
        let fade = honeyamp_ui::fades::CardFade::new(shown);
        let content = column()
            .size_full()
            .opacity(fade.content)
            .child(card.header(step))
            .when(hero, |layer| {
                layer.child(card.glow(
                    breath + (1.0 - breath) * flare.unwrap_or_default(),
                    content_alpha(1.0 - step) * library_alpha,
                ))
            })
            .child(body)
            .when_some(state.error.clone(), |popup, error| {
                popup.child(small().text_center().text_color(rgb(GOLD)).px(px(14.0)).pb(px(6.0)).child(error))
            })
            .when(show_status, |popup| popup.child(status))
            .when(!card.compact, |popup| popup.child(help()))
            .child(card.footer(window, frame.font.clone()));
        let surface = column()
            .size_full()
            .rounded(px(theme::radius::CARD))
            .border_1()
            .border_color(white(0.19))
            .bg(rgb(0x1b1b1d))
            .child(content);
        let popup = div()
            .w(px(width))
            .h(px(height))
            .relative()
            .top(px(9.0 * (1.0 - shown)))
            .opacity(fade.surface)
            .child(state.shadow.drop_layer(theme::radius::CARD, 12.0, 50.0, 0.0, 0.72))
            .child(surface);
        row()
            .absolute()
            .inset_0()
            .occlude()
            .justify_center()
            .bg(Rgba { a: backdrop, ..rgb(0x080809) })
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
            .when_some(state.picker.as_ref().or(state.leaving_picker.as_ref()), |overlay, picker| {
                overlay.child(card.picker(picker, viewport, menu))
            })
            .child(state.motion.overlay())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_waits_for_presentation_and_can_close_without_a_flash() {
        let mut clock = Clock::new();
        for now in [Time(0.0), Time(1.0)] {
            assert_eq!(Entrance::Warming.sample(None, now, &clock), (0.0, 1.0, 0.0));
        }
        let card = Entrance::First(Time(1.0));
        let close = Time(1.06);
        let (shown, dim, _) = card.sample(None, close, &clock);
        assert!(shown > 0.0 && shown < 1.0);
        assert_eq!(card.sample(None, close, &clock), card.sample(Some(close), close, &clock));
        let (fading, backdrop, _) = card.sample(Some(close), Time(1.09), &clock);
        assert!(fading > 0.0 && fading < shown && backdrop > 0.0 && backdrop < dim);
        assert_eq!(card.sample(Some(close), Time(1.3), &clock).0, 0.0);
        assert_eq!(Entrance::Reopen(Time(1.0)).sample(None, Time(1.04), &clock).0, 0.0);
        clock.set_reduce_motion(true);
        assert_eq!(Entrance::Warming.sample(None, Time(0.0), &clock).0, 1.0);
        assert_eq!(card.sample(Some(close), close, &clock).1, 0.0);
    }

    #[test]
    fn adjacent_folders_keep_their_order_during_removal_and_reversal() {
        let clock = Clock::new();
        let paths = ["A", "B", "C", "D"].map(PathBuf::from);
        let mut list = FolderRows::default();
        assert!(!list.sync(&paths, Time(0.0), &clock));
        assert!(list.sync(&paths[1..], Time(1.0), &clock));
        assert!(list.sync(&paths[2..], Time(1.02), &clock));
        assert_eq!(list.item(0), 2);
        assert!(list.0.iter().map(|row| &row.path).eq(&paths));
        let before = list.0[1].size.value(Time(1.04));
        assert!(list.sync(&paths[1..], Time(1.04), &clock));
        assert_eq!(list.0[1].size.value(Time(1.04)), before);
        assert_eq!(list.item(0), 1);
        assert!(!list.sync(&paths[1..], Time(2.0), &clock));
        assert!(list.0.iter().map(|row| &row.path).eq(&paths[1..]));
    }
}
