//! Connects first-run setup and the keyboard tour to the real config and library.

use gpui::{AnyElement, App, Context, KeyDownEvent, PathPromptOptions, Window};
use honeyamp_core::command::{Command, Direction};
use honeyamp_core::keymap::Context as KeyContext;
use honeyamp_core::keys::{Key, KeyStroke};

use super::first_run::{FirstRunAction, FirstRunStep};
use super::tour::{Tour, TourAction, TourStep};
use super::{MainWindow, about, key_sheet, mouse};
use crate::app;
use crate::dispatch::{DispatchError, Outcome};
use crate::keyseq;

impl MainWindow {
    fn setup_action(&mut self, action: FirstRunAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.first_run.as_mut() else { return };
        match action {
            FirstRunAction::PickFolders if !setup.picking => {
                setup.picking = true;
                setup.error = None;
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: Some("Add Music Folders".into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    let result = picked.await;
                    this.update_in(cx, |this, window, cx| {
                        let Some(setup) = this.first_run.as_mut() else { return };
                        setup.picking = false;
                        match result {
                            Ok(Ok(Some(folders))) => {
                                for folder in folders {
                                    if !setup.folders.contains(&folder) {
                                        setup.folders.push(folder);
                                    }
                                }
                            }
                            Ok(Ok(None)) => {}
                            _ => {
                                setup.error =
                                    Some("Could not open the folder picker. Try choosing a folder again.".into())
                            }
                        }
                        window.focus(&this.onboarding_focus, cx);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            FirstRunAction::RemoveFolder(index) if index < setup.folders.len() => {
                setup.folders.remove(index);
                setup.error = None;
            }
            FirstRunAction::Next => {
                setup.step = FirstRunStep::Network;
                setup.error = None;
            }
            FirstRunAction::Back => {
                setup.step = FirstRunStep::Folders;
                setup.error = None;
            }
            FirstRunAction::SetNetwork(enabled) => setup.network = enabled,
            FirstRunAction::Finish => {
                let folders = setup.folders.clone();
                let network = setup.network;
                cx.defer(move |cx| {
                    if !app::first_run_needed(cx) {
                        return;
                    }
                    let result = app::finish_first_run(&folders, network, cx);
                    if let Some(main) = app::main_window(cx) {
                        main.update(cx, |this, window, cx| {
                            if let Err(error) = result {
                                if let Some(setup) = this.first_run.as_mut() {
                                    setup.error = Some(error.to_string());
                                }
                            } else {
                                this.first_run = None;
                                this.onboarding_focus_grid(window, cx);
                            }
                            cx.notify();
                        })
                        .ok();
                    }
                });
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn tour_offer_visible(&self, cx: &App) -> bool {
        app::tour_offer_pending(cx)
            && self.first_run.is_none()
            && self.tour.is_none()
            && !self.grid.read(cx).is_empty()
            && !self.command_open
            && !self.about
            && !self.cache_card.is_open()
            && self.context_menu.is_none()
    }

    pub(super) fn start_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if self.grid.read(cx).is_empty() {
            return Err(DispatchError::NotHere("open a library view with music to start the keyboard tour"));
        }
        app::dismiss_tour_offer(cx);
        self.close_command_line(window, cx);
        self.onboarding_focus_grid(window, cx);
        self.tour = Some(Tour::Step(if self.grid.read(cx).len() > 1 { TourStep::Move } else { TourStep::OpenAlbum }));
        self.keys.reset();
        cx.notify();
        Ok(None)
    }

    fn onboarding_focus_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_takeover(window, cx);
        if self.screen_shown {
            self.close_screen(window, cx);
        }
        self.focus_grid(window, cx);
    }

    fn tour_input(&mut self, action: TourAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            TourAction::Start => {
                if let Err(error) = self.start_tour(window, cx) {
                    self.notify_error(error.to_string(), cx);
                }
            }
            TourAction::SkipStep => {
                if let Some(tour) = self.tour.as_mut() {
                    tour.advance();
                }
            }
            TourAction::Skip | TourAction::Close => {
                if self.tour_offer_visible(cx) {
                    app::dismiss_tour_offer(cx);
                    self.focus_grid(window, cx);
                }
                self.tour = None;
            }
        }
        cx.notify();
    }

    pub(crate) fn tour_action_performed(&mut self, command: &Command, cx: &mut Context<Self>) {
        if let Some(tour @ Tour::Step(_)) = self.tour.as_mut()
            && matches!(tour, Tour::Step(step) if step.matches(command))
        {
            tour.advance();
            cx.notify();
        }
    }

    pub(super) fn onboarding_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let offer = self.tour_offer_visible(cx);
        if self.first_run.is_none() && !offer {
            return false;
        }
        if let Some((stroke, _)) = keyseq::read(&event.keystroke, keyseq::layout(cx), false) {
            if let Some(setup) = self.first_run.as_mut() {
                if !setup.picking
                    && let Some(action) = setup.key(stroke)
                {
                    self.setup_action(action, window, cx);
                }
                cx.notify();
            } else if stroke == KeyStroke::plain(Key::Enter) || stroke == KeyStroke::plain(Key::Space) {
                self.tour_input(TourAction::Start, window, cx);
            } else if stroke == KeyStroke::plain(Key::Escape) {
                self.tour_input(TourAction::Skip, window, cx);
            }
        }
        true
    }

    pub(super) fn onboarding_elements(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        if self.first_run.is_some() {
            let logo = about::about_icon(cx);
            let view = cx.entity().downgrade();
            let setup = self.first_run.as_ref().map(|setup| {
                setup.element(logo, window, cx, move |action, window, cx| {
                    view.update(cx, |this, cx| this.setup_action(action, window, cx)).ok();
                })
            });
            return (setup, None);
        }
        let offer = self.tour_offer_visible(cx);
        let logo = if offer { about::about_icon(cx) } else { None };
        let state = if offer {
            &Tour::Offer
        } else if let Some(tour) = &self.tour {
            tour
        } else {
            return (None, None);
        };
        let hint = if let Tour::Step(step) = state {
            let keymap = &app::state(cx).config.keymap;
            let context = self.key_context(window, cx);
            let context = if context.is_text_input() { KeyContext::Grid } else { context };
            let movement = if *step == TourStep::Move {
                [Direction::Left, Direction::Down, Direction::Up, Direction::Right]
                    .into_iter()
                    .filter_map(|direction| mouse::shortcut_hint(cx, context, &Command::Move(direction)))
                    .map(|hint| hint.to_string())
                    .collect::<Vec<_>>()
                    .join(" / ")
            } else {
                String::new()
            };
            if movement.is_empty() {
                keymap
                    .effective_bindings(context)
                    .filter(|(_, command)| step.matches(command))
                    .min_by_key(|(keys, _)| keys.strokes().len())
                    .map(|(keys, _)| key_sheet::keys_text(keys.strokes()))
            } else {
                Some(movement)
            }
        } else {
            None
        };
        let view = cx.entity().downgrade();
        let card = state.element(hint.as_deref(), logo, window, cx, move |action, window, cx| {
            view.update(cx, |this, cx| this.tour_input(action, window, cx)).ok();
        });
        if offer { (Some(card), None) } else { (None, Some(card)) }
    }
}
