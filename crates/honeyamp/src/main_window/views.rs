//! The views in the regions of the main window that are not components of the UI
//! crate on their own: the title strip, the centre with the grid and the letter index,
//! and the left panel.

use std::sync::Arc;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Pixels, Point, RenderImage, Rgba,
    SharedString, StyleRefinement, Window, div, prelude::*, px,
};
use honeyamp_core::command::Command;
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_ui::album_grid::{AlbumGrid, MetaPart, VisualChanged};
use honeyamp_ui::command_line::SearchField;
use honeyamp_ui::controls::{Button, IconButton, TabHighlight, TabMenu, Tabs, Tooltip};
use honeyamp_ui::icon::{Icon, icon};
use honeyamp_ui::images::ImageStore;
use honeyamp_ui::letter_index::{LetterHighlight, LetterIndex};
use honeyamp_ui::lyrics::{LyricsNote, LyricsView};
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::now_playing::{LinkRows, NowPlaying, PanelFades, PanelTrack, TrackLink, WebLink, WebLinkRows};
use honeyamp_ui::shell::drag_area;
use honeyamp_ui::sized::sized;
use honeyamp_ui::text_input::TextInput;
use honeyamp_ui::theme::{self, Frame, Theme, text};
use honeyamp_ui::tint::{CoverColors, Palette, Rgb};

use super::source::OfflineAction;
use super::surface::LinkTags;
use crate::dispatch::{self, Action, Origin};
use crate::{app, build_info, updates};

mod selection;

// ---- title strip ------------------------------------------------------------------

/// The view tabs on the left, the filter field on the right.
pub(crate) struct TitleView {
    filter: Entity<TextInput>,
    views: Vec<SharedString>,
    pub(super) highlight: TabHighlight,
    pub(super) source_return: Option<SharedString>,
    pub(super) can_go_back: bool,
    pub(super) offline_action: Option<OfflineAction>,
    pub(super) source_tabs: Option<(Vec<SharedString>, usize)>,
    current: usize,
    more: Option<More>,
    /// How many tiles the filter matches, and the spelling it corrected the text to.
    count: Option<usize>,
    correction: Option<SharedString>,
}

/// The tab indices in the open menu. Only the overflow list depends on width.
struct More {
    menu: TabMenu,
    items: Vec<usize>,
    cursor: Option<usize>,
    scroll: honeyamp_ui::menu_scroll::MenuScroll,
}

impl More {
    fn all(count: usize, current: usize) -> Option<Self> {
        if current >= count {
            return None;
        }
        Some(Self {
            menu: TabMenu::All,
            items: (0..count).collect(),
            cursor: Some(current),
            scroll: Default::default(),
        })
    }

    fn selected(&self) -> Option<usize> {
        self.cursor.map(|at| self.items[at])
    }

    fn step(&mut self, forward: bool) {
        let count = self.items.len();
        self.cursor = Some(match (self.cursor, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        });
    }
}

pub(crate) enum TitleMenu {
    Back,
    Application(Point<Pixels>),
    SourceTab(usize),
    Offline(OfflineAction),
    More,
}

impl EventEmitter<TitleMenu> for TitleView {}

impl TitleView {
    pub(crate) fn new(filter: Entity<TextInput>, views: Vec<SharedString>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        cx.observe_global::<updates::State>(|_, cx| cx.notify()).detach();
        // The key hint of the field depends on whether it is focused and empty.
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        Self {
            filter,
            views,
            highlight: TabHighlight::default(),
            source_return: None,
            can_go_back: false,
            offline_action: None,
            source_tabs: None,
            current: 0,
            more: None,
            count: None,
            correction: None,
        }
    }

    /// Replaces the names of the views; the current one keeps its place if it can.
    pub(crate) fn set_views(&mut self, views: Vec<SharedString>, cx: &mut Context<Self>) {
        self.more = None;
        self.current = self.current.min(views.len().saturating_sub(1));
        self.views = views;
        cx.notify();
    }

    pub(crate) fn set_current(&mut self, current: usize, cx: &mut Context<Self>) {
        if self.current != current {
            self.more = None;
            self.current = current;
            cx.notify();
        }
    }

    fn tab_labels(&self) -> Vec<SharedString> {
        if let Some((tabs, _)) = &self.source_tabs {
            return tabs.clone();
        }
        let mut tabs = translated_views(&self.views);
        tabs.extend(self.source_return.clone());
        tabs
    }

    pub(crate) fn list_tabs(&mut self, cx: &mut Context<Self>) -> bool {
        let (count, current) = self.source_tabs.as_ref().map_or_else(
            || (self.views.len() + usize::from(self.source_return.is_some()), self.current),
            |(tabs, i)| (tabs.len(), *i),
        );
        self.more = More::all(count, current);
        cx.notify();
        self.more.is_some()
    }

    pub(crate) fn more_open(&self) -> bool {
        self.more.is_some()
    }

    pub(crate) fn close_more(&mut self, cx: &mut Context<Self>) {
        if self.more.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn more_key(&mut self, stroke: KeyStroke, cx: &mut Context<Self>) -> bool {
        let Some(more) = &mut self.more else { return false };
        let plain = |key| stroke == KeyStroke::plain(key);
        let next = plain(Key::Down) || plain(Key::Char('j')) || plain(Key::Home);
        if next || plain(Key::Up) || plain(Key::Char('k')) || plain(Key::End) {
            if plain(Key::Home) || plain(Key::End) {
                more.cursor = None;
            }
            more.step(next);
            if let Some(slot) = more.cursor {
                more.scroll.reveal(slot);
            }
            cx.notify();
            return true;
        }
        if plain(Key::Enter)
            && let Some(slot) = more.cursor
            && more.scroll.reveal_hidden(slot)
        {
            cx.notify();
            return true;
        }
        let selected = more.selected();
        self.close_more(cx);
        if plain(Key::Enter) {
            if selected == Some(self.views.len()) && self.source_return.is_some() {
                cx.emit(TitleMenu::SourceTab(0));
            } else if let Some(index) = selected
                && self.source_tabs.is_some()
            {
                cx.emit(TitleMenu::SourceTab(index));
            } else if let Some(name) = selected.and_then(|index| self.views.get(index)) {
                dispatch::post(Action::Command(Command::View(name.to_string())), Origin::Window, cx);
            }
            return true;
        }
        plain(Key::Escape)
    }

    /// Shows how many tiles the filter matches (`None` without a filter) and the
    /// spelling it corrected the text to.
    pub(crate) fn set_filter_info(&mut self, count: Option<usize>, correction: Option<String>, cx: &mut Context<Self>) {
        let correction = correction.map(SharedString::from);
        if self.count != count || self.correction != correction {
            self.count = count;
            self.correction = correction;
            cx.notify();
        }
    }
}

fn translated_views(names: &[SharedString]) -> Vec<SharedString> {
    names.iter().map(|name| honeyamp_i18n::view_name(name).to_owned().into()).collect()
}

impl Render for TitleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter.clone();
        let highlight = self.highlight.clone();
        let names = self.views.clone();
        let views = self.tab_labels();
        let language = crate::app::language_opacity(window, cx);
        let current = self.source_tabs.as_ref().map_or(self.current, |(_, i)| *i);
        let service = self.source_tabs.is_some();
        let offline = self.offline_action.filter(|_| service);
        let buttons = TitleButtons {
            back: self.can_go_back,
            reserve_back: service || self.source_return.is_some(),
            offline: offline.is_some(),
        };
        let menu = self.more.as_ref().map(|more| more.menu);
        let cursor = self.more.as_ref().and_then(More::selected);
        let scroll = self.more.as_ref().map(|more| more.scroll.clone()).unwrap_or_default();
        let (count, correction) = if self.source_tabs.is_some() {
            (None, None)
        } else {
            (self.count.map(|count| SharedString::from(count.to_string())), self.correction.clone())
        };
        let entity = cx.entity();
        sized(move |bounds, window, cx| {
            let width = f32::from(bounds.size.width) - button_space(buttons.offline);
            let badges = TitleBadges::new(
                width,
                button_space(buttons.reserve_back),
                build_info::Mark::current(),
                updates::available(cx),
            );
            // Keep a focused filter visible even in a narrow window.
            let field = if width >= 640.0 {
                Some(200.0)
            } else if width >= 520.0 || count.is_some() || filter.read(cx).focus_handle(cx).is_focused(window) {
                Some(NARROW_FILTER)
            } else {
                None
            };
            let show_correction = width >= 900.0 && correction.is_some();
            let strip = buttons.fit(width, &badges, field.is_some());
            let mut tabs_room = strip.tabs_room(field, show_correction);
            let bumpers = (crate::controller::active(cx) && tabs_room >= 400.0)
                .then(|| {
                    let cap = |command| super::mouse::shortcut_hint(cx, honeyamp_core::keymap::Context::Grid, &command);
                    let pair = (cap(Command::PreviousView)?, cap(Command::NextView)?);
                    (pair.0.len() <= 5 && pair.1.len() <= 5).then_some(pair)
                })
                .flatten();
            if bumpers.is_some() {
                tabs_room -= 2.0 * (28.0 + TITLE_GAP);
            }
            let show_tabs = field.is_none() || tabs_room >= 300.0 || Tabs::fits(&views, current, tabs_room, window, cx);
            // In a narrow window the tabs and filter take turns in the same space.
            let field = if show_tabs { field } else { field.map(|w| (w + tabs_room + strip.gap).max(0.0)) };
            let layout = [show_tabs, field.is_some()];
            let state =
                window.use_keyed_state("title-layout", cx, |_, _| layout.map(|shown| (shown, Tween::fixed(1.0))));
            let [tabs_alpha, field_alpha] = state.update(cx, |parts, cx| {
                let clock = Clock::global(cx);
                let now = clock.now();
                let alpha = title_opacities(parts, layout, clock, now);
                if parts.iter().any(|(shown, opacity)| *shown && !opacity.done(now)) {
                    honeyamp_ui::debug::animate(window, cx, "title layout");
                }
                alpha
            });
            let active = menu.filter(|m| match m {
                TabMenu::All => !views.is_empty(),
                TabMenu::Hidden { room } => *room == tabs_room && show_tabs,
            });
            if menu.is_some() && active.is_none() {
                entity.update(cx, TitleView::close_more);
            }

            let picked = entity.clone();
            let toggled = entity.clone();
            let pointed = entity.clone();
            let tabs = Tabs::new(views, current)
                .highlight(highlight, tabs_alpha * language)
                .menu_cursor(cursor.filter(|_| active.is_some()), scroll.clone(), move |index, _, cx| {
                    pointed.update(cx, |this, cx| {
                        if let Some(more) = &mut this.more
                            && more.selected() != Some(index)
                        {
                            more.cursor = more.items.iter().position(|&i| i == index);
                            cx.notify();
                        }
                    });
                })
                .on_select(move |index, _, cx| {
                    picked.update(cx, TitleView::close_more);
                    if index == names.len() && picked.read(cx).source_return.is_some() {
                        picked.update(cx, |_, cx| cx.emit(TitleMenu::SourceTab(0)));
                    } else if picked.read(cx).source_tabs.is_some() {
                        picked.update(cx, |_, cx| cx.emit(TitleMenu::SourceTab(index)));
                    } else if let Some(name) = names.get(index) {
                        dispatch::post(Action::Command(Command::View(name.to_string())), Origin::Window, cx);
                    }
                })
                .fit(show_tabs.then_some(tabs_room), active, move |window, cx| {
                    toggled.update(cx, |this, cx| {
                        if active.is_some() {
                            this.close_more(cx);
                            return;
                        }
                        let hidden = Tabs::hidden(
                            &this.tab_labels(),
                            this.source_tabs.as_ref().map_or(this.current, |(_, i)| *i),
                            tabs_room,
                            window,
                            cx,
                        );
                        if !hidden.is_empty() {
                            this.more = Some(More {
                                menu: TabMenu::Hidden { room: tabs_room },
                                items: hidden,
                                cursor: None,
                                scroll: Default::default(),
                            });
                            cx.emit(TitleMenu::More);
                        }
                        cx.notify();
                    })
                });
            let previous = entity.clone();
            let mut actions = div().flex().flex_none().items_center().gap(px(strip.gap));
            if let Some(action) = offline.filter(|_| !strip.filter_only) {
                let (id, icon, hint) = match action {
                    OfflineAction::Update => ("offline-update", Icon::Refresh, format!("{} · F5", action.label())),
                    OfflineAction::Stop => ("offline-stop", Icon::Stop, action.label().to_owned()),
                };
                let title = entity.clone();
                actions = actions.child(
                    IconButton::new(id, icon).active(action == OfflineAction::Stop).tooltip(hint).on_click(
                        move |event, _, cx| {
                            // A double click on refresh must not cancel the download.
                            if event.click_count() == 1 {
                                title.update(cx, |_, cx| cx.emit(TitleMenu::Offline(action)));
                            }
                        },
                    ),
                );
            }
            if let Some(field) = field {
                let filter = SearchField::new(filter)
                    .width(field)
                    .count(count)
                    .correction(correction.filter(|_| show_correction));
                let hint =
                    super::mouse::shortcut_hint(cx, honeyamp_core::keymap::Context::Grid, &Command::Filter(None));
                let filter = if let Some(hint) = hint { filter.key_hint(hint) } else { filter };
                actions = actions.child(div().flex_none().opacity(field_alpha).child(filter));
            }
            let palette = honeyamp_ui::controls::palette(window, cx);
            actions = actions
                .when(!strip.filter_only, |actions| {
                    actions.child(
                        IconButton::new("search-library", Icon::Search)
                            .tooltip(honeyamp_i18n::tr(if service { "source-search-all" } else { "app-search-lib" }))
                            .on_click(|_, _, cx| {
                                dispatch::post(Action::Command(Command::Search(None)), Origin::Window, cx);
                            }),
                    )
                })
                .child(
                    honeyamp_ui::controls::button_surface(
                        "application-menu",
                        palette.white(0.0),
                        palette.white(0.1),
                        window,
                        cx,
                    )
                    .size(px(HEADER_BUTTON))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .text_color(palette.text_2)
                    .tooltip(|_, cx| Tooltip::view(honeyamp_i18n::tr("app-menu"), cx))
                    .on_click(move |event, _, cx| {
                        let position = event.position();
                        entity.update(cx, |_, cx| cx.emit(TitleMenu::Application(position)));
                    })
                    .child("⋯"),
                );
            let actions = actions.children(badges.element(&palette, window, cx)).child(div().w(px(0.0)));
            let row = div().w(bounds.size.width).h(bounds.size.height).flex().items_center();
            row.gap(px(strip.gap))
                .when(strip.back, |row| {
                    if !buttons.back {
                        return row.child(div().flex_none().w(px(HEADER_BUTTON)));
                    }
                    let label = honeyamp_i18n::tr("source-back");
                    let hint = super::mouse::shortcut_hint(cx, honeyamp_core::keymap::Context::Grid, &Command::Back)
                        .map_or_else(|| label.to_owned(), |key| format!("{label} · {key}"));
                    row.child(
                        honeyamp_ui::controls::button_surface(
                            "source-back",
                            palette.white(0.),
                            palette.white(0.1),
                            window,
                            cx,
                        )
                        .size(px(HEADER_BUTTON))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .child(icon(Icon::ArrowUp, 18., palette.text).with_transformation(
                            gpui::Transformation::rotate(gpui::radians(-std::f32::consts::FRAC_PI_2)),
                        ))
                        .tooltip(move |_, cx| Tooltip::view(hint.clone(), cx))
                        .on_click(move |_, _, cx| {
                            previous.update(cx, |this, cx| {
                                this.close_more(cx);
                                cx.emit(TitleMenu::Back);
                            })
                        }),
                    )
                })
                .map(|row| {
                    if !show_tabs {
                        // The filter owns the strip. Keep the keyboard menu anchored to its start.
                        return row.child(div().absolute().left_0().top(px(6.)).child(tabs));
                    }
                    let cap = |key| {
                        div()
                            .flex_none()
                            .w(px(28.0))
                            .text_center()
                            .text_size(px(11.0))
                            .rounded(px(5.0))
                            .bg(palette.white(0.09))
                            .text_color(palette.text)
                            .child(key)
                    };
                    row.when_some(bumpers.as_ref(), |r, pair| r.child(cap(pair.0.clone())))
                        .child(div().flex_none().opacity(tabs_alpha * language).child(tabs))
                        .when_some(bumpers, |r, pair| r.child(cap(pair.1)))
                })
                .when(!strip.filter_only, |row| row.child(drag_area().flex_1().min_w_0()))
                .child(actions)
                .into_any_element()
        })
    }
}

/// The space between the parts of the title strip, and the narrowest the free stretch
/// between the tabs and the field gets.
const TITLE_GAP: f32 = 12.0;
const DRAG_MIN: f32 = 8.0;
const HEADER_BUTTON: f32 = 28.0;
const NARROW_FILTER: f32 = 140.0;
/// The widest the filter correction and the gap beside it get in SearchField.
const FILTER_CORRECTION: f32 = 230.0;

fn title_opacities(parts: &mut [(bool, Tween); 2], layout: [bool; 2], clock: &Clock, now: Time) -> [f32; 2] {
    for ((previous, opacity), shown) in parts.iter_mut().zip(layout) {
        if clock.reduce_motion() {
            *opacity = Tween::fixed(1.0);
        } else if shown && !*previous && opacity.done(now) {
            *opacity = clock.tween_at(now, 0.0, 1.0, Motion::FADE);
        }
        *previous = shown;
    }
    parts.map(|(_, opacity)| opacity.value(now))
}

fn button_space(visible: bool) -> f32 {
    if visible { HEADER_BUTTON + TITLE_GAP } else { 0. }
}

#[derive(Default)]
struct TitleButtons {
    back: bool,
    reserve_back: bool,
    offline: bool,
}

impl TitleButtons {
    fn fit(&self, width: f32, badges: &TitleBadges, field: bool) -> TitleLayout {
        // A service filter adds Back with the first character. Keep the text still
        // as it appears, but give an unused slot to a short tab with a chevron.
        const MIN_LABEL: f32 = 88.;
        let back = self.back || self.reserve_back && (field || badges.room(width - button_space(true)) >= MIN_LABEL);
        let room = badges.room(width - button_space(back));
        // Two gaps around the drag area, one each for Search and the menu,
        // and one per optional button. Close gaps before clipping a label.
        let badge = badges.mark.is_some() || badges.release.is_some();
        let gaps = 4. + f32::from(back) + f32::from(self.offline) + f32::from(badge);
        let available = room + gaps * TITLE_GAP;
        if field && available < MIN_LABEL {
            // At maximum zoom keep Back, the input and the application menu.
            let buttons = 1. + f32::from(back);
            let gap = 2.;
            let room = width + button_space(self.offline) - buttons * HEADER_BUTTON - (buttons + 1.) * gap;
            return TitleLayout { back, gap, room, filter_only: true };
        }
        let gap = ((available - MIN_LABEL) / gaps).clamp(0., TITLE_GAP);
        let room = available - gap * gaps;
        // The last few pixels of drag space can fit the rest of the tab button.
        TitleLayout { back, gap, room: room.max(HEADER_BUTTON), filter_only: false }
    }
}

struct TitleLayout {
    back: bool,
    gap: f32,
    room: f32,
    filter_only: bool,
}

impl TitleLayout {
    fn tabs_room(&self, field: Option<f32>, correction: bool) -> f32 {
        self.room - field.map_or(0., |w| w + self.gap) - if correction { FILTER_CORRECTION } else { 0. }
    }
}

fn build_badge_width(mark: build_info::Mark) -> f32 {
    match mark {
        build_info::Mark::Source(_) => 48.0,
        build_info::Mark::EarlyRelease => 54.0,
    }
}

const UPDATE_WIDTH: f32 = 54.0;
const BADGE_GAP: f32 = 6.0;

struct TitleBadges {
    mark: Option<build_info::Mark>,
    release: Option<String>,
    stacked: bool,
}

impl TitleBadges {
    fn new(width: f32, back: f32, mark: Option<build_info::Mark>, release: Option<String>) -> Self {
        if width < 300.0 {
            return Self { mark: None, release: None, stacked: false };
        }
        let mut badges = Self { mark, release, stacked: false };
        // Two 20 px pills fit vertically in the strip. Keep the space for the
        // current tab and More, or the filter when it takes their place.
        badges.stacked = badges.mark.is_some() && badges.release.is_some() && badges.room(width - back) < NARROW_FILTER;
        badges
    }

    fn room(&self, width: f32) -> f32 {
        width - DRAG_MIN - 2. * TITLE_GAP - self.actions_width()
    }

    fn actions_width(&self) -> f32 {
        let buttons = 2.0 * HEADER_BUTTON + 2.0 * TITLE_GAP;
        let badges = match (self.mark, self.release.is_some()) {
            (None, false) => return buttons,
            (Some(mark), false) => build_badge_width(mark),
            (None, true) => UPDATE_WIDTH,
            (Some(mark), true) if self.stacked => build_badge_width(mark).max(UPDATE_WIDTH),
            (Some(mark), true) => build_badge_width(mark) + BADGE_GAP + UPDATE_WIDTH,
        };
        buttons + TITLE_GAP + badges
    }

    fn element(self, palette: &Palette, window: &mut Window, cx: &mut App) -> Option<gpui::Div> {
        if self.mark.is_none() && self.release.is_none() {
            return None;
        }
        let mut group = div().flex().flex_none().items_center().gap(px(BADGE_GAP));
        if self.stacked {
            group = group.flex_col().gap(px(2.0));
        }
        if let Some(mark) = self.mark {
            let tooltip = SharedString::from(mark.explanation());
            let pill = mark_pill(mark.badge_label(), palette)
                .id("dev-badge")
                .w(px(build_badge_width(mark)))
                .justify_center()
                .cursor_pointer()
                .tooltip(move |_, cx| Tooltip::view(tooltip.clone(), cx))
                .on_click(|_, _, cx| dispatch::post(Action::Command(Command::About), Origin::Window, cx));
            group = group.child(honeyamp_ui::controls::HoverTint::new(
                pill,
                Rgba { a: 0.12, ..palette.accent_soft },
                Rgba { a: 0.2, ..palette.accent_soft },
            ));
        }
        if let Some(version) = self.release {
            group = group.child(update_badge(version, palette, window, cx));
        }
        Some(group)
    }
}

fn update_sweep(clock: &Clock, now: Time) -> Tween {
    clock.tween_at(now, 0., 1., Motion { seconds: 1.15, moves: true, ..Motion::TINT })
}

/// Play once for a new release. Returning the pointer replays the colour
/// cycle, but leaving it over the badge never keeps the title bar awake.
fn update_badge(version: String, palette: &Palette, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let tooltip = honeyamp_i18n::format("update-open", &[("version", version.as_str().into())]);
    let sweep = window.use_keyed_state(SharedString::from(format!("update-{version}")), cx, |_, cx| {
        let clock = Clock::global(cx);
        update_sweep(clock, clock.now())
    });
    let clock = Clock::global(cx);
    let now = clock.now();
    let phase = if clock.reduce_motion() || sweep.read(cx).done(now) {
        0.
    } else {
        honeyamp_ui::debug::animate(window, cx, "update badge");
        sweep.read(cx).value(now)
    };
    let (pill, hover) = honeyamp_ui::controls::hover_surface("update-badge", window, cx, move |inside, _, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        if *inside && !clock.reduce_motion() && sweep.read(cx).done(now) {
            let next = update_sweep(clock, now);
            sweep.update(cx, |motion, cx| {
                *motion = next;
                cx.notify();
            });
        }
    });
    accent_pill(pill, palette)
        .w(px(UPDATE_WIDTH))
        .justify_center()
        .bg(Rgba { a: 0.12 + 0.08 * hover, ..palette.accent_soft })
        .cursor_pointer()
        .tooltip(move |_, cx| Tooltip::view(tooltip.clone(), cx))
        .child(super::about::color_cycle("", "update", "", phase))
        .on_click(|_, _, cx| updates::open(cx))
}

/// A small pill in the accent with a warning sign and `label`: how the interface marks
/// a build that will still change, in the title strip and on the About card.
pub(super) fn mark_pill(label: impl Into<SharedString>, palette: &Palette) -> gpui::Div {
    accent_pill(div(), palette).child(icon(Icon::Warning, 11.0, palette.accent_soft)).child(label.into())
}

fn accent_pill<T: Styled>(pill: T, palette: &Palette) -> T {
    pill.h(px(20.0))
        .px(px(7.0))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .rounded_full()
        .bg(Rgba { a: 0.12, ..palette.accent_soft })
        .border_1()
        .border_color(Rgba { a: 0.24, ..palette.accent_soft })
        .text_color(palette.accent_soft)
        .text_size(px(text::TINY.size))
        .line_height(px(text::TINY.line))
        .font_weight(FontWeight::SEMIBOLD)
}

// ---- centre -----------------------------------------------------------------------

/// What the user did in the centre, besides the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CenterEvent {
    /// An entry of the letter index was clicked: the place of its first tile.
    LetterPicked(usize),
}

/// How long a clicked letter stays marked while the grid has not yet scrolled to it
/// (a jump the wheel interrupted, say), in seconds of the animation clock.
const PICK_HOLD: f32 = 1.5;

/// The widest the line under the heading of an empty library gets, in logical pixels:
/// longer text wraps into centred lines.
const EMPTY_HINT_WIDTH: f32 = 640.0;

pub(super) fn empty_message(
    frame: &Frame,
    heading: impl Into<SharedString>,
    detail: Option<&'static str>,
    action: Option<Button>,
) -> gpui::Div {
    let palette = frame.palette;
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            div()
                .font_family(frame.display_font.clone())
                .font_weight(FontWeight::BOLD)
                .text_size(px(theme::text::HEADING.size))
                .line_height(px(theme::text::HEADING.line))
                .text_color(palette.text_2)
                .child(heading.into()),
        )
        .children(detail.map(|detail| {
            div()
                .max_w(px(EMPTY_HINT_WIDTH))
                .px(px(theme::size::GAP * 2.0))
                .text_center()
                .text_color(palette.text_3)
                .child(detail)
        }))
        .children(action)
}

/// Which entry of the letter index is marked: the letter of the first tile of the
/// row at the top of the grid, or, right after a click, the letter clicked. That
/// letter's first tile may sit in the middle of the row at the top, after tiles of
/// the letter before, and the index would otherwise mark that one. The click's letter
/// stays until the row at the top no longer holds its first tile.
#[derive(Clone, Debug, Default, PartialEq)]
struct LetterMark {
    /// The places of the tiles of the row at the top.
    top: std::ops::Range<usize>,
    picked: Option<Picked>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Picked {
    entry: usize,
    /// When it was clicked.
    at: Time,
    /// Whether the row at the top has held the entry's first tile yet.
    arrived: bool,
}

impl LetterMark {
    /// The marked entry, given the place of each entry's first tile.
    fn current(&self, starts: &[usize]) -> Option<usize> {
        if let Some(picked) = self.picked.filter(|picked| picked.entry < starts.len()) {
            return Some(picked.entry);
        }
        starts.iter().rposition(|start| *start <= self.top.start)
    }

    /// An entry was clicked.
    fn pick(&mut self, entry: usize, now: Time) {
        self.picked = Some(Picked { entry, at: now, arrived: false });
    }

    /// The row at the top changed to the tiles at `top`.
    fn follow(&mut self, top: std::ops::Range<usize>, starts: &[usize], now: Time) {
        if let Some(picked) = &mut self.picked {
            match starts.get(picked.entry) {
                Some(start) if top.contains(start) => picked.arrived = true,
                Some(_) if !picked.arrived && now.since(picked.at) < PICK_HOLD => {}
                _ => self.picked = None,
            }
        }
        self.top = top;
    }

    /// A new set of entries refers to the new grid, including its restored scroll position.
    fn reset(&mut self, top: std::ops::Range<usize>) {
        self.top = top;
        self.picked = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EmptyAction {
    Clear,
    AddFolder,
    Reading,
    Rescan,
}

impl EmptyAction {
    pub(super) fn run(self, cx: &mut App) -> bool {
        match self {
            Self::Clear => dispatch::post(Action::Command(Command::FilterClear), Origin::Window, cx),
            Self::AddFolder => crate::platform::menu::add_music_folder(cx),
            Self::Reading => return false,
            Self::Rescan => dispatch::post(Action::Command(Command::Rescan), Origin::Window, cx),
        }
        true
    }

    fn content(self, active: bool) -> (&'static str, &'static str, Option<Button>) {
        let button = |id: &'static str, label: &'static str| {
            Some(Button::new(id, label).when(active, |button| {
                button.on_click(move |_, _, cx| {
                    self.run(cx);
                })
            }))
        };
        match self {
            Self::Clear => (
                honeyamp_i18n::tr("app-empty"),
                honeyamp_i18n::tr("app-try"),
                button("reset-filter", honeyamp_i18n::tr("app-clear")),
            ),
            Self::AddFolder => (
                honeyamp_i18n::tr("app-new"),
                honeyamp_i18n::tr("app-choose-folder"),
                button("add-folder", honeyamp_i18n::tr("app-add")),
            ),
            Self::Reading => (honeyamp_i18n::tr("app-loading"), honeyamp_i18n::tr("app-looking"), None),
            Self::Rescan => (
                honeyamp_i18n::tr("app-not-found"),
                honeyamp_i18n::tr("app-check"),
                button("rescan", honeyamp_i18n::tr("app-rescan")),
            ),
        }
    }
}

/// A short prefix can have no hits even when the next character brings
/// back a lyric match. Delay only the hint, never a result or a key press.
fn no_matches_opacity(fade: &mut Tween, show: bool, clock: &Clock, now: Time) -> f32 {
    let target = f32::from(show);
    let value = fade.value(now);
    if fade.target() != target {
        let start = if show && value == 0.0 { now.after(0.10) } else { now };
        *fade = if value == target {
            Tween::fixed(target)
        } else {
            clock.tween_at(start, value, target, Motion { seconds: 0.12, moves: true, ..Motion::FADE })
        };
    }
    fade.value(now)
}

struct LetterRail {
    shown: Tween,
    settled_once: bool,
    outgoing: Vec<(SharedString, usize)>,
    current: Option<usize>,
}

impl LetterRail {
    fn new() -> Self {
        Self { shown: Tween::fixed(0.0), settled_once: false, outgoing: Vec::new(), current: None }
    }

    fn width(&self, opacity: f32) -> f32 {
        // Reserve full width on first layout so a warm library doesn't briefly
        // show an extra column while the letters fade in.
        LetterIndex::WIDTH * if self.settled_once { opacity } else { 1.0 }
    }

    fn update(&mut self, visible: bool, current: Option<usize>, clock: &Clock, now: Time) -> f32 {
        let target = f32::from(visible);
        if self.shown.target() != target {
            self.settled_once |= !visible;
            self.shown = clock.tween_at(now, self.shown.value(now), target, Motion { moves: true, ..Motion::FADE });
        }
        if visible {
            self.current = current;
        }
        if visible || self.shown.done(now) {
            self.outgoing.clear();
        }
        self.shown.value(now)
    }
}

/// The album grid with the letter index beside it, and a message while there is no
/// library. (The command palette, notes and errors float over the whole window, over
/// the full-screen lyrics too.)
pub(crate) struct CenterView {
    pub(super) source: Option<gpui::WeakEntity<super::MainWindow>>,
    pub(super) page_swipe: honeyamp_ui::motion::SwipeFeedback,
    pub(super) playlists: Option<gpui::WeakEntity<super::MainWindow>>,
    pub(super) playlist_grid: Option<Entity<AlbumGrid>>,
    grid: Entity<AlbumGrid>,
    selection: selection::SelectionBar,
    /// Whether the letter index shows, and its fade.
    rail: LetterRail,
    highlight: LetterHighlight,
    index_generation: usize,
    view_shown: Tween,
    empty: Option<EmptyAction>,
    reading_visible: bool,
    empty_shown: Tween,
    no_matches: Tween,
    pub(super) filtered: bool,
    pub(super) loaded: bool,
    pub(super) scanning: bool,
    /// How many library folders the config lists.
    folders: usize,
    /// The letter index: each entry with the place of its first tile.
    letters: Vec<(SharedString, usize)>,
    /// Which of its entries is marked.
    mark: LetterMark,
}

impl EventEmitter<CenterEvent> for CenterView {}

impl CenterView {
    // Commands can arrive while MainWindow itself is borrowed for an update.
    pub(in crate::main_window) fn active_grid(&self, _cx: &App) -> Entity<AlbumGrid> {
        self.playlist_grid.as_ref().unwrap_or(&self.grid).clone()
    }

    pub(super) fn toggle_selection_order(&mut self, cx: &mut Context<Self>) -> bool {
        if self.active_grid(cx).read(cx).visual_count().is_none() {
            return false;
        }
        self.selection.toggle(cx);
        true
    }

    pub(super) fn move_selection_order(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(selection) = self.active_grid(cx).read(cx).visual_count() else { return false };
        self.selection.move_cursor(delta, selection.count, cx)
    }

    pub(super) fn edit_selection_order(&mut self, delta: Option<isize>, cx: &mut Context<Self>) -> bool {
        self.selection.edit(&self.active_grid(cx), delta, cx)
    }

    pub(super) fn collapse_selection(&mut self, cx: &mut Context<Self>) -> bool {
        self.selection.collapse(cx)
    }

    pub(crate) fn new(grid: Entity<AlbumGrid>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        cx.subscribe(&grid, |this, grid, _: &VisualChanged, cx| {
            if grid.read(cx).visual_count().is_none() {
                crate::covers::with(cx, |provider, _| provider.visual_covers(&[]));
            }
            this.cancel_order_drag(cx);
            cx.notify();
        })
        .detach();
        Self {
            grid,
            playlists: None,
            playlist_grid: None,
            source: None,
            page_swipe: honeyamp_ui::motion::SwipeFeedback::content(56.),
            selection: selection::SelectionBar::new(),
            rail: LetterRail::new(),
            highlight: LetterHighlight::default(),
            index_generation: 0,
            view_shown: Tween::fixed(1.0),
            empty: None,
            reading_visible: false,
            empty_shown: Tween::fixed(1.0),
            no_matches: Tween::fixed(0.0),
            filtered: false,
            loaded: false,
            scanning: false,
            folders: 0,
            letters: Vec::new(),
            mark: LetterMark::default(),
        }
    }

    pub(super) fn selection_height(&self, now: Time) -> f32 {
        self.selection.height(now)
    }

    pub(super) fn empty_action(&self) -> EmptyAction {
        if self.filtered {
            EmptyAction::Clear
        } else if self.folders == 0 {
            EmptyAction::AddFolder
        } else if self.scanning || !self.loaded {
            EmptyAction::Reading
        } else {
            EmptyAction::Rescan
        }
    }

    /// Keep a burst of switches on one fade so the grid never pulses with key repeat.
    pub(super) fn view_changed(&mut self, cx: &App) {
        let clock = Clock::global(cx);
        let now = clock.now();
        self.view_shown.reveal_view(clock, now);
        self.no_matches = Tween::fixed(0.0);
        // The next range event comes after the first frame of the new view.
        // Start its highlights at the restored row, with fresh slot animations.
        self.mark.reset(self.grid.read(cx).top_tiles(now));
        self.index_generation += 1;
        self.rail = LetterRail::new();
    }

    /// Says how many library folders the config lists, for the message shown while
    /// the grid is empty.
    pub(crate) fn set_folders(&mut self, folders: usize, cx: &mut Context<Self>) {
        if self.folders != folders {
            self.folders = folders;
            cx.notify();
        }
    }

    /// Sets the entries of the letter index, each with the place of its first tile.
    pub(crate) fn set_letters(&mut self, letters: Vec<(SharedString, usize)>, cx: &mut Context<Self>) {
        if self.letters != letters {
            let old = std::mem::replace(&mut self.letters, letters);
            if old.len() <= 1 && self.letters.len() > 1 {
                self.index_generation += 1;
            }
            if old.len() > 1 && self.letters.len() <= 1 && self.rail.shown.target() > 0.0 {
                self.rail.outgoing = old;
            }
            // The grid reports its visible range after painting. Waiting for
            // that event would briefly mark # when the filter is cleared.
            self.mark.reset(self.grid.read(cx).top_tiles(Clock::global(cx).now()));
            cx.notify();
        }
    }

    pub(super) fn overlay(&self, cx: &mut App) -> impl Fn() -> gpui::AnyElement + use<> {
        let grid = self.grid.update(cx, |grid, _| grid.ring_overlay());
        let letters = self.highlight.clone();
        move || div().absolute().inset_0().child(grid()).child(letters.overlay()).into_any_element()
    }

    fn starts(&self) -> Vec<usize> {
        self.letters.iter().map(|(_, start)| *start).collect()
    }

    /// Follows the row at the top of the grid (the places of its tiles), which marks
    /// the current letter.
    pub(crate) fn set_top_row(&mut self, top: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let starts = self.starts();
        let before = self.mark.current(&starts);
        self.mark.follow(top, &starts, Clock::global(cx).now());
        if self.mark.current(&starts) != before {
            cx.notify();
        }
    }
}

impl Render for CenterView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.highlight.clear();
        if self.source.is_some() || self.playlists.is_some() {
            self.grid.update(cx, |grid, _| grid.prepare_ring_overlay(false));
        }
        if let Some(owner) = self.source.as_ref().and_then(|owner| owner.upgrade()) {
            let clock = Clock::global(cx);
            let now = clock.now();
            let (offset, settling) = self.page_swipe.sample(now, clock);
            if settling || !self.view_shown.done(now) {
                honeyamp_ui::debug::animate(window, cx, "source switch");
            }
            return div()
                .size_full()
                .relative()
                .when(offset != px(0.), |view| view.overflow_hidden())
                .track_focus(&self.grid.read(cx).focus_handle(cx))
                .child(self.page_swipe.measure().size_full())
                .child(
                    div()
                        .relative()
                        .size_full()
                        .left(offset)
                        .opacity(self.view_shown.value(now))
                        .child(super::source::render(owner, window, cx)),
                );
        }
        let frame = Frame::begin(window, cx);
        // The album grid measures the visible rows for navigation. An empty
        // page and the separate playlist grid need their own stationary area.
        let empty = self.grid.read(cx).is_empty();
        let playlists = self.playlists.as_ref().and_then(|owner| owner.upgrade());
        let offset = if empty || playlists.is_some() {
            let (offset, settling) = self.page_swipe.sample(frame.now, Clock::global(cx));
            if settling {
                honeyamp_ui::debug::animate(window, cx, "view switch");
            }
            offset
        } else {
            self.page_swipe.clear();
            px(0.)
        };
        if let Some(owner) = playlists {
            let grid = self.active_grid(cx);
            // Sample the scroll before requesting art for the rows this frame will draw.
            let selection = self.selection.render(&grid, &frame, window, cx);
            let rows = self.selection.visible_order_rows(grid.read(cx));
            owner.update(cx, |this, cx| this.playlists.sync_covers(rows, cx));
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .when(offset != px(0.), |view| view.overflow_hidden())
                        .child(self.page_swipe.measure().size_full())
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .left(offset)
                                .child(grid.cached(StyleRefinement::default().size_full())),
                        ),
                )
                .children(selection);
        }
        let message = empty.then(|| self.empty_action());
        let hint =
            no_matches_opacity(&mut self.no_matches, message == Some(EmptyAction::Clear), Clock::global(cx), frame.now);
        let message = message.filter(|m| *m != EmptyAction::Clear);
        if self.empty != message {
            self.empty = message;
            // A warm library often arrives between the first two frames.
            if message == Some(EmptyAction::Reading) && !self.reading_visible {
                cx.spawn(async move |view, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                    let _ = view.update(cx, |view, cx| {
                        if view.empty == Some(EmptyAction::Reading) {
                            view.reading_visible = true;
                            view.empty_shown =
                                Clock::global(cx).tween_at(Clock::global(cx).now(), 0., 1., Motion::FADE);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            let clock = Clock::global(cx);
            if self.empty_shown.done(frame.now) {
                self.empty_shown = clock.tween_at(frame.now, if empty { 0.65 } else { 0.85 }, 1.0, Motion::FADE);
            }
        }
        if !self.empty_shown.done(frame.now) || !self.no_matches.done(frame.now) {
            honeyamp_ui::debug::animate(window, cx, "library contents");
        }
        let message = message
            .filter(|m| *m != EmptyAction::Reading || self.reading_visible)
            .map(|m| (m, self.empty_shown.value(frame.now)))
            .or_else(|| (hint > 0.0 && message.is_none()).then_some((EmptyAction::Clear, hint)))
            .map(|(message, opacity)| {
                let (heading, detail, action) = message.content(empty);
                empty_message(&frame, heading, Some(detail), action)
                    .opacity(opacity)
                    .absolute()
                    .inset_0()
                    .left(offset)
                    .right(-offset)
            });
        // A dismissed hint fades behind the returning covers and cannot take a click.
        let (leaving, active) = if empty { (None, message) } else { (message, None) };

        let starts = self.starts();
        let letter = self.mark.current(&starts);
        let entity = cx.entity();
        let index_visible = self.letters.len() > 1 && !empty;
        let index_shown = self.rail.update(index_visible, letter, Clock::global(cx), frame.now);
        if !self.rail.shown.done(frame.now) {
            honeyamp_ui::debug::animate(window, cx, "letter index");
        }
        if !self.view_shown.done(frame.now) {
            honeyamp_ui::debug::animate(window, cx, "view switch");
        }
        let index = (index_visible || index_shown > 0.0).then(|| {
            let rail = div().id(("letter-index", self.index_generation));
            let entries = if self.rail.outgoing.is_empty() { &self.letters } else { &self.rail.outgoing };
            let strip = LetterIndex::new(entries.iter().map(|(letter, _)| letter.clone()))
                .current(self.rail.current)
                .height(f32::from(window.viewport_size().height) - 200.0);
            let strip = if index_shown == 1.0 && offset == px(0.) { strip.highlight(&self.highlight) } else { strip };
            // A departing label no longer points at a row in the filtered grid.
            let strip = if index_visible {
                strip.on_select(move |entry, _, cx| {
                    if let Some(start) = starts.get(entry).copied() {
                        entity.update(cx, |this, cx| {
                            this.mark.pick(entry, Clock::global(cx).now());
                            cx.emit(CenterEvent::LetterPicked(start));
                            cx.notify();
                        });
                    }
                })
            } else {
                strip
            };
            rail.flex_none()
                .pt(px(4.0))
                .pb(px(theme::size::GAP))
                .w(px(self.rail.width(index_shown)))
                .overflow_hidden()
                .opacity(index_shown)
                .child(strip)
        });

        let opacity = self.view_shown.value(frame.now).min(self.empty_shown.value(frame.now));
        self.grid.update(cx, |grid, _| grid.prepare_ring_overlay(opacity == 1. && !empty));
        let selection = self.selection.render(&self.grid, &frame, window, cx);
        div()
            .size_full()
            .relative()
            .flex()
            .children(leaving)
            // The grid stays in the tree when it is empty: it holds the keyboard focus.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .opacity(opacity)
                            .child(self.grid.clone().cached(StyleRefinement::default().size_full())),
                    )
                    .children(selection),
            )
            .children(index)
            .when(empty, |center| center.child(self.page_swipe.measure().size_full()))
            .when(offset != px(0.), |view| view.overflow_hidden())
            .children(active)
    }
}

// ---- left panel -------------------------------------------------------------------

/// The colours of the left panel while nothing plays.
const NOTHING_PLAYING: CoverColors = CoverColors { primary: Rgb::hex(0x2a2a33), secondary: Rgb::hex(0x1c1c24) };

/// What the left panel shows of the playing track.
#[derive(Clone)]
pub(crate) struct Shown {
    pub title: SharedString,
    /// The artists as text and links.
    pub artists: Vec<MetaPart>,
    /// The album and year as text and links.
    pub album: Vec<MetaPart>,
    pub format: SharedString,
    pub colors: CoverColors,
    pub hero: Option<Arc<RenderImage>>,
    /// The cover as it is, for the panel as the main screen of a narrow window.
    pub cover: Option<Arc<RenderImage>>,
    /// The tags for the config's `[[links]]`.
    pub tags: LinkTags,
}

/// The playing track with its cover, its artists and album as links, and its lyrics
/// below. A new cover fades in over the old one and the texts that differ fade out,
/// then in. With the keyboard, the cursor walks the links.
pub(crate) struct NowPlayingView {
    shown: Option<Shown>,
    /// The change from the track shown before.
    fades: PanelFades,
    lyrics: Entity<LyricsView>,
    /// Whether the format chip is shown; hidden at first.
    format_shown: bool,
    /// Whether the track turned out to have no lyrics: a quiet line says so.
    no_lyrics: Option<LyricsNote>,
    /// Where the lyrics come from, when not from the track's own file.
    lyrics_credit: Option<SharedString>,
    focus: FocusHandle,
    /// The link under the keyboard cursor while the panel has the keyboard.
    link_cursor: usize,
    /// Where the buttons under the track wrapped when last laid out.
    web_rows: WebLinkRows,
    pub(super) overlay: honeyamp_ui::lyrics::PanelOverlay,
}

impl EventEmitter<TrackLink> for NowPlayingView {}

impl Focusable for NowPlayingView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NowPlayingView {
    pub(crate) fn new(lyrics: Entity<LyricsView>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            shown: None,
            fades: PanelFades::new(&PanelTrack::plain(honeyamp_i18n::tr("ui-nothing-playing"), NOTHING_PLAYING)),
            lyrics,
            format_shown: false,
            no_lyrics: None,
            lyrics_credit: None,
            focus: cx.focus_handle(),
            link_cursor: 0,
            web_rows: WebLinkRows::new(),
            overlay: Default::default(),
        }
    }

    /// Shows or hides the chip with the format of the track.
    pub(crate) fn set_format_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.format_shown != shown {
            self.format_shown = shown;
            cx.notify();
        }
    }

    /// Says whether the playing track has no lyrics.
    pub(super) fn no_lyrics(&self) -> bool {
        self.no_lyrics.is_some()
    }

    pub(crate) fn set_no_lyrics(&mut self, no_lyrics: Option<LyricsNote>, cx: &mut Context<Self>) {
        if self.no_lyrics != no_lyrics {
            self.no_lyrics = no_lyrics;
            cx.notify();
        }
    }

    /// Says where the lyrics come from, when not from the track's own file.
    pub(crate) fn set_lyrics_credit(&mut self, credit: Option<SharedString>, cx: &mut Context<Self>) {
        if self.lyrics_credit != credit {
            self.lyrics_credit = credit;
            cx.notify();
        }
    }

    /// Shows another track, or nothing.
    pub(crate) fn set_shown(&mut self, shown: Option<Shown>, cx: &mut Context<Self>) {
        self.shown = shown;
        self.link_cursor = 0;
        self.show(false, cx);
    }

    /// Brings the shown track up to date (its cover arrived): only what differs
    /// changes, a cover that arrived fades in over its colour.
    pub(crate) fn update_shown(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.shown = Some(shown);
        self.show(true, cx);
    }

    fn show(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if let Some(shown) = &self.shown {
            ImageStore::track_option(cx, shown.hero.as_ref());
            ImageStore::track_option(cx, shown.cover.as_ref());
        }
        let track = self.current_track();
        if refresh {
            self.fades.refresh(&track, Clock::global(cx));
        } else {
            self.fades.show(&track, Clock::global(cx));
        }
        cx.notify();
    }

    pub(super) fn finish_track_change(&mut self, cx: &mut Context<Self>) {
        self.fades = PanelFades::new(&self.current_track());
        cx.notify();
    }

    fn current_track(&self) -> PanelTrack {
        match &self.shown {
            Some(shown) => self.panel_track(shown),
            None => PanelTrack::plain(honeyamp_i18n::tr("ui-nothing-playing"), NOTHING_PLAYING),
        }
    }

    /// The ids of the links of the shown track (its artists, album and year), in the
    /// order the cursor walks them.
    fn links(&self) -> Vec<u64> {
        self.shown
            .as_ref()
            .map(|shown| shown.artists.iter().chain(&shown.album).filter_map(|part| part.link).collect())
            .unwrap_or_default()
    }

    /// The buttons of the config's `[[links]]` under the track, made from the config
    /// each time: a reloaded config shows at once.
    pub(crate) fn web_links(&self, cx: &App) -> Vec<WebLink> {
        self.shown.as_ref().map(|shown| shown.tags.links(&app::state(cx).config.links)).unwrap_or_default()
    }

    /// The links the cursor walks: those of the track, then the buttons under it, in
    /// the rows they stand in on screen.
    fn link_rows(&self, cx: &App) -> LinkRows {
        let Some(shown) = &self.shown else { return LinkRows::new(0, Vec::new()) };
        let artists = shown.artists.iter().filter(|part| part.link.is_some()).count();
        let album = shown.album.iter().filter(|part| part.link.is_some()).count();
        LinkRows::sidebar(artists, album, self.web_rows.rows(self.web_links(cx).len()))
    }

    /// Whether the shown track has links or buttons for the cursor.
    pub(crate) fn has_links(&self, cx: &App) -> bool {
        self.link_rows(cx).total() > 0
    }

    /// Moves the cursor over the links and the buttons by `delta`, stopping at the ends.
    pub(crate) fn move_link(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.link_rows(cx).total().checked_sub(1) else { return };
        let target = (self.link_cursor as isize).saturating_add(delta).clamp(0, last as isize) as usize;
        self.set_link_cursor(target, cx);
    }

    /// Moves the cursor down a row: from the links of the track to the buttons under
    /// them, and from one row of buttons to the next where they wrap. Returns `false`
    /// where there is no row below, to leave the cursor to the lyrics.
    pub(crate) fn link_row_down(&mut self, cx: &mut Context<Self>) -> bool {
        match self.link_rows(cx).down(self.link_cursor) {
            Some(target) => {
                self.set_link_cursor(target, cx);
                true
            }
            None => false,
        }
    }

    /// Moves the cursor up a row, over the rows of buttons to the links of the track.
    /// Returns `false` where there is no row above.
    pub(crate) fn link_row_up(&mut self, cx: &mut Context<Self>) -> bool {
        match self.link_rows(cx).up(self.link_cursor) {
            Some(target) => {
                self.set_link_cursor(target, cx);
                true
            }
            None => false,
        }
    }

    /// Puts the cursor on the first link.
    pub(crate) fn reset_link_cursor(&mut self, cx: &mut Context<Self>) {
        self.set_link_cursor(0, cx);
    }

    /// Puts the cursor on the first link of the lowest row, coming up from the lyrics.
    pub(crate) fn link_cursor_from_below(&mut self, cx: &mut Context<Self>) {
        let target = self.link_rows(cx).last_row();
        self.set_link_cursor(target, cx);
    }

    fn set_link_cursor(&mut self, target: usize, cx: &mut Context<Self>) {
        if target != self.link_cursor {
            self.link_cursor = target;
            cx.notify();
        }
    }

    fn open_playing_album(cx: &mut App) {
        dispatch::post(
            Action::Command(Command::GotoPlayingIn(honeyamp_core::command::Facet::Album)),
            Origin::Window,
            cx,
        )
    }

    /// Follows the link under the cursor, or opens the page of the button under it.
    pub(crate) fn activate_link(&mut self, cx: &mut Context<Self>) {
        if self.shown.is_none() {
            return;
        }
        let Some(index) = self.link_cursor.checked_sub(1) else {
            return Self::open_playing_album(cx);
        };
        let links = self.links();
        if let Some(link) = links.get(index).copied() {
            cx.emit(TrackLink::Follow(link));
        } else if let Some(button) = self.web_links(cx).get(index - links.len()) {
            cx.open_url(&button.url);
        }
    }

    fn panel_track(&self, shown: &Shown) -> PanelTrack {
        PanelTrack {
            title: shown.title.clone(),
            artists: shown.artists.clone(),
            album: shown.album.clone(),
            colors: shown.colors,
            cover: shown.hero.clone(),
            full: shown.cover.clone(),
            format: self.format_shown.then(|| shown.format.clone()),
        }
    }
}

impl Render for NowPlayingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Clock::global(cx).now();
        if self.fades.is_animating(now) {
            honeyamp_ui::debug::animate(window, cx, "left panel track change");
        }
        let track = self.current_track();
        let fades = self.fades.frame(now);
        let focused = self.focus.is_focused(window);
        let entity = cx.entity();
        let web_links = self.web_links(cx);
        // A button gone with a reloaded config leaves the cursor on the last one left.
        let total = usize::from(self.shown.is_some()) + self.links().len() + web_links.len();
        if self.link_cursor >= total {
            self.link_cursor = total.saturating_sub(1);
        }
        let panel = NowPlaying::new(track);
        let panel = if self.shown.is_some() { panel.on_title(|_, cx| Self::open_playing_album(cx)) } else { panel };
        div().track_focus(&self.focus).size_full().child(
            panel
                .fades(fades)
                .panel_lyrics(&self.lyrics, self.overlay.clone(), cx)
                .note(self.no_lyrics.clone().filter(|_| self.shown.is_some()))
                // An outgoing view may still be fading, but its replacement has no words.
                .credit(self.lyrics_credit.clone().filter(|_| !self.lyrics.read(cx).is_empty()))
                .link_cursor(focused.then_some(self.link_cursor))
                .web_links(web_links, |url, _, cx| cx.open_url(url))
                .web_link_rows(self.web_rows.clone())
                .on_link(move |link, _, cx| entity.update(cx, |_, cx| cx.emit(link))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_gap_in_filter_results_never_flashes_the_empty_message() {
        let mut clock = Clock::new();
        for reduced in [false, true] {
            let mut fade = Tween::fixed(0.0);
            clock.set_reduce_motion(reduced);
            assert_eq!(no_matches_opacity(&mut fade, true, &clock, Time(1.0)), 0.0);
            assert_eq!(no_matches_opacity(&mut fade, false, &clock, Time(1.07)), 0.0);
            assert!(fade.done(Time(1.07)));
            assert_eq!(no_matches_opacity(&mut fade, true, &clock, Time(1.08)), 0.0);
            assert_eq!(no_matches_opacity(&mut fade, true, &clock, Time(1.17)), 0.0);
            assert_eq!(no_matches_opacity(&mut fade, true, &clock, Time(1.31)), 1.0);
            assert_eq!(no_matches_opacity(&mut fade, false, &clock, Time(1.32)), f32::from(!reduced));
            if !reduced {
                let now = Time(1.36);
                let dim = fade.value(now);
                assert!(dim > 0.0 && dim < 1.0);
                assert_eq!(no_matches_opacity(&mut fade, true, &clock, now), dim);
                no_matches_opacity(&mut fade, false, &clock, Time(1.39));
            }
            assert_eq!(no_matches_opacity(&mut fade, false, &clock, Time(1.6)), 0.0);
        }
    }

    #[test]
    fn a_disappearing_letter_index_retains_its_mark_and_reverses_in_place() {
        let mut clock = Clock::new();
        let mut rail = LetterRail::new();
        rail.update(true, Some(1), &clock, Time(0.0));
        assert_eq!(rail.width(0.0), LetterIndex::WIDTH);
        rail.outgoing = vec![("A".into(), 0), ("B".into(), 1)];
        assert_eq!(rail.update(false, None, &clock, Time(1.0)), 1.0);
        let now = Time(1.04);
        let middle = rail.update(false, None, &clock, now);
        assert!((0.01..0.99).contains(&middle));
        assert_eq!(rail.width(middle), LetterIndex::WIDTH * middle);
        assert_eq!(rail.current, Some(1));
        assert_eq!(rail.outgoing.len(), 2);
        assert_eq!(rail.update(true, Some(0), &clock, now), middle);
        assert!(rail.outgoing.is_empty());
        assert_eq!(rail.current, Some(0));
        clock.set_reduce_motion(true);
        assert_eq!(rail.update(false, None, &clock, Time(2.0)), 0.0);
    }

    #[test]
    fn only_newly_visible_title_controls_fade_in() {
        let mut clock = Clock::new();
        let mut parts = [(true, Tween::fixed(1.0)); 2];
        let now = Time(1.0);
        assert_eq!(title_opacities(&mut parts, [false, true], &clock, now)[1], 1.0);
        assert_eq!(title_opacities(&mut parts, [true, true], &clock, now), [0.0, 1.0]);
        let middle = now.after(Motion::FADE.seconds / 2.0);
        let tabs = title_opacities(&mut parts, [true, false], &clock, middle)[0];
        assert!(tabs > 0.0 && tabs < 1.0);
        assert_eq!(title_opacities(&mut parts, [true, true], &clock, middle), [tabs, 0.0]);
        clock.set_reduce_motion(true);
        assert_eq!(title_opacities(&mut parts, [true, true], &clock, middle), [1.0, 1.0]);
    }

    #[test]
    fn the_update_badge_stops_after_one_pass_and_stays_still_with_reduced_motion() {
        let mut clock = Clock::new();
        let now = Time(10.);
        let pass = update_sweep(&clock, now);
        assert_eq!(pass.value(now), 0.);
        assert!((0.2..0.8).contains(&pass.value(now.after(0.6))));
        assert!(pass.done(now.after(1.2)));
        assert_eq!(pass.value(now.after(100.)), 1.);
        clock.set_reduce_motion(true);
        assert!(update_sweep(&clock, now).done(now));
    }

    #[test]
    fn the_filter_correction_takes_room_from_the_tabs() {
        let badges = TitleBadges::new(944.0, 0.0, Some(build_info::Mark::Source(None)), None);
        let strip = TitleButtons::default().fit(944., &badges, true);
        let normal = strip.tabs_room(Some(200.0), false);
        let corrected = strip.tabs_room(Some(200.0), true);
        assert_eq!(normal, 560.0);
        assert_eq!(corrected, 330.0);
        assert_eq!(badges.room(334.0), 162.0);
    }

    #[test]
    fn an_update_reserves_one_pill_on_its_own_or_a_second_beside_the_build_mark() {
        let actions =
            |mark, release: bool| TitleBadges::new(944.0, 0.0, mark, release.then(|| "0.6.0".into())).actions_width();
        assert_eq!(actions(None, true) - actions(None, false), TITLE_GAP + UPDATE_WIDTH);
        for mark in [build_info::Mark::Source(None), build_info::Mark::EarlyRelease] {
            assert_eq!(actions(Some(mark), true) - actions(Some(mark), false), BADGE_GAP + UPDATE_WIDTH);
        }
    }

    #[test]
    fn the_back_button_and_filter_keep_their_space_on_narrow_title_strips() {
        let back = HEADER_BUTTON + TITLE_GAP;
        let badges =
            |width, back| TitleBadges::new(width, back, Some(build_info::Mark::EarlyRelease), Some("0.6.0".into()));
        let narrow = badges(334.0, back);
        assert!(narrow.stacked);
        let strip = TitleButtons { back: true, reserve_back: true, offline: false }.fit(334., &narrow, true);
        assert_eq!(strip.room, 116.0);
        let room = strip.tabs_room(Some(NARROW_FILTER), false);
        assert_eq!(NARROW_FILTER + room + TITLE_GAP, 116.0);
        assert!(!badges(400.0, 0.0).stacked);
        assert!(badges(400.0, back).stacked);
        let scaled = badges(280.0, back);
        assert!(scaled.mark.is_none() && scaled.release.is_none());
    }

    #[test]
    fn a_scaled_offline_strip_fits_the_tab_and_keeps_the_caret_still_when_back_appears() {
        let offline = |width: f32, back, editing| {
            let width = width - button_space(true);
            let badges = TitleBadges::new(width, button_space(true), None, None);
            TitleButtons { back, reserve_back: true, offline: true }.fit(width, &badges, editing)
        };
        let tab = offline(269., false, false);
        assert!(!tab.back);
        assert!(tab.room >= 87.);
        assert_eq!(tab.gap, TITLE_GAP);
        for step in 0..=540 {
            let width = 140. + step as f32 / 3.;
            let empty = offline(width, false, true);
            let typed = offline(width, true, true);
            assert!(empty.back && typed.back);
            assert_eq!(empty.room, typed.room);
            assert!(typed.room >= 78.);
            assert_eq!(typed.filter_only, width < 4. * HEADER_BUTTON + DRAG_MIN + 88.);
            for back in [false, true] {
                let tab = offline(width, back, false);
                assert!(!tab.filter_only);
                assert!(tab.room >= HEADER_BUTTON);
                let buttons = 3. + f32::from(tab.back);
                assert!(tab.room + buttons * HEADER_BUTTON + (buttons + 2.) * tab.gap <= width + 0.01);
            }
        }
    }

    #[test]
    fn the_keyboard_menu_starts_on_the_current_tab_and_covers_the_entire_strip() {
        assert!(More::all(0, 0).is_none());
        assert!(More::all(3, 3).is_none());
        let mut more = More::all(35, 34).unwrap();
        assert_eq!(more.selected(), Some(34));
        for expected in 0..35 {
            more.step(true);
            assert_eq!(more.selected(), Some(expected));
        }
        more.step(false);
        assert_eq!(more.selected(), Some(33));
    }

    #[test]
    fn the_more_cursor_only_walks_hidden_tabs_and_wraps() {
        let mut more = More {
            menu: TabMenu::Hidden { room: 280.0 },
            items: vec![1, 3, 4],
            cursor: None,
            scroll: Default::default(),
        };
        assert_eq!(more.selected(), None);
        more.step(false);
        assert_eq!(more.selected(), Some(4));
        more.step(true);
        assert_eq!(more.selected(), Some(1));
        more.step(true);
        assert_eq!(more.selected(), Some(3));
        more.step(false);
        assert_eq!(more.selected(), Some(1));
        more.step(false);
        assert_eq!(more.selected(), Some(4));
    }

    #[test]
    fn full_width_below_the_camera_fits_all_six_library_tabs() {
        let badges = TitleBadges::new(1260.0, 0.0, Some(build_info::Mark::EarlyRelease), None);
        let room = TitleButtons::default().fit(1260., &badges, true).tabs_room(Some(200.0), false);
        let widths = [76.0, 68.0, 61.0, 73.0, 128.0, 122.0];
        assert_eq!(honeyamp_ui::controls::tabs_that_fit(&widths, 0, room).len(), widths.len());
    }

    /// Entries `#`, A, B, I, K, L whose first tiles are at these places, in rows of 9.
    /// Letters without albums (C to H, J) have no entry at all.
    const STARTS: [usize; 6] = [0, 3, 12, 20, 22, 31];
    const K: usize = 4;

    #[test]
    fn clearing_a_filter_marks_the_restored_row_before_the_first_range_event() {
        let clock = Clock::new();
        for delay in [0.04, 1.0] {
            let mut rail = LetterRail::new();
            let mut mark = LetterMark::default();
            mark.pick(1, Time(0.0));
            rail.update(true, mark.current(&STARTS), &clock, Time(0.0));
            rail.update(false, None, &clock, Time(1.0));
            mark.reset(0..0);
            let now = Time(1.0 + delay);
            mark.reset(27..36);
            rail.update(true, mark.current(&STARTS), &clock, now);
            assert_eq!(rail.current, Some(K));
        }
    }

    #[test]
    fn the_letter_of_the_first_tile_of_the_top_row_is_marked() {
        let mut mark = LetterMark::default();
        assert_eq!(mark.current(&STARTS), Some(0));
        mark.follow(9..18, &STARTS, Time(1.0));
        assert_eq!(mark.current(&STARTS), Some(1), "A: tile 9 comes after A's first tile at 3");
        mark.follow(18..27, &STARTS, Time(2.0));
        assert_eq!(mark.current(&STARTS), Some(2), "B: the row starts with B, then I and K");
        mark.follow(27..36, &STARTS, Time(3.0));
        assert_eq!(mark.current(&STARTS), Some(K));
    }

    #[test]
    fn a_clicked_letter_stays_marked_while_its_first_tile_is_in_the_top_row() {
        let mut mark = LetterMark::default();
        mark.pick(K, Time(1.0));
        assert_eq!(mark.current(&STARTS), Some(K), "at once, while the grid scrolls there");
        // On the way there.
        mark.follow(9..18, &STARTS, Time(1.1));
        assert_eq!(mark.current(&STARTS), Some(K));
        // K's first tile (22) is in the middle of the row at the top, after B and I.
        mark.follow(18..27, &STARTS, Time(1.3));
        assert_eq!(mark.current(&STARTS), Some(K), "not I, nor B");
        // Scrolled on by the user: the row at the top decides again.
        mark.follow(27..36, &STARTS, Time(5.0));
        assert_eq!(mark.current(&STARTS), Some(K));
        mark.follow(18..27, &STARTS, Time(6.0));
        assert_eq!(mark.current(&STARTS), Some(2));
    }

    #[test]
    fn a_click_the_grid_never_reached_is_forgotten() {
        let mut mark = LetterMark::default();
        mark.pick(K, Time(1.0));
        mark.follow(9..18, &STARTS, Time(1.0).after(PICK_HOLD + 0.1));
        assert_eq!(mark.current(&STARTS), Some(1));
        mark.pick(5, Time(10.0));
        mark.reset(9..18);
        assert_eq!(mark.current(&STARTS), Some(1));
        // An entry that is gone is not marked.
        mark.pick(40, Time(11.0));
        assert_eq!(mark.current(&STARTS), Some(1));
    }
}
