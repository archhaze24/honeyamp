//! The main window's AppKit chrome across GPUI's same-Space fullscreen transition.

mod hover;

use std::cell::RefCell;

use gpui::{AnyWindowHandle, App, AsyncApp, Global, Pixels, Point, Subscription, Window};
use honeyamp_core::command::Command;
use honeyamp_core::config::FullscreenMode;
use honeyamp_ui::shell::{BORDERLESS_TOP_CLEARANCE, Notch};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSButton, NSEventModifierFlags, NSResponder, NSWindow, NSWindowButton,
    NSWindowDidBecomeKeyNotification, NSWindowDidExitFullScreenNotification, NSWindowStyleMask,
    NSWindowTitleVisibility,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObject, NSPoint};

use super::chrome::{appkit_window, has_notch};
use crate::app;
use crate::dispatch::{self, Action, Origin};
use crate::platform::window_state;

pub(crate) enum ExitAction {
    Close,
    Minimize,
}

struct MainWindowChrome {
    green: Retained<GreenButton>,
    borderless: RefCell<Borderless>,
    _closed: Subscription,
}

impl Global for MainWindowChrome {}

impl Drop for MainWindowChrome {
    fn drop(&mut self) {
        self.borderless.get_mut().buttons.take();
        self.green.restore_action();
        // SAFETY: this is the observer registered by install, and both run on the main thread.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&self.green) };
    }
}

#[derive(Default)]
struct Borderless {
    saved: Option<WindowedChrome>,
    buttons: Option<WindowButtons>,
    pending: bool,
    after_exit: Option<ExitAction>,
}

/// Installs the green button action for this main window and for rebuilt AppKit chrome.
pub(crate) fn install(window: &Window, cx: &mut App, traffic_lights: Option<Point<Pixels>>) {
    let Some(native) = appkit_window(window) else { return };
    let handle = window.window_handle();
    let green = GreenButton::new(
        native.mtm(),
        GreenButtonState { window: handle, app: cx.to_async(), traffic_lights, original: RefCell::default() },
    );
    green.attach(&native);
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: this observer implements the one-argument selector and these AppKit
    // notifications are sent on the main thread for the given NSWindow.
    unsafe {
        for name in [NSWindowDidBecomeKeyNotification, NSWindowDidExitFullScreenNotification] {
            center.addObserver_selector_name_object(&green, sel!(honeyampChromeChanged:), Some(name), Some(&native));
        }
    }
    let closed = cx.on_window_closed(|cx, id| {
        if cx.try_global::<MainWindowChrome>().is_some_and(|chrome| chrome.green.ivars().window.window_id() == id) {
            cx.remove_global::<MainWindowChrome>();
        }
    });
    cx.set_global(MainWindowChrome { green, borderless: RefCell::default(), _closed: closed });
}

fn main_chrome<'a>(window: &Window, cx: &'a App) -> Option<&'a MainWindowChrome> {
    cx.try_global::<MainWindowChrome>()
        .filter(|chrome| chrome.green.ivars().window.window_id() == window.window_handle().window_id())
}

pub(crate) fn uses_borderless(window: &Window, cx: &App) -> bool {
    in_borderless_transition(window, cx)
        || match app::state(cx).config.appearance.fullscreen {
            FullscreenMode::Auto => has_notch(window),
            FullscreenMode::Borderless => true,
            FullscreenMode::Native => false,
        }
}

fn in_borderless_transition(window: &Window, cx: &App) -> bool {
    window.is_simple_fullscreen() || main_chrome(window, cx).is_some_and(|chrome| chrome.borderless.borrow().pending)
}

pub(crate) fn toggle_borderless(window: &Window, cx: &App) {
    if let Some(chrome) = main_chrome(window, cx) {
        change_borderless(window, cx, chrome, None);
    } else {
        window.toggle_simple_fullscreen();
    }
}

/// Takes ownership of a terminal action while the main window is in or entering borderless fullscreen.
pub(crate) fn after_borderless_exit(window: &Window, cx: &App, action: ExitAction) -> bool {
    let Some(chrome) = main_chrome(window, cx) else { return false };
    if !window.is_simple_fullscreen() && !chrome.borderless.borrow().pending {
        return false;
    }
    change_borderless(window, cx, chrome, Some(action));
    true
}

fn change_borderless(window: &Window, cx: &App, chrome: &MainWindowChrome, action: Option<ExitAction>) {
    let was_borderless = window.is_simple_fullscreen();
    let remember_borderless = {
        let mut state = chrome.borderless.borrow_mut();
        state.after_exit = state.after_exit.take().or(action);
        if state.pending {
            return;
        }
        if !was_borderless {
            state.saved = appkit_window(window).map(|native| WindowedChrome::capture(&native));
        }
        state.pending = true;
        was_borderless && matches!(state.after_exit, Some(ExitAction::Close))
    };
    // Close needs titled AppKit chrome, but reopening should restore the mode in use at close.
    let closing_frame = if remember_borderless { window_state::current_frame(window, cx) } else { None };

    // Remove our subviews before AppKit rebuilds the native title bar.
    let old = chrome.borderless.borrow_mut().buttons.take();
    drop(old);
    window.toggle_simple_fullscreen();
    // GPUI 1.30.2 queues the entire style, frame and responder change on the
    // same serial AppKit main queue. This runs after it even without a resize or draw.
    window
        .spawn(cx, async move |cx| {
            cx.update(|window, cx| {
                let Some(chrome) = main_chrome(window, cx) else { return };
                let is_borderless = window.is_simple_fullscreen();
                let (saved, after_exit) = {
                    let mut state = chrome.borderless.borrow_mut();
                    state.pending = false;
                    let saved = if is_borderless { None } else { state.saved.take() };
                    (saved, state.after_exit.take())
                };
                if is_borderless {
                    if let Some(native) = appkit_window(window) {
                        let buttons = WindowButtons::install(&native, &chrome.green);
                        chrome.borderless.borrow_mut().buttons = buttons;
                    }
                    window.refresh();
                    if !was_borderless && after_exit.is_some() {
                        // A close or minimize arrived before the entry task completed.
                        change_borderless(window, cx, chrome, after_exit);
                    }
                    return;
                }

                if let Some(native) = appkit_window(window)
                    && !window.is_fullscreen()
                {
                    if let Some(saved) = saved {
                        saved.restore(&native);
                    }
                    chrome.green.layout_and_attach(window, &native);
                }
                window.refresh();
                match after_exit {
                    Some(ExitAction::Close) => {
                        if let Some(frame) = closing_frame {
                            window_state::remember_frame(frame, cx);
                        } else {
                            window_state::remember(window, cx);
                        }
                        window.remove_window();
                    }
                    Some(ExitAction::Minimize) => window.minimize_window(),
                    None => {}
                }
            })
            .ok();
        })
        .detach();
}

/// Standard AppKit controls above the Metal view. Never move the original
/// title-bar buttons: AppKit may recreate them on either style change.
struct WindowButtons {
    controls: [Retained<NSButton>; 3],
    hover: Option<hover::Symbols>,
}

impl WindowButtons {
    fn install(native: &NSWindow, target: &GreenButton) -> Option<Self> {
        let content = native.contentView()?;
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        let make = |kind| NSWindow::standardWindowButton_forStyleMask(kind, style, native.mtm());
        let mut buttons = Self {
            controls: [
                make(NSWindowButton::CloseButton)?,
                make(NSWindowButton::MiniaturizeButton)?,
                make(NSWindowButton::ZoomButton)?,
            ],
            hover: None,
        };
        for button in &buttons.controls {
            let size = button.frame().size;
            if size.width <= 0.0 || size.height <= 0.0 {
                return None;
            }
            // SAFETY: the target implements this selector for an NSButton sender.
            unsafe {
                button.setTarget(Some(target));
                button.setAction(Some(sel!(honeyampBorderlessButtonPressed:)));
            }
            content.addSubview(button);
            button.setEnabled(true);
            if button.window().is_none() || button.isHidden() || !button.isEnabled() {
                return None;
            }
        }
        buttons.hover = hover::Symbols::install(&content);
        Some(buttons)
    }
}

impl Drop for WindowButtons {
    fn drop(&mut self) {
        self.hover.take();
        for button in &self.controls {
            button.removeFromSuperview();
        }
    }
}

/// Keep the native controls centred on the same row as the sidebar toggles,
/// including after a display change. No AppKit writes on unchanged frames.
pub(crate) fn layout_buttons(window: &Window, cx: &App, notch: Option<Notch>) -> bool {
    if !window.is_simple_fullscreen() {
        return false;
    }
    let Some(chrome) = main_chrome(window, cx) else { return false };
    let state = chrome.borderless.borrow();
    let Some(buttons) = &state.buttons else { return false };
    let Some(content) = appkit_window(window).and_then(|native| native.contentView()) else { return false };
    let top = notch.map_or(BORDERLESS_TOP_CLEARANCE, Notch::controls_top);
    let centre = f64::from(top + honeyamp_ui::theme::size::TITLE_BAR / 2.0);
    let y = if content.isFlipped() { centre } else { content.bounds().size.height - centre };
    let centres = match state.saved.as_ref().and_then(|saved| saved.button_centres) {
        Some(centres) => centres,
        None => {
            // A window opened straight into fullscreen may have no laid-out title bar yet.
            let Some(position) = chrome.green.ivars().traffic_lights else { return false };
            let first = f64::from(f32::from(position.x)) + buttons.controls[0].frame().size.width / 2.0;
            [first, first + 20.0, first + 40.0]
        }
    };
    for (button, x) in buttons.controls.iter().zip(centres) {
        let frame = button.frame();
        let origin = NSPoint::new(x - frame.size.width / 2.0, y - frame.size.height / 2.0);
        if frame.origin != origin {
            button.setFrameOrigin(origin);
        }
    }
    if let Some(hover) = &buttons.hover {
        hover.layout(centres, y);
    }
    true
}

struct WindowedChrome {
    button_centres: Option<[f64; 3]>,
    title_visibility: NSWindowTitleVisibility,
    transparent_titlebar: bool,
    responder: Option<Weak<NSResponder>>,
}

impl WindowedChrome {
    /// Measure before AppKit removes the title bar. The sidebar toggle keeps
    /// the same inset from the content view in both modes.
    fn button_centres(window: &NSWindow) -> Option<[f64; 3]> {
        let content = window.contentView()?;
        let centre = |kind| {
            let button = window.standardWindowButton(kind)?;
            let rect = button.convertRect_toView(button.bounds(), Some(&content));
            let x = rect.origin.x + rect.size.width / 2.0;
            (rect.size.width > 0.0 && x.is_finite() && x > 0.0).then_some(x)
        };
        let close = centre(NSWindowButton::CloseButton)?;
        let minimize = centre(NSWindowButton::MiniaturizeButton)?;
        let zoom = centre(NSWindowButton::ZoomButton)?;
        (close < minimize && minimize < zoom).then_some([close, minimize, zoom])
    }

    fn capture(window: &NSWindow) -> Self {
        Self {
            button_centres: Self::button_centres(window),
            title_visibility: window.titleVisibility(),
            transparent_titlebar: window.titlebarAppearsTransparent(),
            responder: window.firstResponder().as_deref().map(Weak::new),
        }
    }

    fn restore(self, window: &NSWindow) {
        if window.titleVisibility() != self.title_visibility {
            window.setTitleVisibility(self.title_visibility);
        }
        if window.titlebarAppearsTransparent() != self.transparent_titlebar {
            window.setTitlebarAppearsTransparent(self.transparent_titlebar);
        }
        if let Some(responder) = self.responder.and_then(|responder| responder.load()) {
            window.makeFirstResponder(Some(&responder));
        }
    }
}

struct GreenButtonState {
    window: AnyWindowHandle,
    app: AsyncApp,
    traffic_lights: Option<Point<Pixels>>,
    original: RefCell<Option<GreenAction>>,
}

struct GreenAction {
    button: Weak<NSButton>,
    target: Option<Weak<AnyObject>>,
    action: Sel,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements. This target receives
    // AppKit button actions and window notifications on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = GreenButtonState]
    struct GreenButton;

    impl GreenButton {
        #[unsafe(method(honeyampBorderlessButtonPressed:))]
        fn borderless_pressed(&self, sender: &NSButton) {
            let state = self.ivars();
            state.window.update(&mut state.app.clone(), |_, window, cx| {
                let Some(chrome) = main_chrome(window, cx) else { return };
                let transition = chrome.borderless.borrow();
                let Some(buttons) = &transition.buttons else { return };
                let Some(index) = buttons.controls.iter().position(|button| std::ptr::eq(&**button, sender)) else { return };
                let command = [Command::CloseWindow, Command::Minimize, Command::ToggleFullscreen][index].clone();
                drop(transition);
                dispatch::post(Action::Command(command), Origin::Window, cx);
            }).ok();
        }

        #[unsafe(method(honeyampGreenButtonPressed:))]
        fn pressed(&self, sender: &NSButton) {
            let app = NSApplication::sharedApplication(self.mtm());
            let option = app.currentEvent().is_some_and(|event| event.modifierFlags().contains(NSEventModifierFlags::Option));
            let state = self.ivars();
            if !option
                && state.window.update(&mut state.app.clone(), |_, window, cx| {
                    if window.is_fullscreen() || !uses_borderless(window, cx) {
                        return false;
                    }
                    toggle_borderless(window, cx);
                    true
                }).unwrap_or(false)
            {
                return;
            }

            // Use the target and action AppKit assigned, with the original sender
            // and current event. Calling performClick here would invoke us again.
            let original = state.original.borrow().as_ref().map(|original| {
                (original.action, original.target.as_ref().and_then(Weak::load))
            });
            if let Some((action, target)) = original {
                // SAFETY: the target, selector and sender came from this standard NSButton.
                unsafe { app.sendAction_to_from(action, target.as_deref(), Some(sender)) };
            }
        }

        #[unsafe(method(honeyampChromeChanged:))]
        fn chrome_changed(&self, _notification: &NSNotification) {
            let state = self.ivars();
            let (mut cx, handle) = (state.app.clone(), state.window);
            state
                .app
                .foreground_executor()
                .spawn(async move {
                    handle.update(&mut cx, |_, window, cx| {
                        if !window.is_fullscreen()
                            && !in_borderless_transition(window, cx)
                            && let (Some(chrome), Some(native)) = (main_chrome(window, cx), appkit_window(window))
                        {
                            chrome.green.attach(&native);
                        }
                    }).ok();
                })
                .detach();
        }
    }
);

impl GreenButton {
    fn new(mtm: MainThreadMarker, state: GreenButtonState) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(state);
        // SAFETY: NSObject's default initializer has no additional requirements.
        unsafe { msg_send![super(this), init] }
    }

    fn owns_action(&self, button: &NSButton) -> bool {
        let target: &AnyObject = self;
        button.action() == Some(sel!(honeyampGreenButtonPressed:))
            && button.target().as_deref().is_some_and(|current| std::ptr::eq(current, target))
    }

    fn attach(&self, native: &NSWindow) {
        let Some(button) = native.standardWindowButton(NSWindowButton::ZoomButton) else { return };
        if self.owns_action(&button) {
            return;
        }
        self.restore_action();
        let Some(action) = button.action().filter(|action| *action != sel!(honeyampGreenButtonPressed:)) else {
            return;
        };
        *self.ivars().original.borrow_mut() =
            Some(GreenAction { button: Weak::new(&button), target: button.target().as_deref().map(Weak::new), action });
        // SAFETY: GreenButton implements this selector for an NSButton sender.
        unsafe {
            button.setTarget(Some(self));
            button.setAction(Some(sel!(honeyampGreenButtonPressed:)));
        }
    }

    fn restore_action(&self) {
        if let Some(original) = self.ivars().original.borrow_mut().take()
            && let Some(button) = original.button.load()
            && self.owns_action(&button)
        {
            let target = original.target.as_ref().and_then(Weak::load);
            // SAFETY: these are the captured target and action for this same button.
            unsafe {
                button.setTarget(target.as_deref());
                button.setAction(Some(original.action));
            }
        }
    }

    fn layout_and_attach(&self, window: &Window, native: &NSWindow) {
        if !native.styleMask().contains(NSWindowStyleMask::Titled) {
            return;
        }
        if let Some(position) = self.ivars().traffic_lights {
            // Finish laying out AppKit's rebuilt frame before GPUI reads the live
            // traffic lights and positions them for the title strip.
            if let Some(content) = native.contentView() {
                // SAFETY: content is a live AppKit view on the main thread.
                if let Some(frame) = unsafe { content.superview() } {
                    frame.layoutSubtreeIfNeeded();
                }
            }
            window.set_traffic_light_position(position);
        }
        self.attach(native);
    }
}
