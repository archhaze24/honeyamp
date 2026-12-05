//! What initialized and what did not: shown in the main window, printed by
//! `--selftest` and returned by the `status` command.

use std::fmt;

use gpui::App;

/// State of one piece of the shell.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Not attempted yet.
    NotStarted,
    /// Switched off by a command-line flag.
    Disabled,
    /// Waiting for an answer from outside the process (the desktop portal).
    Pending(String),
    Ok(String),
    Failed(String),
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Status::NotStarted => write!(f, "not started"),
            Status::Disabled => write!(f, "disabled by flag"),
            Status::Pending(detail) => write!(f, "PENDING: {detail}"),
            Status::Ok(detail) => write!(f, "OK: {detail}"),
            Status::Failed(detail) => write!(f, "FAILED: {detail}"),
        }
    }
}

/// Everything the spike knows about itself.
pub struct Report {
    pub main_window: Status,
    /// Result of the latest attempt to open the popup, with the window kind used.
    pub popup: Status,
    /// Every window kind tried for the popup, in order, with its outcome.
    pub popup_attempts: Vec<String>,
    pub hotkey: Status,
    pub tray: Status,
    pub ipc: Status,
    pub hotkey_events: u32,
    pub tray_events: u32,
    pub ipc_commands: u32,
    pub popup_opens: u32,
    /// Extra lines appended by `--selftest`.
    pub notes: Vec<String>,
}

impl Report {
    pub fn new() -> Self {
        Self {
            main_window: Status::NotStarted,
            popup: Status::NotStarted,
            popup_attempts: Vec::new(),
            hotkey: Status::NotStarted,
            tray: Status::NotStarted,
            ipc: Status::NotStarted,
            hotkey_events: 0,
            tray_events: 0,
            ipc_commands: 0,
            popup_opens: 0,
            notes: Vec::new(),
        }
    }

    /// The lines shown in the main window.
    pub fn summary_lines(&self) -> Vec<String> {
        vec![
            format!("hotkey: {} (events: {})", self.hotkey, self.hotkey_events),
            format!("tray: {} (menu events: {})", self.tray, self.tray_events),
            format!("socket: {} (commands: {})", self.ipc, self.ipc_commands),
            format!("popup: {} (opened: {})", self.popup, self.popup_opens),
        ]
    }

    /// The full pasteable report.
    pub fn render(&self, cx: &App) -> String {
        let mut out = String::new();
        let mut line = |text: String| {
            out.push_str(&text);
            out.push('\n');
        };

        line("== ui-shell-spike report ==".to_string());
        line(format!("platform: {}", platform_description(cx)));
        for display in cx.displays() {
            let bounds = display.bounds();
            line(format!(
                "display: {:?} {}x{} at {},{}",
                display.id(),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
            ));
        }
        line(format!("main window: {}", self.main_window));
        line(format!("popup: {}", self.popup));
        for attempt in &self.popup_attempts {
            line(format!("  popup attempt: {attempt}"));
        }
        line(format!("global hotkey: {}", self.hotkey));
        line(format!("tray icon: {}", self.tray));
        line(format!("single-instance socket: {}", self.ipc));
        line(format!(
            "events: hotkey={} tray={} socket={} popup-opens={}",
            self.hotkey_events, self.tray_events, self.ipc_commands, self.popup_opens
        ));
        for note in &self.notes {
            line(format!("selftest: {note}"));
        }
        out
    }
}

fn platform_description(cx: &App) -> String {
    let mut parts = vec![format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)];
    if let Some(version) = os_version() {
        parts.push(version);
    }
    let compositor = cx.compositor_name();
    if !compositor.is_empty() {
        parts.push(format!("windowing={compositor}"));
    }
    for variable in ["XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"] {
        if let Ok(value) = std::env::var(variable) {
            parts.push(format!("{variable}={value}"));
        }
    }
    parts.join(", ")
}

#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    let output = std::process::Command::new("sw_vers").arg("-productVersion").output().ok()?;
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!version.is_empty()).then(|| format!("macOS {version}"))
}

#[cfg(not(target_os = "macos"))]
fn os_version() -> Option<String> {
    None
}
