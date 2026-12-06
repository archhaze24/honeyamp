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
use honeyamp_core::command::{Command, Direction, Facet};
use honeyamp_core::keymap::Context as KeyContext;
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_core::queue::Placement;
use honeyamp_ui::search_popup::{self, RelatedHint, SearchChoice, SearchPopup, SearchPopupEvent};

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
            self.refresh_related(cx);
        }
    }

    fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_string();
        let results = player::with(cx, |player, cx| player.search(query, cx));
        self.popup.update(cx, |popup, cx| popup.set_results(results.sections, results.summary, cx));
        self.refresh_related(cx);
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
                    SearchChoice::ShowInWindow => show_action(*id, None),
                };
                dispatch::post(action, Origin::Window, cx);
                window.remove_window();
            }
            SearchPopupEvent::Dismissed => window.remove_window(),
            SearchPopupEvent::SelectionChanged(_) => self.refresh_related(cx),
        }
    }

    /// Tells the popup what the keys that show the selected result's album, artist,
    /// year and genre would show, for its footer while Command is held: their keys
    /// from the keymap, and which of them the result has.
    fn refresh_related(&mut self, cx: &mut Context<Self>) {
        let selected = self.popup.read(cx).selected_id();
        let keymap = app::state(cx).config.keymap.clone();
        let related = RELATED
            .iter()
            .filter_map(|(facet, label)| {
                let wanted = Command::ShowInWindow(Some(*facet));
                let (keys, _) = keymap.bindings(KeyContext::Search).find(|(_, command)| **command == wanted)?;
                let available = selected.is_some_and(|id| {
                    player::with(cx, |player, cx| player.locate_related(Pick::SearchResult { id }, *facet, cx))
                        .is_some()
                });
                Some(RelatedHint { keys: key_caps(keys.strokes()), label: (*label).into(), available })
            })
            .collect();
        self.popup.update(cx, |popup, cx| popup.set_related(related, cx));
    }

    /// `show-in-window` with a facet: the main window shows what the selected result
    /// belongs to, and the popup goes. A result without it (an album has no other
    /// album; a result without a year) leaves the key doing nothing.
    fn show_related(&mut self, facet: Facet, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.popup.read(cx).selected_id() else { return };
        let pick = Pick::SearchResult { id };
        if player::with(cx, |player, cx| player.locate_related(pick, facet, cx)).is_none() {
            return;
        }
        // The same way as Command-O: the popup goes, the window comes forward (opened
        // if it was closed) and shows the place, scrolled to with the cursor on it.
        dispatch::post(show_action(id, Some(facet)), Origin::Window, cx);
        window.remove_window();
    }

    /// Reads a keystroke with the `search` context of the keymap. Returns whether it
    /// was taken; one that was not is typed into the field.
    fn on_keystroke(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(stroke) = option_digit(keystroke).or_else(|| keyseq::key_stroke(keystroke)) else { return false };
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
            Command::ShowInWindow(Some(facet)) => self.show_related(facet, window, cx),
            Command::PickResult { row, queue } => {
                let choice = if queue { SearchChoice::Enqueue } else { SearchChoice::Play };
                popup.update(cx, |popup, cx| popup.choose_at(usize::from(row.saturating_sub(1)), choice, cx));
            }
            // Without a result, the window simply comes forward.
            Command::ShowInWindow(None) if popup.read(cx).selected_id().is_none() => {
                dispatch::post(Action::Command(Command::ShowWindow), Origin::Keymap, cx);
                window.remove_window();
            }
            Command::ShowInWindow(None) => popup.update(cx, |popup, cx| popup.choose(SearchChoice::ShowInWindow, cx)),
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

/// The facets `show-in-window` shows of a result, in the order the footer lists them,
/// with their labels.
const RELATED: [(Facet, &str); 4] =
    [(Facet::Album, "Album"), (Facet::Artist, "Artist"), (Facet::Year, "Year"), (Facet::Genre, "Genre")];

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
            (held.cmd, if mac { "⌘" } else { "ctrl" }),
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

/// Option (Alt) with a digit, read as the digit whatever the keyboard makes of it:
/// with Shift a layout reports the symbol over the digit (`!` for 1), and on macOS
/// Option types a character of its own (`¡`). The keys that pick a result by its row
/// are bound to the digits.
fn option_digit(keystroke: &Keystroke) -> Option<KeyStroke> {
    let held = &keystroke.modifiers;
    if !held.alt || held.control || held.platform {
        return None;
    }
    let mut chars = keystroke.key.chars();
    let key = match (chars.next(), chars.next()) {
        (Some(key), None) => key,
        _ => return None,
    };
    let digit = if key.is_ascii_digit() {
        key
    } else {
        // The symbols over the digits on a US keyboard, as reported with Shift.
        let at = "!@#$%^&*(".chars().position(|symbol| symbol == key)?;
        char::from(b'1' + u8::try_from(at).ok()?)
    };
    Some(KeyStroke::new(
        honeyamp_core::keys::Modifiers { alt: true, shift: held.shift, ..honeyamp_core::keys::Modifiers::NONE },
        Key::Char(digit),
    ))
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
    fn command_digits_take_the_way_of_command_o() {
        // Every key that shows a result in the window asks for the same action, the
        // facet aside: the popup goes, the window comes forward and reveals it.
        assert_eq!(show_action(7, None), Action::ShowInWindow(Pick::SearchResult { id: 7 }, None));
        assert_eq!(
            show_action(7, Some(Facet::Artist)),
            Action::ShowInWindow(Pick::SearchResult { id: 7 }, Some(Facet::Artist))
        );
        // In the popup, Command-2 is the artist of the result, not the second view of
        // the main window: the popup's keys hide the global ones.
        let keymap = Keymap::default();
        let stroke = keyseq::key_stroke(&keystroke("2", false, false, true)).expect("a key");
        assert_eq!(
            keymap.lookup(KeyContext::Search, &[stroke]),
            KeyMatch::Command(&Command::ShowInWindow(Some(Facet::Artist)))
        );
    }

    #[test]
    fn option_digits_pick_rows_whatever_the_layout_reports() {
        let keymap = Keymap::default();
        let picked = |keystroke: Keystroke| match keymap.lookup(KeyContext::Search, &[option_digit(&keystroke)?]) {
            KeyMatch::Command(command) => Some(command.clone()),
            _ => None,
        };
        assert_eq!(picked(keystroke("3", true, false, false)), Some(Command::PickResult { row: 3, queue: false }));
        // With Shift a layout reports the symbol over the digit.
        assert_eq!(picked(keystroke("#", true, true, false)), Some(Command::PickResult { row: 3, queue: true }));
        assert_eq!(picked(keystroke("1", true, true, false)), Some(Command::PickResult { row: 1, queue: true }));
        // Not Option: left to the keymap as usual.
        assert_eq!(option_digit(&keystroke("3", false, false, false)), None);
        assert_eq!(option_digit(&keystroke("3", true, false, true)), None);
        assert_eq!(option_digit(&keystroke("a", true, false, false)), None);
    }

    #[test]
    fn key_caps_follow_the_footer() {
        let stroke = KeyStroke::new(honeyamp_core::keys::Modifiers { cmd: true, ..Default::default() }, Key::Char('o'));
        let command = if cfg!(target_os = "macos") { "⌘" } else { "ctrl" };
        assert_eq!(key_caps(&[stroke]), [command, "O"]);
    }
}
