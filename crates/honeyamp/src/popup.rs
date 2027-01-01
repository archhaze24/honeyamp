//! Search in the main window and in a separate window above other applications.
//! Both hosts use the same search field, results, commands and shortcuts.
//!
//! Its keys come from the `search` context of the core keymap: every keystroke in the
//! popup window is read with a [`KeySequencer`] before the text field sees it
//! ([`intercept`]), and what is not bound there is typed.
//!
//! For global search, the popup window is created each time it is
//! shown and removed each time it is hidden. It is a borderless overlay in the upper
//! part of the screen, of the kind [`search_popup::window_candidates`] picks for the
//! platform: a frameless non-activating panel without the system's shadow on macOS,
//! a layer-shell overlay on Wayland, an undecorated window on X11. A click on the
//! transparent room around the popup closes it.
//!
//! A leading `?` looks up shortcuts. A `:` typed first turns the popup into the [command palette](crate::palette), keyed
//! by the `command-line` context: the player's commands run in place, the window's open
//! the window first, and Backspace over the `:` brings the search back.

mod service;

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, Focusable, Keystroke, KeystrokeEvent, Pixels, Point, Subscription,
    Task, Window, WindowHandle, div, prelude::*,
};
use honeyamp_core::command::{Command, Direction, Facet, Vertical};
use honeyamp_core::keymap::{Context as KeyContext, Keymap};
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
use honeyamp_core::queue::Placement;
use honeyamp_ui::command_palette::{PaletteHint, PaletteMode, PalettePick};
use honeyamp_ui::context_menu::{ContextMenu, MenuItem};
use honeyamp_ui::motion::Clock;
use honeyamp_ui::search_popup::{
    self, RelatedHint, SearchChoice, SearchPopup, SearchPopupEvent, SearchSection, SearchShortcutHint,
    SearchShortcutHints,
};
use honeyamp_ui::toast::{Toast, ToastText};

use crate::app::{self, APP_ID};
use crate::dispatch::{self, Action, DispatchError, Origin, SearchScope};
use crate::keyseq::{self, KeySequencer, SEQUENCE_TIMEOUT, Step};
use crate::main_window::feedback::{STATE_TIME, ToastSlot, copied, sentence};
use crate::main_window::{mouse, setup};
use crate::palette::{self, Palette, Taken};
use crate::player::{self, Pick, SearchResults};
use crate::{log, platform};

/// The root view of the popup window.
pub struct PopupWindow {
    popup: Entity<SearchPopup>,
    embedded: bool,
    return_focus: Option<gpui::FocusHandle>,
    gnome_overlay: bool,
    /// What the results shown are for.
    query: String,
    scope: SearchScope,
    service: Option<service::Service>,
    /// Whether the window goes away when it loses the keyboard focus.
    autohide: bool,
    /// Whether the window has had the keyboard focus yet: it only hides on losing it
    /// once it has had it.
    was_active: bool,
    keys: KeySequencer,
    related: Vec<(Facet, RelatedHint)>,
    result_actions: Option<(Option<gpui::SharedString>, bool, bool, bool)>,
    /// Ends a pending key sequence; replaced by every key.
    key_timer: Option<Task<()>>,
    /// Removes the window once the popup has faded out; dropped if it comes back.
    hide_task: Option<Task<()>>,
    /// The command palette, while a `:` typed first has turned the popup into it.
    palette: Option<Palette>,
    /// Local rows to paint while Backspace requests fresh recent listening.
    recent: Vec<SearchSection>,
    context_menu: Option<ContextMenu>,
    menu_result: Option<u64>,
    toast: Option<ToastSlot>,
    _subscriptions: [Subscription; 6],
}

pub(crate) struct SearchClosed;
impl gpui::EventEmitter<SearchClosed> for PopupWindow {}

impl PopupWindow {
    pub(crate) fn embedded(query: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(false, false, true, window, cx);
        this.show_search(Some(query.as_deref().unwrap_or_default()), window, cx);
        window.focus(&this.popup.read(cx).focus_handle(cx), cx);
        this
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.popup.read(cx).focus_handle(cx), cx);
    }

    pub(crate) fn search_focus(&self, cx: &App) -> gpui::FocusHandle {
        self.popup.read(cx).focus_handle(cx)
    }

    pub(crate) fn plugin_input(&self, cx: &App) -> Option<Entity<honeyamp_ui::text_input::TextInput>> {
        (!self.is_hiding() && self.context_menu.is_none()).then(|| self.popup.read(cx).input().clone())
    }

    fn new(autohide: bool, gnome_overlay: bool, embedded: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let return_focus = if embedded { window.focused(cx) } else { None };
        cx.observe_global::<crate::file_share::FileShare>(|_, cx| cx.notify()).detach();
        if !embedded {
            search_popup::prepare_window(window);
            honeyamp_ui::debug::name_window(window, cx, "popup");
            platform::make_frameless(window, cx);
            platform::animate_itself(window);
        }
        let popup =
            cx.new(|cx| if embedded { SearchPopup::embedded(window, cx) } else { SearchPopup::new(window, cx) });
        let subscriptions = [
            cx.subscribe_in(&popup, window, Self::on_popup_event),
            cx.subscribe(&popup, |this, _, ids: &search_popup::ServiceCovers, cx| {
                this.service_covers(&ids.0, cx);
            }),
            cx.subscribe_in(&popup, window, |this, _, _: &search_popup::ToggleOffline, window, cx| {
                if this.toggle_offline_filter(cx) {
                    this.focus(window, cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                crate::api::plugin_focus(window.is_window_active(), cx);
                if window.is_window_active() {
                    this.was_active = true;
                } else {
                    if !this.is_hiding() {
                        *cx.default_global::<keyseq::ShortcutPress>() = Default::default();
                    }
                    this.dismiss_context_menu(cx);
                    crate::file_share::release_file_key(None, window, cx);
                    if this.was_active && this.autohide {
                        this.hide(window, cx);
                    }
                }
            }),
            cx.observe_global::<crate::api::offline::Changed>(Self::refresh_offline),
            // The current values in the palette follow the player.
            cx.observe_global::<palette::LiveState>(|this, cx| {
                this.refresh_service_playback(cx);
                if let Some(palette) = this.palette.as_mut() {
                    let text = this.popup.read(cx).input().read(cx).text().to_string();
                    palette.refresh_device(&text, cx);
                    this.show_palette(cx);
                }
            }),
        ];
        let mut this = Self {
            popup,
            embedded,
            return_focus,
            gnome_overlay,
            query: String::new(),
            scope: SearchScope::current(cx),
            service: None,
            autohide,
            was_active: window.is_window_active(),
            keys: KeySequencer::new(),
            related: Vec::new(),
            result_actions: None,
            key_timer: None,
            hide_task: None,
            palette: None,
            recent: Vec::new(),
            context_menu: None,
            menu_result: None,
            toast: None,
            _subscriptions: subscriptions,
        };
        this.refresh_shortcuts(cx);
        this
    }

    /// Return the keyboard immediately. Only global search owns a window to remove.
    pub(crate) fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = &mut self.palette {
            palette.cancel_dig();
        }
        if self.hide_task.is_some() {
            return;
        }
        self.keys.reset();
        self.key_timer = None;
        self.recent.clear();
        if let Some(service) = &mut self.service {
            service.retire();
        }
        let fade = self.popup.update(cx, |popup, cx| popup.hide(cx));
        if self.embedded {
            self.dismiss_context_menu(cx);
            player::with(cx, |player, _| player.end_search());
            if let Some(handle) = &self.return_focus {
                window.focus(handle, cx);
            }
            self.hide_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(fade).await;
                this.update(cx, |_, cx| cx.emit(SearchClosed)).ok();
            }));
            cx.notify();
            return;
        }
        self.hide_task = Some(cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(fade).await;
            cx.update(|window, cx| {
                let _work = honeyamp_ui::debug::ui_work(cx, "timer: close search popup");
                window.remove_window();
            })
            .ok();
        }));
    }

    /// Whether the popup is fading out on its way to being removed.
    pub(crate) fn is_hiding(&self) -> bool {
        self.hide_task.is_some()
    }

    /// Brings back a popup that is fading out (its key pressed again meanwhile).
    pub(crate) fn reappear(&mut self, cx: &mut Context<Self>) {
        self.scope = SearchScope::current(cx);
        if self.hide_task.take().is_some() {
            self.popup.update(cx, |popup, cx| popup.reappear(cx));
        }
    }

    /// Replaces the query and shows its results (the results again, if the popup was the
    /// command palette).
    pub(crate) fn show_search(&mut self, query: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let query =
            query.or_else(|| (self.service.is_some() || crate::api::active_library(cx).is_some()).then_some(""));
        if self.palette.is_some() {
            self.leave_command_mode(window, cx);
            if query.is_none_or(str::is_empty) {
                return;
            }
        }
        if let Some(query) = query {
            if let Some(rest) = query.strip_prefix('?') {
                self.enter_palette(PaletteMode::Keys, rest, window, cx);
                return;
            }
            self.popup.update(cx, |popup, cx| popup.input().update(cx, |input, cx| input.set_text(query, window, cx)));
            self.search(query, window, cx);
        }
    }

    // ---- the command palette -------------------------------------------------------

    /// Replace the leading prompt with the palette's own prompt, keeping pasted text.
    fn enter_palette(&mut self, mode: PaletteMode, rest: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut opened = match mode {
            PaletteMode::Commands => Palette::new(KeyContext::Search, cx),
            PaletteMode::Keys => Palette::keys(KeyContext::Search, None, cx),
        };
        if self.service.is_some() {
            self.configure_service_palette(&mut opened, cx);
        } else {
            opened.hide_download();
        }
        opened.refresh(rest, cx);
        if self.palette.is_none() && self.service.is_none() && self.query.is_empty() && self.recent.is_empty() {
            self.recent = self.popup.read(cx).current_sections().to_vec();
        }
        self.palette = Some(opened);
        player::with(cx, |player, _| player.end_search());
        self.keys.reset();
        let rest = rest.to_string();
        self.popup.update(cx, |popup, cx| {
            popup.input().update(cx, |input, cx| {
                input.set_text(&rest, window, cx);
                input.set_placeholder(
                    if mode == PaletteMode::Keys { crate::main_window::keys_placeholder() } else { "" },
                    cx,
                );
            })
        });
        self.show_palette(cx);
    }

    /// Backspace over the `:`: the search again, with an empty query.
    fn leave_command_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.keys.reset();
        self.popup.update(cx, |popup, cx| {
            popup.input().update(cx, |input, cx| {
                input.set_text("", window, cx);
                input.set_placeholder(honeyamp_i18n::tr("app-search"), cx);
            });
            popup.set_command(None, cx);
        });
        self.search("", window, cx);
    }

    /// Shows the palette as it is: its suggestions, and the dimmed completion in the
    /// field.
    fn show_palette(&mut self, cx: &mut Context<Self>) {
        if let Some(palette) = &mut self.palette {
            palette.start_dig(cx, |this, answer, cx| {
                if this.palette.as_mut().is_some_and(|palette| palette.finish_dig(answer)) {
                    this.show_palette(cx);
                }
            });
        }
        let Some(palette) = &self.palette else { return };
        let text = self.popup.read(cx).input().read(cx).text().to_string();
        let completion = palette.completion(&text);
        let content = palette.content(&text, cx);
        self.popup.update(cx, |popup, cx| {
            popup.input().update(cx, |input, cx| input.set_completion(completion, cx));
            popup.set_command(Some(content), cx);
        });
    }

    /// Carries out a command bound in the command line's context while the popup is
    /// the palette: moving through the suggestions, running, closing.
    fn run_in_palette(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::CommandLine if self.palette.as_ref().is_some_and(|p| p.mode() == PaletteMode::Keys) => {
                self.enter_palette(PaletteMode::Commands, "", window, cx);
            }
            Command::Search(query) => self.show_search(query.as_deref(), window, cx),
            Command::Activate => {
                if !self.popup.update(cx, |popup, cx| popup.reveal_selection(cx)) {
                    self.run_command(false, window, cx);
                }
            }
            Command::Close => self.hide(window, cx),
            Command::CloseWindow | Command::Quit => self.run(command, window, cx),
            Command::Move(direction @ (Direction::Down | Direction::Up)) => {
                if let Some(palette) = &mut self.palette {
                    palette.step(direction == Direction::Down);
                }
                self.show_palette(cx);
            }
            // Keys of the other contexts mean nothing while a command is typed.
            _ => {}
        }
    }

    /// Return in the palette: takes the selected suggestion, or runs the text. The
    /// player's commands run in place: success closes the popup, or with `stay`
    /// (Shift-Return) keeps it open for another command; an error shows in the palette,
    /// which stays open. The window's commands open the window first and run there, as
    /// `honeyamp cmd -w` does.
    fn run_command(&mut self, stay: bool, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.popup.read(cx).input().read(cx).text().to_string();
        let Some(current) = &mut self.palette else { return };
        if current.defer_dig(window, cx, |this, window, cx| {
            if !this.is_hiding() {
                this.run_command(false, window, cx);
            }
        }) {
            return;
        }
        let blocked = !self.embedded && dispatch::browser_busy(cx);
        match current.take(&typed) {
            Taken::Source(_) if blocked => {
                current.set_message(PaletteHint::Error(honeyamp_i18n::tr("app-dialog-open").into()));
                self.show_palette(cx);
            }
            Taken::Source(id) => {
                self.hide(window, cx);
                crate::api::select_source(id, cx);
            }
            Taken::Play(album) => {
                self.hide(window, cx);
                dispatch::post(Action::Play(Pick::Album { album }), Origin::Popup, cx);
            }
            Taken::Fill(line) => {
                current.refresh(&line, cx);
                self.popup
                    .update(cx, |popup, cx| popup.input().update(cx, |input, cx| input.set_text(&line, window, cx)));
                self.show_palette(cx);
            }
            Taken::Nothing if !stay => self.hide(window, cx),
            Taken::Nothing => {}
            Taken::Invalid | Taken::Grid(..) => self.show_palette(cx),
            Taken::Run(command) => {
                if setup::needs_setup_done(&command) && setup::active(window, cx) {
                    current.set_message(PaletteHint::Error(honeyamp_i18n::tr("welcome-command-blocked").into()));
                    self.show_palette(cx);
                    return;
                }
                if self.run_service_palette_command(&command, window, cx) {
                    return;
                }
                if blocked && dispatch::needs_window(&command) {
                    if let Some(current) = &mut self.palette {
                        current.set_message(PaletteHint::Error(honeyamp_i18n::tr("app-dialog-open").into()));
                    }
                    self.show_palette(cx);
                    return;
                }
                // The palette replaces the result list. Do not send a result export
                // to the unrelated cursor in the main window.
                if command == Command::Download || self.service.is_some() && command == Command::CopyFile {
                    self.leave_command_mode(window, cx);
                    return;
                }
                palette::remember(&command, cx);
                if command == Command::ToggleSearchPopup {
                    self.hide(window, cx);
                    return;
                }
                if let Command::Search(query) = &command {
                    self.show_search(query.as_deref(), window, cx);
                    return;
                }
                if dispatch::needs_window(&command) {
                    self.hide(window, cx);
                    let restore = !dispatch::changes_view(&command);
                    let scope = SearchScope::for_command(&command, cx);
                    cx.defer(move |cx| {
                        app::with_main_window(restore, cx, move |opened, cx| {
                            match opened.and_then(|_| scope.check(cx)) {
                                Ok(()) => dispatch::post(Action::Command(command), Origin::CommandLine, cx),
                                Err(error) => log::info(&error),
                            }
                        })
                    });
                    return;
                }
                let stay = stay && dispatch::keeps_palette(&command);
                if stay && let Some(current) = &mut self.palette {
                    current.refresh("", cx);
                    self.popup
                        .update(cx, |popup, cx| popup.input().update(cx, |input, cx| input.set_text("", window, cx)));
                    self.show_palette(cx);
                }
                // A usage line is an answer to read: the palette stays to show it.
                let answer_to_read = matches!(command, Command::Help(Some(_)));
                let ran = command.to_string();
                let popup = cx.entity().downgrade();
                let handle = window.window_handle();
                cx.defer(move |cx| {
                    dispatch::dispatch(Action::Command(command), Origin::Popup, None, cx, move |outcome, cx| {
                        if let Err(error) = &outcome {
                            log::info(error);
                        }
                        handle
                            .update(cx, |_, window, cx| {
                                popup
                                    .update(cx, |this, cx| {
                                        this.command_done(outcome, stay || answer_to_read, &ran, window, cx);
                                    })
                                    .ok();
                            })
                            .ok();
                    });
                });
            }
        }
    }

    /// What became of a command run from the palette: an error, or with `stay` what it
    /// answered, shows in the palette; otherwise the popup goes.
    fn command_done(
        &mut self,
        outcome: dispatch::Outcome,
        stay: bool,
        ran: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_hiding() {
            return;
        }
        let message = match outcome {
            Err(error) => PaletteHint::Error(sentence(&error.to_string()).into()),
            Ok(_) if !stay => {
                self.hide(window, cx);
                return;
            }
            Ok(Some(message)) => PaletteHint::Done(sentence(&message).into()),
            Ok(None) => {
                PaletteHint::Done(honeyamp_i18n::format("app-ran", &[("command", ran.to_string().into())]).into())
            }
        };
        if let Some(palette) = &mut self.palette {
            palette.set_message(message);
        }
        self.show_palette(cx);
    }

    /// Shows results that arrived later for `query`, if it is still what is typed.
    pub(crate) fn update_results(&mut self, query: &str, results: SearchResults, cx: &mut Context<Self>) {
        if self.service.is_some() || crate::api::active_library(cx).is_some() {
            return;
        }
        if self.palette.is_none() && self.query == query {
            if !results.pending {
                self.recent.clear();
            }
            if self.context_menu.as_ref().is_some_and(|menu| menu.is_open())
                && let Some(id) = self.menu_result
                && (results.pending
                    || !results.sections.iter().flat_map(|section| &section.rows).any(|row| row.id == id))
            {
                self.dismiss_context_menu(cx);
            }
            self.popup.update(cx, |popup, cx| {
                popup.set_results_pending(results.pending, cx);
                if !results.pending {
                    popup.update_results(results.sections, results.summary, cx);
                }
            });
            self.refresh_related(cx);
        }
    }

    fn search(&mut self, query: &str, window: &Window, cx: &mut Context<Self>) {
        self.dismiss_context_menu(cx);
        self.query = query.to_string();
        if let Some(source) = crate::api::active_library(cx) {
            self.recent.clear();
            self.service_search(source, cx);
            return;
        }
        if self.service.take().is_some() {
            self.result_actions = None;
            self.refresh_result_hints(cx);
            self.popup.update(cx, |popup, cx| {
                popup.set_results_pending(false, cx);
                popup.set_results(Vec::new(), "", cx);
            });
        }
        let side = (search_popup::RESULT_IMAGE_SIDE * window.scale_factor()).round().max(1.0) as u32;
        let results = player::with(cx, |player, cx| player.search(query, side, cx));
        self.popup.update(cx, |popup, cx| {
            popup.set_results_pending(results.pending, cx);
            if results.pending && query.is_empty() && !self.recent.is_empty() {
                // Keep the snapshot through another quick trip into the palette.
                popup.update_results(self.recent.clone(), "", cx);
            } else {
                self.recent.clear();
                popup.set_results(results.sections, results.summary, cx);
            }
        });
        self.refresh_related(cx);
    }

    fn on_popup_event(
        &mut self,
        _: &Entity<SearchPopup>,
        event: &SearchPopupEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A popup on its way out has already done what it was for: a click on a row
        // as it fades does nothing more.
        // The text field can still have an event queued when its source changes.
        if self.is_hiding() || self.scope.check(cx).is_err() {
            return;
        }
        match event {
            SearchPopupEvent::QueryChanged(text) if self.palette.is_some() => {
                if let Some(palette) = &mut self.palette {
                    palette.refresh(text, cx);
                }
                self.show_palette(cx);
            }
            // Only a `:` typed first: `year:1997` in a query is a filter of the search.
            SearchPopupEvent::QueryChanged(query) if query.starts_with(':') => {
                self.enter_palette(PaletteMode::Commands, &query[1..], window, cx);
            }
            SearchPopupEvent::QueryChanged(query) if query.starts_with('?') => {
                self.enter_palette(PaletteMode::Keys, &query[1..], window, cx);
            }
            SearchPopupEvent::QueryChanged(query) => self.search(query, window, cx),
            SearchPopupEvent::CommandPicked(PalettePick::Select(index)) => {
                if let Some(palette) = &mut self.palette {
                    palette.select(*index);
                }
                self.run_command(false, window, cx);
            }
            SearchPopupEvent::CommandPicked(pick) => {
                if let Some(palette) = &mut self.palette {
                    palette.change_dig(*pick, cx);
                    self.show_palette(cx);
                }
            }
            SearchPopupEvent::Activated { id, choice } => {
                if self.service.is_some() || crate::api::active_library(cx).is_some() {
                    if self.activate_service(*id, *choice, cx) {
                        self.hide(window, cx);
                    }
                    return;
                }
                let pick = Pick::SearchResult { id: *id };
                let action = match choice {
                    SearchChoice::Play => Action::Play(pick),
                    SearchChoice::PlayNext => Action::Enqueue(pick, Placement::Next),
                    SearchChoice::Enqueue => Action::Enqueue(pick, Placement::End),
                    SearchChoice::PlayFromLine => Action::PlayFromLine(pick),
                    SearchChoice::ShowInWindow => show_action(*id, None),
                };
                self.run_result(action, window, cx);
            }
            SearchPopupEvent::Dismissed => self.hide(window, cx),
            SearchPopupEvent::SelectionChanged(_) => {
                if let Some(service) = &mut self.service {
                    service.hold_order = true;
                }
                self.refresh_related(cx);
            }
            &SearchPopupEvent::ContextMenu { id, position } => self.open_result_menu(id, position, false, cx),
        }
    }

    pub(crate) fn refresh_language(&mut self, cx: &mut Context<Self>) {
        let input = self.popup.read(cx).input().clone();
        let placeholder = match self.palette.as_mut() {
            Some(palette) => {
                let text = input.read(cx).text().to_string();
                palette.refresh(&text, cx);
                if palette.mode() == PaletteMode::Keys { crate::main_window::keys_placeholder() } else { "" }
            }
            None => honeyamp_i18n::tr("app-search"),
        };
        input.update(cx, |field, cx| field.set_placeholder(placeholder, cx));
        self.refresh_shortcuts(cx);
    }

    /// Updates the search affordances from the same effective bindings that dispatch the keys.
    pub(crate) fn refresh_shortcuts(&mut self, cx: &mut Context<Self>) {
        let keymap = &app::state(cx).config.keymap;
        let controller = crate::controller::active(cx).then_some(&**cx);
        let shortcut = |wanted| shortcut_hint(keymap, KeyContext::Search, wanted, controller);
        self.related = RELATED
            .into_iter()
            .filter_map(|(facet, label)| {
                let hint = shortcut(Command::ShowInWindow(Some(facet)))?;
                Some((
                    facet,
                    RelatedHint {
                        keys: hint.keys,
                        modifiers: hint.modifiers,
                        label: honeyamp_i18n::tr(label).into(),
                        available: false,
                    },
                ))
            })
            .collect();
        self.result_actions = None;
        if self.service.is_none() {
            self.refresh_result_hints(cx);
        }
        self.show_palette(cx);
        self.refresh_related(cx);
    }

    fn refresh_result_hints(&mut self, cx: &mut Context<Self>) {
        let keymap = &app::state(cx).config.keymap;
        let controller = crate::controller::active(cx).then_some(&**cx);
        let shortcut = |wanted| shortcut_hint(keymap, KeyContext::Search, wanted, controller);
        let actions = if self.service.is_some() { self.service_hints(cx) } else { (None, true, true, true) };
        if self.result_actions.as_ref() == Some(&actions) {
            return;
        }
        self.result_actions = Some(actions.clone());
        let (alternate, queue, next, open) = actions;
        let hints = SearchShortcutHints {
            field: field_shortcuts(keymap, KeyContext::Search, controller),
            play: shortcut(Command::Activate),
            enqueue: if queue { shortcut(Command::QueueAdd) } else { None },
            play_next: if next { shortcut(Command::PlayNext) } else { None },
            show_in_window: if open { shortcut(Command::ShowInWindow(None)) } else { None },
            play_from_line: if self.service.is_none() || alternate.is_some() {
                shortcut(Command::PlayFromLine)
            } else {
                None
            },
            alternate,
            service: self.service.is_some(),
            offline_filter: self.offline_filter(cx),
            row_play: std::array::from_fn(|index| shortcut(Command::PickResult { row: index as u8 + 1, queue: false })),
            row_enqueue: std::array::from_fn(|index| {
                shortcut(Command::PickResult { row: index as u8 + 1, queue: true })
            }),
        };
        self.popup.update(cx, |popup, cx| popup.set_shortcut_hints(hints, cx));
    }

    fn open_result_menu(&mut self, id: u64, position: Point<Pixels>, keyboard: bool, cx: &mut Context<Self>) {
        let Some(row) = self.popup.read(cx).result(id) else { return };
        let title = row.title.clone();
        if self.service.is_some() {
            if let Some((kind, items)) = self.service_menu(id, cx) {
                self.present_result_menu(id, keyboard, ContextMenu::new(position, items).with_title(title, kind), cx);
            }
            return;
        }
        let from_line = matches!(row.meta, search_popup::SearchMeta::Timestamp(_));
        let kind = if from_line || matches!(row.meta, search_popup::SearchMeta::PlainLyrics) {
            honeyamp_i18n::tr("app-lyrics")
        } else if row.round {
            honeyamp_i18n::tr("app-artist")
        } else if row.action == honeyamp_i18n::tr("playlist-play") {
            honeyamp_i18n::tr("queue-playlist")
        } else if row.action == honeyamp_i18n::tr("app-play-album") {
            honeyamp_i18n::tr("app-album")
        } else {
            honeyamp_i18n::tr("app-track")
        };
        let play = if from_line { honeyamp_i18n::tr("app-start").into() } else { row.action.clone() };
        let pick = Pick::SearchResult { id };
        let related = player::with(cx, |player, cx| {
            let target = player.locate(pick, cx);
            RELATED.map(|(facet, label)| {
                player
                    .locate_related(pick, facet, cx)
                    .filter(|related| Some(related) != target.as_ref())
                    .map(|_| (facet, label))
            })
        });
        let has_folder = player::with(cx, |player, _| player.folder_for(pick).is_some());
        let action = |label, command: Command, action: Action| {
            let hint = mouse::shortcut_hint(cx, KeyContext::Search, &command);
            let host = cx.entity().downgrade();
            MenuItem::new(label, hint, move |window, cx| {
                host.update(cx, |popup, cx| {
                    if !popup.is_hiding() && popup.menu_result == Some(id) && popup.popup.read(cx).result(id).is_some()
                    {
                        popup.run_result(action.clone(), window, cx);
                    }
                })
                .ok();
            })
        };
        let mut items = vec![action(play, Command::Activate, Action::Play(pick))];
        if from_line {
            items.push(action(honeyamp_i18n::tr("app-line").into(), Command::PlayFromLine, Action::PlayFromLine(pick)));
        }
        items.extend([
            action(
                honeyamp_i18n::tr("app-play-next").into(),
                Command::PlayNext,
                Action::Enqueue(pick, Placement::Next),
            ),
            action(honeyamp_i18n::tr("app-enqueue").into(), Command::QueueAdd, Action::Enqueue(pick, Placement::End)),
            MenuItem::separator(),
            action(honeyamp_i18n::tr("app-window").into(), Command::ShowInWindow(None), show_action(id, None)),
        ]);
        items.extend(related.into_iter().flatten().map(|(facet, _)| {
            let label = honeyamp_i18n::tr(match facet {
                Facet::Album => "app-show-album",
                Facet::Artist => "app-show-artist",
                Facet::Year => "app-year",
                Facet::Genre => "app-genre",
            });
            action(label.into(), Command::ShowInWindow(Some(facet)), show_action(id, Some(facet)))
        }));
        if has_folder {
            items.push(action(honeyamp_i18n::tr("app-folder").into(), Command::OpenFolder, Action::OpenFolder(pick)));
        }
        items.extend(mouse::copy_file_menu_items(pick, KeyContext::Search, cx));
        self.present_result_menu(id, keyboard, ContextMenu::new(position, items).with_title(title, kind), cx);
    }

    fn present_result_menu(&mut self, id: u64, keyboard: bool, mut menu: ContextMenu, cx: &mut Context<Self>) {
        self.keys.reset();
        self.key_timer = None;
        if keyboard {
            menu.navigate(true);
        }
        if let Some(text) = self.result_copy_text(id, cx) {
            let host = cx.entity().downgrade();
            menu = menu.with_title_copy(text, move |_, cx| {
                host.update(cx, |popup, cx| popup.show_copied(cx)).ok();
            });
        }
        menu.present(&mut self.context_menu, cx);
        self.menu_result = Some(id);
        cx.notify();
    }

    fn result_copy_text(&self, id: u64, cx: &mut App) -> Option<String> {
        let row = self.popup.read(cx).result(id)?;
        let title = row.title.clone();
        let plain_title = row.round
            || matches!(row.meta, search_popup::SearchMeta::Timestamp(_) | search_popup::SearchMeta::PlainLyrics);
        Some(if plain_title || self.service.is_some() {
            title.to_string()
        } else {
            player::clipboard_text(Pick::SearchResult { id }, &title, cx)
        })
    }

    // Keep the result and query available if the main window belongs to a
    // dialog. Embedded search already owns that window and yields on hide.
    fn can_open_result(&mut self, cx: &mut Context<Self>) -> bool {
        if self.embedded || !dispatch::browser_busy(cx) {
            return true;
        }
        let message = ToastText::Error(honeyamp_i18n::tr("app-dialog-open").into());
        ToastSlot::show(self, |this| &mut this.toast, message, STATE_TIME, cx);
        false
    }

    fn run_result(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(action, Action::ShowInWindow(..)) && !self.can_open_result(cx) {
            return;
        }
        dispatch::post(action, Origin::Window, cx);
        self.hide(window, cx);
    }

    fn show_copied(&mut self, cx: &mut Context<Self>) {
        ToastSlot::show(self, |this| &mut this.toast, copied(), STATE_TIME, cx);
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let input = self.popup.read(cx).input().clone();
        if input.update(cx, |input, cx| input.copy_selection(cx))
            || self.popup.update(cx, |popup, cx| popup.reveal_selection(cx))
        {
            return;
        }
        let Some(id) = self.popup.read(cx).selected_id() else { return };
        if let Some(text) = self.result_copy_text(id, cx).filter(|text| !text.trim().is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.show_copied(cx);
        }
    }

    fn dismiss_context_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.context_menu.as_mut().filter(|menu| menu.is_open()) {
            menu.close(cx);
            cx.notify();
        }
    }

    /// Tells the popup what the keys that show the selected result's album, artist,
    /// year and genre would show, for its footer while Command is held: their keys
    /// from the keymap, and which of them the result has.
    fn refresh_related(&mut self, cx: &mut Context<Self>) {
        if self.service.is_some() {
            self.refresh_result_hints(cx);
            let selected = self.service_selection(cx);
            let related = self
                .related
                .iter()
                .filter_map(|(facet, hint)| {
                    service::related(selected?, *facet)?;
                    Some(RelatedHint { available: true, ..hint.clone() })
                })
                .collect();
            self.popup.update(cx, |popup, cx| popup.set_related(related, cx));
            return;
        }
        let selected = self.popup.read(cx).selected_id();
        let related = self
            .related
            .iter()
            .map(|(facet, hint)| {
                let available = selected.is_some_and(|id| {
                    player::with(cx, |player, cx| player.locate_related(Pick::SearchResult { id }, *facet, cx))
                        .is_some()
                });
                RelatedHint { available, ..hint.clone() }
            })
            .collect();
        self.popup.update(cx, |popup, cx| popup.set_related(related, cx));
    }

    /// `show-in-window` with a facet: the main window shows what the selected result
    /// belongs to, and the popup goes. A result without it (an album has no other
    /// album; a result without a year) leaves the key doing nothing.
    fn show_related(&mut self, facet: Facet, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.popup.read(cx).selected_id() else { return };
        if self.service.is_some() || crate::api::active_library(cx).is_some() {
            if self.service_related(id, facet, cx) {
                self.hide(window, cx);
            }
            return;
        }
        let pick = Pick::SearchResult { id };
        if player::with(cx, |player, cx| player.locate_related(pick, facet, cx)).is_none() {
            return;
        }
        // The same way as Command-O: the popup goes, the window comes forward (opened
        // if it was closed) and shows the place, scrolled to with the cursor on it.
        self.run_result(show_action(id, Some(facet)), window, cx);
    }

    /// Reads a keystroke with the `search` context of the keymap. Returns whether it
    /// was taken; one that was not is typed into the field.
    pub(crate) fn on_keystroke(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let _work = honeyamp_ui::debug::ui_work(cx, "input: search popup key");
        if self.keys.begin_key(crate::controller::sender(cx)) {
            self.key_timer = None;
        }
        // Keys typed while the popup fades out would land in a field about to go.
        if self.is_hiding() {
            return true;
        }
        if let Some(menu) = self.context_menu.as_mut().filter(|menu| menu.is_open()) {
            let consumed = mouse::menu_key(menu, keystroke, KeyContext::Search, window, cx);
            cx.notify();
            return consumed;
        }
        let layout = keyseq::layout(cx);
        // The query is text: only shortcuts are read by the place of their key.
        let Some((stroke, alternate)) = keyseq::read(keystroke, layout, true) else { return false };
        let command_mode = self.palette.is_some();
        if !command_mode
            && !self.keys.is_pending()
            && service::offline_shortcut(stroke, &app::state(cx).config.keymap)
            && self.offline_filter(cx).is_some()
        {
            if crate::file_share::claim_file_key(&keystroke.key, window, cx) {
                self.toggle_offline_filter(cx);
            }
            return true;
        }
        if !command_mode && stroke == KeyStroke::plain(Key::Escape) && crate::file_share::dismiss_pending(window, cx) {
            return true;
        }
        if !self.keys.is_pending()
            && let Some(palette) = &mut self.palette
            && let Some(pick) = palette.dig_key(stroke, cx)
        {
            if crate::file_share::claim_file_key(&keystroke.key, window, cx)
                && (!matches!(pick, PalettePick::Hide(_))
                    || !self.popup.update(cx, |popup, cx| popup.reveal_selection(cx)))
            {
                palette.change_dig(pick, cx);
                self.show_palette(cx);
            }
            return true;
        }
        if command_mode {
            let text_empty = self.popup.read(cx).input().read(cx).text().is_empty();
            if let Some(keys) = self.palette.as_mut().filter(|p| p.mode() == PaletteMode::Keys) {
                let searched = !text_empty || keys.has_chord() || self.keys.is_pending();
                if crate::main_window::closes_key_help(stroke, searched) {
                    self.hide(window, cx);
                    return true;
                }
                if matches!(stroke.key, Key::Backspace | Key::Escape) && keys.clear_chord(cx) {
                    self.show_palette(cx);
                    return true;
                }
                if stroke == KeyStroke::plain(Key::Escape) && !text_empty {
                    self.popup.read(cx).input().clone().update(cx, |input, cx| input.set_text("", window, cx));
                    keys.refresh("", cx);
                    self.show_palette(cx);
                    return true;
                }
                let map = &app::state(cx).config.keymap;
                if crate::main_window::lookup_chord(map, &self.keys, (stroke, alternate)) {
                    self.popup.read(cx).input().clone().update(cx, |input, cx| input.set_text("", window, cx));
                    keys.press((stroke, alternate), cx);
                    self.show_palette(cx);
                    return true;
                }
            }
            if stroke == KeyStroke::plain(Key::Backspace) && text_empty {
                self.leave_command_mode(window, cx);
                return true;
            }
            if stroke == KeyStroke::new(Modifiers { shift: true, ..Modifiers::NONE }, Key::Enter) {
                if !self.popup.update(cx, |popup, cx| popup.reveal_selection(cx)) {
                    self.run_command(true, window, cx);
                }
                return true;
            }
        }
        let context = if command_mode { KeyContext::CommandLine } else { KeyContext::Search };
        let (step, wait_for_release) = self.keys.feed_press(&app::state(cx).config.keymap, context, stroke, alternate);
        // A leading : or ? switches modes through QueryChanged, outside the keymap.
        let opens_palette = !command_mode
            && matches!(step, Step::Unhandled)
            && matches!(stroke.key, Key::Char(':' | '?'))
            && self.popup.read(cx).input().read(cx).text().is_empty();
        if wait_for_release || opens_palette {
            cx.default_global::<keyseq::ShortcutPress>().capture(&keystroke.key);
        }
        let taken = match step {
            Step::Unhandled => false,
            Step::Pending => true,
            Step::Run(resolved) => {
                let mut fresh = None;
                for resolved in resolved {
                    let once = keyseq::single_press_action(&resolved.command)
                        || matches!(resolved.command, Command::Activate | Command::ShowInWindow(_))
                        || self.service.is_some() && resolved.command == Command::PlayFromLine
                        || self.is_service_item_command(&resolved.command, cx);
                    if once
                        && !*fresh.get_or_insert_with(|| crate::file_share::claim_file_key(&keystroke.key, window, cx))
                    {
                        continue;
                    }
                    self.run_key(resolved.command, window, cx);
                }
                true
            }
        };
        self.key_timer = self.keys.wants_timeout().then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SEQUENCE_TIMEOUT).await;
                this.update_in(cx, |this, window, cx| {
                    let _work = honeyamp_ui::debug::ui_work(cx, "timer: popup key sequence");
                    for resolved in this.keys.timeout() {
                        this.run_key(resolved.command, window, cx);
                    }
                })
                .ok();
            })
        });
        taken
    }

    pub(crate) fn native_close_binding(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let context = if self.palette.is_some() { KeyContext::CommandLine } else { KeyContext::Search };
        if !self.is_hiding()
            && let Some(stroke) = keyseq::key_stroke(key)
            && (self.context_menu.as_ref().is_some_and(ContextMenu::is_open)
                || self.keys.binds(&app::state(cx).config.keymap, context, stroke))
            && self.on_keystroke(key, window, cx)
        {
            cx.stop_propagation();
        }
    }

    /// Carries out a command bound to a key: in the palette's context while the popup is
    /// the palette, else in the search's.
    fn run_key(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() { self.run_in_palette(command, window, cx) } else { self.run(command, window, cx) }
    }

    /// Carries out a command bound in the `search` context. What the popup has no
    /// use for goes to the dispatcher.
    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if self.service.is_some() && matches!(command, Command::OpenFolder | Command::CopyOriginal)
            || self.service.is_none() && matches!(command, Command::Download | Command::TrackWave)
        {
            return;
        }
        let popup = self.popup.clone();
        // Cover remapped bindings as well as Enter. Numbered shortcuts name
        // visible rows directly, while copy first belongs to selected input text.
        let item_action = self.is_service_item_command(&command, cx);
        if (item_action
            || matches!(
                command,
                Command::Activate
                    | Command::Like
                    | Command::ContextMenu
                    | Command::QueueAdd
                    | Command::PlayNext
                    | Command::PlayFromLine
                    | Command::CopyFile
                    | Command::Download
                    | Command::CopyOriginal
                    | Command::OpenFolder
                    | Command::ShowInWindow(_)
            ))
            && popup.update(cx, |popup, cx| popup.reveal_selection(cx))
        {
            return;
        }
        match command {
            Command::CommandLine => self.enter_palette(PaletteMode::Commands, "", window, cx),
            Command::ContextMenu => {
                if let Some((id, position)) = popup.read(cx).selected_menu_target() {
                    self.open_result_menu(id, position, true, cx);
                }
            }
            Command::CopySelection => self.copy_selection(cx),
            Command::Like | Command::TrackWave | Command::Plugin { .. } if item_action => {
                if let Some(id) = popup.read(cx).selected_id()
                    && self.run_service_command(id, &command, None, cx)
                {
                    self.hide(window, cx);
                }
            }
            Command::OpenFolder => {
                if let Some(id) = popup.read(cx).selected_id() {
                    let pick = Pick::SearchResult { id };
                    match dispatch::open_folder(pick, cx) {
                        Ok(_) => self.hide(window, cx),
                        Err(error) => ToastSlot::show(
                            self,
                            |this| &mut this.toast,
                            ToastText::Note(sentence(&error.to_string()).into()),
                            STATE_TIME,
                            cx,
                        ),
                    }
                }
            }
            Command::Download | Command::CopyFile if self.service.is_some() => {
                self.export_selection(command == Command::Download, window, cx);
            }
            Command::CopyFile | Command::CopyOriginal => {
                if let Some(id) = popup.read(cx).selected_id() {
                    crate::file_share::copy_at(Pick::SearchResult { id }, command == Command::CopyOriginal, window, cx);
                }
            }
            Command::Search(query) => self.show_search(query.as_deref(), window, cx),
            Command::Move(Direction::Down) => popup.update(cx, |popup, cx| popup.select_next(cx)),
            Command::Move(Direction::Up) => popup.update(cx, |popup, cx| popup.select_previous(cx)),
            Command::Page(direction) => {
                popup.update(cx, |popup, cx| popup.select_page(direction == Vertical::Down, cx))
            }
            Command::Activate => popup.update(cx, |popup, cx| popup.choose(SearchChoice::Play, cx)),
            Command::PlayNext => popup.update(cx, |popup, cx| popup.choose(SearchChoice::PlayNext, cx)),
            Command::QueueAdd => popup.update(cx, |popup, cx| popup.choose(SearchChoice::Enqueue, cx)),
            Command::PlayFromLine => popup.update(cx, |popup, cx| popup.choose(SearchChoice::PlayFromLine, cx)),
            Command::ShowInWindow(Some(facet)) => self.show_related(facet, window, cx),
            Command::PickResult { row, queue } => {
                let choice = if queue { SearchChoice::Enqueue } else { SearchChoice::Play };
                if let Some(slot) = row.checked_sub(1) {
                    popup.update(cx, |popup, cx| popup.choose_visible(usize::from(slot), choice, cx));
                }
            }
            // Without a result, the window simply comes forward.
            Command::ShowInWindow(None)
                if !popup.read(cx).has_pending_results() && popup.read(cx).selected_id().is_none() =>
            {
                dispatch::post(Action::Command(Command::ShowWindow), Origin::Keymap, cx);
                self.hide(window, cx);
            }
            Command::ShowInWindow(None) => popup.update(cx, |popup, cx| popup.choose(SearchChoice::ShowInWindow, cx)),
            Command::Close => self.hide(window, cx),
            other => dispatch::post(Action::Command(other), Origin::Keymap, cx),
        }
    }

    /// Gives the keyboard to the search field.
    fn take_focus(&self, window: &mut Window, activation_token: Option<&str>, cx: &mut App) {
        window.focus(&self.popup.read(cx).focus_handle(cx), cx);
        // Only this window: activating the app would bring the main window up too.
        crate::platform::activate_window(window, activation_token);
    }
}

impl Render for PopupWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Clock::global(cx).now();
        if self.toast.as_ref().is_some_and(|toast| toast.gone(now)) {
            self.toast = None;
        }
        let toast = self.toast.as_ref().map(|toast| {
            if !toast.shown.done(now) {
                honeyamp_ui::debug::animate(window, cx, "toast");
            }
            Toast::new(toast.text.clone()).shown(toast.shown.value(now)).into_any_element()
        });
        let (toast, controls) =
            match self.palette.is_none().then(|| crate::file_share::feedback(true, window, cx)).flatten() {
                Some(crate::file_share::FeedbackElement::Notice(notice)) => (Some(notice), None),
                Some(crate::file_share::FeedbackElement::Controls(controls)) => (None, Some(controls)),
                None => (toast, None),
            };
        let menu = ContextMenu::frame(&mut self.context_menu, now).map(|menu| {
            menu.on_dismiss(cx.listener(|this, (), _, cx| {
                this.dismiss_context_menu(cx);
            }))
        });
        div()
            .size_full()
            .relative()
            .when(cfg!(windows) && !self.embedded, |root| {
                root.on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if keyseq::pass_native_close(event, cx) && !event.is_held {
                        this.native_close_binding(&event.keystroke, window, cx);
                    }
                }))
            })
            .on_key_up(cx.listener(|_, event: &gpui::KeyUpEvent, window, cx| {
                cx.default_global::<keyseq::ShortcutPress>().release(&event.keystroke.key);
                crate::file_share::release_file_key(Some(&event.keystroke.key), window, cx);
            }))
            .when(!self.embedded, |root| {
                root.child(crate::profile::phase_marks()).child(crate::volume_buttons::listen(window, cx))
            })
            .child(if self.embedded {
                search_popup::embedded_content(&self.popup, toast, controls, window, cx)
            } else {
                search_popup::window_content(&self.popup, self.gnome_overlay, toast, controls, window, cx)
            })
            .children(menu)
            .when(!self.embedded, |root| root.child(crate::profile::painted()))
    }
}

/// The facets `show-in-window` shows of a result, in the order the footer lists them,
/// with their labels.
const RELATED: [(Facet, &str); 4] = [
    (Facet::Album, "app-album"),
    (Facet::Artist, "app-artist"),
    (Facet::Year, "app-year-label"),
    (Facet::Genre, "app-genre-label"),
];

fn shortcut_hint(
    keymap: &Keymap,
    context: KeyContext,
    wanted: Command,
    controller: Option<&App>,
) -> Option<SearchShortcutHint> {
    let bindings = keymap.effective_bindings(context).filter(|(_, command)| **command == wanted);
    let (keys, caps) = if let Some(cx) = controller {
        bindings
            .filter_map(|(keys, _)| Some((keys, vec![crate::controller::hint(cx, context, keys.strokes())?])))
            .min_by_key(|(keys, _)| {
                let arrows = matches!(keys.strokes(), [stroke] if matches!(stroke.key, Key::Up | Key::Down));
                (!arrows, keys.strokes().len())
            })?
    } else {
        let (keys, _) = bindings.min_by_key(|(keys, _)| keys.strokes().len())?;
        (keys, key_caps(keys.strokes()))
    };
    let held = keys.strokes().first()?.modifiers;
    let modifiers = gpui::Modifiers {
        control: held.ctrl,
        alt: held.alt,
        shift: held.shift,
        platform: held.cmd,
        ..gpui::Modifiers::default()
    };
    Some(SearchShortcutHint { keys: caps, modifiers })
}

/// Keep each direction on one key cap so a pair cannot look like one chord.
pub(crate) fn field_shortcuts(
    keymap: &Keymap,
    context: KeyContext,
    controller: Option<&App>,
) -> search_popup::FieldShortcuts {
    let shortcut = |wanted| shortcut_hint(keymap, context, wanted, controller);
    let mut hints = search_popup::FieldShortcuts {
        activate: shortcut(Command::Activate),
        close: shortcut(Command::Close),
        ..Default::default()
    };
    if controller.is_some() {
        for direction in [Direction::Up, Direction::Down] {
            if let Some(hint) = shortcut(Command::Move(direction)) {
                hints.select.extend(hint.keys);
            }
        }
        return hints;
    }
    let mut directions = [Vec::new(), Vec::new()];
    for (keys, command) in keymap.effective_bindings(context) {
        let Command::Move(direction @ (Direction::Up | Direction::Down)) = command else { continue };
        let [stroke] = keys.strokes() else { continue };
        if *stroke == KeyStroke::plain(Key::Tab) && *direction == Direction::Down && context == KeyContext::CommandLine
        {
            hints.tab = true;
            continue;
        }
        directions[usize::from(*direction == Direction::Down)].push(stroke);
    }
    for keys in &mut directions {
        keys.sort_by_key(|stroke| match stroke.key {
            Key::Up | Key::Down if stroke.modifiers == Modifiers::NONE => 0,
            Key::Char('j' | 'k') if stroke.modifiers.ctrl => 1,
            _ => 2,
        });
        if let Some(first) = keys.first() {
            hints.select.push(crate::main_window::key_sheet::chord_text(first));
        }
    }
    if directions.iter().all(|keys| keys.len() > 1) {
        for keys in directions.iter().rev() {
            hints.alternate.push(crate::main_window::key_sheet::chord_text(keys[1]));
        }
    }
    hints
}

/// The key caps of a key sequence for the popup's footer, in its style: a cap per
/// modifier (`⌘`, or `ctrl` where Command bindings are read with Control) and one
/// for the key, letters as capitals (`⌘` `1`, `⌘` `O`).
fn key_caps(strokes: &[KeyStroke]) -> Vec<gpui::SharedString> {
    let mac = cfg!(target_os = "macos");
    let mut caps = Vec::new();
    for stroke in strokes {
        let held = stroke.modifiers;
        let names = [
            (held.ctrl, if mac { "⌃" } else { "ctrl" }),
            (held.alt, if mac { "⌥" } else { "alt" }),
            (held.shift, if mac { "⇧" } else { "shift" }),
            (held.cmd, if mac { "⌘" } else { "super" }),
        ];
        caps.extend(names.into_iter().filter(|(on, _)| *on).map(|(_, name)| gpui::SharedString::from(name)));
        let key = match stroke.key {
            Key::Char(c) => c.to_uppercase().collect(),
            _ => stroke.key_name().into_owned(),
        };
        caps.push(key.into());
    }
    caps
}

/// What showing result `id` in the main window asks the dispatcher for: the result
/// itself (Command-O) or what it belongs to (Command-1 to 4) take one path.
fn show_action(id: u64, facet: Option<Facet>) -> Action {
    Action::ShowInWindow(Pick::SearchResult { id }, facet)
}

/// Reads a keystroke of the popup window with the keymap before anything else sees
/// it; keystrokes of other windows pass. Installed with
/// [`App::intercept_keystrokes`].
pub(crate) fn intercept(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let Some(Some(popup)) = window.root::<PopupWindow>() else { return };
    if keyseq::native_close_key(&event.keystroke) {
        return;
    }
    // Each window checks a physical press exactly once. Embedded search has
    // already gone through MainWindow's interceptor.
    if cx.default_global::<keyseq::ShortcutPress>().consume_repeat(&event.keystroke.key)
        || popup.update(cx, |popup, cx| popup.on_keystroke(&event.keystroke, window, cx))
    {
        cx.stop_propagation();
    }
}

/// On Wayland a newly created surface can still be waiting for its first buffer.
/// Replying "popup shown" then sends the caller's next keys to the previous app.
pub(crate) async fn wait_for_keyboard(handle: WindowHandle<PopupWindow>, cx: &mut gpui::AsyncApp) {
    if !cfg!(target_os = "linux") || !cx.update(|cx| cx.compositor_name() == "Wayland") {
        return;
    }
    let Ok(Some((ready, _subscription))) = handle.update(cx, |_, window, cx| {
        if window.is_window_active() {
            return None;
        }
        let (send, ready) = async_channel::bounded(1);
        let subscription = cx.observe_window_activation(window, move |_, window, _| {
            if window.is_window_active() {
                let _ = send.try_send(());
            }
        });
        Some((ready, subscription))
    }) else {
        return;
    };
    // A compositor can decline activation. Keep the command socket available.
    let limit = cx.background_executor().timer(std::time::Duration::from_millis(500));
    let _ = futures_util::future::select(std::pin::pin!(ready.recv()), limit).await;
}

/// Opens the popup window with `query` typed in it and gives it the keyboard.
pub(crate) async fn open(
    query: Option<String>,
    scope: SearchScope,
    autohide: bool,
    activation_token: Option<&str>,
    cx: &mut gpui::AsyncApp,
) -> Result<WindowHandle<PopupWindow>, DispatchError> {
    cx.update(|cx| scope.check(cx))?;
    let mut failures = Vec::new();
    for (kind, mut options) in cx.update(|cx| search_popup::window_candidates(APP_ID, app::state(cx).gnome_overlay, cx))
    {
        let gnome_overlay = matches!(options.window_bounds, Some(gpui::WindowBounds::Maximized(_)));
        cx.update(|cx| crate::platform::power::limit_frames(&mut options, cx));
        match cx
            .open_window(options, move |window, cx| {
                honeyamp_ui::shell::enable_auxiliary_paint(window);
                cx.new(|cx| PopupWindow::new(autohide, gnome_overlay, false, window, cx))
            })
            .await
        {
            Ok(handle) => {
                if !failures.is_empty() {
                    log::info(format_args!("search popup opened as {kind}; {}", failures.join("; ")));
                }
                handle
                    .update(cx, |popup, window, cx| {
                        if let Err(error) = scope.check(cx) {
                            window.remove_window();
                            return Err(error);
                        }
                        popup.show_search(Some(query.as_deref().unwrap_or_default()), window, cx);
                        popup.take_focus(window, activation_token, cx);
                        Ok(())
                    })
                    .map_err(|_| DispatchError::NoWindow)??;
                return Ok(handle);
            }
            Err(error) => failures.push(format!("{kind}: {error:#}")),
        }
    }
    Err(DispatchError::Popup(failures.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::keymap::{KeyMatch, Keymap};

    fn keystroke(key: &str, alt: bool, shift: bool, platform: bool) -> Keystroke {
        Keystroke {
            modifiers: gpui::Modifiers { alt, shift, platform, ..gpui::Modifiers::default() },
            key: key.to_string(),
            key_char: None,
        }
    }

    #[test]
    fn field_hints_follow_changes_and_removals() {
        let config = honeyamp_core::config::Config::from_toml(
            r#"
[keymap.command-line]
"<Enter>" = ""
"<C-y>" = "activate"
"<Tab>" = ""
"<Esc>" = ""
[keymap.search]
"<Up>" = ""
"<Down>" = ""
"<C-j>" = ""
"<C-k>" = ""
"#,
        )
        .expect("custom keymap")
        .config;
        let command = field_shortcuts(&config.keymap, KeyContext::CommandLine, None);
        assert!(!command.tab);
        // macOS keeps Control-C as a second way out after unbinding Escape.
        if cfg!(target_os = "macos") {
            let close = command.close.expect("Control-C");
            assert!(close.modifiers.control);
            assert_eq!(close.keys.last().expect("key").as_ref(), "C");
        } else {
            assert!(command.close.is_none());
        }
        assert_eq!(command.activate.expect("run").keys.last().expect("key").as_ref(), "Y");
        let search = field_shortcuts(&config.keymap, KeyContext::Search, None);
        assert!(search.alternate.is_empty());
        assert_eq!(search.select.len(), 2);
        assert!(search.select[0].ends_with('P') && search.select[1].ends_with('N'));
    }

    #[test]
    fn an_alternate_close_binding_only_appears_when_escape_is_removed() {
        let config = honeyamp_core::config::Config::from_toml(
            r#"
[keymap.command-line]
"<C-c>" = "close"
[keymap.search]
"<C-c>" = "close"
"<Esc>" = ""
"#,
        )
        .expect("custom keymap")
        .config;
        let close = |context| field_shortcuts(&config.keymap, context, None).close.expect("close");
        assert_eq!(close(KeyContext::CommandLine).keys, ["escape"]);
        assert!(close(KeyContext::Search).modifiers.control);
    }

    #[test]
    fn comma_f_types_in_the_search_field() {
        let keymap = Keymap::default();
        let mut keys = KeySequencer::new();
        for key in [',', 'f'] {
            let stroke = KeyStroke::plain(Key::Char(key));
            assert_eq!(keys.feed(&keymap, KeyContext::Search, stroke, None), Step::Unhandled);
        }
    }

    #[test]
    fn search_menu_uses_shift_f10_and_leaves_letters_to_the_query() {
        let keymap = Keymap::default();
        let lookup = |key| {
            let stroke = keyseq::key_stroke(&keystroke(key, false, true, false)).expect("a key");
            keymap.lookup(KeyContext::Search, &[stroke])
        };
        assert_eq!(lookup("f10"), KeyMatch::Command(&Command::ContextMenu));
        assert_eq!(lookup("m"), KeyMatch::None);
    }

    #[test]
    fn command_digits_take_the_way_of_command_o() {
        // Every key that shows a result in the window asks for the same action, the
        // facet aside: the popup goes, the window comes forward and reveals it.
        assert_eq!(show_action(7, None), Action::ShowInWindow(Pick::SearchResult { id: 7 }, None));
        assert_eq!(
            show_action(7, Some(Facet::Artist)),
            Action::ShowInWindow(Pick::SearchResult { id: 7 }, Some(Facet::Artist))
        );
        // The app modifier with 2 opens the artist of the popup result.
        let keymap = Keymap::default();
        let mac = cfg!(target_os = "macos");
        let stroke = keyseq::key_stroke(&keystroke("2", !mac, false, mac)).expect("a key");
        assert_eq!(
            keymap.lookup(KeyContext::Search, &[stroke]),
            KeyMatch::Command(&Command::ShowInWindow(Some(Facet::Artist)))
        );
    }

    #[test]
    fn key_caps_follow_the_footer() {
        let stroke = KeyStroke::new(honeyamp_core::keys::Modifiers { cmd: true, ..Default::default() }, Key::Char('o'));
        let command = if cfg!(target_os = "macos") { "⌘" } else { "super" };
        assert_eq!(key_caps(&[stroke]), [command, "O"]);
    }
}
