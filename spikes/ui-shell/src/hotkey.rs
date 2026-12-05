//! The global hotkey that toggles the popup.
//!
//! - macOS and X11: the `global-hotkey` crate (Carbon `RegisterEventHotKey`
//!   and an X11 key grab on a private thread).
//! - Wayland: the GlobalShortcuts interface of xdg-desktop-portal through
//!   `ashpd`. Compositors without it leave only the command line fallback
//!   (`ui-shell-spike toggle-popup` bound to a key in the compositor).

use gpui::App;

use crate::ShellEvent;
use crate::report::Status;

/// Keeps the registration alive; dropping it unregisters the hotkey.
pub struct HotkeyHandle {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    _manager: global_hotkey::GlobalHotKeyManager,
}

/// Registers `combo` (for example `alt+space`) and reports how it went.
///
/// On Wayland the answer comes later: the returned status is `Pending` and a
/// [`ShellEvent::HotkeyStatus`] follows.
///
/// Must run on the main thread: the macOS backend installs a Carbon event
/// handler on the application event target.
pub fn init(combo: &str, events: async_channel::Sender<ShellEvent>, cx: &mut App) -> (Status, Option<HotkeyHandle>) {
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "Wayland" {
        use gpui::AppContext as _;

        let executor = cx.background_executor().clone();
        cx.background_spawn(portal::run(combo.to_string(), events, executor)).detach();
        return (
            Status::Pending(
                "asked xdg-desktop-portal GlobalShortcuts, no answer yet \
                 (the desktop may be showing a confirmation dialog)"
                    .to_string(),
            ),
            None,
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let _ = cx;
        match native::register(combo, events) {
            Ok(manager) => (
                Status::Ok(format!("{combo} registered through global-hotkey")),
                Some(HotkeyHandle { _manager: manager }),
            ),
            Err(error) => (Status::Failed(error), None),
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (combo, events, cx);
        (Status::Failed("no global hotkey backend for this platform".to_string()), None)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod native {
    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    use crate::{ShellEvent, Source};

    pub fn register(combo: &str, events: async_channel::Sender<ShellEvent>) -> Result<GlobalHotKeyManager, String> {
        let hotkey: HotKey = combo.parse().map_err(|error| format!("cannot parse hotkey {combo:?}: {error}"))?;
        let manager =
            GlobalHotKeyManager::new().map_err(|error| format!("cannot create the hotkey manager: {error}"))?;
        manager.register(hotkey).map_err(|error| format!("cannot register {combo}: {error}"))?;

        // The handler runs on whichever thread the backend delivers events
        // on (the main thread on macOS, a private thread on X11); sending to
        // the channel wakes the GPUI task that owns the receiving end.
        let id = hotkey.id();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.id == id && event.state == HotKeyState::Pressed {
                let _ = events.try_send(ShellEvent::TogglePopup(Source::Hotkey));
            }
        }));

        Ok(manager)
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use std::time::Duration;

    use ashpd::desktop::CreateSessionOptions;
    use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
    use futures_util::StreamExt as _;
    use futures_util::future::{Either, select};
    use gpui::BackgroundExecutor;

    use crate::report::Status;
    use crate::shell::APP_ID;
    use crate::{ShellEvent, Source};

    const SHORTCUT_ID: &str = "toggle-search";
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

    /// Binds the shortcut and forwards activations until the channel closes.
    pub async fn run(combo: String, events: async_channel::Sender<ShellEvent>, executor: BackgroundExecutor) {
        let status = |status| ShellEvent::HotkeyStatus(status);

        // Portals identify host (non-sandboxed) applications by an ID that
        // has to be registered first and needs a matching .desktop file.
        // Failure is expected for a spike that is not installed; some portal
        // backends refuse to bind shortcuts without it.
        let registration = match APP_ID.parse() {
            Ok(app_id) => ashpd::register_host_app(app_id).await.map_err(|error| error.to_string()),
            Err(_) => Err("invalid application id".to_string()),
        };
        let registration_note = match registration {
            Ok(()) => format!("host app id {APP_ID} registered"),
            Err(error) => format!("host app id not registered: {error}"),
        };

        let connect = Box::pin(connect());
        let timeout = executor.timer(CONNECT_TIMEOUT);
        let (portal, session) = match select(connect, timeout).await {
            Either::Left((Ok(connected), _)) => connected,
            Either::Left((Err(error), _)) => {
                let _ = events
                    .send(status(Status::Failed(format!("xdg-desktop-portal GlobalShortcuts unavailable: {error}"))))
                    .await;
                return;
            }
            Either::Right(_) => {
                let _ = events
                    .send(status(Status::Failed(format!(
                        "xdg-desktop-portal did not answer in {} s",
                        CONNECT_TIMEOUT.as_secs()
                    ))))
                    .await;
                return;
            }
        };

        let trigger = xdg_trigger(&combo);
        let shortcut = NewShortcut::new(SHORTCUT_ID, "Toggle the search popup").preferred_trigger(trigger.as_str());
        let bound = async {
            portal.bind_shortcuts(&session, &[shortcut], None, BindShortcutsOptions::default()).await?.response()
        }
        .await;
        let description = match bound {
            Ok(bound) => {
                let triggers: Vec<String> = bound
                    .shortcuts()
                    .iter()
                    .map(|shortcut| format!("{}={:?}", shortcut.id(), shortcut.trigger_description()))
                    .collect();
                format!(
                    "bound through xdg-desktop-portal GlobalShortcuts v{}, asked for {trigger}, \
                     got [{}] ({registration_note})",
                    portal.version(),
                    triggers.join(", ")
                )
            }
            Err(error) => {
                let _ = events
                    .send(status(Status::Failed(format!(
                        "portal refused to bind the shortcut: {error} ({registration_note})"
                    ))))
                    .await;
                return;
            }
        };

        let mut activations = match portal.receive_activated().await {
            Ok(stream) => Box::pin(stream),
            Err(error) => {
                let _ =
                    events.send(status(Status::Failed(format!("cannot listen for portal activations: {error}")))).await;
                return;
            }
        };
        if events.send(status(Status::Ok(description))).await.is_err() {
            return;
        }

        while let Some(activation) = activations.next().await {
            if activation.shortcut_id() == SHORTCUT_ID
                && events.send(ShellEvent::TogglePopup(Source::Hotkey)).await.is_err()
            {
                break;
            }
        }
        // The session must outlive the loop: closing it unbinds the shortcut.
        drop(session);
    }

    async fn connect() -> Result<(GlobalShortcuts, ashpd::desktop::Session<GlobalShortcuts>), ashpd::Error> {
        let portal = GlobalShortcuts::new().await?;
        let session = portal.create_session(CreateSessionOptions::default()).await?;
        Ok((portal, session))
    }

    /// Converts `alt+space` to the trigger syntax of the XDG shortcuts
    /// specification (`ALT+space`): modifiers in capitals, then an xkb keysym
    /// name. Only the common modifier names are translated.
    pub fn xdg_trigger(combo: &str) -> String {
        combo
            .split('+')
            .map(|token| {
                let token = token.trim();
                match token.to_ascii_lowercase().as_str() {
                    "ctrl" | "control" => "CTRL".to_string(),
                    "alt" | "option" => "ALT".to_string(),
                    "shift" => "SHIFT".to_string(),
                    "super" | "cmd" | "command" | "meta" => "LOGO".to_string(),
                    key if key.len() == 1 => key.to_string(),
                    key => match key {
                        "space" => "space".to_string(),
                        "enter" | "return" => "Return".to_string(),
                        "tab" => "Tab".to_string(),
                        "escape" | "esc" => "Escape".to_string(),
                        _ => token.to_string(),
                    },
                }
            })
            .collect::<Vec<_>>()
            .join("+")
    }
}
