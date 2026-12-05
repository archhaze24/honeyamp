//! Spike of the honeyamp application shell on GPUI: a search popup opened by
//! a global hotkey, a text field, a tray icon, life without windows and
//! single-instance control from the command line. See README.md.

mod albums;
mod hotkey;
mod ipc;
mod popup;
mod report;
mod shell;
mod text_input;
mod tray;

use std::fmt;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use gpui::{App, Application, AsyncApp, QuitMode};

use crate::popup::PopupKind;
use crate::report::Status;
use crate::shell::Shell;

const DEFAULT_HOTKEY: &str = "alt+space";

const USAGE: &str = "\
ui-shell-spike: prototype of the honeyamp application shell

Start the application (a second start only brings the first one forward):
  ui-shell-spike [OPTIONS]

Control the running instance:
  ui-shell-spike toggle-popup     show or hide the search popup
  ui-shell-spike show             show the main window, reopening it if closed
  ui-shell-spike close-window     close the main window, keep running
  ui-shell-spike status           print the report of the running instance
  ui-shell-spike quit             stop the running instance
  ui-shell-spike type TEXT        debug: insert TEXT into the open popup
  ui-shell-spike key KEYSTROKE    debug: send a keystroke such as `down`,
                                  `enter`, `escape`, `ctrl-n`, `shift-left`

Options:
  --hotkey COMBO      global hotkey that toggles the popup [default: alt+space]
                      examples: ctrl+alt+space, cmd+shift+k, alt+KeyP
  --no-hotkey         do not register a global hotkey
  --no-tray           do not create a tray icon
  --popup-kind KIND   auto, layer-shell, plain or popup [default: auto]
  --no-autohide       keep the popup open when it loses keyboard focus
  --open-popup        show the popup right after start
  --query TEXT        preload TEXT into the first popup
  --selftest          start, exercise every piece, print a report and exit
  -h, --help          print this help
";

/// Command-line options of the application itself.
#[derive(Clone, Debug)]
pub struct Options {
    pub hotkey: String,
    pub no_hotkey: bool,
    pub no_tray: bool,
    pub popup_kind: PopupKind,
    pub no_autohide: bool,
    pub open_popup: bool,
    pub query: Option<String>,
    pub selftest: bool,
}

/// Where a request came from; used for the log and the event counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Hotkey,
    Tray,
    Socket,
    MainWindow,
    Dock,
    Flag,
    Selftest,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Source::Hotkey => "global hotkey",
            Source::Tray => "tray menu",
            Source::Socket => "socket",
            Source::MainWindow => "main window",
            Source::Dock => "dock icon",
            Source::Flag => "command-line flag",
            Source::Selftest => "selftest",
        })
    }
}

/// Everything that reaches the UI thread from outside GPUI. Senders may live
/// on any thread; one task on the UI thread receives.
pub enum ShellEvent {
    TogglePopup(Source),
    ShowWindow(Source),
    Quit(Source),
    /// The asynchronous hotkey backend (the desktop portal) reported in.
    HotkeyStatus(Status),
    /// A line from the socket; the reply goes back to the socket thread.
    Ipc {
        command: String,
        reply: mpsc::Sender<String>,
    },
}

enum Invocation {
    Help,
    Run(Options),
    /// Send this line to the running instance.
    Command(String),
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Invocation, String> {
    let mut options = Options {
        hotkey: DEFAULT_HOTKEY.to_string(),
        no_hotkey: false,
        no_tray: false,
        popup_kind: PopupKind::Auto,
        no_autohide: false,
        open_popup: false,
        query: None,
        selftest: false,
    };

    let mut args = args.peekable();
    while let Some(argument) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        match argument.as_str() {
            "-h" | "--help" => return Ok(Invocation::Help),
            "--hotkey" => options.hotkey = value("--hotkey")?,
            "--no-hotkey" => options.no_hotkey = true,
            "--no-tray" => options.no_tray = true,
            "--popup-kind" => {
                let kind = value("--popup-kind")?;
                options.popup_kind = PopupKind::parse(&kind).ok_or_else(|| format!("unknown popup kind {kind:?}"))?;
            }
            "--no-autohide" => options.no_autohide = true,
            "--open-popup" => options.open_popup = true,
            "--query" => options.query = Some(value("--query")?),
            "--selftest" => options.selftest = true,
            "toggle-popup" | "show" | "close-window" | "status" | "quit" | "ping" => {
                return Ok(Invocation::Command(argument));
            }
            "type" | "key" => {
                let rest: Vec<String> = args.collect();
                if rest.is_empty() {
                    return Err(format!("{argument} needs an argument"));
                }
                return Ok(Invocation::Command(format!("{argument} {}", rest.join(" "))));
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Invocation::Run(options))
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Ok(Invocation::Help) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Invocation::Command(command)) => send_command(&command),
        Ok(Invocation::Run(options)) => run(options),
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Client mode: pass one command to the running instance.
fn send_command(command: &str) -> ExitCode {
    match ipc::send(command) {
        Ok(reply) => {
            print!("{reply}");
            if reply.starts_with("error:") { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Err(error) => {
            eprintln!("error: no running instance answers on {} ({error})", ipc::socket_path().display());
            ExitCode::FAILURE
        }
    }
}

fn run(options: Options) -> ExitCode {
    if ipc::instance_running() {
        let reply = ipc::send("show").unwrap_or_else(|error| format!("error: {error}\n"));
        eprint!("already running; asked the running instance to show its window: {reply}");
        if options.selftest {
            eprintln!("error: --selftest needs to be the only instance; run `ui-shell-spike quit` first");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    // The socket is bound before the UI starts so that a second launch finds
    // it as early as possible.
    let (events_sender, events_receiver) = async_channel::unbounded::<ShellEvent>();
    let ipc_status = match ipc::listen(events_sender.clone()) {
        Ok(path) => Status::Ok(format!("listening on {}", path.display())),
        Err(error) => Status::Failed(format!("cannot bind {}: {error}", ipc::socket_path().display())),
    };

    // `Explicit`: closing the last window never quits, on any platform. The
    // popup is itself a window that opens and closes all the time.
    let application =
        Application::with_platform(gpui_platform::current_platform(false)).with_quit_mode(QuitMode::Explicit);

    // macOS: a click on the Dock icon while no window is open.
    application.on_reopen(|cx| {
        if cx.has_global::<Shell>() {
            shell::show_main_window(Source::Dock, cx);
        }
    });

    application.run(move |cx: &mut App| {
        cx.set_global(Shell::new(options.clone()));
        text_input::bind_keys(cx);
        popup::bind_keys(cx);
        shell::bind_keys(cx);
        cx.global_mut::<Shell>().report.ipc = ipc_status;

        shell::open_main_window(cx);
        cx.activate(true);

        let (hotkey_status, hotkey_handle) = if options.no_hotkey {
            (Status::Disabled, None)
        } else {
            hotkey::init(&options.hotkey, events_sender.clone(), cx)
        };
        let (tray_status, tray_handle) = if options.no_tray {
            (Status::Disabled, None)
        } else {
            match tray::init(events_sender.clone()) {
                Ok((handle, backend)) => (Status::Ok(backend), Some(handle)),
                Err(error) => (Status::Failed(error), None),
            }
        };
        let shell = cx.global_mut::<Shell>();
        shell.report.hotkey = hotkey_status;
        shell.report.tray = tray_status;
        shell.keep_alive(hotkey_handle, tray_handle);

        cx.on_window_closed(|cx, window_id| shell::window_closed(window_id, cx)).detach();

        // The one place where events from other threads enter GPUI. Waking
        // this task is what replaces an "event loop proxy": the channel's
        // waker schedules it on the main thread.
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Ok(event) = events_receiver.recv().await {
                cx.update(|cx| shell::handle_event(event, cx));
            }
        })
        .detach();

        if options.open_popup {
            let _ = shell::toggle_popup(Source::Flag, cx);
        }

        if options.selftest {
            cx.spawn(async move |cx: &mut AsyncApp| selftest(cx).await).detach();
        } else {
            eprint!("{}", shell::status_text(cx));
        }
    });

    ExitCode::SUCCESS
}

/// Exercises every piece once, prints the report to stdout and quits.
async fn selftest(cx: &mut AsyncApp) {
    let executor = cx.background_executor().clone();
    let pause = |milliseconds| executor.timer(Duration::from_millis(milliseconds));
    let note = |cx: &mut AsyncApp, text: String| {
        cx.update(|cx| cx.global_mut::<Shell>().report.notes.push(text));
    };

    // The Wayland hotkey backend answers asynchronously; give it time.
    for _ in 0..120 {
        let pending = cx.update(|cx| matches!(cx.global::<Shell>().report.hotkey, Status::Pending(_)));
        if !pending {
            break;
        }
        pause(100).await;
    }
    pause(500).await;

    let opened = cx.update(|cx| shell::toggle_popup(Source::Selftest, cx));
    pause(1500).await;
    let state = cx.update(shell::popup_state);
    note(cx, format!("popup opened: {opened:?}; after 1.5 s: {state}"));

    let typed = cx.update(|cx| shell::handle_command("type снег", cx));
    pause(300).await;
    let state = cx.update(shell::popup_state);
    note(cx, format!("typed \"снег\" ({typed}): {state}"));

    let reply = executor.spawn(async { ipc::send("ping") }).await;
    note(
        cx,
        match reply {
            Ok(reply) => format!("socket round trip: sent ping, got {:?}", reply.trim()),
            Err(error) => format!("socket round trip FAILED: {error}"),
        },
    );

    let dismissed = cx.update(|cx| shell::handle_command("key escape", cx));
    pause(300).await;
    let still_open = cx.update(shell::popup_is_open);
    note(cx, format!("Esc through the key dispatcher ({dismissed}): popup open afterwards: {still_open}"));

    cx.update(|cx| shell::close_main_window(cx));
    pause(1000).await;
    let windows = cx.update(|cx| cx.windows().len());
    note(cx, format!("main window closed; still running 1 s later with {windows} window(s) open"));

    let report = cx.update(shell::status_text);
    print!("{report}");
    cx.update(shell::quit);
}
