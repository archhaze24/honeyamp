//! The search popup: a borderless window of its own that appears over other
//! applications, shows the search popup of the UI crate, and goes away on Escape, on
//! a choice, or when it loses the keyboard focus.
//!
//! Its keys come from the `search` context of the core keymap: every keystroke in the
//! popup window is read with a [`KeySequencer`] before the text field sees it
//! ([`intercept`]), and what is not bound there is typed.
//!
//! GPUI cannot hide a single window, so the popup window is created each time it is
//! shown and removed each time it is hidden. It is a borderless overlay in the upper
//! part of the screen, of the kind [`search_popup::window_candidates`] picks for the
//! platform: a frameless non-activating panel without the system's shadow on macOS,
//! a layer-shell overlay on Wayland, an undecorated window on X11. A click on the
//! transparent room around the popup closes it.

use gpui::{
    App, AppContext, Context, Entity, Focusable, Keystroke, KeystrokeEvent, Subscription, Task, Window, WindowHandle,
    prelude::*,
};
use honeyamp_core::command::{Command, Direction};
use honeyamp_core::keymap::Context as KeyContext;
use honeyamp_core::queue::Placement;
use honeyamp_ui::search_popup::{self, SearchChoice, SearchPopup, SearchPopupEvent};

use crate::app::{self, APP_ID};
use crate::dispatch::{self, Action, Origin};
use crate::keyseq::{self, KeySequencer, SEQUENCE_TIMEOUT, Step};
use crate::player::{self, Pick, SearchResults};
use crate::{log, platform};

/// The root view of the popup window.
pub struct PopupWindow {
    popup: Entity<SearchPopup>,
    /// What the results shown are for.
    query: String,
    /// Whether the window goes away when it loses the keyboard focus.
    autohide: bool,
    /// Whether the window has had the keyboard focus yet: it only hides on losing it
    /// once it has had it.
    was_active: bool,
    keys: KeySequencer,
    /// Ends a pending key sequence; replaced by every key.
    key_timer: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl PopupWindow {
    fn new(query: Option<String>, autohide: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        search_popup::prepare_window(window);
        // Only the rounded popup and its own shadow show, not the window around them.
        platform::make_frameless(window);
        let popup = cx.new(|cx| SearchPopup::new(window, cx));
        let subscriptions = [
            cx.subscribe_in(&popup, window, Self::on_popup_event),
            cx.observe_window_activation(window, |this, window, _| {
                if window.is_window_active() {
                    this.was_active = true;
                } else if this.was_active && this.autohide {
                    window.remove_window();
                }
            }),
        ];
        let mut this = Self {
            popup,
            query: String::new(),
            autohide,
            was_active: window.is_window_active(),
            keys: KeySequencer::new(),
            key_timer: None,
            _subscriptions: subscriptions,
        };
        this.set_query(query.as_deref().unwrap_or_default(), window, cx);
        this
    }

    /// Replaces the query and shows its results.
    pub(crate) fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.popup.update(cx, |popup, cx| popup.input().update(cx, |input, cx| input.set_text(query, window, cx)));
        self.search(query, cx);
    }

    /// Shows results that arrived later for `query`, if it is still what is typed.
    pub(crate) fn update_results(&mut self, query: &str, results: SearchResults, cx: &mut Context<Self>) {
        if self.query == query {
            self.popup.update(cx, |popup, cx| popup.update_results(results.sections, results.summary, cx));
        }
    }

    fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_string();
        let results = player::with(cx, |player, cx| player.search(query, cx));
        self.popup.update(cx, |popup, cx| popup.set_results(results.sections, results.summary, cx));
    }

    fn on_popup_event(
        &mut self,
        _: &Entity<SearchPopup>,
        event: &SearchPopupEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SearchPopupEvent::QueryChanged(query) => self.search(query, cx),
            SearchPopupEvent::Activated { id, choice } => {
                let pick = Pick::SearchResult { id: *id };
                let action = match choice {
                    SearchChoice::Play => Action::Play(pick),
                    SearchChoice::PlayNext => Action::Enqueue(pick, Placement::Next),
                    SearchChoice::Enqueue => Action::Enqueue(pick, Placement::End),
                    SearchChoice::PlayFromLine => Action::PlayFromLine(pick),
                    SearchChoice::ShowInWindow => Action::ShowInWindow(pick),
                };
                dispatch::post(action, Origin::Window, cx);
                window.remove_window();
            }
            SearchPopupEvent::Dismissed => window.remove_window(),
            SearchPopupEvent::SelectionChanged(_) => {}
        }
    }

    /// Reads a keystroke with the `search` context of the keymap. Returns whether it
    /// was taken; one that was not is typed into the field.
    fn on_keystroke(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(stroke) = keyseq::key_stroke(keystroke) else { return false };
        let alternate = keyseq::alternate_stroke(keystroke);
        let step = self.keys.feed(&app::state(cx).config.keymap, KeyContext::Search, stroke, alternate);
        let taken = match step {
            Step::Unhandled => false,
            Step::Pending => true,
            Step::Run(resolved) => {
                for resolved in resolved {
                    self.run(resolved.command, window, cx);
                }
                true
            }
        };
        self.key_timer = self.keys.wants_timeout().then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(SEQUENCE_TIMEOUT).await;
                this.update_in(cx, |this, window, cx| {
                    for resolved in this.keys.timeout() {
                        this.run(resolved.command, window, cx);
                    }
                })
                .ok();
            })
        });
        taken
    }

    /// Carries out a command bound in the `search` context. What the popup has no
    /// use for goes to the dispatcher.
    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let popup = self.popup.clone();
        match command {
            Command::Move(Direction::Down) => popup.update(cx, |popup, cx| popup.select_next(cx)),
            Command::Move(Direction::Up) => popup.update(cx, |popup, cx| popup.select_previous(cx)),
            Command::Activate => popup.update(cx, |popup, cx| popup.choose(SearchChoice::Play, cx)),
            Command::PlayNext => popup.update(cx, |popup, cx| popup.choose(SearchChoice::PlayNext, cx)),
            Command::QueueAdd => popup.update(cx, |popup, cx| popup.choose(SearchChoice::Enqueue, cx)),
            Command::PlayFromLine => popup.update(cx, |popup, cx| popup.choose(SearchChoice::PlayFromLine, cx)),
            // Without a result, the window simply comes forward.
            Command::ShowInWindow if popup.read(cx).selected_id().is_none() => {
                dispatch::post(Action::Command(Command::ShowWindow), Origin::Keymap, cx);
                window.remove_window();
            }
            Command::ShowInWindow => popup.update(cx, |popup, cx| popup.choose(SearchChoice::ShowInWindow, cx)),
            Command::Close => window.remove_window(),
            other => dispatch::post(Action::Command(other), Origin::Keymap, cx),
        }
    }

    /// Gives the keyboard to the search field.
    fn take_focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.popup.read(cx).focus_handle(cx), cx);
        // Only this window: activating the app would bring the main window up too.
        window.activate_window();
    }
}

impl Render for PopupWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        search_popup::window_content(&self.popup, window, cx)
    }
}

/// Reads a keystroke of the popup window with the keymap before anything else sees
/// it; keystrokes of other windows pass. Installed with
/// [`App::intercept_keystrokes`].
pub(crate) fn intercept(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let Some(Some(popup)) = window.root::<PopupWindow>() else { return };
    if popup.update(cx, |popup, cx| popup.on_keystroke(&event.keystroke, window, cx)) {
        cx.stop_propagation();
    }
}

/// Opens the popup window with `query` typed in it and gives it the keyboard.
pub(crate) fn open(query: Option<String>, autohide: bool, cx: &mut App) -> Result<WindowHandle<PopupWindow>, String> {
    let mut failures = Vec::new();
    for (kind, options) in search_popup::window_candidates(APP_ID, cx) {
        let query = query.clone();
        match cx.open_window(options, move |window, cx| cx.new(|cx| PopupWindow::new(query, autohide, window, cx))) {
            Ok(handle) => {
                if !failures.is_empty() {
                    log::info(format_args!("search popup opened as {kind}; {}", failures.join("; ")));
                }
                handle.update(cx, |popup, window, cx| popup.take_focus(window, cx)).ok();
                return Ok(handle);
            }
            Err(error) => failures.push(format!("{kind}: {error:#}")),
        }
    }
    Err(failures.join("; "))
}
