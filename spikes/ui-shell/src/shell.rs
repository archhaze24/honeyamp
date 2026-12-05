//! Application state shared by the windows, and the handling of everything
//! that arrives from outside GPUI: hotkey, tray menu, socket commands.

use std::sync::Arc;

use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, Global, KeyBinding, Keystroke, Menu, MenuItem, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowOptions, actions, div, prelude::*, px, rgb, size,
};

use crate::albums::Catalogue;
use crate::hotkey::HotkeyHandle;
use crate::popup::{self, PopupView};
use crate::report::{Report, Status};
use crate::tray::TrayHandle;
use crate::{Options, ShellEvent, Source, ipc};

/// Application identifier: Wayland `app_id`, X11 `WM_CLASS`, portal host app id.
pub const APP_ID: &str = "io.github.archhaze24.honeyamp.UiShellSpike";

actions!(shell, [Quit, CloseWindow, ToggleSearch]);

/// Registers application-level keys and the macOS application menu.
pub fn bind_keys(cx: &mut App) {
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseWindow, Some(MAIN_KEY_CONTEXT)),
            KeyBinding::new("cmd-k", ToggleSearch, Some(MAIN_KEY_CONTEXT)),
        ]);
    } else {
        cx.bind_keys([
            KeyBinding::new("ctrl-q", Quit, None),
            KeyBinding::new("ctrl-w", CloseWindow, Some(MAIN_KEY_CONTEXT)),
            KeyBinding::new("ctrl-k", ToggleSearch, Some(MAIN_KEY_CONTEXT)),
        ]);
    }
    cx.on_action(|_: &Quit, cx| quit(cx));
    cx.on_action(|_: &ToggleSearch, cx| {
        let _ = toggle_popup(Source::MainWindow, cx);
    });
    cx.set_menus([Menu::new("ui-shell-spike").items([
        MenuItem::action("Toggle Search", ToggleSearch),
        MenuItem::separator(),
        MenuItem::action("Quit", Quit),
    ])]);
}

/// Global state. It lives on the UI thread, which also makes it the right
/// owner for the tray icon and the hotkey registration.
pub struct Shell {
    pub options: Options,
    pub report: Report,
    /// Human-readable description of the latest thing that happened.
    pub last_event: String,
    catalogue: Arc<Catalogue>,
    main_window: Option<WindowHandle<MainView>>,
    popup: Option<WindowHandle<PopupView>>,
    /// Text of `--query`, consumed by the first popup.
    pending_query: Option<String>,
    _hotkey: Option<HotkeyHandle>,
    _tray: Option<TrayHandle>,
}

impl Global for Shell {}

impl Shell {
    pub fn new(options: Options) -> Self {
        Self {
            pending_query: options.query.clone(),
            options,
            report: Report::new(),
            last_event: "started".to_string(),
            catalogue: Arc::new(Catalogue::new()),
            main_window: None,
            popup: None,
            _hotkey: None,
            _tray: None,
        }
    }

    pub fn keep_alive(&mut self, hotkey: Option<HotkeyHandle>, tray: Option<TrayHandle>) {
        self._hotkey = hotkey;
        self._tray = tray;
    }
}

/// Records the latest event for the main window and the log (stderr).
pub fn note(text: impl Into<String>, cx: &mut App) {
    let text = text.into();
    eprintln!("[ui-shell-spike] {text}");
    cx.global_mut::<Shell>().last_event = text;
}

pub fn open_main_window(cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(720.), px(420.)), cx))),
        titlebar: Some(TitlebarOptions { title: Some("honeyamp ui-shell spike".into()), ..Default::default() }),
        app_id: Some(APP_ID.to_string()),
        ..Default::default()
    };
    let result = cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            let view = MainView::new(cx);
            window.focus(&view.focus_handle, cx);
            view
        })
    });
    let shell = cx.global_mut::<Shell>();
    match result {
        Ok(handle) => {
            shell.main_window = Some(handle);
            shell.report.main_window = Status::Ok("WindowKind::Normal".to_string());
        }
        Err(error) => {
            shell.main_window = None;
            shell.report.main_window = Status::Failed(format!("{error:#}"));
        }
    }
}

/// Brings the main window forward, reopening it if it was closed.
pub fn show_main_window(source: Source, cx: &mut App) {
    let existing = cx.global::<Shell>().main_window;
    let reused = existing.is_some_and(|handle| handle.update(cx, |_, window, _| window.activate_window()).is_ok());
    if !reused {
        open_main_window(cx);
    }
    cx.activate(true);
    note(format!("main window {} ({source})", if reused { "activated" } else { "reopened" }), cx);
}

/// Closes the main window; the application keeps running.
pub fn close_main_window(cx: &mut App) -> bool {
    let existing = cx.global_mut::<Shell>().main_window.take();
    existing.is_some_and(|handle| handle.update(cx, |_, window, _| window.remove_window()).is_ok())
}

pub fn popup_is_open(cx: &mut App) -> bool {
    let existing = cx.global::<Shell>().popup;
    existing.is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok())
}

/// Shows the popup if it is hidden and hides it otherwise. Returns whether it
/// is open afterwards, or why it could not be opened.
pub fn toggle_popup(source: Source, cx: &mut App) -> Result<bool, String> {
    let existing = cx.global_mut::<Shell>().popup.take();
    let closed = existing.is_some_and(|handle| handle.update(cx, |_, window, _| window.remove_window()).is_ok());
    if closed {
        note(format!("popup hidden ({source})"), cx);
        return Ok(false);
    }

    let shell = cx.global_mut::<Shell>();
    let preference = shell.options.popup_kind;
    let hide_on_focus_loss = !shell.options.no_autohide;
    let catalogue = shell.catalogue.clone();
    let query = shell.pending_query.take();

    let mut attempts = Vec::new();
    let result = popup::open(preference, catalogue, query, hide_on_focus_loss, &mut attempts, cx);

    let shell = cx.global_mut::<Shell>();
    shell.report.popup_attempts = attempts;
    match result {
        Ok((handle, kind)) => {
            shell.popup = Some(handle);
            shell.report.popup = Status::Ok(kind.to_string());
            shell.report.popup_opens += 1;
            note(format!("popup shown ({source}): {kind}"), cx);
            Ok(true)
        }
        Err(error) => {
            shell.report.popup = Status::Failed(error.clone());
            note(format!("popup failed to open ({source}): {error}"), cx);
            Err(error)
        }
    }
}

/// Tracks the main window being closed by its close button.
pub fn window_closed(window_id: gpui::WindowId, cx: &mut App) {
    let main_window = cx.global::<Shell>().main_window;
    if main_window.is_some_and(|handle| handle.window_id() == window_id) {
        cx.global_mut::<Shell>().main_window = None;
        note("main window closed; the application keeps running", cx);
    }
}

/// One line about the popup for `status` and `--selftest`.
pub fn popup_state(cx: &mut App) -> String {
    let popup = cx.global::<Shell>().popup;
    popup
        .and_then(|handle| handle.update(cx, |view, window, _| view.describe(window)).ok())
        .unwrap_or_else(|| "hidden".to_string())
}

/// Called by the popup when it closes itself (Enter, Esc, focus loss).
pub fn popup_closed(reason: &str, cx: &mut App) {
    cx.global_mut::<Shell>().popup = None;
    note(format!("popup hidden ({reason})"), cx);
}

pub fn quit(cx: &mut App) {
    ipc::cleanup();
    cx.quit();
}

/// The full report plus the live state of the popup.
pub fn status_text(cx: &mut App) -> String {
    let popup_state = popup_state(cx);
    let main_window = cx.global::<Shell>().main_window;
    let main_open = main_window.is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok());

    let shell = cx.global::<Shell>();
    let mut text = shell.report.render(cx);
    text.push_str(&format!("main window now: {}\n", if main_open { "open" } else { "closed" }));
    text.push_str(&format!("popup now: {popup_state}\n"));
    text.push_str(&format!("last event: {}\n", shell.last_event));
    text
}

/// Handles one event from the hotkey, the tray or the socket.
pub fn handle_event(event: ShellEvent, cx: &mut App) {
    match event {
        ShellEvent::TogglePopup(source) => {
            count(source, cx);
            // A failure is already recorded in the report and the log.
            let _ = toggle_popup(source, cx);
        }
        ShellEvent::ShowWindow(source) => {
            count(source, cx);
            show_main_window(source, cx);
        }
        ShellEvent::Quit(source) => {
            count(source, cx);
            note(format!("quit ({source})"), cx);
            quit(cx);
        }
        ShellEvent::HotkeyStatus(status) => {
            note(format!("global hotkey: {status}"), cx);
            cx.global_mut::<Shell>().report.hotkey = status;
        }
        ShellEvent::Ipc { command, reply } => {
            cx.global_mut::<Shell>().report.ipc_commands += 1;
            let answer = handle_command(&command, cx);
            let _ = reply.send(answer);
        }
    }
}

fn count(source: Source, cx: &mut App) {
    let report = &mut cx.global_mut::<Shell>().report;
    match source {
        Source::Hotkey => report.hotkey_events += 1,
        Source::Tray => report.tray_events += 1,
        _ => {}
    }
}

/// Executes one line received on the socket and returns the reply.
pub fn handle_command(command: &str, cx: &mut App) -> String {
    let (name, argument) = match command.split_once(' ') {
        Some((name, argument)) => (name, argument),
        None => (command, ""),
    };
    match name {
        "ping" => "pong".to_string(),
        "toggle-popup" => match toggle_popup(Source::Socket, cx) {
            Ok(true) => "ok: popup shown".to_string(),
            Ok(false) => "ok: popup hidden".to_string(),
            Err(error) => format!("error: {error}"),
        },
        "show" => {
            show_main_window(Source::Socket, cx);
            "ok: main window shown".to_string()
        }
        "close-window" => {
            if close_main_window(cx) {
                note("main window closed (socket)", cx);
                "ok: main window closed".to_string()
            } else {
                "ok: main window was not open".to_string()
            }
        }
        "quit" => {
            note("quit (socket)", cx);
            // Quit after this reply has been handed to the socket thread.
            cx.defer(quit);
            "ok: quitting".to_string()
        }
        "status" => status_text(cx),
        // Debug commands for machines without a keyboard: they drive the
        // popup through the same code paths as real input.
        "type" => {
            let popup = cx.global::<Shell>().popup;
            let typed = popup.is_some_and(|handle| {
                handle.update(cx, |view, window, cx| view.type_text(argument, window, cx)).is_ok()
            });
            if typed { "ok: text inserted".to_string() } else { "error: the popup is not open".to_string() }
        }
        "key" => {
            let os = cx.platform_info().os;
            let Ok(keystroke) = Keystroke::parse_with_os(argument, os) else {
                return format!("error: cannot parse keystroke {argument:?}");
            };
            let popup = cx.global::<Shell>().popup.map(|handle| handle.into());
            let main_window = cx.global::<Shell>().main_window.map(|handle| handle.into());
            for window in [popup, main_window].into_iter().flatten() {
                let window: gpui::AnyWindowHandle = window;
                if let Ok(handled) = window.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke.clone(), cx))
                {
                    return format!("ok: keystroke dispatched, handled: {handled}");
                }
            }
            "error: no window is open".to_string()
        }
        _ => format!("error: unknown command {name:?}"),
    }
}

const MAIN_KEY_CONTEXT: &str = "MainWindow";

/// The plain main window: a title and the status of every piece.
pub struct MainView {
    focus_handle: FocusHandle,
}

impl MainView {
    fn new(cx: &mut Context<Self>) -> Self {
        // Redraw whenever the shared state changes.
        cx.observe_global::<Shell>(|_, cx| cx.notify()).detach();
        Self { focus_handle: cx.focus_handle() }
    }
}

impl Focusable for MainView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MainView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.global::<Shell>();
        let hotkey = shell.options.hotkey.clone();
        let lines = shell.report.summary_lines();
        let last_event = shell.last_event.clone();
        let search_key = if cfg!(target_os = "macos") { "Cmd-K" } else { "Ctrl-K" };

        div()
            .key_context(MAIN_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(|_: &CloseWindow, window, cx| {
                window.remove_window();
                note("main window closed (key)", cx);
            })
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_6()
            .bg(rgb(0x1e2030))
            .text_color(rgb(0xc8d3f5))
            .text_size(px(14.))
            .child(div().text_size(px(24.)).child("honeyamp ui-shell spike / проверка оболочки"))
            .child(format!(
                "Global hotkey {hotkey} or {search_key} here toggles the search popup. \
                 Closing this window leaves the app running."
            ))
            .child(div().h(px(8.)))
            .children(lines)
            .child(div().h(px(8.)))
            .child(div().text_color(rgb(0xffc777)).child(format!("last event: {last_event}")))
    }
}
