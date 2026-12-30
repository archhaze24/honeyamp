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

mod credentials;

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
use honeyamp_core::command::{self, CacheBuildAction, Command};
use honeyamp_core::config::{Config, ConfigWarning};
use honeyamp_core::paths;
use honeyamp_core::task::{TaskKind, TaskProgress};
use honeyamp_ui::motion::Clock;
use honeyamp_ui::theme::Theme;

use crate::covers::{self, CoverProvider, NoCovers};
use crate::dispatch::{self, Action, Completion, DispatchError, Origin, Outcome, SearchScope, Started};
use crate::hotkey::{self, HotkeyGuard};
use crate::instance::{Claim, Endpoint, Guard, Primary, Reply, Request, SendError};
use crate::log;
use crate::main_window::{MainWindow, tasks};
use crate::platform::login;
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

pub(crate) fn is_package(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("hamp"))
}

fn package_url(value: &str) -> Option<PathBuf> {
    let url = url::Url::parse(value).ok()?;
    if url.scheme() != "file" || url.host_str().is_some() || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let path = url.to_file_path().ok()?;
    (path.is_absolute() && is_package(&path)).then_some(path)
}

#[cfg(test)]
mod package_tests {
    use super::*;
    #[test]
    fn only_local_package_urls_are_accepted() {
        #[cfg(unix)]
        assert_eq!(package_url("file:///tmp/%D0%9C%20%23.HAMP"), Some(PathBuf::from("/tmp/М #.HAMP")));
        for url in [
            "https://example.org/a.hamp",
            "file://example.org/a.hamp",
            "file:///tmp/a.mp3",
            "file:///tmp/a.hamp?x",
            "file:///tmp/a.hamp#x",
        ] {
            assert_eq!(package_url(url), None);
        }
    }
}

/// How the app starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartOptions {
    /// Whether the search popup goes away when it loses the keyboard focus.
    pub autohide: bool,
    /// Whether the app starts in the menu bar or tray without opening its window, as
    /// at login (`--background`). A player already running is left as it is.
    pub background: bool,
    /// Local plugin package to review after opening the window.
    pub package: Option<PathBuf>,
}

/// What other threads ask of the main thread.
pub(crate) enum AppEvent {
    Package(PathBuf),
    PluginPlaylist {
        scope: std::sync::Arc<std::sync::atomic::AtomicBool>,
        text: String,
        reply: mpsc::SyncSender<Reply>,
    },
    RulePlaylistChanged,
    Credential(credentials::Request),
    PluginInput(crate::api::PluginInput),
    Panel(crate::panels::Update),
    /// A left click on the menu bar or tray icon: show the panel, or hide it.
    TogglePanel(Option<String>),
    /// A global shortcut and any activation token supplied by the compositor.
    Hotkey {
        command: Command,
        activation_token: Option<String>,
    },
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
    pub(crate) gnome_overlay: bool,
    options: StartOptions,
    demo: bool,
    /// The config in use.
    pub(crate) config: Config,
    /// The config file, if a home folder is known.
    config_path: Option<PathBuf>,
    /// What was wrong with the config file at startup, until the main window has said
    /// so.
    config_notice: Option<ConfigNotice>,
    main: Option<WindowHandle<MainWindow>>,
    /// Commands waiting for the same window, in the order they arrived.
    opening_main: Vec<MainReady>,
    /// Notes where the main window is, while it is open.
    main_frame: Option<Subscription>,
    popup: Option<WindowHandle<PopupWindow>>,
    opening_popup: Option<Vec<(PopupRequest, PopupReply)>>,
    /// The panel of the menu bar icon, while it is shown, and when it last closed.
    panel: Option<WindowHandle<TrayPanel>>,
    panel_closed: Option<Instant>,
    /// Desired visibility while GPUI creates the tray panel.
    pending_panel_visibility: Option<bool>,
    pub(crate) events: async_channel::Sender<AppEvent>,
    instance: Guard,
    tray: Option<Tray>,
    /// Keep the last confirmed launch setting while the desktop asks for consent.
    pub(crate) login_pending: bool,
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

/// Starts the app, or asks the running one to show its window. The demo supplies
/// its own player and a temporary profile. Other launches use `make_backend`.
pub fn start(
    options: StartOptions,
    demo: bool,
    make_backend: impl FnOnce(&Config, &mut App) -> Backend + 'static,
) -> ExitCode {
    let endpoint = match Endpoint::locate() {
        Ok(endpoint) => endpoint,
        Err(error) => {
            log::warn(&error);
            return ExitCode::FAILURE;
        }
    };
    let primary = match become_instance(&endpoint, &options) {
        Ok(Some(primary)) => primary,
        Ok(None) if options.background => {
            println!("honeyamp is already running");
            return ExitCode::SUCCESS;
        }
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
    // Keep the normal control socket, then isolate all profile access before
    // loading settings or starting any workers that can open a database.
    let mut demo_profile = match demo.then(paths::demo_profile).transpose() {
        Ok(profile) => profile,
        Err(error) => {
            log::warn(format_args!("cannot create a temporary demo profile: {error}"));
            return ExitCode::FAILURE;
        }
    };
    crate::crash::install();
    if !demo {
        credentials::install(events.clone());
    }
    #[cfg(target_os = "linux")]
    crate::platform::scope::enter();
    let (config, config_path, config_notice) = load_config();
    honeyamp_i18n::select(config.appearance.language);

    let application = honeyamp_ui::application().with_quit_mode(QuitMode::Explicit);
    let files = events.clone();
    application.on_open_urls(move |urls| {
        if let [url] = urls.as_slice()
            && let Some(path) = package_url(url)
        {
            let _ = files.try_send(AppEvent::Package(path));
        }
    });
    let reopen = events.clone();
    application.on_reopen(move |_| {
        let action = Action::Command(Command::ShowWindow);
        let _ = reopen.try_send(AppEvent::Dispatch { action, origin: Origin::System });
    });
    let mut options = options;
    let package = options.package.take();
    application.run(move |cx: &mut App| {
        let gnome_overlay = cfg!(target_os = "linux")
            && cx.compositor_name() == "Wayland"
            && std::env::var_os("HONEYAMP_GNOME_OVERLAY").is_some_and(|value| value == "1")
            && std::env::var("XDG_CURRENT_DESKTOP")
                .is_ok_and(|desktop| desktop.split(':').any(|name| name.trim().eq_ignore_ascii_case("GNOME")));
        honeyamp_ui::init(cx);
        crate::file_share::install(cx);
        // Slow motion and frame times, for looking at animations; see the UI crate.
        honeyamp_ui::debug::from_env(cx);
        // Before the backend, which reports what plays to it from the start.
        media::install(events.clone(), cx);
        let backend = if demo { crate::demo::backend() } else { make_backend(&config, cx) };
        player::install(backend.player, cx);
        covers::install(backend.covers, cx);
        // The keys of the popup come from the keymap, ahead of its text field.
        crate::controller::install(cx);
        cx.intercept_keystrokes(popup::intercept).detach();
        cx.intercept_keystrokes(MainWindow::intercept).detach();
        let tray = tray::create(events.clone(), tray::panel_is_light(cx))
            .inspect_err(|error| log::warn(format_args!("no tray icon: {error}")))
            .ok();
        // Demo defaults must not take over a desktop shortcut.
        let hotkey = if demo { None } else { hotkey::register(&config.hotkeys, events.clone(), cx) };
        cx.set_global(AppState {
            gnome_overlay,
            events: events.clone(),
            options,
            demo,
            config,
            config_path,
            config_notice,
            main: None,
            opening_main: Vec::new(),
            main_frame: None,
            popup: None,
            opening_popup: None,
            panel: None,
            pending_panel_visibility: None,
            panel_closed: None,
            instance,
            tray,
            login_pending: false,
            _hotkey: hotkey,
        });
        crate::api::load_directory(cx);
        apply_appearance(cx);
        crate::platform::power::install(cx);
        crate::sound::install(cx);
        menu::install(cx);
        window_state::install(cx);
        cx.on_window_closed(window_closed).detach();
        // Quitting from the Dock or by logging out does not pass through `quit`.
        cx.on_app_quit(move |cx| {
            save_before_quitting(cx);
            // macOS can exit without unwinding the main thread.
            drop(demo_profile.take());
            async {}
        })
        .detach();
        // An app moved or replaced since the login item was made still starts at login.
        if !demo {
            login::refresh();
        }
        if state(cx).options.background {
            // In the menu bar only: out of the Dock and the app switcher (macOS) until
            // the window opens.
            cx.set_activation_policy(ActivationPolicy::Accessory);
        }
        let background = state(cx).options.background && package.is_none();
        let start_events = move |cx: &mut App| {
            if let Some(path) = package {
                handle_event(AppEvent::Package(path), cx);
            }
            cx.spawn(async move |cx: &mut AsyncApp| {
                while let Ok(event) = receiver.recv().await {
                    cx.update(|cx| {
                        let _work = honeyamp_ui::debug::ui_work(cx, "task: app event pump");
                        handle_event(event, cx);
                    });
                }
            })
            .detach();
        };
        if background {
            start_events(cx);
        } else {
            with_main_window(true, cx, move |opened, cx| {
                if let Err(error) = opened {
                    log::warn(&error);
                }
                start_events(cx);
            });
        }
    });
    ExitCode::SUCCESS
}

/// Takes the lock and the socket, or shows the window of the instance that has them
/// (`Ok(None)`); a `background` start leaves that instance as it is.
fn become_instance(endpoint: &Endpoint, options: &StartOptions) -> Result<Option<Primary>, String> {
    let request = match &options.package {
        Some(path) => {
            let path = path.to_str().ok_or("Invalid package path.")?;
            let review = serde_json::json!({"api":1,"id":1,"method":"plugins.review","params":{"path":path}});
            Request::Api(review.to_string())
        }
        None => Request::Show,
    };
    for _ in 0..CLAIM_ATTEMPTS {
        match endpoint.claim().map_err(|error| error.to_string())? {
            Claim::Primary(primary) => return Ok(Some(primary)),
            Claim::Running if options.background => return Ok(None),
            Claim::Running => match endpoint.send(&request) {
                Ok(Reply::Ok(Some(text))) if options.package.is_some() => {
                    let reply: serde_json::Value =
                        serde_json::from_str(&text).map_err(|_| "Invalid package review response.")?;
                    if reply["result"]["accepted"] != true {
                        return Err(reply["error"]["message"]
                            .as_str()
                            .unwrap_or("Cannot review the package.")
                            .to_owned());
                    }
                    return Ok(None);
                }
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
pub(crate) fn ask_app(events: &async_channel::Sender<AppEvent>, request: Request) -> Reply {
    let (reply, answer) = mpsc::sync_channel(1);
    if events.send_blocking(AppEvent::Remote { request, reply }).is_err() {
        return Reply::Error("honeyamp is quitting".into());
    }
    answer.recv_timeout(ANSWER_TIMEOUT).unwrap_or_else(|_| Reply::Error("honeyamp did not answer in time".into()))
}

/// Called on the login worker. GPUI's open_url cannot report launch errors.
pub(crate) fn open_account_browser(url: String, cancelled: bool) -> Result<(), String> {
    if cancelled || !url.starts_with("https://") {
        return Err("Sign-in cancelled.".into());
    }
    launch_browser(&url).then_some(()).ok_or_else(|| "Cannot open the browser.".into())
}

#[cfg(not(windows))]
fn launch_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let start = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    #[cfg(target_os = "macos")]
    let child = start("/usr/bin/open", &[]);
    #[cfg(not(target_os = "macos"))]
    let child = start("xdg-open", &[])
        .or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { start("gio", &["open"]) } else { Err(e) });
    let Ok(mut child) = child else { return false };
    // Some desktop launchers wait for the browser to exit. The callback
    // listener must keep accepting connections while that window is open.
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("ha-browser".into())
        .spawn(move || {
            let _ = tx.send(child.wait().is_ok_and(|s| s.success()));
        })
        .expect("spawn browser waiter");
    rx.recv_timeout(Duration::from_secs(1)).unwrap_or_else(|e| e == mpsc::RecvTimeoutError::Timeout)
}

#[cfg(windows)]
fn launch_browser(url: &str) -> bool {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let url: Vec<_> = url.encode_utf16().chain([0]).collect();
    // SAFETY: the OS reads the terminated URL during this call. No shell command is constructed.
    let result =
        unsafe { ShellExecuteW(null_mut(), windows_sys::w!("open"), url.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    (result as isize) > 32
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "requires a display and an isolated, unlocked Secret Service session"]
fn desktop_credentials_round_trip() {
    let address = format!("https://test-{}.accounts.honeyamp.invalid", std::process::id());
    let (tx, rx) = mpsc::sync_channel(1);
    honeyamp_ui::application().with_quit_mode(QuitMode::Explicit).run(move |cx| {
        cx.spawn(async move |cx| {
            let sample = b"synthetic test data";
            let result: gpui::Result<bool> = async {
                if cx.update(|cx| cx.read_credentials(&address)).await?.is_some() {
                    return Ok(false);
                }
                cx.update(|cx| cx.write_credentials(&address, "honeyamp", sample)).await?;
                let read = cx.update(|cx| cx.read_credentials(&address)).await;
                cx.update(|cx| cx.delete_credentials(&address)).await?;
                let cleared = cx.update(|cx| cx.read_credentials(&address)).await?.is_none();
                Ok(cleared && read?.is_some_and(|(user, bytes)| user == "honeyamp" && bytes == sample))
            }
            .await;
            let _ = tx.send(result.unwrap_or(false));
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    assert!(rx.recv().unwrap());
}

fn handle_event(event: AppEvent, cx: &mut App) {
    match event {
        AppEvent::PluginPlaylist { scope, text, reply } => {
            if scope.load(std::sync::atomic::Ordering::Acquire) {
                let _ = reply.send(Reply::Error("Library changed.".into()));
            } else {
                crate::api::answer(&text, reply, cx);
            }
        }
        AppEvent::RulePlaylistChanged => {
            if crate::api::active_library(cx).is_none() {
                crate::player::with(cx, |p, _| p.playlists_changed());
                crate::api::playlists_changed(cx);
                if let Some(window) = main_window(cx) {
                    let _ = window.update(cx, |main, _, cx| main.refresh_playlists(cx));
                }
            }
        }
        AppEvent::Credential(request) => request.enqueue(cx),
        AppEvent::Package(path) => with_main_window(true, cx, move |opened, cx| {
            if let Ok(handle) = opened {
                let _ = handle.update(cx, |view, window, cx| view.review_local_file(path, window, cx));
            }
        }),
        AppEvent::PluginInput(input) => input.apply(cx),
        AppEvent::Panel(update) => update.apply(cx),
        AppEvent::TogglePanel(activation_token) => toggle_panel(activation_token.as_deref(), cx),
        AppEvent::Hotkey { command, activation_token } => {
            dispatch::dispatch(
                Action::Command(command),
                Origin::Hotkey,
                activation_token.as_deref(),
                cx,
                |outcome, cx| dispatch::report(outcome, Origin::Hotkey, cx),
            );
        }
        AppEvent::Dispatch { action, origin } => {
            dispatch::dispatch(action, origin, None, cx, move |outcome, cx| dispatch::report(outcome, origin, cx));
        }
        // The window first, then the command: a window that has just opened is filled
        // by the player right after (deferred), so the command waits for that too.
        // A command that cannot run does not bring the window up for nothing.
        AppEvent::Remote { request: Request::ShowAndCommand(text), reply } => match command::parse(&text) {
            Err(error) => {
                let _ = reply.send(Reply::Error(error.to_string()));
            }
            Ok(command) => {
                match dispatch::validate_source(&command, cx).and_then(|()| dispatch::validate_view(&command, cx)) {
                    Ok(()) => show_then_answer(text, &command, reply, cx),
                    Err(error) => {
                        let _ = reply.send(Reply::Error(error.to_string()));
                    }
                }
            }
        },
        AppEvent::Remote { request: Request::Command(text), reply } => answer_command(text, reply, cx),
        AppEvent::Remote { request: Request::Api(text), reply } => crate::api::answer(&text, reply, cx),
        AppEvent::Remote { request, reply } => {
            // The client may have given up waiting; nothing to do about that.
            answer_remote(request, reply, cx);
        }
    }
}

/// Brings the main window forward (opening it), then runs a command from a `honeyamp
/// cmd --show-window` and replies.
fn show_then_answer(text: String, command: &Command, reply: mpsc::SyncSender<Reply>, cx: &mut App) {
    let scope = SearchScope::for_command(command, cx);
    let restore = !dispatch::changes_view(command);
    with_main_window(restore, cx, move |opened, cx| match opened.and_then(|_| scope.check(cx)) {
        Ok(()) => answer_command(text, reply, cx),
        Err(error) => {
            let _ = reply.send(Reply::Error(error.to_string()));
        }
    });
}

fn answer_command(text: String, reply: mpsc::SyncSender<Reply>, cx: &mut App) {
    match command::parse(&text) {
        #[cfg(target_os = "linux")]
        Ok(Command::LaunchAtLogin(switch)) if !state(cx).demo && login::portal::active() => {
            if let Err(error) = request_launch_at_login(switch, Some(reply.clone()), cx) {
                let _ = reply.send(Reply::Error(error.to_string()));
            }
        }
        // These requests have asynchronous replies and bypass the normal dispatcher.
        Ok(command @ (Command::CacheBuild(CacheBuildAction::Ask) | Command::MergeData(_))) => {
            if let Err(error) = dispatch::validate_source(&command, cx) {
                let _ = reply.send(Reply::Error(error.to_string()));
                return;
            }
            let Command::MergeData(path) = command else {
                return answer_cache_estimate(reply, cx);
            };
            let result = player::with(cx, |player, cx| player.merge_data(path.into(), cx));
            let Some(result) = result else {
                let _ = reply.send(Reply::Error("there is no user data store to merge into".into()));
                return;
            };
            let waiting = reply.clone();
            if let Err(error) = std::thread::Builder::new().name("ha-merge-reply".into()).spawn(move || {
                let answer = match result.recv_timeout(ANSWER_TIMEOUT) {
                    Ok(Ok(message)) => Reply::Ok(Some(message)),
                    Ok(Err(message)) => Reply::Error(message),
                    Err(_) => Reply::Error("honeyamp did not answer in time".into()),
                };
                let _ = waiting.send(answer);
            }) {
                let _ = reply.send(Reply::Error(error.to_string()));
            }
        }
        _ => {
            answer_remote(Request::Command(text), reply, cx);
        }
    }
}

/// Carries out a request from a `honeyamp` command.
fn answer_remote(request: Request, reply: mpsc::SyncSender<Reply>, cx: &mut App) {
    let mut activation_token = None;
    let action = match request {
        Request::Api(_) => unreachable!("API requests have a separate reply channel"),
        Request::Show => Action::Command(Command::ShowWindow),
        Request::TogglePopup => Action::Command(Command::ToggleSearchPopup),
        Request::TogglePopupWithToken(token) => {
            activation_token = Some(token);
            Action::Command(Command::ToggleSearchPopup)
        }
        Request::Quit => Action::Command(Command::Quit),
        // `handle_event` shows the window of this one first.
        Request::Command(text) | Request::ShowAndCommand(text) => match command::parse(&text) {
            Ok(command) => Action::Command(command),
            Err(error) => {
                let _ = reply.send(Reply::Error(error.to_string()));
                return;
            }
        },
    };
    dispatch::dispatch(action, Origin::Remote, activation_token.as_deref(), cx, move |outcome, _| {
        let response = match outcome {
            Ok(message) => Reply::Ok(message),
            Err(error) => {
                log::info(&error);
                Reply::Error(error.to_string())
            }
        };
        let _ = reply.send(response);
    });
}

/// Reads the config file; a broken one is logged and the defaults are used.
fn load_config() -> (Config, Option<PathBuf>, Option<ConfigNotice>) {
    let Some(path) = paths::config_file() else {
        log::warn("no home folder is known, so there is no config file; using the default settings");
        return (Config::default(), None, None);
    };
    match Config::load(&path) {
        Ok(loaded) => {
            for warning in &loaded.warnings {
                log::warn(warning);
            }
            let notice = ignored_keys(&loaded.warnings).map(|text| ConfigNotice { text, error: false });
            (loaded.config, Some(path), notice)
        }
        Err(error) => {
            log::warn(format_args!("{error}; using the default settings"));
            let text =
                format!("{error}. History sync paused. Network access is off. Fix the file and run :reload-config.");
            (Config::after_load_error(), Some(path), Some(ConfigNotice { text, error: true }))
        }
    }
}

/// What the main window says about the config file read at startup, once it opens:
/// the problems were only in the log before, which nobody watches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfigNotice {
    text: String,
    /// A broken file (the defaults are in use) rather than keys that were ignored.
    error: bool,
}

/// The most ignored keys a message names.
const KEYS_NAMED: usize = 3;

/// The keys of the config file that were ignored, in a short sentence for a toast, or
/// `None` without any.
fn ignored_keys(warnings: &[ConfigWarning]) -> Option<String> {
    // Quoted as the window quotes elsewhere: a toast shows backticks as they are.
    let named: Vec<String> = warnings.iter().take(KEYS_NAMED).map(|warning| format!("“{}”", warning.key)).collect();
    let more = warnings.len().saturating_sub(KEYS_NAMED);
    Some(match (warnings.len(), more) {
        (0, _) => return None,
        (1, _) => format!("unknown config key {} ignored", named[0]),
        (_, 0) => format!("unknown config keys {} ignored", named.join(", ")),
        (_, more) => format!("unknown config keys {} and {more} more ignored", named.join(", ")),
    })
}

/// Shows the problems of the config file read at startup in the main window, once.
fn show_config_notice(cx: &mut App) {
    let (Some(main), Some(notice)) = (state(cx).main, state(cx).config_notice.clone()) else { return };
    cx.global_mut::<AppState>().config_notice = None;
    main.update(cx, |view, window, cx| {
        if notice.error {
            view.notify_error(notice.text, cx);
        } else {
            view.notify_user(notice.text, window, cx);
        }
    })
    .ok();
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
/// What became of it is also shown in the main window when the dispatcher does not
/// show it there itself (`shown_by_dispatcher`: asked from inside the window): from
/// the menu, the tray or a terminal, a broken file would go unnoticed otherwise.
pub(crate) fn reload_config(shown_by_dispatcher: bool, cx: &mut App) -> Outcome {
    let outcome = load_and_apply_config(cx);
    if !shown_by_dispatcher && let Some(main) = state(cx).main {
        let shown = outcome.clone();
        main.update(cx, |view, window, cx| view.show_reload_result(shown, window, cx)).ok();
    }
    outcome
}

fn load_and_apply_config(cx: &mut App) -> Outcome {
    let path = state(cx).config_path.clone().ok_or_else(|| DispatchError::Config("no home folder is known".into()))?;
    let loaded = Config::load(&path).map_err(|error| DispatchError::Config(error.to_string()))?;
    for warning in &loaded.warnings {
        log::warn(warning);
    }
    // The problems of the old file are past.
    cx.global_mut::<AppState>().config_notice = None;
    let config = loaded.config;
    player::with(cx, |player, cx| player.config_changed(&config, cx));
    crate::main_window::setup::network_changed(&config.network, cx);
    cx.global_mut::<AppState>().config = config;
    crate::main_window::setup::update_caches(cx);
    crate::updates::sync(cx);
    apply_appearance(cx);
    // The menus show the keymap's keys, the views and the library folders.
    menu::rebuild(cx);
    if let Some(main) = state(cx).main {
        main.update(cx, |view, window, cx| view.config_changed(window, cx)).ok();
    }
    if let Some(popup) = state(cx).popup {
        popup.update(cx, |view, _, cx| view.refresh_shortcuts(cx)).ok();
    }
    Ok(Some(match ignored_keys(&loaded.warnings) {
        None => honeyamp_i18n::tr("app-reloaded").to_string(),
        Some(ignored) => format!("config reloaded; {ignored}"),
    }))
}

/// Applies the appearance settings to the theme and the animation clock.
fn apply_appearance(cx: &mut App) {
    let appearance = state(cx).config.appearance.clone();
    Theme::set_font_family(cx, appearance.font_family);
    Theme::set_tint_enabled(cx, appearance.cover_tint);
    cx.update_global::<Clock, _>(|clock, _| clock.set_reduce_motion(appearance.reduce_motion));
    crate::platform::power::apply_inactive_fps(appearance.inactive_fps, cx);
    // Windows and Linux: text smoothed in shades of grey, as on macOS. Subpixel smoothing
    // (ClearType on Windows; on Linux GPUI uses it whatever the screen's subpixel order)
    // gives coloured edges that stand out on the cover-tinted surfaces.
    #[cfg(not(target_os = "macos"))]
    cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
}

fn window_closed(cx: &mut App, id: WindowId) {
    crate::sound::closed(id, cx);
    let state = cx.global_mut::<AppState>();
    let main_closed = state.main.is_some_and(|main| main.window_id() == id);
    if main_closed {
        state.main = None;
        state.main_frame = None;
    }
    let popup_closed = state.popup.is_some_and(|popup| popup.window_id() == id);
    if popup_closed {
        state.popup = None;
    }
    if state.panel.is_some_and(|panel| panel.window_id() == id) {
        state.panel = None;
        state.panel_closed = Some(Instant::now());
    }
    let search_closed = popup_closed || (main_closed && state.popup.is_none());
    if popup_closed || main_closed {
        crate::file_share::windows_changed(cx);
    }
    if search_closed {
        player::with(cx, |player, _| player.end_search());
    }
    if main_closed {
        player::with(cx, |player, _| player.main_visibility(false));
        crate::api::plugin_focus(false, cx);
        crate::main_window::setup::cancel_preview(cx);
        log::info("the main window is closed; honeyamp keeps running until `quit`");
        // Out of the Dock and the app switcher until the window opens again (macOS),
        // once the menu bar has gone to the next application.
        crate::platform::leave_dock_after_close(cx, |cx| !main_window_open(cx) && crate::sound::handle(cx).is_none());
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

pub(crate) fn popup_handle(cx: &App) -> Option<WindowHandle<PopupWindow>> {
    state(cx).popup
}

/// The search popup's window, if it is shown.
pub(crate) fn popup_window(cx: &App) -> Option<AnyWindowHandle> {
    state(cx).popup.map(Into::into)
}

/// The menu bar panel's window, if it is shown.
pub(crate) fn panel_window(cx: &App) -> Option<AnyWindowHandle> {
    state(cx).panel.map(Into::into)
}

type OpenedMain = Result<WindowHandle<MainWindow>, DispatchError>;
type MainReady = Box<dyn FnOnce(OpenedMain, &mut App)>;

/// Bring the main window forward. Requests that arrive during creation share
/// the first request's window and run after the player has filled it.
pub(crate) fn with_main_window(restore_browse: bool, cx: &mut App, ready: impl FnOnce(OpenedMain, &mut App) + 'static) {
    if let Some(main) = main_window(cx)
        && main.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        cx.activate(true);
        ready(Ok(main), cx);
        return;
    }
    let waiting = &mut cx.global_mut::<AppState>().opening_main;
    waiting.push(Box::new(ready));
    if waiting.len() > 1 {
        return;
    }
    cx.set_activation_policy(ActivationPolicy::Regular);
    let opening = MainWindow::open(restore_browse, cx);
    cx.spawn(async move |cx| {
        let opened = opening.await.map_err(|error| format!("{error:#}"));
        cx.update(|cx| {
            let waiting = std::mem::take(&mut cx.global_mut::<AppState>().opening_main);
            if let Ok(main) = opened
                && let Ok((frame, window, visible)) = main.update(cx, |_, window, cx| {
                    (window_state::watch(window, cx), cx.entity().downgrade(), window.is_visible())
                })
            {
                let state = cx.global_mut::<AppState>();
                state.main = Some(main);
                state.main_frame = Some(frame);
                crate::file_share::windows_changed(cx);
                player::with(cx, |player, cx| {
                    player.main_visibility(visible);
                    player.window_opened(window, cx);
                });
                show_config_notice(cx);
                cx.activate(true);
            }
            cx.defer(move |cx| {
                for ready in waiting {
                    let result = match &opened {
                        Ok(main) if main_window(cx) == Some(*main) => Ok(*main),
                        Ok(_) => Err(DispatchError::NoWindow),
                        Err(error) => Err(DispatchError::Window(error.clone())),
                    };
                    ready(result, cx);
                }
            });
        });
    })
    .detach();
}

/// Commands that open a card or palette can bring back the closed window.
/// Other window commands still require an existing selection.
pub(crate) fn run_in_main_window(command: Command, cx: &mut App) -> Started {
    let can_open = matches!(command, Command::CommandLine | Command::About | Command::CheckUpdates | Command::Settings);
    let run = move |main: WindowHandle<MainWindow>, cx: &mut App| {
        main.update(cx, |view, window, cx| view.run(command, window, cx)).unwrap_or(Err(DispatchError::NoWindow))
    };
    if let Some(main) = main_window(cx) {
        run(main, cx).map(Completion::Done)
    } else if can_open {
        Ok(Completion::main(true, run))
    } else {
        Err(DispatchError::NoWindow)
    }
}

/// Change launch at login and undo the tray's automatic check on failure.
pub(crate) fn set_launch_at_login(switch: command::Switch, cx: &mut App) -> Outcome {
    if state(cx).demo {
        show_launch_at_login(None, cx);
        return Err(DispatchError::NotHere(honeyamp_i18n::tr("app-unavailable")));
    }
    #[cfg(target_os = "linux")]
    if login::portal::active() {
        return request_launch_at_login(switch, None, cx);
    }
    let wanted = switch.apply(login::state().is_set());
    let result = login::set_native(wanted);
    show_launch_at_login(None, cx);
    result.map(|state| Some(login::describe(state))).map_err(DispatchError::LoginItem)
}

#[cfg(target_os = "linux")]
fn request_launch_at_login(
    switch: command::Switch,
    mut reply: Option<mpsc::SyncSender<Reply>>,
    cx: &mut App,
) -> Outcome {
    use futures_util::future::{Either, select};
    use gpui::AppContext as _;

    // Keep the last confirmed state while the desktop asks for permission.
    show_launch_at_login(None, cx);
    let pending = honeyamp_i18n::tr("platform-login-pending");
    if state(cx).login_pending {
        return Err(DispatchError::LoginItem(pending.into()));
    }
    cx.global_mut::<AppState>().login_pending = true;
    let wanted = switch.apply(login::state().is_set());
    let request = cx.background_spawn(login::portal::request(wanted));
    cx.spawn(async move |cx| {
        // The Unix socket serves one command at a time. Return an immediate
        // decision to the caller, but let other commands through during a prompt.
        let result = if reply.is_some() {
            match select(request, cx.background_executor().timer(Duration::from_millis(500))).await {
                Either::Left((result, _)) => result,
                Either::Right((_, request)) => {
                    if let Some(reply) = reply.take() {
                        let _ = reply.send(Reply::Ok(Some(pending.into())));
                    }
                    request.await
                }
            }
        } else {
            request.await
        };
        cx.update(|cx| {
            cx.global_mut::<AppState>().login_pending = false;
            let outcome = result.map(|state| Some(login::describe(state))).map_err(DispatchError::LoginItem);
            if let Err(error) = &outcome {
                log::info(error);
            }
            if let Some(reply) = reply {
                let _ = reply.send(match &outcome {
                    Ok(message) => Reply::Ok(message.clone()),
                    Err(error) => Reply::Error(error.to_string()),
                });
            }
            show_launch_at_login(Some(outcome), cx);
        });
    })
    .detach();
    Ok(Some(pending.into()))
}

/// `cache-build` without `start`: says how far a build that runs is; otherwise brings
/// the main window forward with the card that asks first, which the estimate fills in
/// a second later.
pub(crate) fn ask_cache_build(cx: &mut App) -> Started {
    if let Some(progress) = player::with(cx, |player, cx| player.task(TaskKind::CacheBuild, cx)) {
        return Ok(Completion::Done(Some(building(&progress, ":"))));
    }
    Ok(Completion::main(true, |main, cx| {
        main.update(cx, |view, _, cx| view.ask_cache_build(cx)).map_err(|_| DispatchError::NoWindow)?;
        // Outside of the window's update: the answer may come at once.
        player::with(cx, |player, cx| {
            player.estimate_caches(
                Box::new(move |estimate, cx| {
                    main.update(cx, |view, _, cx| view.set_cache_estimate(estimate, cx)).ok();
                }),
                cx,
            );
        });
        Ok(None)
    }))
}

/// What to say of a cache build that runs.
fn building(progress: &TaskProgress, prefix: &str) -> String {
    format!("Building caches ({}). Run `{prefix}build-caches stop` to stop.", tasks::progress_text(progress))
}

/// `honeyamp cmd cache-build`: replies with what building the caches would take, once
/// the estimate is in, and how to start; or how far a build that runs is.
fn answer_cache_estimate(reply: mpsc::SyncSender<Reply>, cx: &mut App) {
    if let Some(progress) = player::with(cx, |player, cx| player.task(TaskKind::CacheBuild, cx)) {
        let _ = reply.send(Reply::Ok(Some(building(&progress, "honeyamp cmd "))));
        return;
    }
    player::with(cx, |player, cx| {
        player.estimate_caches(
            Box::new(move |estimate, _| {
                let answer = match estimate {
                    Ok(estimate) if estimate.is_complete() => Reply::Ok(Some(estimate.describe())),
                    Ok(estimate) => Reply::Ok(Some(format!(
                        "{}\nRun `honeyamp cmd build-caches start` to begin.",
                        estimate.describe()
                    ))),
                    Err(error) => Reply::Error(error),
                };
                // The client may have given up waiting; nothing to do about that.
                let _ = reply.send(answer);
            }),
            cx,
        );
    });
}

/// The request may come from Settings itself. Wait until the window is free
/// to refresh the check mark and report a deferred portal response.
fn show_launch_at_login(outcome: Option<Outcome>, cx: &mut App) {
    let on = login::state().is_set();
    if let Some(tray) = &state(cx).tray {
        tray.set_launch_at_login(on);
    }
    menu::rebuild(cx);
    if let Some(main) = main_window(cx) {
        cx.defer(move |cx| {
            main.update(cx, |view, window, cx| view.launch_at_login_updated(on, outcome, window, cx)).ok();
        });
    }
}

/// Fade in the new labels without delaying input or dimming the window at startup.
pub(crate) fn language_opacity(window: &mut gpui::Window, cx: &mut App) -> f32 {
    use honeyamp_ui::motion::{Motion, Tween};
    let language = honeyamp_i18n::selected();
    let state = window.use_keyed_state("language-fade", cx, |_, _| (language, Tween::fixed(1.0)));
    state.update(cx, |(previous, fade), cx| {
        let clock = Clock::global(cx);
        if *previous != language {
            *previous = language;
            *fade = clock.tween(0.8, 1.0, Motion::FADE);
        }
        let now = clock.now();
        if !clock.reduce_motion() && !fade.done(now) {
            honeyamp_ui::debug::animate(window, cx, "language");
            fade.value(now)
        } else {
            1.0
        }
    })
}

pub(crate) fn refresh_language(cx: &mut App) {
    crate::api::load_directory(cx);
    if let Some(tray) = &state(cx).tray {
        tray.refresh_language();
    }
    menu::rebuild(cx);
    if let Some(popup) = state(cx).popup {
        popup
            .update(cx, |view, window, cx| {
                window.set_window_title(honeyamp_i18n::tr("ui-search-window"));
                view.refresh_language(cx);
            })
            .ok();
    }
    cx.refresh_windows();
}

/// Opens the palette looking up the keys in the main window, or closes it.
pub(crate) fn toggle_key_help(cx: &mut App) -> Outcome {
    let main = state(cx).main.ok_or(DispatchError::NoWindow)?;
    main.update(cx, |view, window, cx| view.toggle_key_help(window, cx)).map_err(|_| DispatchError::NoWindow)?;
    Ok(None)
}

/// Shows a message in the main window, if it is open.
pub(crate) fn notify_main_window(text: String, cx: &mut App) {
    if let Some(main) = state(cx).main {
        main.update(cx, |view, window, cx| view.notify_user(text, window, cx)).ok();
    }
}

/// Shows the search popup or hides it if it is already visible.
pub(crate) fn toggle_popup(from_player: bool, activation_token: Option<&str>, cx: &mut App) -> Started {
    PopupRequest::start(None, true, from_player, activation_token, cx)
}

/// A service owns its search page in the main window. Local search can
/// instead have a standalone window, even while the player is in the tray.
pub(crate) fn show_popup(
    query: Option<String>,
    from_player: bool,
    activation_token: Option<&str>,
    cx: &mut App,
) -> Started {
    if crate::api::active_library(cx).is_none() {
        return PopupRequest::start(query, false, from_player, activation_token, cx);
    }
    let scope = SearchScope::current(cx);
    let token = activation_token.map(str::to_owned);
    let search = move |main: WindowHandle<MainWindow>, cx: &mut App| {
        scope.check(cx)?;
        main.update(cx, |view, window, cx| {
            view.search_source(query, window, cx)?;
            if !from_player {
                crate::platform::activate_window(window, token.as_deref());
            }
            Ok(())
        })
        .map_err(|_| DispatchError::NoWindow)?
        .map_err(DispatchError::NotHere)?;
        Ok((!from_player).then(|| "popup shown".into()))
    };
    match main_window(cx) {
        Some(main) => search(main, cx).map(Completion::Done),
        None => Ok(Completion::main(true, search)),
    }
}

type PopupReply = Box<dyn FnOnce(Outcome, &mut App)>;

pub(crate) struct PopupRequest {
    scope: SearchScope,
    query: Option<String>,
    toggle: bool,
    from_player: bool,
    token: Option<String>,
}

impl PopupRequest {
    fn start(query: Option<String>, toggle: bool, from_player: bool, token: Option<&str>, cx: &mut App) -> Started {
        let mut request =
            Self { scope: SearchScope::current(cx), query, toggle, from_player, token: token.map(str::to_owned) };
        if state(cx).opening_popup.is_none()
            && let Some(result) = request.reuse(cx)
        {
            return result.map(Completion::Done);
        }
        Ok(Completion::Popup(request))
    }

    fn shown(&self) -> Outcome {
        Ok((!self.from_player).then(|| "popup shown".into()))
    }

    /// Keep a second shortcut behind the first. It may close the window
    /// that is still being opened, or replace its query.
    pub(crate) fn open(mut self, cx: &mut App, reply: PopupReply) {
        let state = cx.global_mut::<AppState>();
        if let Some(waiting) = &mut state.opening_popup {
            waiting.push((self, reply));
            return;
        }
        state.opening_popup = Some(Vec::new());
        let autohide = state.options.autohide;
        cx.spawn(async move |cx| {
            let opened = popup::open(self.query.take(), self.scope, autohide, self.token.as_deref(), cx).await;
            if let Ok(popup) = &opened {
                cx.update(|cx| {
                    cx.global_mut::<AppState>().popup = Some(*popup);
                    crate::file_share::windows_changed(cx);
                });
                popup::wait_for_keyboard(*popup, cx).await;
            }
            cx.update(|cx| {
                let waiting = cx.global_mut::<AppState>().opening_popup.take().unwrap_or_default();
                reply(opened.and_then(|_| self.shown()), cx);
                for (mut request, reply) in waiting {
                    if let Some(result) = request.reuse(cx) {
                        reply(result, cx);
                    } else {
                        request.open(cx, reply);
                    }
                }
            });
        })
        .detach();
    }

    fn reuse(&mut self, cx: &mut App) -> Option<Outcome> {
        if let Err(error) = self.scope.check(cx) {
            return Some(Err(error));
        }
        if self.toggle {
            if self.from_player
                && main_window(cx).is_some_and(|main| {
                    main.update(cx, |view, window, cx| view.close_search(window, cx)).unwrap_or(false)
                })
            {
                return Some(Ok(None));
            }
            // A popup that is fading out counts as hidden: the key brings it back.
            if let Some(open) = state(cx).popup
                && open
                    .update(cx, |popup, window, cx| {
                        if popup.is_hiding() {
                            return false;
                        }
                        popup.hide(window, cx);
                        true
                    })
                    .unwrap_or(false)
            {
                return Some(Ok((!self.from_player).then(|| "popup hidden".into())));
            }
        }
        // Both hosts use the same search worker. Retire the previous host before
        // submitting a query, so its close callback cannot clear the new results.
        if let Some(main) = main_window(cx) {
            if self.from_player {
                if let Some(open) = cx.global_mut::<AppState>().popup.take() {
                    open.update(cx, |popup, window, cx| popup.hide(window, cx)).ok();
                    player::with(cx, |player, _| player.end_search());
                    crate::file_share::windows_changed(cx);
                }
                let result = main
                    .update(cx, |view, window, cx| view.open_search(self.query.take(), window, cx))
                    .map_err(|_| DispatchError::NoWindow)
                    .and_then(|_| self.shown());
                return Some(result);
            }
            main.update(cx, |view, window, cx| view.close_search(window, cx)).ok();
        }
        if let Some(open) = state(cx).popup {
            let reused = open.update(cx, |popup, window, cx| {
                popup.reappear(cx);
                popup.show_search(self.query.as_deref(), window, cx);
                crate::platform::activate_window(window, self.token.as_deref());
            });
            if reused.is_ok() {
                return Some(self.shown());
            }
            cx.global_mut::<AppState>().popup = None;
            player::with(cx, |player, _| player.end_search());
        }
        None
    }
}

/// Shows the panel of the menu bar icon under the icon, or hides it if it is shown.
fn toggle_panel(activation_token: Option<&str>, cx: &mut App) {
    let open = state(cx).panel;
    if open.is_some_and(|panel| panel.update(cx, |view, window, cx| view.hide(window, cx)).is_ok()) {
        return;
    }
    if state(cx).panel_closed.is_some_and(|closed| closed.elapsed() < PANEL_REOPEN_DELAY) {
        return;
    }
    let state = cx.global_mut::<AppState>();
    if let Some(visible) = &mut state.pending_panel_visibility {
        *visible = !*visible;
        return;
    }
    state.pending_panel_visibility = Some(true);
    let anchor = state.tray.as_ref().and_then(Tray::anchor);
    let token = activation_token.map(str::to_owned);
    cx.spawn(async move |cx| {
        let opened = panel::open(anchor, token.as_deref(), cx).await;
        cx.update(|cx| {
            let state = cx.global_mut::<AppState>();
            let hide = state.pending_panel_visibility.take() == Some(false);
            match opened {
                Ok(panel) => {
                    state.panel = Some(panel);
                    if hide {
                        let _ = panel.update(cx, |view, window, cx| view.hide(window, cx));
                    }
                }
                Err(error) => log::warn(format_args!("cannot open the menu bar panel: {error}")),
            }
        });
    })
    .detach();
}

/// Shows new results in the search popup, if it is open and still shows `query`:
/// for a search that finishes later, or results whose covers have arrived. The
/// selection stays on the result with the same id.
pub fn update_search_results(query: &str, results: SearchResults, cx: &mut App) {
    if let Some(open) = state(cx).popup {
        open.update(cx, |popup, _, cx| popup.update_results(query, results, cx)).ok();
    } else if let Some(main) = state(cx).main {
        main.update(cx, |view, _, cx| {
            if let Some(search) = view.active_search(cx).cloned() {
                search.update(cx, |popup, cx| popup.update_results(query, results, cx));
            }
        })
        .ok();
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
    crate::api::stop_plugins(cx);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_profile_is_temporary_and_shared_with_workers() {
        // The profile applies to the whole process, including background jobs.
        // Run this test in isolation even under the default parallel test runner.
        const CHILD: &str = "HONEYAMP_TEST_DEMO_PROFILE";
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "app::tests::demo_profile_is_temporary_and_shared_with_workers"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{result:?}"
            );
            return;
        }

        let profile = paths::demo_profile().unwrap();
        let root = profile.path().to_path_buf();
        let config = root.join("config.toml");
        assert_eq!(paths::config_file().as_ref(), Some(&config));
        std::fs::write(&config, "[appearance]\nfont_family = 'Demo'").unwrap();
        assert_eq!(load_config().0.appearance.font_family, "Demo");

        let worker_root = root.clone();
        std::thread::spawn(move || {
            assert_eq!(paths::cache_dir(), Some(worker_root.join("cache")));
            assert_eq!(paths::data_dir().as_ref(), Some(&worker_root));
            assert_eq!(paths::user_store_file(), Some(worker_root.join("user-data.sqlite")));
            let store = crate::api::search_playlist_store().unwrap();
            assert_eq!(store.window_frame().unwrap(), None);
            let plugins = paths::data_dir().unwrap().join("plugins.sqlite");
            let registry = honeyamp_plugins::Registry::open(&plugins).unwrap();
            assert!(registry.list().unwrap().is_empty());
        })
        .join()
        .unwrap();
        assert!(root.join("user-data.sqlite").is_file());
        assert!(root.join("plugins.sqlite").is_file());
        assert!(paths::demo_profile().is_err());
        drop(profile);
        assert!(!root.exists());
        assert_eq!(paths::config_file(), Some(config));
    }

    #[test]
    fn ignored_keys_are_named_in_a_short_sentence() {
        let warnings = |keys: &[&str]| -> Vec<ConfigWarning> {
            keys.iter().map(|key| ConfigWarning { location: None, key: (*key).to_string() }).collect()
        };
        assert_eq!(ignored_keys(&[]), None);
        assert_eq!(
            ignored_keys(&warnings(&["playback.gian"])).as_deref(),
            Some("unknown config key “playback.gian” ignored")
        );
        assert_eq!(ignored_keys(&warnings(&["a", "b"])).as_deref(), Some("unknown config keys “a”, “b” ignored"));
        assert_eq!(
            ignored_keys(&warnings(&["a", "b", "c", "d", "e"])).as_deref(),
            Some("unknown config keys “a”, “b”, “c” and 2 more ignored")
        );
    }
}
