//! The optional keyboard tour. The main window observes the exercises as the user
//! works in their library, and passes in the shortcut that works in the current view.

use std::{rc::Rc, sync::Arc};

use gpui::{AnyElement, App, Div, FontWeight, RenderImage, Rgba, SharedString, Window, div, img, prelude::*, px};
use honeyamp_core::command::Command;
use honeyamp_ui::{
    controls::{Button, ButtonStyle, Kbd, Tooltip, palette},
    search_popup::popup_shadow,
    theme::{self, Theme, size, text},
    tint::Palette,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TourStep {
    Move,
    OpenAlbum,
    Filter,
    Search,
    Commands,
    Help,
}

impl TourStep {
    const ORDER: [Self; 6] = [Self::Move, Self::OpenAlbum, Self::Filter, Self::Search, Self::Commands, Self::Help];

    fn index(self) -> usize {
        Self::ORDER.iter().position(|step| *step == self).expect("every tour step is in ORDER")
    }

    /// A command that can complete this step. The window checks that it succeeded
    /// in the right place and also observes the equivalent pointer interactions.
    pub(super) fn matches(&self, command: &Command) -> bool {
        match self {
            Self::Move => {
                matches!(
                    command,
                    Command::Move(_) | Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_)
                )
            }
            Self::OpenAlbum => matches!(command, Command::Open | Command::Activate),
            Self::Filter => matches!(command, Command::Filter(_)),
            Self::Search => matches!(command, Command::Search(_) | Command::ToggleSearchPopup),
            Self::Commands => matches!(command, Command::CommandLine),
            Self::Help => matches!(command, Command::Help(None)),
        }
    }

    fn instruction(self) -> (&'static str, &'static str) {
        match self {
            Self::Move => ("Move through the library", "Move the selection, or click a different tile."),
            Self::OpenAlbum => {
                ("Open a library tile", "Open the selected album or group, or click a closed tile once.")
            }
            Self::Filter => {
                ("Filter this view", "Type part of a name in Filter, then press Enter to keep it or Esc to clear it.")
            }
            Self::Search => ("Search the whole library", "Click Search in the title bar to find albums and tracks."),
            Self::Commands => (
                "Open the command palette",
                "Choose Command palette from the application menu (⋯) to find and run commands.",
            ),
            Self::Help => (
                "Look up shortcuts",
                "Choose Keyboard shortcuts from the application menu (⋯) to see your current shortcuts.",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tour {
    Offer,
    Step(TourStep),
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TourAction {
    Start,
    Skip,
    SkipStep,
    Close,
}

impl Tour {
    pub(super) fn advance(&mut self) {
        *self = match *self {
            Self::Offer => Self::Step(TourStep::ORDER[0]),
            Self::Step(step) => TourStep::ORDER.get(step.index() + 1).copied().map_or(Self::Done, Self::Step),
            Self::Done => Self::Done,
        };
    }

    /// The invitation is a centered overlay. Exercises and completion take space
    /// in the window's layout so the library and transport remain clickable.
    pub(super) fn element(
        &self,
        hint: Option<&str>,
        logo: Option<Arc<RenderImage>>,
        _window: &Window,
        _cx: &App,
        on_action: impl Fn(TourAction, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        Card {
            tour: *self,
            hint: hint.map(str::trim).filter(|hint| !hint.is_empty()).map(SharedString::from),
            logo,
            on_action: Rc::new(on_action),
        }
        .into_any_element()
    }
}

type ActionHandler = Rc<dyn Fn(TourAction, &mut Window, &mut App)>;

#[derive(IntoElement)]
struct Card {
    tour: Tour,
    hint: Option<SharedString>,
    logo: Option<Arc<RenderImage>>,
    on_action: ActionHandler,
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = &palette(window, cx);
        let font = Theme::global(cx).font_family();
        let button = |id, label, action, style| {
            let on_action = self.on_action.clone();
            Button::new(id, label).style(style).on_click(move |_, window, cx| on_action(action, window, cx))
        };
        if self.tour == Tour::Offer {
            let accent = palette.accent_soft;
            let hero = self.logo.map(|logo| {
                div()
                    .relative()
                    .size(px(104.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().absolute().size(px(80.0)).rounded_full().shadow(theme::glow(
                        Rgba { a: 0.46, ..accent },
                        32.0,
                        5.0,
                    )))
                    .child(img(logo).size(px(104.0)))
            });
            let card = frame_card(352.0, palette, 0.22)
                .p(px(22.0))
                .items_center()
                .text_center()
                .gap(px(10.0))
                .children(hero)
                .child(
                    div()
                        .font_family(Theme::global(cx).display_font_family())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(theme::text::HEADING.size))
                        .line_height(px(theme::text::HEADING.line))
                        .child("Try the keyboard tour"),
                )
                .child(div().text_color(palette.text_2).child("Learn to browse and search with your own music."))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.0))
                        .child(button("tour-later", "Later", TourAction::Skip, ButtonStyle::Secondary))
                        .child(button("tour-start", "Start tour", TourAction::Start, ButtonStyle::Primary)),
                );
            return div()
                .absolute()
                .inset_0()
                .occlude()
                .p(px(size::GAP))
                .flex()
                .items_center()
                .justify_center()
                .bg(palette.black(0.32))
                .font_family(font)
                .child(card);
        }

        let mut card = frame_card(840.0, palette, 0.09)
            .min_h(px(64.0))
            .py(px(8.0))
            .px(px(14.0))
            .gap(px(8.0))
            .flex_row()
            .flex_wrap()
            .justify_between()
            .items_center();
        if let Tour::Step(step) = self.tour {
            let (title, instruction) = step.instruction();
            card = card
                .child(
                    div()
                        .flex_1()
                        .min_w(px(235.0))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().text_size(px(text::SMALL.size)).text_color(palette.text_2).child(
                                    SharedString::from(format!("{} of {}", step.index() + 1, TourStep::ORDER.len())),
                                )),
                        )
                        .child(div().text_color(palette.text_2).child(instruction)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .gap(px(6.0))
                        .children(self.hint.map(|hint| {
                            div()
                                .id("tour-key-hint")
                                .flex()
                                .max_w_full()
                                .items_center()
                                .gap(px(6.0))
                                .overflow_hidden()
                                .text_color(palette.text_2)
                                .child("Shortcut")
                                .child(Kbd::new(hint.clone()))
                                .tooltip(move |_, cx| Tooltip::view(hint.clone(), cx))
                        }))
                        .child(
                            div()
                                .ml_auto()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(button("tour-exit", "End tour", TourAction::Close, ButtonStyle::Secondary))
                                .child(button("tour-skip", "Skip step", TourAction::SkipStep, ButtonStyle::Secondary)),
                        ),
                );
        } else {
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Tour complete"))
                    .child(button("tour-done", "Done", TourAction::Close, ButtonStyle::Primary)),
            );
        }
        div()
            .flex()
            .flex_none()
            .justify_end()
            .px(px(size::GAP))
            .pb(px(size::GAP))
            .bg(Rgba { a: 1.0, ..palette.ground })
            .font_family(font)
            .child(card)
    }
}

fn frame_card(width: f32, palette: &Palette, glow: f32) -> Div {
    let mut shadow = popup_shadow();
    shadow.extend(theme::glow(Rgba { a: glow, ..palette.accent_soft }, 20.0, 0.0));
    div()
        .occlude()
        .w(px(width))
        .max_w_full()
        .flex()
        .flex_col()
        .rounded(px(16.0))
        .bg(Rgba { a: 1.0, ..palette.overlay })
        .border_1()
        .border_color(palette.white(0.14))
        .shadow(shadow)
        .text_size(px(text::BODY.size))
        .line_height(px(text::BODY.line))
        .text_color(palette.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advances_from_offer_through_each_step_to_done() {
        let mut tour = Tour::Offer;
        for step in [
            TourStep::Move,
            TourStep::OpenAlbum,
            TourStep::Filter,
            TourStep::Search,
            TourStep::Commands,
            TourStep::Help,
        ] {
            tour.advance();
            assert_eq!(tour, Tour::Step(step));
        }
        tour.advance();
        assert_eq!(tour, Tour::Done);
        tour.advance();
        assert_eq!(tour, Tour::Done);
    }

    #[test]
    fn open_needs_an_open_command_and_help_needs_the_shortcuts_sheet() {
        assert!(TourStep::OpenAlbum.matches(&Command::Open));
        assert!(!TourStep::OpenAlbum.matches(&Command::PlayAlbum));
        assert!(TourStep::Help.matches(&Command::Help(None)));
        assert!(!TourStep::Help.matches(&Command::Help(Some("play".into()))));
    }
}
