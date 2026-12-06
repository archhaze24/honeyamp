//! The application: start-up, the state the windows share, and the events that
//! arrive from other threads.
//!
//! The app keeps running without windows ([`QuitMode::Explicit`]): closing the main
//! window leaves it in the menu bar or the tray, and it ends only on `quit`. On macOS
//! it is an ordinary app with a Dock icon while the main window is open, and an
//! accessory without one (out of the Dock and the app switcher) while it is closed;
//! the search popup and the menu bar panel work either way.
//!
//! The socket thread, the tray, the global hotkey, the media controls and the Dock
//! post [`AppEvent`]s into one channel, drained by a single task on the main thread
//! that hands them to the [dispatcher](crate::dispatch).

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::{
    ActivationPolicy, AnyWindowHandle, App, AsyncApp, BorrowAppContext, Global, QuitMode, SharedString, Subscription,
    WindowHandle, WindowId,
};
use honeyamp_core::command::{self, Command};
use honeyamp_core::config::Config;
use honeyamp_core::paths;
use honeyamp_ui::motion::Clock;
use honeyamp_ui::theme::Theme;

use crate::covers::{self, CoverProvider, NoCovers};
use crate::dispatch::{self, Action, DispatchError, Origin, Outcome};
use crate::hotkey::{self, HotkeyGuard};
use crate::instance::{Claim, Endpoint, Guard, Primary, Reply, Request, SendError};
use crate::log;
use crate::main_window::MainWindow;
use crate::platform::panel::{self, TrayPanel};
use crate::platform::{media, menu, window_state};
use crate::player::{self, Player, SearchResults, StubPlayer};
use crate::popup::{self, PopupWindow};
use crate::tray::{self, Tray};

/// The application id: the Wayland app id, the X11 window class and the id the
/// desktop portal knows the app by.
pub const APP_ID: &str = "io.github.archhaze24.honeyamp";

/// How long the control thread waits for the main thread to answer a request; less
/// than a client waits for the reply.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a quitting app waits, so that the reply to `honeyamp quit` gets out.
const QUIT_DELAY: Duration = Duration::from_millis(100);
/// How often, and how far apart, a start tries to reach an instance that holds the
/// lock but does not answer yet (it is starting or quitting).
const CLAIM_ATTEMPTS: u32 = 30;
const CLAIM_PAUSE: Duration = Duration::from_millis(100);
/// A click on the menu bar icon this soon after the panel closed is the click that
/// closed it (by taking the keyboard from it), not one to open it again.
const PANEL_REOPEN_DELAY: Duration = Duration::from_millis(300);

/// How the app starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartOptions {
    /// Whether the search popup goes away when it loses the keyboard focus.
    pub autohide: bool,
}

/// What other threads ask of the main thread.
pub(crate) enum AppEvent {
    /// A left click on the menu bar or tray icon: show the panel, or hide it.
    TogglePanel,
    /// An action from the tray, the hotkey, the media controls or the Dock.
    Dispatch {
        /// The action.
        action: Action,
        /// Where it came from.
        origin: Origin,
    },
    /// A request from a `honeyamp` command, with the way back for the reply.
    Remote {
        /// The request.
        request: Request,
        /// Takes the reply.
        reply: mpsc::SyncSender<Reply>,
    },
}

/// The state shared by the windows.
pub(crate) struct AppState {
    options: StartOptions,
    /// The config in use.
    pub(crate) config: Config,
    /// The config file, if a home folder is known.
    config_path: Option<PathBuf>,
    main: Option<WindowHandle<MainWindow>>,
    /// Notes where the main window is, while it is open.
    main_frame: Option<Subscription>,
    popup: Option<WindowHandle<PopupWindow>>,
    /// The panel of the menu bar icon, while it is shown, and when it last closed.
    panel: Option<WindowHandle<TrayPanel>>,
    panel_closed: Option<Instant>,
    instance: Guard,
    tray: Option<Tray>,
    _hotkey: Option<HotkeyGuard>,
}

impl Global for AppState {}

/// The state of the running app.
pub(crate) fn state(cx: &App) -> &AppState {
    cx.global::<AppState>()
}

/// What plays music behind the shell: the player and the provider of covers.
pub struct Backend {
    /// The player.
    pub player: Box<dyn Player>,
    /// Where the covers of the grid come from.
    pub covers: Box<dyn CoverProvider>,
}

impl Backend {
    /// A backend without a library: plays nothing, shows no albums.
    pub fn none() -> Self {
        Self { player: Box::new(StubPlayer), covers: Box::new(NoCovers) }
    }
}

/// Starts the app, or asks the running one to show its window. `make_backend` makes
/// the player and the cover provider once the app runs.
pub fn start(options: StartOptions, make_backend: impl FnOnce(&Config, &mut App) -> Backend + 'static) -> ExitCode {
    let endpoint = match Endpoint::locate() {
        Ok(endpoint) => endpoint,
        Err(error) => {
            log::warn(&error);
            return ExitCode::FAILURE;
        }
    };
    let primary = match become_instance(&endpoint) {
        Ok(Some(primary)) => primary,
        Ok(None) => {
            println!("honeyamp is already running; its window is shown");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            log::warn(message);
            return ExitCode::FAILURE;
        }
    };

    let (events, receiver) = async_channel::unbounded::<AppEvent>();
    let to_app = events.clone();
    let instance = match primary.serve(move |request| ask_app(&to_app, request)) {
        Ok(guard) => guard,
        Err(error) => {
            log::warn(&error);
            return ExitCode::FAILURE;
        }
    };
    let (config, config_path) = load_config();

    let application = honeyamp_ui::application().with_quit_mode(QuitMode::Explicit);
    let reopen = events.clone();
    application.on_reopen(move |_| {
        let action = Action::Command(Command::ShowWindow);
        let _ = reopen.try_send(AppEvent::Dispatch { action, origin: Origin::System });
    });
    application.run(move |cx: &mut App| {
        honeyamp_ui::init(cx);
        // Slow motion and frame times, for looking at animations; see the UI crate.
        honeyamp_ui::debug::from_env(cx);
        // Before the backend, which reports what plays to it from the start.
        media::install(events.clone(), cx);
        let backend = make_backend(&config, cx);
        player::install(backend.player, cx);
        covers::install(backend.covers, cx);
        // The keys of the popup come from the keymap, ahead of its text field.
        cx.intercept_keystrokes(popup::intercept).detach();
        let tray =
            tray::create(events.clone()).inspect_err(|error| log::warn(format_args!("no tray icon: {error}"))).ok();
        let hotkey = hotkey::register(&config.hotkeys, events.clone(), cx);
        cx.set_global(AppState {
            options,
            config,
            config_path,
            main: None,
            main_frame: None,
            popup: None,
            panel: None,
            panel_closed: None,
            instance,
            tray,
            _hotkey: hotkey,
        });
        apply_appearance(cx);
        menu::install(cx);
        window_state::install(cx);
        cx.on_window_closed(window_closed).detach();
        // Quitting from the Dock or by logging out does not pass through `quit`.
        cx.on_app_quit(|cx| {
            save_before_quitting(cx);
            async {}
        })
        .detach();
        if let Err(error) = show_main_window(cx) {
            log::warn(&error);
        }
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Ok(event) = receiver.recv().await {
                cx.update(|cx| handle_event(event, cx));
            }
        })
        .detach();
    });
    ExitCode::SUCCESS
}

/// Takes the lock and the socket, or shows the window of the instance that has them
/// (`Ok(None)`).
fn become_instance(endpoint: &Endpoint) -> Result<Option<Primary>, String> {
    for _ in 0..CLAIM_ATTEMPTS {
        match endpoint.claim().map_err(|error| error.to_string())? {
            Claim::Primary(primary) => return Ok(Some(primary)),
            Claim::Running => match endpoint.send(&Request::Show) {
                Ok(Reply::Ok(_)) => return Ok(None),
                Ok(Reply::Error(message)) => {
                    return Err(format!("the running honeyamp cannot show its window: {message}"));
                }
                // Starting up or quitting: try again shortly.
                Err(SendError::NotRunning) => std::thread::sleep(CLAIM_PAUSE),
                Err(error) => return Err(error.to_string()),
            },
        }
    }
    Err(format!("another honeyamp holds the lock but does not answer on {}", endpoint.socket_path().display()))
}

/// Hands a request from the control thread to the main thread and waits for the reply.
fn ask_app(events: &async_channel::Sender<AppEvent>, request: Request) -> Reply {
    let (reply, answer) = mpsc::sync_channel(1);
    if events.send_blocking(AppEvent::Remote { request, reply }).is_err() {
        return Reply::Error("honeyamp is quitting".into());
    }
    answer.recv_timeout(ANSWER_TIMEOUT).unwrap_or_else(|_| Reply::Error("honeyamp did not answer in time".into()))
}

fn handle_event(event: AppEvent, cx: &mut App) {
    match event {
        AppEvent::TogglePanel => toggle_panel(cx),
        AppEvent::Dispatch { action, origin } => {
            let outcome = dispatch::dispatch(action, origin, cx);
            dispatch::report(outcome, origin, cx);
        }
        AppEvent::Remote { request, reply } => {
            // The client may have given up waiting; nothing to do about that.
            let _ = reply.send(answer_remote(request, cx));
        }
    }
}

/// Carries out a request from a `honeyamp` command.
fn answer_remote(request: Request, cx: &mut App) -> Reply {
    let action = match request {
        Request::Show => Action::Command(Command::ShowWindow),
        Request::TogglePopup => Action::Command(Command::ToggleSearchPopup),
        Request::Quit => Action::Command(Command::Quit),
        Request::Command(text) => match command::parse(&text) {
            Ok(command) => Action::Command(command),
            Err(error) => return Reply::Error(error.to_string()),
        },
    };
    match dispatch::dispatch(action, Origin::Remote, cx) {
        Ok(message) => Reply::Ok(message),
        Err(error) => {
            log::info(&error);
            Reply::Error(error.to_string())
        }
    }
}

/// Reads the config file; a broken one is logged and the defaults are used.
fn load_config() -> (Config, Option<PathBuf>) {
    let Some(path) = paths::config_file() else {
        log::warn("no home folder is known, so there is no config file; using the default settings");
        return (Config::default(), None);
    };
    match Config::load(&path) {
        Ok(loaded) => {
            for warning in &loaded.warnings {
                log::warn(warning);
            }
            (loaded.config, Some(path))
        }
        Err(error) => {
            log::warn(format_args!("{error}; using the default settings"));
            (Config::default(), Some(path))
        }
    }
}

/// The config file, if a home folder is known.
pub(crate) fn config_path(cx: &App) -> Option<PathBuf> {
    state(cx).config_path.clone()
}

/// The config file as shown to the user, with the home folder as `~`.
pub(crate) fn config_path_text(cx: &App) -> SharedString {
    let Some(path) = state(cx).config_path.as_ref() else { return "the config file".into() };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_ref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.display()).into(),
        None => path.display().to_string().into(),
    }
}

/// Reads the config file again and applies it. A broken file leaves the config in use.
pub(crate) fn reload_config(cx: &mut App) -> Outcome {
    let path = state(cx).config_path.clone().ok_or_else(|| DispatchError::Config("no home folder is known".into()))?;
    let loaded = Config::load(&path).map_err(|error| DispatchError::Config(error.to_string()))?;
    for warning in &loaded.warnings {
        log::warn(warning);
    }
    let config = loaded.config;
    player::with(cx, |player, cx| player.config_changed(&config, cx));
    cx.global_mut::<AppState>().config = config;
    apply_appearance(cx);
    // The menus show the keymap's keys, the views and the library folders.
    menu::rebuild(cx);
    if let Some(main) = state(cx).main {
        main.update(cx, |view, _, cx| view.config_changed(cx)).ok();
    }
    Ok(Some(match loaded.warnings.len() {
        0 => "config reloaded".to_string(),
        count => format!("config reloaded; {count} unknown key(s) ignored, see the log"),
    }))
}

/// Applies the appearance settings to the theme and the animation clock.
fn apply_appearance(cx: &mut App) {
    let appearance = state(cx).config.appearance.clone();
    Theme::set_font_family(cx, appearance.font_family);
    Theme::set_tint_enabled(cx, appearance.cover_tint);
    cx.update_global::<Clock, _>(|clock, _| clock.set_reduce_motion(appearance.reduce_motion));
}

fn window_closed(cx: &mut App, id: WindowId) {
    let state = cx.global_mut::<AppState>();
    let main_closed = state.main.is_some_and(|main| main.window_id() == id);
    if main_closed {
        state.main = None;
        state.main_frame = None;
    }
    if state.popup.is_some_and(|popup| popup.window_id() == id) {
        state.popup = None;
    }
    if state.panel.is_some_and(|panel| panel.window_id() == id) {
        state.panel = None;
        state.panel_closed = Some(Instant::now());
    }
    if main_closed {
        log::info("the main window is closed; honeyamp keeps running until `quit`");
        // Out of the Dock and the app switcher until the window opens again (macOS).
        cx.set_activation_policy(ActivationPolicy::Accessory);
    }
}

/// Notes where the main window is, if it is open, so that it opens there next time.
pub(crate) fn remember_main_window(cx: &mut App) {
    if let Some(main) = state(cx).main {
        main.update(cx, |_, window, cx| window_state::remember(window, cx)).ok();
    }
}

/// Whether the main window is open.
pub(crate) fn main_window_open(cx: &App) -> bool {
    state(cx).main.is_some()
}

/// The main window, if it is open.
pub(crate) fn main_window(cx: &App) -> Option<WindowHandle<MainWindow>> {
    state(cx).main
}

/// The search popup's window, if it is shown.
pub(crate) fn popup_window(cx: &App) -> Option<AnyWindowHandle> {
    state(cx).popup.map(Into::into)
}

/// The menu bar panel's window, if it is shown.
pub(crate) fn panel_window(cx: &App) -> Option<AnyWindowHandle> {
    state(cx).panel.map(Into::into)
}

/// Brings the main window to the front, opening it if it is closed.
pub(crate) fn show_main_window(cx: &mut App) -> Result<(), DispatchError> {
    let shown = state(cx).main.is_some_and(|main| main.update(cx, |_, window, _| window.activate_window()).is_ok());
    if !shown {
        // Back in the Dock and the app switcher (macOS); `activate` below brings the
        // menu bar back with it.
        cx.set_activation_policy(ActivationPolicy::Regular);
        let main = MainWindow::open(cx).map_err(DispatchError::Window)?;
        let frame = main.update(cx, |_, window, cx| window_state::watch(window, cx)).ok();
        let state = cx.global_mut::<AppState>();
        state.main = Some(main);
        state.main_frame = frame;
        // A new window knows nothing yet: the player fills it.
        if let Ok(window) = main.update(cx, |_, _, cx| cx.entity().downgrade()) {
            player::with(cx, |player, cx| player.window_opened(window, cx));
        }
    }
    cx.activate(true);
    Ok(())
}

/// Runs a command of the main window in it. The command line opens the window if it
/// is closed; the other commands need it open.
pub(crate) fn run_in_main_window(command: Command, cx: &mut App) -> Outcome {
    if command == Command::CommandLine && !main_window_open(cx) {
        show_main_window(cx)?;
    }
    let main = state(cx).main.ok_or(DispatchError::NoWindow)?;
    main.update(cx, |view, window, cx| view.run(command, window, cx)).unwrap_or(Err(DispatchError::NoWindow))
}

/// Lays the sheet of keys over the main window, or takes it away.
pub(crate) fn toggle_key_help(cx: &mut App) -> Outcome {
    let main = state(cx).main.ok_or(DispatchError::NoWindow)?;
    main.update(cx, |view, _, cx| view.toggle_key_help(cx)).map_err(|_| DispatchError::NoWindow)?;
    Ok(None)
}

/// Shows a message in the main window, if it is open.
pub(crate) fn notify_main_window(text: String, cx: &mut App) {
    if let Some(main) = state(cx).main {
        main.update(cx, |view, window, cx| view.notify_user(text, window, cx)).ok();
    }
}

/// Shows the search popup with `query` typed in it, or hides it if it is shown.
pub(crate) fn toggle_popup(query: Option<String>, cx: &mut App) -> Outcome {
    // A popup that is fading out counts as hidden: the key brings it back.
    let shown = state(cx).popup.and_then(|open| {
        open.update(cx, |popup, window, cx| {
            let shown = !popup.is_hiding();
            if shown {
                popup.hide(window, cx);
            }
            shown
        })
        .ok()
    });
    if shown == Some(true) {
        return Ok(Some("popup hidden".into()));
    }
    show_popup(query, cx)
}

/// Shows the search popup, with `query` typed in it if one is given.
pub(crate) fn show_popup(query: Option<String>, cx: &mut App) -> Outcome {
    if let Some(open) = state(cx).popup {
        let updated = open.update(cx, |popup, window, cx| {
            popup.reappear(cx);
            if let Some(query) = &query {
                popup.set_query(query, window, cx);
            }
            window.activate_window();
        });
        if updated.is_ok() {
            return Ok(Some("popup shown".into()));
        }
    }
    let autohide = state(cx).options.autohide;
    let popup = popup::open(query, autohide, cx).map_err(DispatchError::Popup)?;
    cx.global_mut::<AppState>().popup = Some(popup);
    Ok(Some("popup shown".into()))
}

/// Shows the panel of the menu bar icon under the icon, or hides it if it is shown.
fn toggle_panel(cx: &mut App) {
    let open = cx.global_mut::<AppState>().panel.take();
    if open.is_some_and(|panel| panel.update(cx, |_, window, _| window.remove_window()).is_ok()) {
        return;
    }
    if state(cx).panel_closed.is_some_and(|closed| closed.elapsed() < PANEL_REOPEN_DELAY) {
        return;
    }
    let anchor = state(cx).tray.as_ref().and_then(Tray::anchor);
    match panel::open(anchor, cx) {
        Ok(panel) => cx.global_mut::<AppState>().panel = Some(panel),
        Err(error) => log::warn(format_args!("cannot open the menu bar panel: {error}")),
    }
}

/// Shows new results in the search popup, if it is open and still shows `query`:
/// for a search that finishes later, or results whose covers have arrived. The
/// selection stays on the result with the same id.
pub fn update_search_results(query: &str, results: SearchResults, cx: &mut App) {
    if let Some(open) = state(cx).popup {
        open.update(cx, |popup, _, cx| popup.update_results(query, results, cx)).ok();
    }
}

/// What runs when the app quits, before the player saves its state ([`before_quit`]).
#[derive(Default)]
struct QuitHooks {
    next: u64,
    hooks: Rc<RefCell<Vec<(u64, QuitHook)>>>,
    /// Whether they have run: quitting runs them once, however the app quits.
    done: bool,
}

type QuitHook = Box<dyn FnMut(&mut App)>;

impl Global for QuitHooks {}

/// Runs `hook` when the app is about to quit, however it quits (`quit`, the menu, the
/// Dock, logging out), before the player saves its session and stops: the last moment
/// to hand the player what must outlive the app. Requests sent to the player from the
/// hook (such as `Request::SaveBrowseState`) are still carried out and saved. Each hook
/// runs once, on the main thread, in the order they were added; dropping the
/// subscription removes it.
pub(crate) fn before_quit(cx: &mut App, hook: impl FnMut(&mut App) + 'static) -> Subscription {
    let quit = cx.default_global::<QuitHooks>();
    let id = quit.next;
    quit.next += 1;
    quit.hooks.borrow_mut().push((id, Box::new(hook)));
    let hooks = Rc::downgrade(&quit.hooks);
    Subscription::new(move || {
        if let Some(hooks) = hooks.upgrade() {
            hooks.borrow_mut().retain(|(known, _)| *known != id);
        }
    })
}

/// Saves what must outlive the app, once: runs the hooks of [`before_quit`], notes where
/// the main window is, and stops the player, which saves its session. On macOS the
/// process ends without unwinding, so nothing is saved later.
fn save_before_quitting(cx: &mut App) {
    let quit = cx.default_global::<QuitHooks>();
    if std::mem::replace(&mut quit.done, true) {
        return;
    }
    let hooks = quit.hooks.clone();
    let mut running = std::mem::take(&mut *hooks.borrow_mut());
    for (_, hook) in &mut running {
        hook(cx);
    }
    remember_main_window(cx);
    player::with(cx, |player, cx| player.quitting(cx));
}

/// Quits: no new client reaches the socket, and the app ends once a pending reply
/// has had time to get out.
pub(crate) fn quit(cx: &mut App) {
    log::info("quitting");
    state(cx).instance.release();
    save_before_quitting(cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(QUIT_DELAY).await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}
