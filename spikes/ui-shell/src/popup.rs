//! The Spotlight-style search popup: a small borderless window with a text
//! field and a filtered list under it.
//!
//! The window is created when the popup is shown and removed when it is
//! hidden; GPUI has no per-window "hide", only an application-wide one.

use std::io::Write as _;
use std::sync::Arc;

use gpui::{
    App, Bounds, Context, Entity, Focusable, KeyBinding, ScrollStrategy, Subscription, UniformListScrollHandle, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions, actions, div,
    prelude::*, px, rgb, size, uniform_list,
};

use crate::albums::Catalogue;
use crate::shell::{self, APP_ID};
use crate::text_input::TextInput;

const KEY_CONTEXT: &str = "SearchPopup";
const POPUP_WIDTH: f32 = 640.;
const POPUP_HEIGHT: f32 = 432.;
const ROW_HEIGHT: f32 = 32.;

actions!(search_popup, [SelectNext, SelectPrevious, Confirm, Dismiss]);

/// Registers the popup keys. Call once at startup.
pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("ctrl-n", SelectNext, context),
        KeyBinding::new("ctrl-p", SelectPrevious, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("escape", Dismiss, context),
    ]);
}

/// Which window kind to use for the popup (`--popup-kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKind {
    /// The best kind for the platform, with a fallback.
    Auto,
    /// Wayland layer-shell only, no fallback.
    LayerShell,
    /// A normal undecorated window.
    Plain,
    /// `WindowKind::PopUp` (macOS panel; override-redirect on X11).
    PopUp,
}

impl PopupKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "layer-shell" => Some(Self::LayerShell),
            "plain" => Some(Self::Plain),
            "popup" => Some(Self::PopUp),
            _ => None,
        }
    }
}

pub struct PopupView {
    input: Entity<TextInput>,
    catalogue: Arc<Catalogue>,
    /// Indices into the catalogue that match `query`.
    matches: Vec<usize>,
    query: String,
    selected: usize,
    scroll_handle: UniformListScrollHandle,
    /// The window has had keyboard focus at least once.
    was_active: bool,
    hide_on_focus_loss: bool,
    _subscriptions: Vec<Subscription>,
}

impl PopupView {
    fn new(
        catalogue: Arc<Catalogue>,
        initial_query: Option<String>,
        hide_on_focus_loss: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Never drawn by the popup itself; window lists and task switchers
        // show it when the popup is a normal window.
        window.set_window_title("honeyamp search");

        let input = cx.new(|cx| TextInput::new("Search albums…", cx));
        if let Some(query) = initial_query.as_deref() {
            input.update(cx, |input, cx| input.set_text(query, window, cx));
        }

        let subscriptions = vec![
            cx.observe(&input, |this: &mut Self, input, cx| {
                let query = input.read(cx).text().to_string();
                if query != this.query {
                    this.set_query(query);
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                if window.is_window_active() {
                    this.was_active = true;
                } else if this.was_active && this.hide_on_focus_loss {
                    this.close("focus lost", window, cx);
                }
            }),
        ];

        let query = initial_query.unwrap_or_default();
        let matches = catalogue.filter(&query);
        Self {
            input,
            catalogue,
            matches,
            query,
            selected: 0,
            scroll_handle: UniformListScrollHandle::new(),
            was_active: window.is_window_active(),
            hide_on_focus_loss,
            _subscriptions: subscriptions,
        }
    }

    fn set_query(&mut self, query: String) {
        self.matches = self.catalogue.filter(&query);
        self.query = query;
        self.selected = 0;
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index;
        self.scroll_handle.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            self.select((self.selected + 1) % self.matches.len(), cx);
        }
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        if !self.matches.is_empty() {
            let count = self.matches.len();
            self.select((self.selected + count - 1) % count, cx);
        }
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&index) = self.matches.get(self.selected) else {
            return;
        };
        let album = self.catalogue.album(index).to_string();
        // The chosen item is the popup's "result": it goes to stdout, while
        // all diagnostics go to stderr.
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{album}");
        let _ = stdout.flush();
        drop(stdout);
        self.close(&format!("chosen: {album}"), window, cx);
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        self.close("dismissed", window, cx);
    }

    fn close(&mut self, reason: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        shell::popup_closed(reason, cx);
    }

    /// Inserts text as if it was typed (the `type` debug command).
    pub fn type_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.insert(text, window, cx));
    }

    /// One line for the `status` command.
    pub fn describe(&self, window: &Window) -> String {
        let selected = self.matches.get(self.selected).map(|&index| self.catalogue.album(index)).unwrap_or("-");
        format!(
            "open, keyboard focus: {}, query: {:?}, matches: {} of {}, selected: {}",
            if window.is_window_active() { "yes" } else { "no" },
            self.query,
            self.matches.len(),
            self.catalogue.len(),
            selected,
        )
    }
}

impl Render for PopupView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let match_count = self.matches.len();
        let total = self.catalogue.len();

        div()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::dismiss))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(0x1e2030))
            .border_1()
            .border_color(rgb(0x3b4261))
            .rounded(px(12.))
            .text_color(rgb(0xc8d3f5))
            .text_size(px(15.))
            .child(div().flex_none().px_4().py_3().text_size(px(20.)).line_height(px(28.)).child(self.input.clone()))
            .child(div().flex_none().h(px(1.)).bg(rgb(0x3b4261)))
            .child(
                uniform_list(
                    "results",
                    match_count,
                    cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                        range
                            .map(|row| {
                                let album = this.catalogue.album(this.matches[row]).to_string();
                                div()
                                    .id(row)
                                    .w_full()
                                    .h(px(ROW_HEIGHT))
                                    .px_4()
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .when(row == this.selected, |row| row.bg(rgb(0x2f334d)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.selected = row;
                                        this.confirm(&Confirm, window, cx);
                                    }))
                                    .child(album)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll_handle)
                .flex_1(),
            )
            .child(div().flex_none().h(px(1.)).bg(rgb(0x3b4261)))
            .child(
                div().flex_none().px_4().py_1().text_size(px(12.)).text_color(rgb(0x828bb8)).child(format!(
                    "{match_count} of {total}   ↑↓ or Ctrl-n/Ctrl-p: move   Enter: choose   Esc: close"
                )),
            )
    }
}

/// Opens the popup, trying the window kinds allowed by `preference` in order.
/// Returns the handle and a description of the kind that worked; every
/// attempt is pushed to `attempts`.
pub fn open(
    preference: PopupKind,
    catalogue: Arc<Catalogue>,
    initial_query: Option<String>,
    hide_on_focus_loss: bool,
    attempts: &mut Vec<String>,
    cx: &mut App,
) -> Result<(WindowHandle<PopupView>, &'static str), String> {
    let mut last_error = "no window kind is available for this preference".to_string();

    for (description, options) in window_candidates(preference, cx) {
        let catalogue = catalogue.clone();
        let initial_query = initial_query.clone();
        let result = cx.open_window(options, move |window, cx| {
            cx.new(|cx| PopupView::new(catalogue, initial_query, hide_on_focus_loss, window, cx))
        });
        match result {
            Ok(handle) => {
                attempts.push(format!("{description}: ok"));
                // Keyboard focus goes straight to the text field. Only the
                // popup window is activated: activating the application would
                // bring the main window forward as well.
                let _ = handle.update(cx, |view, window, cx| {
                    let focus_handle = view.input.focus_handle(cx);
                    window.focus(&focus_handle, cx);
                    window.activate_window();
                });
                return Ok((handle, description));
            }
            Err(error) => {
                attempts.push(format!("{description}: failed: {error:#}"));
                last_error = format!("{description}: {error:#}");
            }
        }
    }

    Err(last_error)
}

fn base_options(kind: WindowKind, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(POPUP_WIDTH), px(POPUP_HEIGHT)),
            cx,
        ))),
        titlebar: None,
        focus: true,
        show: true,
        kind,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(APP_ID.to_string()),
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

/// The window kinds to try, best first.
fn window_candidates(preference: PopupKind, cx: &App) -> Vec<(&'static str, WindowOptions)> {
    let mut candidates = Vec::new();

    #[cfg(target_os = "linux")]
    {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};

        let wayland = cx.compositor_name() == "Wayland";
        if wayland && matches!(preference, PopupKind::Auto | PopupKind::LayerShell) {
            // No anchor centers the surface on the output. Exclusive keyboard
            // interactivity is what launchers use: the surface gets the
            // keyboard as soon as it is mapped, without a pointer click.
            let kind = WindowKind::LayerShell(LayerShellOptions {
                namespace: "honeyamp-search".to_string(),
                layer: Layer::Overlay,
                anchor: Anchor::empty(),
                keyboard_interactivity: KeyboardInteractivity::Exclusive,
                ..Default::default()
            });
            candidates.push(("Wayland layer-shell overlay (WindowKind::LayerShell)", base_options(kind, cx)));
        }
    }

    #[cfg(not(target_os = "linux"))]
    if preference == PopupKind::Auto {
        candidates.push(("pop-up panel (WindowKind::PopUp)", base_options(WindowKind::PopUp, cx)));
    }

    if preference == PopupKind::PopUp {
        candidates.push(("pop-up (WindowKind::PopUp, forced)", base_options(WindowKind::PopUp, cx)));
    }

    // On Linux this is the fallback for compositors without layer-shell
    // (GNOME) and the only focusable choice on X11, where `PopUp` is an
    // override-redirect window that the window manager never focuses.
    let plain_allowed = match preference {
        PopupKind::Plain => true,
        PopupKind::Auto => cfg!(target_os = "linux"),
        PopupKind::LayerShell | PopupKind::PopUp => false,
    };
    if plain_allowed {
        candidates.push(("plain undecorated window (WindowKind::Normal)", base_options(WindowKind::Normal, cx)));
    }

    candidates
}
