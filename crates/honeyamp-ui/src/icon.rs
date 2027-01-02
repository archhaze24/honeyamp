//! The icons of the interface, compiled into the binary.
//!
//! Outline icons come from Lucide; the solid transport glyphs are drawn for this
//! project. Sources and licenses are listed in `assets/README.md`.

use gpui::{Hsla, Styled, Svg, px, svg};

/// An icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    /// Start playback.
    Play,
    /// Pause playback.
    Pause,
    /// Previous track.
    Previous,
    /// Next track.
    Next,
    /// Three bars: the marker of the playing track.
    Playing,
    /// A local music folder.
    Folder,
    /// An ordered list of items.
    List,
    /// A magnifying glass.
    Search,
    /// An arrow leaving a box: a link that opens elsewhere.
    Link,
    /// A window with its left panel marked.
    PanelLeft,
    /// A window with its right panel marked.
    PanelRight,
    /// A loudspeaker.
    Volume,
    /// Equalizer sliders for the Sound window.
    Sound,
    /// A muted loudspeaker.
    Muted,
    /// The Return key.
    Enter,
    /// The Shift key.
    Shift,
    /// An arrow pointing up.
    ArrowUp,
    /// An arrow pointing down.
    ArrowDown,
    /// Reload the current content.
    Refresh,
    /// Stop a download.
    Stop,
    /// A cross.
    Close,
    /// Add to the queue.
    Add,
    /// Close a borderless window.
    WindowClose,
    /// Minimize a borderless window.
    WindowMinimize,
    /// Leave borderless full screen.
    WindowFullscreen,
    /// Something folded open: a chevron pointing down.
    ChevronDown,
    /// Something folded shut: a chevron pointing right.
    ChevronRight,
    /// A triangle with an exclamation mark: something worth a look.
    Warning,
}

impl Icon {
    /// The SVG source of the icon.
    pub fn svg(self) -> &'static [u8] {
        match self {
            Icon::Play => include_bytes!("../assets/icons/honeyamp/play.svg"),
            Icon::Pause => include_bytes!("../assets/icons/honeyamp/pause.svg"),
            Icon::Previous => include_bytes!("../assets/icons/honeyamp/previous.svg"),
            Icon::Next => include_bytes!("../assets/icons/honeyamp/next.svg"),
            Icon::Playing => include_bytes!("../assets/icons/honeyamp/playing.svg"),
            Icon::Folder => include_bytes!("../assets/icons/honeyamp/folder.svg"),
            Icon::List => include_bytes!("../assets/icons/honeyamp/list.svg"),
            Icon::Search => include_bytes!("../assets/icons/lucide/search.svg"),
            Icon::Link => include_bytes!("../assets/icons/lucide/external-link.svg"),
            Icon::PanelLeft => include_bytes!("../assets/icons/lucide/panel-left.svg"),
            Icon::PanelRight => include_bytes!("../assets/icons/lucide/panel-right.svg"),
            Icon::Muted => include_bytes!("../assets/icons/honeyamp/muted.svg"),
            Icon::Volume => include_bytes!("../assets/icons/lucide/volume-2.svg"),
            Icon::Sound => include_bytes!("../assets/icons/honeyamp/sound.svg"),
            Icon::Enter => include_bytes!("../assets/icons/lucide/corner-down-left.svg"),
            Icon::Shift => include_bytes!("../assets/icons/lucide/arrow-big-up.svg"),
            Icon::ArrowUp => include_bytes!("../assets/icons/lucide/arrow-up.svg"),
            Icon::ArrowDown => include_bytes!("../assets/icons/lucide/arrow-down.svg"),
            Icon::Refresh => include_bytes!("../assets/icons/honeyamp/refresh.svg"),
            Icon::Stop => include_bytes!("../assets/icons/honeyamp/stop.svg"),
            Icon::Close => include_bytes!("../assets/icons/lucide/x.svg"),
            Icon::Add => include_bytes!("../assets/icons/honeyamp/add.svg"),
            Icon::WindowClose => include_bytes!("../assets/icons/honeyamp/window-close.svg"),
            Icon::WindowMinimize => include_bytes!("../assets/icons/honeyamp/window-minimize.svg"),
            Icon::WindowFullscreen => include_bytes!("../assets/icons/honeyamp/window-fullscreen.svg"),
            Icon::ChevronDown => include_bytes!("../assets/icons/lucide/chevron-down.svg"),
            Icon::ChevronRight => include_bytes!("../assets/icons/lucide/chevron-right.svg"),
            Icon::Warning => include_bytes!("../assets/icons/lucide/triangle-alert.svg"),
        }
    }
}

/// A square icon element of the given size and colour.
pub fn icon(icon: Icon, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().data(icon.svg()).size(px(size)).flex_none().text_color(color)
}
