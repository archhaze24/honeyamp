//! What only macOS has, through AppKit and the MediaPlayer framework.
//!
//! These modules use AppKit with the native handles from GPUI and `tray-icon`.
//!
//! - [`application`]: bringing all windows to the front, and stepping back from the
//!   front before leaving the Dock.
//! - [`chrome`]: bare panels and the safe area of a fullscreen display.
//! - [`panel_swipe`]: trackpad gestures that open and close the side panels.
//! - [`status_item`]: where the menu bar icon is on the screen.
//! - [`now_playing`]: the media keys and the Now Playing widget.
//! - [`login_items`]: whether the system lets the login item run.
//! - [`power_source`]: mains power or the battery.

pub(crate) mod application;
pub(crate) mod chrome;
pub(crate) mod file_clipboard;
pub(crate) mod fullscreen;
pub(crate) mod login_items;
pub(crate) mod now_playing;
pub(crate) mod panel_swipe;
pub(crate) mod power_source;
pub(crate) mod status_item;
