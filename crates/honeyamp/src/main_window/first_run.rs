//! The first-launch card. The window owns the folder picker and applies both choices.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Div, FontWeight, RenderImage, Rgba, ScrollHandle, Stateful, Window, div, img, prelude::*, px, rgb,
};
use honeyamp_core::{
    keys::{Key, KeyStroke, Modifiers},
    paths,
};
use honeyamp_ui::{
    search_popup::popup_shadow,
    theme::{self, DEFAULT_DISPLAY_FONT, DEFAULT_FONT, radius},
    tint::Palette,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FirstRunStep {
    #[default]
    Folders,
    Network,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstRunAction {
    PickFolders,
    RemoveFolder(usize),
    Next,
    Back,
    SetNetwork(bool),
    Finish,
}

#[derive(Default)]
pub(super) struct FirstRun {
    pub folders: Vec<PathBuf>,
    pub network: bool,
    pub step: FirstRunStep,
    pub error: Option<String>,
    pub picking: bool,
    focused: Option<FirstRunAction>,
    folders_scroll: ScrollHandle,
    network_scroll: ScrollHandle,
}

type OnAction = Rc<dyn Fn(FirstRunAction, &mut Window, &mut App)>;

impl FirstRun {
    /// The window routes keys here while the card is up, dispatches the returned action,
    /// and redraws after a focus change. The card keeps the window's normal bindings idle.
    pub(super) fn key(&mut self, stroke: KeyStroke) -> Option<FirstRunAction> {
        use FirstRunAction::*;

        let shift = Modifiers { shift: true, ..Modifiers::NONE };
        let forward = stroke == KeyStroke::plain(Key::Tab);
        let backward = stroke == KeyStroke::new(shift, Key::Tab);
        let activate = stroke == KeyStroke::plain(Key::Enter) || stroke == KeyStroke::plain(Key::Space);
        if self.picking {
            return None;
        }
        if stroke == KeyStroke::plain(Key::Escape) && self.step == FirstRunStep::Network {
            return Some(Back);
        }
        if !forward && !backward && !activate {
            return None;
        }

        // The indices are into the scrollable card: its heading comes first, and
        // the two buttons in the network footer share one row.
        let controls = match self.step {
            FirstRunStep::Folders => std::iter::once((PickFolders, 1))
                .chain((0..self.folders.len()).map(|index| (RemoveFolder(index), index + 2)))
                .chain(std::iter::once((Next, self.folders.len().max(1) + 2)))
                .collect::<Vec<_>>(),
            FirstRunStep::Network => vec![(SetNetwork(false), 1), (SetNetwork(true), 2), (Back, 3), (Finish, 3)],
        };
        let current = controls.iter().position(|&(action, _)| Some(action) == self.focused);
        if activate {
            return current.map(|index| controls[index].0);
        }
        let next = if forward {
            current.map_or(0, |index| (index + 1) % controls.len())
        } else {
            current.and_then(|index| index.checked_sub(1)).unwrap_or(controls.len() - 1)
        };
        let (action, row) = controls[next];
        self.focused = Some(action);
        self.scroll().scroll_to_item(row);
        None
    }

    pub fn element(
        &self,
        logo: Option<Arc<RenderImage>>,
        window: &Window,
        _: &App,
        on_action: impl Fn(FirstRunAction, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        use FirstRunAction::*;

        let on_action: OnAction = Rc::new(on_action);
        let palette = Palette::neutral();
        let button = |action, label, primary| self.button(action, label, primary, palette, Rc::clone(&on_action));
        let error = || {
            self.error.as_ref().map(|message| {
                div().text_size(px(12.0)).line_height(px(17.0)).text_color(rgb(0xffb5a7)).child(message.clone())
            })
        };

        let (step, title, description) = match self.step {
            FirstRunStep::Folders => (
                "Step 1 of 2",
                "Choose your music",
                "Pick a folder such as Music or an individual album folder. Your music files stay as they are.",
            ),
            FirstRunStep::Network => (
                "Step 2 of 2",
                "Online lookups",
                "You can change this later with network on or network off in the command palette.",
            ),
        };
        let header = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .when_some(logo, |row, logo| {
                        row.child(
                            div()
                                .relative()
                                .size(px(44.0))
                                .flex_none()
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(6.0))
                                        .left(px(6.0))
                                        .size(px(32.0))
                                        .rounded_full()
                                        .shadow(theme::glow(Rgba { a: 0.30, ..palette.accent_soft }, 19.0, 2.0)),
                                )
                                .child(img(logo).size_full()),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div().text_size(px(11.0)).line_height(px(15.0)).text_color(palette.text_3).child(step),
                            )
                            .child(
                                div()
                                    .font_family(DEFAULT_DISPLAY_FONT)
                                    .font_weight(FontWeight::BOLD)
                                    .text_size(px(22.0))
                                    .line_height(px(27.0))
                                    .child(title),
                            ),
                    ),
            )
            .child(div().line_height(px(18.0)).text_color(palette.text_2).child(description));
        let body = div()
            .id("first-run-scroll")
            .max_h((window.viewport_size().height - px(26.0)).max(px(0.0)))
            .overflow_y_scroll()
            .track_scroll(self.scroll())
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(14.0))
            .child(header);

        let body = match self.step {
            FirstRunStep::Folders => {
                let empty = self.folders.is_empty();
                let pick = if self.picking { "Choosing folders…" } else { "Add music folders…" };
                let next = if empty { "Continue without folders" } else { "Continue" };
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .flex_none()
                        .gap(px(8.0))
                        .child(button(PickFolders, pick, false))
                        .children(error()),
                )
                .when(empty, |body| {
                    body.child(div().flex_none().py(px(6.0)).text_color(palette.text_3).child("No folders added"))
                })
                .children(self.folders.iter().enumerate().map(|(index, path)| {
                    div()
                        .flex()
                        .items_center()
                        .flex_none()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(radius::ROW))
                        .bg(palette.white(0.04))
                        .child(div().flex_1().min_w_0().line_height(px(17.0)).child(paths::display(path)))
                        .child(button(RemoveFolder(index), "Remove", false))
                }))
                .child(footer().child(button(Next, next, true)))
            }
            FirstRunStep::Network => {
                let buttons = footer().child(button(Back, "Back", false)).child(button(Finish, "Open library", true));
                body.child(self.network_choice(false, palette, Rc::clone(&on_action)))
                    .child(self.network_choice(true, palette, Rc::clone(&on_action)))
                    .child(div().flex_none().children(error()).child(buttons))
            }
        };

        let mut shadows = popup_shadow();
        shadows.extend(theme::glow(Rgba { a: 0.18, ..palette.accent_soft }, 22.0, 0.0));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p(px(12.0))
            .bg(Rgba { a: 1.0, ..palette.ground })
            .child(
                div()
                    .w(px(416.0))
                    .max_w_full()
                    .rounded(px(16.0))
                    .border_1()
                    .border_color(palette.white(0.14))
                    .bg(Rgba { a: 1.0, ..palette.overlay })
                    .shadow(shadows)
                    .font_family(DEFAULT_FONT)
                    .text_size(px(13.0))
                    .text_color(palette.text)
                    .child(body),
            )
            .into_any_element()
    }

    fn scroll(&self) -> &ScrollHandle {
        match self.step {
            FirstRunStep::Folders => &self.folders_scroll,
            FirstRunStep::Network => &self.network_scroll,
        }
    }

    fn control(&self, action: FirstRunAction, hover: Rgba, on_action: OnAction) -> Stateful<Div> {
        use FirstRunAction::*;

        let id = match action {
            PickFolders => ("first-run-pick", 0),
            RemoveFolder(index) => ("first-run-remove", index),
            Next => ("first-run-next", 0),
            Back => ("first-run-back", 0),
            SetNetwork(allow) => ("first-run-network", usize::from(allow)),
            Finish => ("first-run-finish", 0),
        };
        div().id(id).flex_none().rounded(px(radius::ROW)).border_1().when_else(
            self.picking,
            |control| control.opacity(0.55),
            |control| {
                control.cursor_pointer().hover(move |style| style.bg(hover)).on_click(move |_, window, cx| {
                    on_action(action, window, cx);
                })
            },
        )
    }

    fn button(
        &self,
        action: FirstRunAction,
        label: &'static str,
        primary: bool,
        palette: Palette,
        on_action: OnAction,
    ) -> Stateful<Div> {
        let focused = self.focused == Some(action);
        let hover = if primary { palette.accent_soft } else { palette.white(0.12) };
        self.control(action, hover, on_action)
            .px(px(10.0))
            .py(px(6.0))
            .text_center()
            .line_height(px(16.0))
            .when_else(
                primary,
                |button| {
                    button
                        .bg(palette.accent)
                        .text_color(palette.ink)
                        .font_weight(FontWeight::SEMIBOLD)
                        .border_color(if focused { palette.ink } else { palette.accent })
                },
                |button| {
                    button.bg(palette.white(0.06)).border_color(if focused {
                        palette.accent_soft
                    } else {
                        palette.white(0.10)
                    })
                },
            )
            .child(label)
    }

    fn network_choice(&self, allow: bool, palette: Palette, on_action: OnAction) -> Stateful<Div> {
        let action = FirstRunAction::SetNetwork(allow);
        let selected = self.network == allow;
        let (label, detail) = if allow {
            ("Allow online lookups", "Look up artist pictures and lyrics timed to the music.")
        } else {
            ("Stay offline", "Use your music, lyrics, and pictures on this device without network access.")
        };
        self.control(action, palette.white(0.12), on_action)
            .flex()
            .items_center()
            .gap(px(9.0))
            .px(px(10.0))
            .py(px(7.0))
            .bg(if selected { Rgba { a: 0.09, ..palette.accent } } else { palette.white(0.04) })
            .border_color(if self.focused == Some(action) { palette.accent_soft } else { palette.white(0.11) })
            .child(
                div()
                    .size(px(14.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(if selected { palette.accent_soft } else { palette.text_3 })
                    .when(selected, |mark| mark.child(div().size(px(6.0)).rounded_full().bg(palette.accent_soft))),
            )
            .child(
                div()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).line_height(px(17.0)).child(label))
                    .child(div().text_size(px(12.0)).line_height(px(16.0)).text_color(palette.text_2).child(detail)),
            )
    }
}

fn footer() -> Div {
    div().flex().flex_wrap().justify_end().flex_none().gap(px(8.0)).pt(px(3.0))
}
