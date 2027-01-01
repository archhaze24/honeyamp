//! The look of honeyamp: theme, fonts, icons and the GPUI components of its windows.
//!
//! The crate draws and animates; it plays nothing and reads no library. Every
//! component is fed plain data and reports what the user did, through events of its
//! entity or through callbacks.
//!
//! Call [`init`] once at startup. Views that hold state ([`album_grid::AlbumGrid`],
//! [`lyrics::LyricsView`], [`lyrics_screen::LyricsScreen`], [`queue::QueueView`],
//! [`player_bar::PlayerBar`], [`shell::Shell`], [`search_popup::SearchPopup`],
//! [`text_input::TextInput`]) are
//! GPUI entities; the smaller pieces are elements built on the spot.
//!
//! Colours follow the playing cover through [`theme::Theme`], and everything that
//! moves reads one clock, [`motion::Clock`], which can be slowed down for review and
//! told to reduce motion. A window that shows nothing moving draws no frames.
//! [`debug`] has the switches for looking at animations: slow motion and frame times.
//!
//! Three rules for the application around the components:
//! - Views and elements of its own take the theme's colours from
//!   [`theme::Frame::begin`] or [`controls::palette`], so that they follow a change of
//!   tint to its end.
//! - Covers and other images are `Arc<RenderImage>`s that may be shared freely; the
//!   [`images::ImageStore`] frees an image's texture once nobody but the store holds
//!   it. Images the application draws itself are registered with
//!   [`images::ImageStore::track`].
//! - Albums, queue entries and search results are named by ids the application
//!   chooses ([`album_grid::AlbumKey`], [`queue::QueueAlbum::id`],
//!   [`search_popup::SearchRow::id`]), never by their place in a list.

#![warn(missing_docs)]

use std::borrow::Cow;

use gpui::{App, Application};

mod scale;
mod soft_shadow;
pub use scale::{factor as ui_scale, set_ui_scale};

pub mod album_grid;
pub mod backdrop;
mod clock_text;
pub mod command_line;
pub mod command_palette;
pub mod confirm_card;
pub mod context_menu;
pub mod controls;
pub mod debug;
pub mod fades;
pub mod format;
pub mod highlight;
pub mod icon;
pub mod images;
pub mod keyboard_cursor;
pub mod letter_index;
pub mod loading;
mod lyric_text;
pub mod lyrics;
pub mod lyrics_screen;
pub mod lyrics_visual;
pub mod marquee;
pub mod menu_scroll;
pub mod motion;
pub mod now_playing;
pub mod player_bar;
pub mod playing_bars;
mod pointer;
pub mod power;
pub mod queue;
pub mod scrollbar;
pub mod search_popup;
pub mod shell;
pub mod sized;
pub mod spectrum;
pub mod task_chip;
pub mod text_input;
pub mod theme;
pub mod tint;
pub mod toast;
pub mod waveform;
pub mod which_key;

/// Prepares an application for the components of this crate: registers the bundled
/// fonts, installs the [`theme::Theme`] and the [`motion::Clock`], and binds the
/// editing keys of text fields. Call it once, before opening a window.
pub fn init(cx: &mut App) {
    let fonts: [&'static [u8]; 4] = [
        include_bytes!("../assets/fonts/inter/Inter-Regular.ttf"),
        include_bytes!("../assets/fonts/inter/Inter-SemiBold.ttf"),
        include_bytes!("../assets/fonts/inter/Inter-Bold.ttf"),
        include_bytes!("../assets/fonts/inter/InterDisplay-Bold.ttf"),
    ];
    // A font that fails to load leaves the system's fallback in place.
    let _ = cx.text_system().add_fonts(fonts.into_iter().map(Cow::Borrowed).collect());
    cx.set_global(images::ImageStore::default());
    cx.on_window_closed(images::ImageStore::window_closed).detach();
    cx.set_global(motion::Clock::new());
    cx.set_global(theme::Theme::default());
    text_input::bind_keys(cx);
}

/// A GPUI application on the platform this binary was built for.
pub fn application() -> Application {
    scale::application()
}
