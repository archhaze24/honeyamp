//! What only macOS has, through AppKit and the MediaPlayer framework.
//!
//! These modules use plain data and the raw handles GPUI and `tray-icon` hand out,
//! never GPUI itself, so that they can be checked for macOS on their own.
//!
//! - [`application`]: the About panel and bringing all windows to the front.
//! - [`chrome`]: windows that float as bare panels, without a frame or the system's
//!   shadow.
//! - [`status_item`]: where the menu bar icon is on the screen.
//! - [`now_playing`]: the media keys and the Now Playing widget.

pub(crate) mod application;
pub(crate) mod chrome;
pub(crate) mod now_playing;
pub(crate) mod status_item;
