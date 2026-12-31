//! The settings card, scrollable panes and the two types of overlay: a
//! value list anchored to a control, or a prompt with explicit confirmation.

mod page;
mod review;
mod steps;

pub(super) use steps::AccountMotion;

use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, Div, Entity, FontWeight, MouseButton, Rgba, Stateful, Window, div, linear_color_stop, linear_gradient,
    prelude::*, px, rgb, svg,
};
use honeyamp_core::config::{Preference, PreferenceKind};
use honeyamp_core::media_cache::{CacheKind, CacheUsage};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::Tooltip,
    icon::{Icon, icon},
    motion::Clock,
    scrollbar,
    search_popup::FooterMeter,
    theme::{self, Frame},
    tint::{Palette, mix},
};

use super::{
    Dialog, Event, Focus, MainWindow, Menu, Prompt, Settings,
    plugins::runtime_label,
    rows::{Field, Item, PLUGINS, PluginTab, section_title},
    session::{Logout, LogoutMode},
};

use crate::preferences::{self, DIALOG, DIM, INK, key_hint, white};

// Fade only the clipped edge of the permissions list. Keep the consent
// checkbox and the confirmation buttons at full contrast.
fn review_edges(pane: Div, scroll: &gpui::ScrollHandle) -> Div {
    let above = -f32::from(scroll.offset().y);
    let below = f32::from(scroll.max_offset().y) - above;
    let ground = rgb(DIALOG);
    let clear = Rgba { a: 0., ..ground };
    let edge = |distance: f32, from, to| {
        div().absolute().left_0().right_0().h(px(14.)).opacity((distance / 14.).clamp(0., 1.)).bg(linear_gradient(
            180.,
            linear_color_stop(from, 0.),
            linear_color_stop(to, 1.),
        ))
    };
    pane.when(above > 0., |pane| pane.child(edge(above, ground, clear).top_0()))
        .when(below > 0., |pane| pane.child(edge(below, clear, ground).bottom_0()))
}

fn cache_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.),
        1_048_576..1_073_741_824 => format!("{:.1} MiB", bytes as f64 / 1_048_576.),
        _ => format!("{:.2} GiB", bytes as f64 / 1_073_741_824.),
    }
}

fn cache_labels(kind: CacheKind, usage: CacheUsage) -> (String, Option<String>) {
    if kind == CacheKind::Audio {
        let copies =
            honeyamp_i18n::format("settings-offline-usage", &[("size", cache_size(usage.pinned_bytes).into())]);
        (cache_size(usage.audio_bytes), Some(copies))
    } else {
        (cache_size(usage.metadata_bytes), None)
    }
}

fn row() -> Div {
    div().flex().items_center()
}

fn column() -> Div {
    div().flex().flex_col()
}

fn small() -> Div {
    div().text_size(px(12.0)).line_height(px(17.0)).text_color(rgb(DIM))
}

// Measure the full message, including wrapped translations. Retain the last
// measurement while dismissing it so the surrounding controls stay in place.
fn reveal(height: &Rc<Cell<gpui::Pixels>>, amount: f32, message: impl IntoElement, gap: f32) -> Div {
    reveal_from_top(height, amount, message, gap).justify_center()
}

fn reveal_from_top(height: &Rc<Cell<gpui::Pixels>>, amount: f32, message: impl IntoElement, gap: f32) -> Div {
    let height = height.clone();
    column()
        .flex_none()
        .opacity(amount)
        .when(amount < 1., |area| area.overflow_hidden().h((height.get() + px(gap)) * amount))
        .child(message)
        .when(gap > 0., |area| area.child(div().h(px(gap)).flex_none()))
        .on_children_prepainted(move |children, window, _| {
            if let Some(bounds) = children.first()
                && height.replace(bounds.size.height) != bounds.size.height
                && amount < 1.
            {
                window.request_animation_frame();
            }
        })
}

fn bold() -> Div {
    div().font_weight(FontWeight::SEMIBOLD)
}

fn title(text: &'static str) -> Div {
    bold().text_size(px(21.0)).line_height(px(27.0)).child(text)
}

pub(in crate::main_window) fn section_icon(section: &str, color: Rgba) -> gpui::Svg {
    macro_rules! path {
        ($d:literal) => {
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d=""#,
                $d,
                r#""/></svg>"#
            ).as_bytes()
        }
    }
    let data = match if section.starts_with("plugin:") { "plugins" } else { section } {
        "account" => path!("M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM4 21a8 7 0 0 1 16 0"),
        "radio" => path!("M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0M8 7q-5 5 0 10m8-10q5 5 0 10M5 4q-8 8 0 16M19 4q8 8 0 16"),
        "general" => path!("M4 5h16M4 12h16M4 19h16M9 2v6m6 1v6m-7 1v6"),
        "library" => path!("M4 3v18m5-18v18m4-17 6 16m-4-1 6-2"),
        "appearance" => path!("M12 3a9 9 0 1 0 0 18c5 0-3-7 4-7h2c5 0 4-11-6-11ZM7 10h1m3-3h1m3 2h1"),
        "playback" => path!("M6 3l14 9-14 9Z"),
        "audio" => path!("M2 10v4m5-9v14m5-17v20m5-15v10m5-8v6"),
        "queue" => path!("M3 5h17M3 11h10M3 17h8m5-5 6 4-6 4Z"),
        "network" => path!("M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M3 12h18M12 3q-8 9 0 18 8-9 0-18"),
        "keyboard" => path!("M2 5h20v14H2ZM5 9h1m3 0h1m3 0h1m3 0h1M7 15h10"),
        "links" => path!("M10 14 14 10m-5 0 4-5a5 5 0 0 1 7 7l-4 4m-1-2-4 5a5 5 0 0 1-7-7l4-4"),
        "plugins" => path!("M7 3v6m10-6v6M5 9h14v2a7 7 0 0 1-14 0ZM12 18v4"),
        "advanced" => path!("M9 3h6m-5 0v7L4 20h16l-6-10V3M8 14h8"),
        "modified" => path!("M4 17 17 4l3 3L7 20H4Z"),
        "lrclib" => path!("M3 5h18M3 10h13M3 15h18M3 20h10"),
        _ => path!("M3 3h18v18H3ZM3 17l6-6 4 4 3-3 5 5M15 7h1"),
    };
    svg().data(data).size(px(16.0)).flex_none().text_color(color)
}

fn modified_dot(palette: Palette, amount: f32) -> Div {
    div().flex_none().size(px(6.0 * amount)).rounded_full().bg(palette.accent_wash(amount))
}

fn reset_icon(palette: Palette) -> Div {
    div().text_color(palette.accent_soft).text_size(px(17.0)).line_height(px(19.0)).child("↶")
}

#[derive(Clone, Copy)]
enum Author<'a> {
    Row(usize),
    Page,
    Dialog(&'a Dialog),
}

struct View<'a> {
    controller: bool,
    login_pending: bool,
    app: &'a gpui::App,
    state: &'a Settings,
    section: &'a str,
    searching: bool,
    tab: PluginTab,
    visible: &'a [Item],
    scroll: &'a super::Pane,
    effects: &'a super::PopupMotion,
    account_motion: &'a AccountMotion,
    reduced: bool,
    outgoing: bool,
    window: &'a Window,
    font: gpui::Font,
    palette: Palette,
    entity: Entity<MainWindow>,
    narrow: bool,
    viewport: (f32, f32),
}

impl View<'_> {
    fn wheel(&self, pane: &super::Pane) -> impl Fn(&gpui::ScrollEvent, &mut Window, &mut gpui::App) + use<> {
        let pane = pane.clone();
        let painted = -f32::from(pane.handle.offset().y);
        move |event, window, cx| {
            let gpui::ScrollDelta::Lines(lines) = event.delta else {
                pane.manual();
                return;
            };
            // GPUI applies the native wheel step too. Start from the painted position.
            pane.by(-lines.y * 44.0, painted, Clock::global(cx));
            window.refresh();
            cx.stop_propagation();
        }
    }

    fn focused(&self, focus: Focus) -> bool {
        !self.outgoing && self.state.dialog.is_none() && self.state.menu.is_none() && self.state.focus == focus
    }

    fn click(&self, id: &'static str, index: usize, event: Event) -> Stateful<Div> {
        let entity = self.entity.clone();
        let hovered = self.state.hovered.clone();
        let key = (id, index);
        let pointer = self.state.keyboard_pointer.clone();
        let hover = self.effects.value(format!("hover-{id}-{index}"), hovered.get() == Some(key));
        row()
            .id(key)
            .relative()
            .cursor_pointer()
            .when(hover > 0.0, |button| {
                button.child(div().absolute().inset_0().rounded(px(8.0)).bg(white(0.09 * hover)))
            })
            .on_mouse_move({
                let hovered = hovered.clone();
                let pointer = pointer.clone();
                move |event, window, _| {
                    if pointer.get().is_some_and(|at| at != event.position) {
                        pointer.set(None);
                        hovered.set(Some(key));
                        window.refresh();
                    }
                }
            })
            .on_hover(move |inside, window, _| {
                if pointer.get().is_some() {
                    return;
                }
                let target = inside.then_some(key);
                if (*inside || hovered.get() == Some(key)) && hovered.replace(target) != target {
                    window.refresh();
                }
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                entity.update(cx, |this, cx| this.settings_event(event, window, cx));
            })
    }

    fn author(&self, manifest: &honeyamp_plugins::Manifest, at: Author<'_>) -> Option<Div> {
        let name = manifest.author.clone()?;
        let label = small().truncate().child(name);
        let mut line = row().min_w_0().child(small().mr(px(5.)).child(tr("plugins-author")));
        if let Some(url) = manifest.author_link.as_deref() {
            let (id, index, event, focused) = match at {
                Author::Row(i) => ("settings-author", i, Event::Author(i), false),
                Author::Page => ("settings-page-author", 0, Event::Author(self.state.index), false),
                Author::Dialog(dialog) => ("review-author", 0, Event::Dialog(0), dialog.index == 0),
            };
            let link = self
                .click(id, index, event)
                .min_w_0()
                .rounded(px(5.0))
                .px(px(4.0))
                .gap(px(3.0))
                .when(focused, |el| el.child(self.effects.marker_in_pane(px(8.), true)))
                .child(label.text_color(self.palette.accent_soft))
                .child(icon(Icon::Link, 12., self.palette.accent_soft));
            line = line.child(link);
            if let Author::Dialog(dialog) = at {
                if matches!(dialog.prompt, Prompt::Permission(_)) {
                    return Some(column().min_w_0().gap(px(2.)).child(line).child(small().child(url.to_owned())));
                }
            } else {
                let active = matches!(at, Author::Page) || self.state.index == index;
                // The covered page keeps its layout until the menu or dialog closes.
                let amount = self.effects.value(
                    format!("author-key-{id}-{index}"),
                    active && self.state.focus == Focus::Row && !self.controller,
                );
                // Collapse the space before the key as well as the key itself.
                let key = small()
                    .flex_none()
                    .w(px(17.))
                    .text_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(white(0.14))
                    .bg(white(0.05))
                    .child("a");
                line = line.child(
                    row().flex_none().overflow_hidden().justify_end().w(px(22. * amount)).opacity(amount).child(key),
                );
            }
        } else {
            line = line.child(label);
        }
        Some(line)
    }

    fn button_marker(&self, scrolling: bool) -> Div {
        // Absolute children start inside the 1 px button border.
        let edge = px(-4.0);
        let radius = px(8.0) - edge - px(1.0);
        div()
            .absolute()
            .left(edge)
            .top(edge)
            .right(edge)
            .bottom(edge)
            .child(self.effects.marker_in_pane(radius, scrolling))
    }

    fn button(&self, id: &'static str, index: usize, event: Event, focused: bool) -> Stateful<Div> {
        let amount = self.effects.value(format!("button-{id}-{index}"), focused);
        let primary = id == "settings-ok";
        self.click(id, index, event)
            .justify_center()
            .h(px(33.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .text_size(px(12.0))
            .gap(px(5.0))
            .bg(mix(white(0.055), if primary { self.palette.accent } else { white(0.115) }, amount))
            .when(primary, |button| button.text_color(mix(rgb(INK), self.palette.ink, amount)))
            .border_1()
            .border_color(white(0.09))
            .when(focused, |button| {
                button.child(self.button_marker(!primary && matches!(event, Event::Activate(_) | Event::Dialog(_))))
            })
    }

    fn search(&self) -> Div {
        let state = self.state;
        let active = self.focused(Focus::Search);
        let amount = state.motion.value("search", active);
        row()
            .relative()
            .w_full()
            .h(px(35.0))
            .flex_none()
            .rounded(px(8.0))
            .bg(mix(Rgba { a: 0.15, ..rgb(0) }, self.palette.accent_wash(0.045), amount))
            .border_1()
            .border_color(white(0.09))
            .text_size(px(12.0))
            .when(active, |field| field.px(px(8.0)).child(state.input.clone()).child(self.effects.marker()))
            .when(!active, |field| {
                field.child(
                    self.click("settings-search", 0, Event::Search)
                        .size_full()
                        .rounded(px(8.0))
                        .px(px(8.0))
                        .when(state.query.is_empty(), |button| {
                            button
                                .text_color(rgb(DIM))
                                .child(div().flex_1().min_w_0().truncate().child(tr("settings-search")))
                                .child("/")
                        })
                        .when(!state.query.is_empty(), |button| {
                            button.child(div().truncate().child(state.query.clone()))
                        }),
                )
            })
    }

    fn sidebar(&self) -> Div {
        let state = self.state;
        let count = state.rows.fields.iter().filter(|field| field.modified()).count();
        let config = self
            .button("settings-config", 0, Event::Config, self.focused(Focus::Config))
            .child(if self.narrow { "TOML" } else { tr("settings-open-config") })
            .child(icon(Icon::Link, 12.0, rgb(DIM)));
        if self.narrow {
            let bounds = state.section_bounds.clone();
            let open = state.menu.as_ref().is_some_and(|menu| menu.item.is_none());
            return row()
                .flex_none()
                .p(px(9.0))
                .gap(px(6.0))
                .border_b_1()
                .border_color(white(0.09))
                .child(div().flex_1().min_w_0().child(self.search()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .on_children_prepainted(move |items, window, _| {
                            if let Some(&next) = items.first()
                                && bounds.replace(next) != next
                                && open
                            {
                                window.refresh();
                            }
                        })
                        .child(
                            self.button("settings-sections", 0, Event::Sections, self.focused(Focus::Sidebar))
                                .w_full()
                                .child(
                                    div().flex_1().min_w_0().truncate().child(state.rows.title(state.menu_section())),
                                )
                                .child(icon(Icon::ChevronDown, 13.0, rgb(DIM))),
                        ),
                )
                .child(config);
        }
        let sidebar_focused = self.focused(Focus::Sidebar);
        let show_ring = sidebar_focused && honeyamp_ui::keyboard_cursor::visible(self.window, self.app);
        let fill = self.effects.value("sidebar-fill", !show_ring);
        let nav = state.rows.sections.iter().map(String::as_str).enumerate().map(|(index, section)| {
            let active = section == state.menu_section() && state.query.trim().is_empty();
            let focused = section == state.menu_section() && sidebar_focused;
            let amount = self.effects.value(format!("section-{section}"), active);
            let color = mix(rgb(0xd4d0cb), self.palette.accent_soft, amount);
            div()
                .when(matches!(section, "modified" | "lrclib"), |item| {
                    item.child(div().my(px(6.0)).h(px(1.0)).bg(white(0.09)))
                })
                .child(
                    self.click("settings-section", index, Event::Section(index))
                        .h(px(30.0))
                        .px(px(8.0))
                        .w_full()
                        .gap(px(9.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(white(0.0))
                        .text_color(color)
                        .bg(self.palette.accent_wash(0.13 * amount * fill))
                        .when(focused, |button| button.child(self.effects.marker_in_pane(px(8.), true)))
                        .child(section_icon(section, color))
                        .child(div().flex_1().min_w_0().truncate().child(state.rows.title(section)))
                        .when(section == "modified", |button| {
                            button.child(small().text_color(self.palette.accent_soft).child(count.to_string()))
                        }),
                )
        });
        column()
            .w(px(177.0))
            .flex_none()
            .p(px(10.0))
            .gap(px(8.0))
            .border_r_1()
            .border_color(white(0.09))
            .child(self.search())
            .child(
                div()
                    .id("settings-navigation")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&state.sidebar.handle)
                    .on_scroll(self.wheel(&state.sidebar))
                    .children(nav),
            )
            .child(config)
    }

    fn label_width(&self, label: gpui::SharedString) -> f32 {
        let run = gpui::TextRun {
            len: label.len(),
            font: self.font.clone(),
            color: rgb(INK).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };

        f32::from(self.window.text_system().shape_line(label, px(12.0), &[run], None).width).ceil()
    }

    fn control(&self, field: &Field, index: usize) -> Div {
        let state = self.state;
        let active = self.focused(Focus::Edit) && state.index == index;
        let event = Event::Activate(index);
        if matches!(field.kind, PreferenceKind::Toggle) {
            let on = self.effects.value(format!("toggle-{}", field.key), field.checked());
            return row().child(preferences::toggle(self.click("settings-toggle", index, event), self.palette, on));
        }
        let button = self.button("settings-edit", index, event, false);
        if field.item == Item::Folders {
            return row().child(button.child(format!("{}…", tr("settings-edit"))));
        }
        if field.key == "link-add" || field.key.starts_with("link-remove:") {
            let name = field.name.clone();
            return row().child(
                button
                    .max_w(px(if self.narrow { 136. } else { 205. }))
                    .tooltip(move |_, cx| Tooltip::view(name.clone(), cx))
                    .child(div().min_w_0().truncate().child(field.name.clone())),
            );
        }
        let choice = matches!(field.kind, PreferenceKind::Choice(_));
        let label = match field.item {
            Item::SoundPreset => crate::sound::current(self.app),
            Item::Provider(_) => state.rows.provider_name(&field.display(&field.value)),
            _ => field.display(&field.value),
        };
        if field.item == Item::SoundPreset && crate::sound::external(self.app) {
            return small().max_w(px(if self.narrow { 102. } else { 138. })).truncate().child(label);
        }
        let label: gpui::SharedString = label.into();
        let text_width = self.label_width(label.clone());
        let limit = if self.narrow {
            102.0
        } else if choice {
            138.0
        } else {
            115.0
        };
        let natural = (text_width + if choice { 41.0 } else { 23.0 }).min(limit);
        let target = if active { self.editor_space(field) } else { natural };
        let key = format!("width-{}", field.key);
        let width = if choice { self.effects.dimension(key, target) } else { self.effects.reflow(key, target) };
        if active {
            return row()
                .relative()
                .w(px(width))
                .h(px(33.0))
                .overflow_hidden()
                .px(px(8.0))
                .bg(white(0.05))
                .rounded(px(8.0))
                .border_1()
                .border_color(white(0.09))
                .text_size(px(12.0))
                .child(self.effects.marker_in_pane(px(8.), true))
                .child(state.input.clone());
        }
        let button = button.when(natural < text_width + if choice { 41. } else { 23. }, |button| {
            let full = label.clone();
            button.tooltip(move |_, cx| Tooltip::view(full.clone(), cx))
        });
        let anchor = field.bounds.clone();
        let open = state.menu.is_some() && state.index == index;
        row()
            .on_children_prepainted(move |items, window, _| {
                if let Some(&next) = items.first()
                    && anchor.replace(next) != next
                    && open
                {
                    window.refresh();
                }
            })
            .child(
                button
                    .w(px(width))
                    .px(px((10.0 - (natural - width).max(0.0) * 0.5).max(3.0)))
                    .overflow_hidden()
                    .child(div().min_w_0().truncate().child(label))
                    .when(choice, |button| button.child(icon(Icon::ChevronDown, 13.0, rgb(DIM)))),
            )
    }

    fn editor_space(&self, field: &Field) -> f32 {
        if self.narrow {
            102.0
        } else if matches!(field.kind, PreferenceKind::Number { .. }) {
            115.0
        } else {
            192.0
        }
    }

    fn detail(&self, item: Item) -> bool {
        matches!(item, Item::Permission(_)) && PLUGINS.contains(&self.section) && !self.searching
    }

    fn group_heading(&self, item: Item) -> Option<String> {
        let field = self.state.rows.get(item)?;
        if self.searching || self.section == "modified" {
            return Some(self.state.rows.title(&field.category));
        }
        match self.section {
            "appearance" => Some(tr(match item {
                Item::Scalar(Preference::Waveform | Preference::Spectrum) => "settings-player-bar",
                Item::Scalar(
                    Preference::TrackpadSidebarSwipes
                    | Preference::TrackpadViewSwipes
                    | Preference::TrackpadTrackSwipes,
                ) => "settings-trackpad",
                _ => "settings-interface",
            })),
            "pictures" | "lrclib" if !matches!(item, Item::Permission(_)) => Some(tr("settings-plugin-settings")),
            _ => None,
        }
        .map(str::to_owned)
    }

    fn plugin_action(&self, item: Item, action: &'static str) -> Div {
        let active = self.state.show_busy()
            && match (&self.state.downloading, item) {
                (Some(pending), Item::Release(i, j)) => {
                    let source = &self.state.rows.sources[i];
                    pending.matches(source, &source.releases[j])
                }
                (Some(_), _) => false,
                (None, _) => true,
            };
        let busy = self.effects.value(format!("plugin-busy-{item:?}"), active);
        let action = tr(action);
        let working = tr("plugins-busy");
        // Reserve both widths so the focus ring and the adjacent title stay put.
        // A fast operation can finish before the label needs to change.
        let width = self.label_width(action.into()).max(self.label_width(working.into()));
        let label = if busy < 0.5 { action } else { working };
        div().w(px(width)).text_center().opacity(0.65 + 0.35 * (2.0 * busy - 1.0).abs()).child(label)
    }

    fn setting(&self, index: usize, item: Item) -> Div {
        let state = self.state;
        let focused = self.focused(Focus::Row) && state.index == index;
        let Some(field) = state.rows.get(item) else {
            let label = match item {
                Item::Official => "plugins-official",
                Item::AddSource => "plugins-source-add",
                Item::RemoveSource(_) => "plugins-source-remove",
                Item::RefreshSource(n) | Item::Release(n, _) => {
                    let source = &state.rows.sources[n];
                    let (name, details, action) = if let Item::Release(_, j) = item {
                        let release = &source.releases[j];
                        let (name, is_update) =
                            super::catalog::release_name(&release.id, source.names.get(release), &state.rows.installed);
                        let domain = honeyamp_core::net::plugin_http::domain(&release.url).unwrap_or_default();
                        (
                            format!("{name} · {}", release.version),
                            format!("{} · {domain}", release.id),
                            if is_update {
                                "plugins-update"
                            } else if state.prepared.as_ref().is_some_and(|p| p.available(source, release)) {
                                "plugins-source-review"
                            } else {
                                "plugins-source-package"
                            },
                        )
                    } else {
                        let label = if source.expires <= super::catalog::now() {
                            tr("plugins-source-expired").to_owned()
                        } else {
                            format!(
                                "{} · {} · {} {}",
                                source.url,
                                tr("plugins-source-signed"),
                                tr("plugins-source-count"),
                                super::catalog::available(source, &state.rows.installed).len()
                            )
                        };
                        let name = if source.id == honeyamp_plugins::registry::OFFICIAL_ID {
                            tr("plugins-official-name").to_owned()
                        } else {
                            source.id.clone()
                        };
                        (name, label, "plugins-source-refresh")
                    };
                    return row().child(
                        self.click("settings-source", index, Event::Activate(index))
                            .relative()
                            .w_full()
                            .gap(px(8.0))
                            .mt(px(6.0))
                            .p(px(12.0))
                            .rounded(px(12.0))
                            .bg(white(0.045))
                            .when(focused, |row| row.child(self.effects.marker_in_pane(px(8.), true)))
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .child(bold().truncate().child(name))
                                    .child(small().truncate().child(details)),
                            )
                            .child(
                                small().text_color(self.palette.accent_soft).child(self.plugin_action(item, action)),
                            ),
                    );
                }
                Item::AddPlugin => "plugins-add",
                Item::Plugin(_) | Item::Bundled(_) => return self.plugin_tile(index, item, focused),
                Item::BundledDetails(i) => {
                    let manifest = honeyamp_core::net::bundled_provider(i == 1);
                    return self.permissions_row(index, manifest, true, focused);
                }
                Item::Step(step) => return self.page_step(index, step, focused),
                Item::ClearCache(kind) => {
                    let label =
                        if kind == CacheKind::Audio { "settings-clear-audio" } else { "settings-clear-metadata" };
                    let (size, copies) = state.cache_usage.map(|usage| cache_labels(kind, usage)).unwrap_or_default();
                    let clear = row()
                        .gap(px(12.))
                        .child(self.button("settings-action", index, Event::Activate(index), focused).child(tr(label)))
                        .child(small().child(if state.cache_busy { "…".into() } else { size }));
                    return column()
                        .py(px(6.))
                        .gap(px(4.))
                        .child(clear)
                        .when_some(copies, |area, copies| area.child(small().child(copies)));
                }
                Item::Setup => "settings-reopen",
                _ => "settings-reset-all",
            };
            let button = self.button("settings-action", index, Event::Activate(index), focused);
            let button = match item {
                Item::Official | Item::AddPlugin => button.child(self.plugin_action(item, label)),
                _ => button.child(tr(label)),
            };
            return row().py(px(12.0)).when(item == Item::ResetAll, |line| line.justify_end()).child(button);
        };
        if let Item::Permission(i) = item
            && self.detail(item)
        {
            return self.bundled_access(index, i, field, focused);
        }
        let heading = self.group_heading(item);
        let same_group = |other: &Item| state.rows.get(*other).is_some() && self.group_heading(*other) == heading;
        let first = index == 0 || !same_group(&self.visible[index - 1]);
        let last = !self.visible.get(index + 1).is_some_and(same_group);
        let plugin = matches!(item, Item::Permission(_));
        let modified = self.effects.dimension(format!("modified-{}", field.key), f32::from(field.resettable()));
        let link_button = field.key == "link-add" || field.key.starts_with("link-remove:");
        let toggle = matches!(field.kind, PreferenceKind::Toggle);
        let name = match item {
            Item::Permission(i) => {
                format!("{} · {}", field.name, honeyamp_core::net::bundled_provider(i == 1).version).into()
            }
            _ => field.name.clone(),
        };
        let info = if item == Item::SoundPreset {
            column()
                .child(
                    row().child(
                        self.click("settings-sound", index, Event::OpenSound(index))
                            .rounded(px(5.0))
                            .text_color(self.palette.accent_soft)
                            .text_size(px(12.0))
                            .child(format!("{} ›", field.info)),
                    ),
                )
                .when(crate::sound::external(self.app), |label| label.child(small().child(tr("sound-external"))))
        } else {
            small().child(if self.login_pending && field.key == "launch-at-login" {
                tr("platform-login-pending").into()
            } else {
                field.info.clone()
            })
        };
        let mut label = column()
            .flex_1()
            .min_w_0()
            .gap(px(3.0))
            .when(!link_button, |label| {
                label.child(row().child(bold().min_w_0().child(name)).when(toggle || modified > 0.0, |line| {
                    let space = if toggle { 13.0 } else { 13.0 * modified };
                    line.child(modified_dot(self.palette, modified).ml(px(space - 6.0 * modified)))
                }))
            })
            .child(info);
        if item == Item::Folders {
            label = label.child(small().truncate().child(field.display(&field.value)));
        }
        if modified > 0.0 {
            label = label.child(
                small()
                    // Keep the text clear of the border until the growing gap and
                    // the row padding fit a full line. Plugin rows have an author below.
                    .when(!plugin, |line| line.mb(px(-20.0 * (1.0 - modified))).h(px(17.0)))
                    .when(plugin, |line| line.mt(px(-3.0 * (1.0 - modified))).h(px(17.0 * modified)))
                    .truncate()
                    .opacity(if plugin { modified } else { ((modified - 0.4) / 0.6).max(0.) })
                    .text_color(self.palette.accent_soft)
                    .text_size(px(11.0))
                    .child(format!("{} · {}", tr("settings-default"), field.display(&field.default))),
            );
        }
        if let Item::Permission(i) = item {
            label = label.children(self.author(honeyamp_core::net::bundled_provider(i == 1), Author::Row(index)));
        }
        if plugin {
            label = label.child(
                row().child(
                    self.click("settings-permission", index, Event::Activate(index))
                        .rounded(px(5.0))
                        .text_color(self.palette.accent_soft)
                        .text_size(px(12.0))
                        .child(format!("{} ›", tr("settings-permissions"))),
                ),
            );
        }
        let entity = self.entity.clone();
        let amount = self.effects.value(format!("row-{}", field.key), focused);
        // Keep the description's wrap width constant as the editor opens
        // and the reset action appears or disappears beside it.
        let editable = matches!(field.kind, PreferenceKind::Number { .. } | PreferenceKind::Text)
            && !link_button
            && field.item != Item::Folders;
        let picker = state.rows.path_picker(item).is_some();
        let controls = row()
            .flex_none()
            .justify_end()
            .gap(px(7.0))
            .when(editable, |controls| {
                controls.w(px(self.editor_space(field) + if picker && self.narrow { 68.0 } else { 34.0 }))
            })
            .when(toggle, |controls| controls.w(px(34.0 + 34.0)))
            .when(modified > 0.0, |line| {
                line.child(
                    self.click("settings-reset", index, Event::Reset(index))
                        .opacity(modified)
                        .ml(px(-7.0 * (1.0 - modified)))
                        .w(px(27.0 * modified))
                        .h(px(27.0))
                        .overflow_hidden()
                        .rounded(px(6.0))
                        .justify_center()
                        .child(reset_icon(self.palette)),
                )
            })
            .when(matches!(item, Item::PluginClient(i) if matches!(state.rows.displayed_account(&state.rows.installed[i].manifest.id), Some(honeyamp_core::net::account::SavedStatus::SignedIn | honeyamp_core::net::account::SavedStatus::SignedOut))), |line| {
                line.child(small().text_color(self.palette.accent_soft).child(tr("plugins-client-saved")))
            })
            .child(self.control(field, index))
            .when(picker && !(self.focused(Focus::Edit) && state.index == index), |line| {
                line.child(
                    self.click("settings-pick-path", index, Event::PickPath(index))
                        .size(px(27.0))
                        .rounded(px(6.0))
                        .justify_center()
                        .child(icon(Icon::Folder, 16.0, rgb(INK))),
                )
            });
        let line = row()
            .id(("settings-row", index))
            .relative()
            .w_full()
            .min_h(px(66.0))
            .p(px(if self.narrow { 9.0 } else { 12.0 }))
            .gap(px(7.0))
            .border_1()
            .border_color(white(0.0))
            .rounded(px(9.0))
            .bg(white(0.025 * amount))
            .when(focused, |line| {
                line.child(self.effects.field_marker(px(if first || last { 12. } else { 8. }), &field.key))
            })
            .when(first, |line| line.rounded_t(px(13.0)))
            .when(last, |line| line.rounded_b(px(13.0)))
            .when(!(self.focused(Focus::Edit) && state.index == index), |line| {
                line.on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.settings_event(Event::Row(index), window, cx));
                })
            })
            .child(label)
            .child(controls);
        let group = div()
            .when(first && index > 0 && matches!(self.visible[index - 1], Item::Step(_)), |group| {
                group.mt(px(self.step_gap(index)))
            })
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(white(0.085))
            .bg(white(0.043))
            .when(first, |group| group.rounded_t(px(14.0)))
            .when(last, |group| group.border_b_1().rounded_b(px(14.0)))
            .child(line);
        div()
            .when_some(heading.filter(|_| first), |block, heading| {
                block.child(
                    small()
                        .mt(px(16.0))
                        .mb(px(7.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xd1ccc5))
                        .child(heading),
                )
            })
            .child(group)
    }

    fn plugin_tabs(&self) -> Div {
        let tabs = PluginTab::ALL.into_iter().enumerate().map(|(i, tab)| {
            let active = self.tab == tab;
            let amount = self.effects.value(format!("plugin-tab-{i}"), active);
            self.click("plugin-tab", i, Event::PluginTab(tab))
                .justify_center()
                .rounded(px(8.0))
                .px(px(if self.narrow { 7.0 } else { 12.0 }))
                .h(px(29.0))
                .bg(white(0.13 * amount))
                .text_color(mix(rgb(DIM), rgb(INK), amount))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tab.label())
        });
        row()
            .mt(px(12.0))
            .gap(px(4.0))
            .flex_wrap()
            .when(!self.controller, |r| r.child(key_hint("[")))
            .children(tabs)
            .when(!self.controller, |r| r.child(key_hint("]")))
    }

    fn plugin_heading(&self) -> Div {
        let padding = px(if self.narrow { 12. } else { 17. });
        self.page_title(self.state.rows.title("plugins"))
            .child(self.plugin_tabs())
            .flex_none()
            .px(padding)
            .pt(padding)
            .mb(px(12.))
    }

    fn body(&self, scan: Option<Div>, offset: f32, shared_tabs: bool) -> Div {
        let state = self.state;
        let searching = self.searching;
        let offline = state.rows.get(Item::Scalar(Preference::Network)).is_some_and(|field| !field.checked());
        let changed =
            self.visible.iter().any(|item| !self.detail(*item) && state.rows.get(*item).is_some_and(Field::resettable));
        let legend = self.effects.visibility(&format!("reset-legend:{}:{searching}", self.section), changed);
        let padding = px(if self.narrow { 12.0 } else { 17.0 });
        let mut page = column().absolute().left_0().w_full().top(px(offset)).h_full();
        let scrolling_title = if !searching && self.section == "plugins" {
            if !shared_tabs {
                page = page.child(self.plugin_heading());
            }
            None
        } else {
            let heading = if searching { tr("settings-results").to_owned() } else { state.rows.title(self.section) };
            Some(
                self.page_title(heading)
                    .when_some(scan, |title, scan| title.child(div().mt(px(9.0)).child(scan)))
                    .when(!searching && self.section != "appearance", |header| header.mb(px(12.0))),
            )
        };
        let start = usize::from(scrolling_title.is_some());
        let target = self.scroll.following().filter(|_| !self.outgoing);
        let layout = super::scroll::RowLayout::default();
        let list = div()
            .id(if self.outgoing { "settings-previous" } else { "settings-content" })
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll.handle)
            .when(!self.outgoing, |list| list.on_scroll(self.wheel(self.scroll)))
            .px(padding)
            .pb(padding)
            .when_some(scrolling_title, |list, title| list.pt(padding).child(title))
            .children(self.visible.iter().enumerate().map(|(index, item)| {
                if *item == Item::AddPlugin {
                    return div().into_any_element();
                }
                let row = self.setting(index, *item);
                let row = if index == 0 { self.standalone_login(row) } else { row };
                if target == Some(index + start) { layout.track(row) } else { row.into_any_element() }
            }))
            .when(self.visible.is_empty(), |list| {
                list.child(small().mt(px(12.0)).child(tr(if searching {
                    "settings-empty"
                } else if self.section == "plugins" {
                    "settings-catalog-empty"
                } else {
                    "settings-defaults"
                })))
            })
            .when(!searching && offline && (self.section == "plugins" || PLUGINS.contains(&self.section)), |list| {
                list.child(small().mt(px(14.0)).child(tr("settings-offline")))
            })
            .when(legend > 0., |list| {
                let info = row()
                    .flex_none()
                    .gap(px(6.0))
                    .flex_wrap()
                    .child(modified_dot(self.palette, 1.0))
                    .child(small().child(tr("settings-modified")))
                    .child(small().child("·"))
                    .child(reset_icon(self.palette))
                    .child(small().child(tr("settings-reset")));
                list.child(reveal(&state.legend_height, legend, info, 0.).mt(px(14.) * legend))
            });
        page.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .when(target.is_some(), |pane| {
                    pane.child(layout.before_list(self.scroll.clone(), self.effects.clone()))
                })
                .child(list),
        )
    }

    fn menu(&self, menu: &Menu, progress: f32, anchor: gpui::Bounds<gpui::Pixels>, labels: Vec<String>) -> Div {
        let state = self.state;
        let longest = labels.iter().map(|label| label.chars().count()).max().unwrap_or_default();
        let width = (self.viewport.0 - 20.0).clamp(1.0, (longest as f32 * 8. + 58.).clamp(202., 360.));
        let left = (f32::from(anchor.right()) - width).min(self.viewport.0 - width - 8.0).max(8.0);
        let search_height = if menu.unfiltered.is_some() { 36.0 } else { 0.0 };
        let count = menu.choices.len().max(1);
        let desired = (count as f32 * 30.0 + 12.0).min(248.0) + search_height;
        let above = f32::from(anchor.top()) - 12.0;
        let below = self.viewport.1 - f32::from(anchor.bottom()) - 12.0;
        let up = below < if menu.unfiltered.is_some() { 248.0 + search_height } else { desired } && above > below;
        let available = (if up { above } else { below }).max(64.0);
        let height = self.effects.dimension("choice-height".into(), desired.min(available)).min(available);
        let top = (if up { f32::from(anchor.top()) - height - 4.0 } else { f32::from(anchor.bottom()) + 4.0 })
            .clamp(8., (self.viewport.1 - height - 8.).max(8.));
        let options = labels.into_iter().enumerate().map(|(index, text)| {
            let option = &menu.choices[index];
            let full = text.clone();
            let focused = index == menu.index && !menu.filtering;
            let amount = self.effects.value(format!("option-{option}"), focused);
            self.click("settings-choice", index, Event::Choose(index))
                .tooltip(move |_, cx| Tooltip::view(full.clone(), cx))
                .w_full()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(white(0.08 * amount))
                .when(focused, |button| button.child(self.effects.marker_in_pane(px(8.), true)))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .when(menu.selected_choice(option), |button| button.text_color(self.palette.accent_soft).child("✓"))
        });
        let entity = self.entity.clone();
        let thumb = scrollbar::thumb(
            height - 12.0 - search_height,
            menu.choices.len() as f32 * 30.0,
            -f32::from(menu.scroll.handle.offset().y),
        );
        let list = div()
            .id("settings-list")
            .size_full()
            .when(menu.choices.is_empty(), |list| {
                list.child(row().size_full().justify_center().text_color(rgb(DIM)).child(tr("app-empty")))
            })
            .overflow_y_scroll()
            .track_scroll(&menu.scroll.handle)
            .when(thumb.is_some(), |list| list.pr(px(12.)))
            .on_scroll(self.wheel(&menu.scroll))
            .children(options);
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                entity.update(cx, |this, cx| this.settings_event(Event::Cancel, window, cx));
            }))
            .child(
                div()
                    .occlude()
                    .absolute()
                    .left(px(left))
                    .top(px(top + (if up { 4.0 } else { -4.0 }) * (1.0 - progress)))
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(white(0.14))
                    .bg(rgb(DIALOG))
                    .shadow(theme::drop_shadow(6.0, 24.0, 0.0, 0.54))
                    .p(px(5.0))
                    .flex()
                    .flex_col()
                    .when(menu.unfiltered.is_some(), |panel| {
                        panel.child(
                            row()
                                .h(px(32.))
                                .mb(px(4.))
                                .flex_none()
                                .relative()
                                .rounded(px(7.))
                                .bg(white(0.055))
                                .when(menu.filtering, |field| {
                                    field.px(px(10.)).child(state.input.clone()).child(self.effects.marker())
                                })
                                .when(!menu.filtering, |field| {
                                    field.child(
                                        self.click("settings-menu-search", 0, Event::MenuSearch)
                                            .size_full()
                                            .px(px(10.))
                                            .text_color(rgb(DIM))
                                            .child(div().flex_1().min_w_0().truncate().child(
                                                if menu.query.is_empty() {
                                                    tr("ui-search").to_string()
                                                } else {
                                                    menu.query.clone()
                                                },
                                            ))
                                            .child("/"),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(list)
                            .when_some(thumb, |pane, thumb| pane.child(scrollbar::bar(thumb, white(0.28)))),
                    ),
            )
    }

    fn dialog_field(
        &self,
        dialog: &Dialog,
        index: usize,
        name: impl Into<String>,
        input: &Entity<super::TextInput>,
    ) -> Div {
        let entity = self.entity.clone();
        let focused = dialog.index == index;
        let amount = self.effects.value(name, focused);
        row()
            .relative()
            .w_full()
            .h(px(34.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(white(0.13))
            .bg(mix(white(0.05), self.palette.accent_wash(0.075), amount))
            .when(focused, |field| field.child(self.effects.marker()))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                entity.update(cx, |this, cx| this.settings_event(Event::Dialog(index), window, cx));
            })
            .child(input.clone())
    }

    fn dialog_actions(&self, dialog: &Dialog, buttons: Div, confirm: &'static str, progress: f32) -> Div {
        let feedback = &dialog.feedback;
        let mut actions = column().flex_none();
        if let Some(mut error) = feedback.text.clone() {
            if error == tr("plugins-database-unavailable") && matches!(confirm, "settings-apply" | "plugins-login") {
                let retry = honeyamp_i18n::format("plugins-form-retry", &[("action", tr(confirm).into())]);
                error.push('\n');
                error.push_str(&retry);
            }
            let gap = if self.viewport.1 < 350. { 7. } else { 12. };
            let message = small()
                .id("settings-dialog-error")
                .flex_none()
                .max_h(px((self.viewport.1 * 0.2).clamp(18.0, 85.0)))
                .overflow_y_scroll()
                .text_color(self.palette.accent_soft)
                .child(error);
            actions = actions.child(reveal(&feedback.height, feedback.amount, message, gap));
        }
        actions.child(buttons).opacity(progress)
    }

    fn dialog(&self, dialog: &Dialog, progress: f32) -> Div {
        let state = self.state;
        let cancel = dialog.cancel();
        let missing_link = dialog.missing_link;
        let mut content = column()
            .id("settings-dialog-body")
            .min_h_0()
            .gap(px(if self.viewport.1 < 350. && dialog.prompt.field_count() > 0 { 7. } else { 12. }))
            .overflow_y_scroll()
            .track_scroll(&dialog.scroll.handle)
            .on_scroll(self.wheel(&dialog.scroll));
        let confirm = match &dialog.prompt {
            Prompt::Plugin(review) => {
                content = content
                    .child(self.review(review, dialog))
                    .when(review.shows_access(), |body| body.child(self.package_info(review, dialog)));
                review.label()
            }
            Prompt::ClearFolders => {
                content = content.child(title(tr("settings-roots"))).child(small().child(tr("settings-clear-folders")));
                "settings-apply"
            }
            Prompt::Reset => {
                content =
                    content.child(title(tr("settings-reset-title"))).child(small().child(tr("settings-reset-info")));
                "settings-restore"
            }
            Prompt::Permission(index) => {
                let provider = honeyamp_core::net::bundled_provider(*index == 1);
                let granted = state.rows.get(Item::Permission(*index)).is_some_and(Field::checked);
                content = content
                    .child(title(section_title(PLUGINS[*index])))
                    .children(self.author(provider, Author::Dialog(dialog)))
                    .child(small().child(tr("settings-bundled")))
                    .child(div().child(tr(if *index == 0 { "welcome-lyrics" } else { "welcome-pictures" })));
                content = content.children(review::bundled_hosts(provider));
                if state.rows.get(Item::Scalar(Preference::Network)).is_some_and(|field| !field.checked()) {
                    content = content.child(small().child(tr("settings-offline")));
                }
                if granted { "settings-revoke" } else { "settings-allow" }
            }
            Prompt::Folders(folders) => {
                let entries = folders.iter().enumerate().map(|(index, path)| {
                    self.button("settings-folder", index, Event::Dialog(index), dialog.index == index)
                        .flex_none()
                        .w_full()
                        .h(px(40.0))
                        .child(div().min_w_0().flex_1().truncate().child(path.display().to_string()))
                        .child(icon(Icon::Close, 14.0, rgb(DIM)))
                });
                content = content
                    .p(px(4.0))
                    .max_h(px(375.0))
                    .child(
                        column()
                            .flex_none()
                            .gap(px(12.0))
                            .child(title(tr("settings-roots")))
                            .child(small().child(tr("settings-roots-info"))),
                    )
                    .children(entries)
                    .child(
                        self.button("settings-add", 0, Event::Dialog(folders.len()), dialog.index == folders.len())
                            .flex_none()
                            .child(icon(Icon::Add, 13.0, rgb(INK)))
                            .child(tr("welcome-add")),
                    );
                "settings-apply"
            }
            Prompt::RemoveSource(id) => {
                content = content
                    .child(title(tr("plugins-source-remove")))
                    .child(bold().child(id.clone()))
                    .child(small().child(tr("plugins-source-warning")));
                "plugins-source-remove"
            }
            Prompt::Logout(logout) => {
                let (heading, info, action) = match logout.mode {
                    LogoutMode::Expired => ("plugins-logout-expired", "plugins-logout-expired-info", "ui-close"),
                    LogoutMode::Choose => {
                        ("plugins-logout-offline", "plugins-logout-offline-info", "plugins-logout-keep")
                    }
                    LogoutMode::RemoveOnly => {
                        ("plugins-logout-required", "plugins-logout-required-info", "plugins-logout-remove")
                    }
                };
                content = content
                    .child(title(tr(heading)))
                    .child(bold().child(logout.name.clone()))
                    .child(small().child(tr(info)));
                action
            }
            Prompt::Session(form) => {
                let author = form.author.as_deref().unwrap_or(tr("ui-power-unknown"));
                let heading = column()
                    .gap(px(5.))
                    .flex_none()
                    .child(title(tr("plugins-login")))
                    .child(bold().child(form.name.clone()))
                    .child(small().child(format!("{} · {author} · {}", tr("plugins-author"), form.id)))
                    .child(small().child(tr("plugins-web-save")))
                    .when(form.read, |heading| {
                        heading.child(bold().text_color(self.palette.accent_soft).child(tr("plugins-web-read")))
                    });
                content = content.child(heading);
                for (i, (field, input)) in form.fields.iter().enumerate() {
                    let name = if field.optional {
                        format!("{} · {}", field.label, tr("plugins-optional"))
                    } else {
                        field.label.clone()
                    };
                    let label = row()
                        .flex_wrap()
                        .justify_between()
                        .gap(px(4.))
                        .child(bold().min_w_0().child(name))
                        .child(small().min_w_0().text_color(self.palette.accent_soft).child(field.host.clone()));
                    content = content.child(column().flex_none().gap(px(6.)).child(label).child(self.dialog_field(
                        dialog,
                        i,
                        format!("web-field-{i}"),
                        input,
                    )));
                }
                if state.show_busy() { "plugins-busy" } else { "plugins-login" }
            }
            Prompt::AddLink | Prompt::AddSource | Prompt::Client { .. } => {
                let client = matches!(dialog.prompt, Prompt::Client { .. });
                let second = match &dialog.prompt {
                    Prompt::Client { secret, .. } => secret,
                    _ => &state.link_url,
                };
                let source = matches!(dialog.prompt, Prompt::AddSource);
                content = content.child(title(tr(if client {
                    "plugins-client"
                } else if source {
                    "plugins-source-add"
                } else {
                    "settings-link-add"
                })));
                let labels = if client {
                    ["plugins-client-id", "plugins-client-secret"]
                } else if source {
                    ["plugins-source-url", "plugins-source-key"]
                } else {
                    ["settings-link-label", "settings-link-url"]
                };
                for (index, (name, input)) in [(labels[0], &state.input), (labels[1], second)].into_iter().enumerate() {
                    let field = self.dialog_field(dialog, index, name, input);
                    content =
                        content.child(column().flex_none().gap(px(6.0)).child(small().child(tr(name))).child(field));
                }
                if let Prompt::Client { endpoint, .. } = &dialog.prompt {
                    content =
                        content.child(small().child(tr("plugins-client-help"))).child(small().child(endpoint.clone()));
                } else if missing_link {
                    content =
                        content.child(small().text_color(self.palette.accent_soft).child(tr("plugins-web-required")));
                } else {
                    content = content.child(small().child(tr(if source {
                        "plugins-source-check"
                    } else {
                        "settings-link-url-info"
                    })));
                }
                if source { "plugins-source-trust" } else { "settings-apply" }
            }
            Prompt::RemoveLink(_) => {
                content = content
                    .child(title(tr("settings-link-remove")))
                    .child(small().child(tr("settings-link-remove-info")));
                "settings-link-remove"
            }
        };
        let (delay, remaining) = match &dialog.prompt {
            Prompt::Plugin(review) => (review.delay_seconds(), review.remaining()),
            _ => (0, 0),
        };
        let scroll = dialog.scroll.handle.clone();
        let measure_thumb = move || {
            let height = f32::from(scroll.bounds().size.height);
            let max = f32::from(scroll.max_offset().y);
            scrollbar::thumb(height, height + max, -f32::from(scroll.offset().y))
        };
        let thumb = measure_thumb();
        let access = matches!(&dialog.prompt, Prompt::Plugin(review) if review.shows_access());
        if thumb.is_some()
            || access
            || self.viewport.1 < 350.
                && matches!(dialog.prompt, Prompt::Client { .. } | Prompt::Session(_) | Prompt::AddSource)
        {
            // Leave 12 px between controls and the 4 px thumb with its 3 px inset.
            content = content.pr(px(19.));
        }
        let close_only = dialog.close_only();
        let buttons = row().flex_none().justify_end().flex_wrap().gap(px(9.0)).child(
            self.button("settings-cancel", 0, Event::Cancel, dialog.index == cancel).child(tr(if close_only {
                "ui-close"
            } else {
                "settings-cancel"
            })),
        );
        let buttons = if close_only {
            buttons
        } else {
            buttons.child(
                self.button("settings-ok", 0, Event::Dialog(cancel + 1), dialog.index == cancel + 1 && remaining == 0)
                    // Ending the countdown must not move Cancel out from under the pointer.
                    .when(delay > 0, |button| {
                        let widest = format!("{} · {delay} {}", tr(confirm), tr("plugins-seconds"));
                        button.min_w(px(self.label_width(widest.into()) + 24.))
                    })
                    .when(remaining > 0, |button| {
                        button
                            .opacity(0.65)
                            .when(dialog.index > cancel, |button| button.child(self.button_marker(false)))
                    })
                    .child(if remaining > 0 {
                        format!("{} · {remaining} {}", tr(confirm), tr("plugins-seconds"))
                    } else {
                        tr(confirm).to_owned()
                    }),
            )
        };
        let buttons = buttons.when(dialog.offers_keep(), |buttons| {
            buttons.child(
                self.button("settings-remove-copies", 0, Event::Dialog(Logout::REMOVE), dialog.index == Logout::REMOVE)
                    .child(tr("plugins-logout-remove")),
            )
        });
        // Make the card opaque before the form labels reach full contrast.
        // Otherwise two sets of text are legible in the same place mid-fade.
        let cover = honeyamp_ui::fades::CardFade::new(progress).surface;
        row().absolute().inset_0().occlude().justify_center().bg(Rgba { a: 0.56 * progress, ..rgb(0) }).child(
            column()
                .gap(px(if self.viewport.1 < 350. { 7. } else { 12. }))
                .relative()
                .top(px(9.0 * (1.0 - progress)))
                .w(px(match dialog.prompt {
                    Prompt::Plugin(_) => 690.0,
                    Prompt::Logout(_) => 520.0,
                    _ => 418.0,
                }))
                .max_w(px((self.viewport.0 - 36.0).max(1.0)))
                .max_h(px((self.viewport.1 - 36.0).max(1.0)))
                .rounded(px(17.0))
                .p(px(if self.viewport.1 < 350.0 { 10.0 } else { 22.0 }))
                .border_1()
                .border_color(white(0.14 * cover))
                .bg(Rgba { a: cover, ..rgb(DIALOG) })
                .shadow(theme::drop_shadow(9.0, 28.0, 0.0, 0.6 * progress))
                .child(
                    column()
                        .opacity(progress)
                        .relative()
                        .min_h_0()
                        .child(content)
                        .on_children_prepainted(move |_, window, _| {
                            // Validation can shrink the pane even when motion is reduced.
                            if measure_thumb() != thumb {
                                window.request_animation_frame();
                            }
                        })
                        .when(access && thumb.is_some(), |pane| review_edges(pane, &dialog.scroll.handle))
                        .when_some(thumb, |pane, thumb| pane.child(scrollbar::bar(thumb, white(0.5)))),
                )
                // Keep the default grant visible even when the permissions need scrolling.
                .children(match &dialog.prompt {
                    Prompt::Plugin(review) => self.install_choice(review, dialog).map(|row| row.opacity(progress)),
                    _ => None,
                })
                .child(self.dialog_actions(dialog, buttons, confirm, progress)),
        )
    }
}

// The spectrum can change while the entire settings card stays still.
// Keep edits on the main window and invalidate the card on its notifications.
pub(super) struct SettingsCard {
    owner: gpui::WeakEntity<MainWindow>,
    meter: Entity<Meter>,
}

struct Meter(FooterMeter);

impl Render for Meter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.overlay()
    }
}

impl SettingsCard {
    pub(super) fn bind(cx: &mut Context<MainWindow>) -> Entity<Self> {
        let owner = cx.entity();
        cx.new(|cx| {
            cx.observe(&owner, |_, _, cx| cx.notify()).detach();
            cx.observe_global::<theme::Theme>(|_, cx| cx.notify()).detach();
            Self { owner: owner.downgrade(), meter: cx.new(|_| Meter(FooterMeter::default())) }
        })
    }
}

impl Render for SettingsCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let meter = self.meter.read(cx).0.clone();
        meter.clear();
        self.owner.update(cx, |owner, cx| owner.settings_card(window, cx, &meter)).unwrap_or_else(|_| div())
    }
}

impl MainWindow {
    pub(in crate::main_window) fn settings_element(&self, window: &Window, cx: &Context<Self>) -> Div {
        let Some(state) = &self.settings else { return div() };
        let meter = state.card.read(cx).meter.clone();
        // Keep live data and overlays inline. A second layout root also
        // rounds the edges of a fractional viewport twice.
        let card = if window.scale_factor().fract() == 0.
            && state.section != "library"
            && state.section != "plugins"
            && state.query.is_empty()
            && state.menu.is_none()
            && state.dialog.is_none()
            && state.focus != Focus::Edit
        {
            state.card.clone().cached(gpui::StyleRefinement::default().size_full()).into_any_element()
        } else {
            state.card.clone().into_any_element()
        };
        div().absolute().inset_0().child(card).child(meter)
    }

    fn settings_card(&mut self, window: &mut Window, cx: &mut Context<Self>, meter: &FooterMeter) -> Div {
        let scan = if self
            .settings
            .as_ref()
            .is_some_and(|state| state.section == "library" && state.query.trim().is_empty())
        {
            self.scan_bar(window, cx)
        } else {
            None
        };
        let Some(state) = self.settings.as_mut() else { return div() };
        if state.menu.as_ref().is_some_and(|menu| menu.item == Some(Item::SoundPreset)) && crate::sound::external(cx) {
            state.dismiss_menu();
            window.focus(&state.handle, cx);
        }
        let motion = &state.motion;
        motion.begin(window, cx);
        let layer = if state.dialog.is_some() {
            2
        } else if state.menu.is_some() {
            1
        } else {
            0
        };
        motion.layer(if layer == 0 && state.focus == Focus::Edit { 3 } else { layer });
        let menu_opacity = motion.visibility("menu", layer == 1);
        let dialog_opacity = motion.visibility("dialog", layer == 2 || state.holding_review());
        let error = state.error.as_ref().filter(|_| state.dialog.is_none());
        state.feedback.update(error, motion.visibility("settings-error", error.is_some()));
        if let Some(dialog) = &mut state.dialog {
            dialog.missing_link =
                matches!(dialog.prompt, Prompt::AddLink) && state.error.as_deref() == Some(tr("plugins-web-required"));
            let error = state.error.as_ref().filter(|_| !dialog.missing_link);
            dialog.feedback.update(error, motion.visibility("dialog-error", error.is_some()));
        }
        // Keep only the presentation. Reopening immediately gives input to the new overlay.
        if menu_opacity < 0.001 || layer != 0 {
            state.fading_menu = None;
        }
        if dialog_opacity < 0.001 || layer != 0 || state.editing_text() {
            state.fading_dialog = None;
        }
        // Reload applies the language after the new config has arrived.
        if state.rows.language_changed() {
            state.reselect();
        }
        let frame = Frame::begin(window, cx);
        let clock = Clock::global(cx);
        let now = frame.now;
        let mut scrolling = state.sidebar.advance(clock, now, None);
        let ring = (layer == 0 && state.focus == Focus::Row).then_some(&state.motion);
        scrolling |= state.scroll.advance(clock, now, ring);
        scrolling |= state.menu.as_ref().is_some_and(|m| m.scroll.advance(clock, now, None));
        scrolling |= state.dialog.as_ref().is_some_and(|d| d.scroll.advance(clock, now, Some(&state.motion)));
        let sidebar = state.sidebar.record_offset();
        let body = state.scroll.record_offset();
        let menu = state.menu.as_ref().map_or(px(0.), |m| m.scroll.record_offset());
        state.motion.scroll_by(match layer {
            1 => menu,
            0 if state.focus == Focus::Sidebar => sidebar,
            0 if matches!(state.focus, Focus::Row | Focus::Edit) => body,
            _ => px(0.),
        });
        if scrolling {
            honeyamp_ui::debug::animate(window, cx, "settings scroll");
        }
        state.opened.get_or_insert(now);
        let (amount, top) = state.entrance_at(clock, state.closing.unwrap_or(now));
        let reduced = clock.reduce_motion();
        let phase = state.previous.as_ref().filter(|_| !reduced).map_or(1., |old| old.progress(now));
        let offset = state.previous.as_ref().map_or(0.0, |old| old.offset(phase.max(0.)));
        state.motion.align_while_sliding(match layer {
            1 => menu_opacity < 1.0,
            2 => {
                dialog_opacity < 1.0
                    || state.dialog.as_ref().is_some_and(|d| {
                        d.index < d.prompt.field_count() || (d.feedback.text.is_some() && d.feedback.amount < 1.)
                    })
            }
            // The input already animates its width. A second spring would leave
            // the selected value outside the focus ring while the field opens.
            _ if state.focus == Focus::Edit => true,
            _ => amount < 1.0 || state.closing.is_some() || (offset != 0.0 && state.focus == Focus::Row),
        });
        if phase >= 1.0 {
            state.previous = None;
        }
        let closing = state.closing.map_or(1.0, |time| clock.tween_at(time, 1.0, 0.0, super::DISMISS).value(now));
        // A setup card is replacing Settings. Keep the library covered until
        // the new card has its own backdrop.
        let replacing = self.welcome.is_some() && state.closing.is_some();
        let dim = if state.from_setup { 1.0 - 0.52 * amount } else { 0.48 * amount };
        let backdrop = dim * closing + if replacing { 1.0 - closing } else { 0.0 };
        let menu_opacity = menu_opacity * amount * closing;
        let dialog_opacity = dialog_opacity * amount * closing;
        state.motion.opacity(match layer {
            1 => menu_opacity,
            2 => dialog_opacity,
            _ => {
                let page = if state.focus == Focus::Row { phase.max(0.) } else { 1. };
                page * amount * closing * (1. - dialog_opacity.max(menu_opacity))
            }
        });
        if closing <= 0.0 {
            let entity = cx.entity();
            window.defer(cx, move |window, cx| entity.update(cx, |this, cx| this.finish_settings_close(window, cx)));
        } else if amount < 1.0 || closing < 1.0 || phase < 1.0 || state.closing.is_some() {
            honeyamp_ui::debug::animate(window, cx, "settings");
        }
        let viewport = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let width = super::card_width(viewport.0);
        let height = (viewport.1 - 20.0).clamp(1.0, 650.0);
        let view = View {
            controller: crate::controller::active(cx),
            login_pending: crate::app::state(cx).login_pending,
            app: cx,
            state,
            section: &state.section,
            searching: !state.query.trim().is_empty(),
            tab: state.rows.plugin_tab,
            visible: &state.visible,
            scroll: &state.scroll,
            effects: &state.motion,
            account_motion: &state.account_motion,
            reduced,
            outgoing: false,
            window,
            font: gpui::font(frame.font.clone()),
            palette: frame.palette,
            entity: cx.entity(),
            narrow: super::narrow(viewport.0),
            viewport,
        };
        let header = preferences::header().child(preferences::title(tr("settings-title"))).child(
            view.click("settings-close", 0, Event::Close)
                .absolute()
                .right(px(10.0))
                .size(px(29.0))
                .justify_center()
                .rounded(px(8.0))
                .child(icon(Icon::Close, 16.0, rgb(DIM))),
        );
        // A tab change replaces only the list. Keep the shared controls
        // painted and clickable even as the outgoing rows disappear.
        let shared_tabs = view.section == "plugins"
            && !view.searching
            && state.previous.as_ref().is_some_and(|p| p.section == "plugins" && p.query.trim().is_empty());
        let content = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .when_some(state.previous.as_ref().filter(|_| phase < 0.0), |pages, old| {
                let previous = View {
                    controller: view.controller,
                    login_pending: view.login_pending,
                    app: cx,
                    state,
                    section: &old.section,
                    searching: !old.query.trim().is_empty(),
                    tab: old.tab,
                    visible: &old.visible,
                    scroll: &old.scroll,
                    effects: &old.motion,
                    account_motion: &old.account_motion,
                    reduced: false,
                    outgoing: true,
                    window,
                    font: view.font.clone(),
                    palette: frame.palette,
                    entity: cx.entity(),
                    narrow: view.narrow,
                    viewport,
                };
                pages.child(previous.body(None, old.offset(phase), shared_tabs).opacity(-phase))
            })
            .child(view.body(scan, offset, shared_tabs).opacity(phase.max(0.)).occlude())
            .when(phase < 0., |pane| pane.child(div().absolute().inset_0().occlude()));
        let pages = column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(white(0.012))
            .when(shared_tabs, |pane| pane.child(view.plugin_heading()))
            .child(content);
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(view.narrow, |body| body.flex_col())
            .child(view.sidebar())
            .child(pages);
        let resettable = view.focused(Focus::Row)
            && state.visible.get(state.index).and_then(|item| state.rows.get(*item)).is_some_and(Field::resettable);
        let preset = view.focused(Focus::Row) && state.visible.get(state.index) == Some(&Item::SoundPreset);
        let mut shortcuts = vec![
            (2, "j k", tr("welcome-move")),
            if preset {
                (1, "p", tr("sound-title"))
            } else if view.focused(Focus::Row) && state.has_path_picker() {
                (1, "p", tr("ui-select"))
            } else if view.focused(Focus::Row) && state.has_permissions() {
                (1, "p", tr("settings-permissions"))
            } else {
                (4, "h l", tr("settings-panels"))
            },
            (
                0,
                "enter",
                tr(
                    if state.focus == Focus::Row
                        && matches!(
                            state.visible.get(state.index),
                            Some(
                                Item::Step(_)
                                    | Item::SoundPreset
                                    | Item::Plugin(_)
                                    | Item::Bundled(_)
                                    | Item::Permission(_)
                                    | Item::BundledDetails(_)
                                    | Item::Release(..)
                            )
                        )
                    {
                        "ui-select"
                    } else {
                        "settings-edit"
                    },
                ),
            ),
            (5, "/", tr("settings-search")),
            (1, "escape", tr("platform-back")),
        ];
        if resettable {
            shortcuts.insert(3, (6, "r", tr("settings-reset")));
        }
        if preset && crate::sound::external(cx) {
            shortcuts.retain(|(_, keys, _)| *keys != "enter");
        }
        if !state.history.is_empty() && state.before_search.is_none() {
            shortcuts.retain(|(_, keys, _)| *keys != "h l");
            if let Some((_, keys, _)) = shortcuts.last_mut() {
                *keys = "h escape";
            }
        }
        let labels: Vec<_> = shortcuts
            .iter()
            .filter_map(|&(rank, keys, label)| {
                let buttons = match keys {
                    "j k" => "down up",
                    "h l" => "left right",
                    "h escape" => "left escape",
                    // The contextual Settings shortcut has no controller equivalent.
                    "p" => return None,
                    _ => keys,
                };
                let caps = buttons
                    .split_whitespace()
                    .filter_map(|name| crate::controller::binding(cx, state.editing_text(), name))
                    .collect::<Vec<_>>();
                (!caps.is_empty())
                    .then(|| (rank, caps.iter().map(|s| s.as_ref()).collect::<Vec<&str>>().join(" "), label))
            })
            .collect();
        let mapped: Vec<_> = labels.iter().map(|(rank, keys, label)| (*rank, keys.as_str(), *label)).collect();
        let fade = honeyamp_ui::fades::CardFade::new(amount * closing);
        let content = column()
            .size_full()
            .opacity(fade.content)
            .child(header)
            .child(body)
            .when_some(state.feedback.text.clone(), |card, error| {
                let message = small()
                    .flex_none()
                    .px(px(12.0))
                    .py(px(6.0))
                    .text_center()
                    .text_color(view.palette.accent_soft)
                    .child(error);
                card.child(reveal(&state.feedback.height, state.feedback.amount, message, 0.))
            })
            .child(honeyamp_ui::search_popup::shortcut_footer(
                if view.controller { &mapped } else { &shortcuts },
                None,
                (fade.content == 1.0 && menu_opacity == 0. && dialog_opacity == 0.).then_some(meter),
                frame.palette,
                window,
                cx,
            ));
        let card = div()
            .relative()
            .top(px(top))
            .opacity(fade.surface)
            .w(px(width))
            .h(px(height))
            .child(state.shadow.drop_layer(theme::radius::CARD, 12., 50., 0., 0.72))
            .child(preferences::card().size_full().child(content));
        row()
            .absolute()
            .inset_0()
            .occlude()
            .justify_center()
            .track_focus(&state.handle)
            .bg(Rgba { a: backdrop, ..rgb(0) })
            .font_family(frame.font)
            .text_size(px(13.0))
            .line_height(px(19.0))
            .text_color(rgb(INK))
            .child(card)
            .when(state.fading_menu.is_some() || state.fading_dialog.is_some(), |overlay| {
                let outgoing = |effects| View {
                    effects,
                    outgoing: true,
                    font: view.font.clone(),
                    entity: view.entity.clone(),
                    ..view
                };
                overlay
                    .when_some(state.fading_menu.as_ref(), |root, last| {
                        last.motion.opacity(menu_opacity);
                        root.child(
                            outgoing(&last.motion)
                                .menu(&last.menu, menu_opacity, last.anchor, last.labels.clone())
                                .opacity(menu_opacity),
                        )
                        .child(last.motion.overlay())
                    })
                    .when_some(state.fading_dialog.as_ref(), |root, (dialog, motion)| {
                        motion.opacity(dialog_opacity);
                        root.child(outgoing(motion).dialog(dialog, dialog_opacity)).child(motion.overlay())
                    })
                    .child(div().absolute().inset_0().occlude())
            })
            .when_some(state.menu.as_ref(), |overlay, menu| {
                let Some((anchor, labels)) = menu.presentation(state) else { return overlay };
                overlay.child(view.menu(menu, menu_opacity, anchor, labels).opacity(menu_opacity))
            })
            .when_some(state.dialog.as_ref(), |overlay, dialog| overlay.child(view.dialog(dialog, dialog_opacity)))
            .child(state.motion.overlay())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_usage_stays_separate_when_the_music_cache_is_empty() {
        let usage = CacheUsage { audio_bytes: 0, pinned_bytes: 3 << 20, metadata_bytes: 7 };
        let (ordinary, copies) = cache_labels(CacheKind::Audio, usage);
        assert_eq!(ordinary, "0 B");
        assert!(copies.unwrap().contains("3.0 MiB"));
        assert_eq!(cache_labels(CacheKind::Metadata, usage), ("7 B".into(), None));
    }
}
