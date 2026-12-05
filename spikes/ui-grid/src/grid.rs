//! The album grid: a hand-virtualized grid with a panel that opens inline.
//!
//! Layout is plain arithmetic. Rows have a fixed height, an open album adds a panel of
//! known height under its row, and every frame only the rows and panels that intersect
//! the viewport become elements, placed at absolute positions. Scrolling and the panel
//! animation are values interpolated here, per frame, because the positions of the rows
//! below a panel depend on them.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use futures::{StreamExt, channel::mpsc};
use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, ClickEvent, Context, FocusHandle, FontWeight, Hsla, ImageSource,
    KeyBinding, Keystroke, RenderImage, Rgba, ScrollDelta, ScrollEvent, SharedString, Window, actions, canvas, div,
    fill, img, point, prelude::*, px, rgb, rgba, size,
};

use crate::{
    Options,
    bench::Bench,
    library::{self, Album, Track},
    metrics::{self, FrameStats, Summary},
    thumbs::{Event, Job, Kind, Source, ThumbLoader},
};

// Grid geometry, in logical pixels.
const COVER: f32 = 160.0;
/// Space between a cover and its selection ring, and the ring itself.
const RING_GAP: f32 = 3.0;
const RING: f32 = 2.0;
const COVER_BLOCK: f32 = COVER + 2.0 * (RING_GAP + RING);
const TITLE_HEIGHT: f32 = 18.0;
const ARTIST_HEIGHT: f32 = 16.0;
const ROW_GAP: f32 = 14.0;
pub const ROW_HEIGHT: f32 = COVER_BLOCK + 2.0 + TITLE_HEIGHT + ARTIST_HEIGHT + ROW_GAP;
const MIN_CELL_WIDTH: f32 = COVER_BLOCK + 8.0;
const PAD_X: f32 = 12.0;
const PAD_TOP: f32 = 12.0;
const PAD_BOTTOM: f32 = 24.0;
const SCROLLBAR_SPACE: f32 = 8.0;
const CORNER: f32 = 4.0;

// Panel geometry.
const PANEL_PAD: f32 = 20.0;
const PANEL_COVER: f32 = 260.0;
const PANEL_TITLE_HEIGHT: f32 = 30.0;
const PANEL_SUBTITLE_HEIGHT: f32 = 22.0;
const PANEL_HEADER_GAP: f32 = 14.0;
const TRACK_LINE_HEIGHT: f32 = 24.0;

/// Thumbnails are stored at twice the logical cover size, for HiDPI displays.
const GRID_THUMB_PIXELS: u32 = (COVER * 2.0) as u32;
const LARGE_COVER_PIXELS: u32 = (PANEL_COVER * 2.0) as u32;
/// Rows beyond the viewport whose thumbnails are loaded ahead of time.
const PREFETCH_ROWS: usize = 2;

const PANEL_DURATION: Duration = Duration::from_millis(200);
const KEY_SCROLL_DURATION: Duration = Duration::from_millis(120);
const WHEEL_SCROLL_DURATION: Duration = Duration::from_millis(140);
const COVER_FADE: Duration = Duration::from_millis(140);
/// Distance scrolled per line on devices that report lines. GPUI's Wayland backend
/// reports three lines per wheel notch, which makes a notch about half a row.
const WHEEL_LINE: f32 = 40.0;
const HUD_REFRESH: Duration = Duration::from_millis(250);

const BACKGROUND: u32 = 0x121214;
const TEXT: u32 = 0xe8e8ea;
const TEXT_DIM: u32 = 0x9c9ca4;
const ACCENT: u32 = 0xf5b83d;
const PLACEHOLDER: u32 = 0x26262b;

#[cfg(target_os = "macos")]
const MONOSPACE: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const MONOSPACE: &str = "DejaVu Sans Mono";

actions!(
    album_grid,
    [
        MoveLeft,
        MoveDown,
        MoveUp,
        MoveRight,
        HalfPageDown,
        HalfPageUp,
        JumpToStart,
        JumpToEnd,
        ToggleAlbum,
        CloseAlbum,
        ToggleHud,
        ToggleFrameOverlay,
        Quit,
    ]
);

const KEY_CONTEXT: &str = "AlbumGrid";

pub fn bind_keys(cx: &mut App) {
    let grid = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("h", MoveLeft, grid),
        KeyBinding::new("left", MoveLeft, grid),
        KeyBinding::new("j", MoveDown, grid),
        KeyBinding::new("down", MoveDown, grid),
        KeyBinding::new("k", MoveUp, grid),
        KeyBinding::new("up", MoveUp, grid),
        KeyBinding::new("l", MoveRight, grid),
        KeyBinding::new("right", MoveRight, grid),
        KeyBinding::new("ctrl-d", HalfPageDown, grid),
        KeyBinding::new("pagedown", HalfPageDown, grid),
        KeyBinding::new("ctrl-u", HalfPageUp, grid),
        KeyBinding::new("pageup", HalfPageUp, grid),
        KeyBinding::new("g g", JumpToStart, grid),
        KeyBinding::new("home", JumpToStart, grid),
        KeyBinding::new("shift-g", JumpToEnd, grid),
        KeyBinding::new("end", JumpToEnd, grid),
        KeyBinding::new("enter", ToggleAlbum, grid),
        KeyBinding::new("escape", CloseAlbum, grid),
        KeyBinding::new("f", ToggleHud, grid),
        KeyBinding::new("shift-f", ToggleFrameOverlay, grid),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
}

/// A value moving from `from` to `to` with an ease-out curve.
#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Tween {
    fn new(from: f32, to: f32, start: Instant, duration: Duration) -> Self {
        Self { from, to, start, duration }
    }

    fn progress(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return 1.0;
        }
        (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0)
    }

    fn value(&self, now: Instant) -> f32 {
        let remaining = 1.0 - self.progress(now);
        let eased = 1.0 - remaining * remaining * remaining;
        self.from + (self.to - self.from) * eased
    }

    fn done(&self, now: Instant) -> bool {
        self.progress(now) >= 1.0
    }
}

/// One line of the track list of an open album.
enum Line {
    Disc(SharedString),
    Track { number: SharedString, title: SharedString, duration: SharedString },
}

/// The inline panel of an open (or closing) album.
struct Panel {
    album: usize,
    lines: Vec<Line>,
    /// Height of the tinted box at rest.
    content_height: f32,
    /// Current outer height: the tinted box plus the gap to the next row.
    height: Tween,
    fade: Tween,
    closing: bool,
}

struct Thumb {
    image: Arc<RenderImage>,
    last_used: u64,
    loaded_at: Instant,
}

#[derive(Default)]
pub(crate) struct ThumbCounters {
    pub from_cache: usize,
    pub generated: usize,
    pub failed: usize,
    pub evicted: usize,
    pub cache_millis: f32,
    pub generated_millis: f32,
}

/// Where the panels sit in the current frame.
struct PanelSlot {
    panel: usize,
    row: usize,
    height_now: f32,
    height_final: f32,
}

impl PanelSlot {
    fn height(&self, at_rest: bool) -> f32 {
        if at_rest { self.height_final } else { self.height_now }
    }
}

/// The geometry of one frame. `at_rest` variants answer for the state after all
/// running panel animations have finished.
pub(crate) struct Layout {
    pub cols: usize,
    pub rows: usize,
    pub cell_width: f32,
    pub width: f32,
    pub height: f32,
    panels: Vec<PanelSlot>,
}

impl Layout {
    pub fn row_top(&self, row: usize, at_rest: bool) -> f32 {
        let panels_above: f32 = self.panels.iter().filter(|slot| slot.row < row).map(|slot| slot.height(at_rest)).sum();
        PAD_TOP + row as f32 * ROW_HEIGHT + panels_above
    }

    pub fn total_height(&self, at_rest: bool) -> f32 {
        self.row_top(self.rows, at_rest) + PAD_BOTTOM
    }

    pub fn max_scroll(&self, at_rest: bool) -> f32 {
        (self.total_height(at_rest) - self.height).max(0.0)
    }

    /// The first row whose bottom edge, panels under it included, lies below `y`.
    fn first_row_ending_after(&self, y: f32) -> usize {
        let (mut low, mut high) = (0, self.rows);
        while low < high {
            let middle = (low + high) / 2;
            if self.row_top(middle + 1, false) > y {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        low
    }

    /// The first row that starts at or below `y`.
    fn first_row_starting_at(&self, y: f32) -> usize {
        let row = self.first_row_ending_after(y);
        if row + 1 < self.rows && self.row_top(row, false) < y { row + 1 } else { row }
    }
}

fn columns_for(width: f32) -> usize {
    (((width - 2.0 * PAD_X - SCROLLBAR_SPACE) / MIN_CELL_WIDTH).floor() as usize).max(1)
}

pub struct GridView {
    pub(crate) albums: Vec<Album>,
    pub(crate) options: Options,
    focus: FocusHandle,

    pub(crate) selected: usize,
    pub(crate) scroll: f32,
    scroll_tween: Option<Tween>,
    last_scroll: f32,
    scrolling_down: bool,
    /// Viewport size and column count of the last frame.
    viewport: (f32, f32),
    pub(crate) cols: usize,
    max_scroll_at_rest: f32,
    visible_rows: Range<usize>,

    panels: Vec<Panel>,
    /// Bumped on every open or close, so a late track listing can tell it is stale.
    open_request: u64,

    loader: ThumbLoader,
    thumbs: HashMap<usize, Thumb>,
    large: HashMap<usize, Arc<RenderImage>>,
    failed: HashSet<Job>,
    colors: Vec<Option<[u8; 3]>>,
    last_wanted: Vec<Job>,
    pub(crate) counters: ThumbCounters,

    pub(crate) frame: u64,
    /// Whether the previous frame asked for this one.
    continuous: bool,
    pub(crate) stats: FrameStats,
    work_probe: Rc<Cell<Option<Duration>>>,
    hud: bool,
    hud_lines: Vec<SharedString>,
    hud_refreshed: Option<Instant>,
    pub(crate) bench: Option<Bench>,
    startup_done: bool,
}

impl GridView {
    pub fn new(albums: Vec<Album>, options: Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (sender, mut receiver) = mpsc::unbounded();
        let loader = ThumbLoader::new(
            albums.iter().map(Album::cover_path).collect(),
            thumbnail_cache_dir(),
            GRID_THUMB_PIXELS,
            LARGE_COVER_PIXELS,
            options.workers,
            sender,
        );
        cx.spawn(async move |this, cx| {
            while let Some(event) = receiver.next().await {
                if this.update(cx, |this, cx| this.thumb_event(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        if !options.keys.is_empty() {
            Self::replay_keys(options.keys.clone(), window, cx);
        }

        let last = albums.len().saturating_sub(1);
        Self {
            colors: vec![None; albums.len()],
            selected: options.select.or(options.open).unwrap_or(0).min(last),
            hud: options.hud,
            bench: options.bench.then(|| Bench::new(options.bench_seconds)),
            albums,
            options,
            focus,
            scroll: 0.0,
            scroll_tween: None,
            last_scroll: 0.0,
            scrolling_down: true,
            viewport: (0.0, 0.0),
            cols: 1,
            max_scroll_at_rest: 0.0,
            visible_rows: 0..0,
            panels: Vec::new(),
            open_request: 0,
            loader,
            thumbs: HashMap::new(),
            large: HashMap::new(),
            failed: HashSet::new(),
            last_wanted: Vec::new(),
            counters: ThumbCounters::default(),
            frame: 0,
            continuous: false,
            stats: FrameStats::default(),
            work_probe: Rc::new(Cell::new(None)),
            hud_lines: Vec::new(),
            hud_refreshed: None,
            startup_done: false,
        }
    }

    /// Feeds the keystrokes of `--keys` through GPUI's normal key dispatch, so the key
    /// bindings can be exercised where no keyboard exists. `wait:<ms>` pauses.
    fn replay_keys(keys: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |_, cx| {
            let executor = cx.background_executor().clone();
            let pause = |millis: u64| executor.timer(Duration::from_millis(millis));
            pause(1000).await;
            for key in keys {
                if let Some(millis) = key.strip_prefix("wait:") {
                    pause(millis.parse().unwrap_or(0)).await;
                    continue;
                }
                pause(150).await;
                // The parser wants a static string; a handful of debug keys may leak.
                let key: &'static str = Box::leak(key.into_boxed_str());
                match Keystroke::parse(key) {
                    Ok(keystroke) => {
                        let dispatched = cx.update(|window, cx| {
                            window.dispatch_keystroke(keystroke, cx);
                        });
                        if dispatched.is_err() {
                            return;
                        }
                    }
                    Err(error) => eprintln!("--keys: cannot parse {key:?}: {error}"),
                }
            }
        })
        .detach();
    }

    fn scaled(&self, duration: Duration) -> Duration {
        duration.mul_f32(self.options.anim_scale)
    }

    // ---- thumbnails ----------------------------------------------------------------

    fn thumb_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Colors(colors) => {
                for (album, color) in colors {
                    if let Some(slot) = self.colors.get_mut(album) {
                        *slot = Some(color);
                    }
                }
            }
            Event::Loaded { job, image, color, source, millis } => {
                match source {
                    Source::DiskCache => {
                        self.counters.from_cache += 1;
                        self.counters.cache_millis += millis;
                    }
                    Source::Generated => {
                        self.counters.generated += 1;
                        self.counters.generated_millis += millis;
                    }
                    Source::Failed => self.counters.failed += 1,
                }
                if let Some(color) = color {
                    self.colors[job.album] = Some(color);
                }
                match (image, job.kind) {
                    (None, _) => {
                        self.failed.insert(job);
                    }
                    // A job can rarely be done twice; the first image stays, the second
                    // was never painted and is simply dropped.
                    (Some(image), Kind::Grid) => {
                        let frame = self.frame;
                        self.thumbs.entry(job.album).or_insert_with(|| Thumb {
                            image,
                            last_used: frame,
                            loaded_at: Instant::now(),
                        });
                    }
                    (Some(image), Kind::Large) => {
                        self.large.entry(job.album).or_insert(image);
                    }
                }
            }
        }
        cx.notify();
    }

    /// Tells the loader what this frame needs, most urgent first, and marks the
    /// thumbnails in and around the viewport as recently used.
    fn request_thumbnails(&mut self, layout: &Layout) {
        let frame = self.frame;
        let count = self.albums.len();
        let cols = layout.cols;
        let mut wanted = Vec::new();

        for panel in &self.panels {
            let job = Job { album: panel.album, kind: Kind::Large };
            if !panel.closing && !self.large.contains_key(&panel.album) && !self.failed.contains(&job) {
                wanted.push(job);
            }
        }

        let visible = self.visible_rows.clone();
        let before = visible.start.saturating_sub(PREFETCH_ROWS)..visible.start;
        let after = visible.end..(visible.end + PREFETCH_ROWS).min(layout.rows);
        let (ahead, behind) = if self.scrolling_down { (after, before) } else { (before, after) };
        for rows in [visible, ahead, behind] {
            for album in (rows.start * cols).min(count)..(rows.end * cols).min(count) {
                if let Some(thumb) = self.thumbs.get_mut(&album) {
                    thumb.last_used = frame;
                    continue;
                }
                let job = Job { album, kind: Kind::Grid };
                if !self.failed.contains(&job) {
                    wanted.push(job);
                }
            }
        }

        if wanted != self.last_wanted {
            self.loader.want(&wanted);
            self.last_wanted = wanted;
        }
    }

    /// Keeps the in-memory set bounded. An image must also leave GPUI's sprite atlas,
    /// or its texture would stay allocated for the lifetime of the window.
    fn evict_images(&mut self, window: &mut Window) {
        let limit = self.options.mem_thumbs;
        if self.thumbs.len() > limit {
            let frame = self.frame;
            let mut unused: Vec<(u64, usize)> = self
                .thumbs
                .iter()
                .filter(|(_, thumb)| thumb.last_used != frame)
                .map(|(album, thumb)| (thumb.last_used, *album))
                .collect();
            unused.sort_unstable();
            let excess = self.thumbs.len() - limit;
            for (_, album) in unused.into_iter().take(excess) {
                if let Some(thumb) = self.thumbs.remove(&album) {
                    let _ = window.drop_image(thumb.image);
                    self.counters.evicted += 1;
                }
            }
        }

        let panels = &self.panels;
        let stale: Vec<usize> =
            self.large.keys().filter(|album| !panels.iter().any(|panel| panel.album == **album)).copied().collect();
        for album in stale {
            if let Some(image) = self.large.remove(&album) {
                let _ = window.drop_image(image);
            }
        }
    }

    pub(crate) fn thumbnails_in_memory(&self) -> usize {
        self.thumbs.len()
    }

    /// Whether everything the last frame asked for has arrived.
    pub(crate) fn thumbnails_settled(&self) -> bool {
        self.frame > 2 && self.last_wanted.is_empty() && self.loader.backlog() == 0
    }

    // ---- layout and scrolling ------------------------------------------------------

    pub(crate) fn layout(&self, now: Instant) -> Layout {
        let (width, height) = self.viewport;
        let cols = columns_for(width);
        let mut panels: Vec<PanelSlot> = self
            .panels
            .iter()
            .enumerate()
            .map(|(index, panel)| PanelSlot {
                panel: index,
                row: panel.album / cols,
                height_now: panel.height.value(now),
                height_final: panel.height.to,
            })
            .collect();
        panels.sort_by_key(|slot| slot.row);
        Layout {
            cols,
            rows: self.albums.len().div_ceil(cols),
            cell_width: (width - 2.0 * PAD_X - SCROLLBAR_SPACE) / cols as f32,
            width,
            height,
            panels,
        }
    }

    /// Where the view is heading: the end of a running scroll animation, or where it is.
    fn scroll_goal(&self) -> f32 {
        self.scroll_tween.map_or(self.scroll, |tween| tween.to)
    }

    fn animate_scroll(&mut self, goal: f32, duration: Duration, now: Instant) {
        if (goal - self.scroll).abs() < 0.5 {
            self.scroll = goal;
            self.scroll_tween = None;
        } else {
            self.scroll_tween = Some(Tween::new(self.scroll, goal, now, duration));
        }
    }

    pub(crate) fn set_scroll(&mut self, scroll: f32) {
        self.scroll = scroll;
        self.scroll_tween = None;
    }

    fn ensure_visible(&mut self, album: usize, animate: bool, now: Instant) {
        let layout = self.layout(now);
        let top = layout.row_top(album / layout.cols, true);
        let bottom = top + ROW_HEIGHT;
        let current = self.scroll_goal();
        let goal = if top - PAD_TOP < current {
            top - PAD_TOP
        } else if bottom > current + layout.height {
            bottom - layout.height
        } else {
            return;
        };
        let goal = goal.clamp(0.0, layout.max_scroll(true));
        if animate {
            self.animate_scroll(goal, self.scaled(KEY_SCROLL_DURATION), now);
        } else {
            self.set_scroll(goal);
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.bench.is_some() {
            return;
        }
        match event.delta {
            // Trackpads report pixels, with the system's own momentum: follow them 1:1.
            ScrollDelta::Pixels(delta) => {
                let scroll = self.scroll - f32::from(delta.y);
                self.set_scroll(scroll);
            }
            // Wheel notches are coarse: glide to the new position instead of jumping.
            ScrollDelta::Lines(delta) => {
                let goal = (self.scroll_goal() - delta.y * WHEEL_LINE).clamp(0.0, self.max_scroll_at_rest);
                self.animate_scroll(goal, self.scaled(WHEEL_SCROLL_DURATION), Instant::now());
            }
        }
        cx.notify();
    }

    // ---- selection -----------------------------------------------------------------

    fn select(&mut self, album: usize, cx: &mut Context<Self>) {
        let album = album.min(self.albums.len().saturating_sub(1));
        if album != self.selected {
            self.selected = album;
            self.ensure_visible(album, true, Instant::now());
            cx.notify();
        }
    }

    fn move_rows(&mut self, rows: isize, cx: &mut Context<Self>) {
        let cols = self.cols.max(1) as isize;
        let last = self.albums.len() as isize - 1;
        let target = self.selected as isize + rows * cols;
        let target = if target > last {
            // Stepping down into a shorter last row lands on its last album.
            if self.selected as isize / cols == last / cols {
                return;
            }
            last
        } else if target < 0 {
            if self.selected as isize / cols == 0 {
                return;
            }
            self.selected as isize % cols
        } else {
            target
        };
        self.select(target as usize, cx);
    }

    fn half_page(&self) -> isize {
        ((self.viewport.1 / ROW_HEIGHT / 2.0).floor() as isize).max(1)
    }

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected.saturating_sub(1), cx);
    }

    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected + 1, cx);
    }

    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_rows(1, cx);
    }

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_rows(-1, cx);
    }

    fn half_page_down(&mut self, _: &HalfPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_rows(self.half_page(), cx);
    }

    fn half_page_up(&mut self, _: &HalfPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_rows(-self.half_page(), cx);
    }

    fn jump_to_start(&mut self, _: &JumpToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select(0, cx);
    }

    fn jump_to_end(&mut self, _: &JumpToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.albums.len(), cx);
    }

    fn toggle_album(&mut self, _: &ToggleAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.activate(self.selected, cx);
    }

    fn close_album(&mut self, _: &CloseAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.close_panels(cx);
    }

    fn toggle_hud(&mut self, _: &ToggleHud, _: &mut Window, cx: &mut Context<Self>) {
        self.hud = !self.hud;
        self.hud_refreshed = None;
        cx.notify();
    }

    /// Cycles GPUI's own frame time overlay (bottom right is ours, top right is GPUI's).
    fn toggle_frame_overlay(&mut self, _: &ToggleFrameOverlay, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "profiler")]
        window.cycle_debug_frame_overlay_mode();
        #[cfg(not(feature = "profiler"))]
        let _ = window;
        cx.notify();
    }

    // ---- opening and closing albums ------------------------------------------------

    /// Click or Enter: opens the album, or closes it if it is the open one.
    fn activate(&mut self, album: usize, cx: &mut Context<Self>) {
        self.selected = album;
        let is_open = self.panels.iter().any(|panel| panel.album == album && !panel.closing);
        if is_open {
            self.close_panels(cx);
        } else {
            self.open_album(album, cx);
        }
        cx.notify();
    }

    /// Lists the album's files in the background and opens the panel as soon as the
    /// listing is there; the tags follow and fill in durations without moving anything.
    pub(crate) fn open_album(&mut self, album: usize, cx: &mut Context<Self>) {
        self.open_request += 1;
        let request = self.open_request;
        let dir = self.albums[album].dir.clone();
        cx.spawn(async move |this, cx| {
            let tracks = cx.background_executor().spawn(async move { library::list_tracks(&dir) }).await;
            let listed = tracks.clone();
            let shown = this.update(cx, |this, cx| this.show_panel(album, request, &listed, cx));
            if shown.is_err() {
                return;
            }
            let tagged = cx.background_executor().spawn(async move { library::read_tags(tracks) }).await;
            this.update(cx, |this, cx| this.apply_tags(album, request, &tagged, cx)).ok();
        })
        .detach();
    }

    fn show_panel(&mut self, album: usize, request: u64, tracks: &[Track], cx: &mut Context<Self>) {
        if request != self.open_request {
            return;
        }
        let now = Instant::now();
        let duration = self.scaled(PANEL_DURATION);
        let lines = track_lines(tracks, &self.albums[album].artist);
        let content_height = panel_content_height(lines.len());
        let target = content_height + ROW_GAP;
        let cols = self.cols.max(1);
        let row = album / cols;

        let in_same_row = self.panels.iter_mut().find(|panel| !panel.closing && panel.album / cols == row);
        if let Some(panel) = in_same_row {
            // The neighbour's panel is already there: swap what it shows and let the
            // height glide to the new album's size.
            let current = panel.height.value(now);
            panel.album = album;
            panel.lines = lines;
            panel.content_height = content_height;
            panel.height = Tween::new(current, target, now, duration);
            panel.fade = Tween::new(0.0, 1.0, now, duration);
        } else {
            self.start_closing(now);
            self.panels.push(Panel {
                album,
                lines,
                content_height,
                height: Tween::new(0.0, target, now, duration),
                fade: Tween::new(0.0, 1.0, now, duration),
                closing: false,
            });
        }

        // Scroll in step with the animation: first keep the album where it is on
        // screen while panels above it close, then bring the whole panel into view,
        // but never push the album's own row out at the top.
        let layout = self.layout(now);
        let row_top = layout.row_top(row, true);
        let panel_bottom = row_top + ROW_HEIGHT + target;
        let mut goal = self.scroll + row_top - layout.row_top(row, false);
        if panel_bottom > goal + layout.height {
            goal = panel_bottom - layout.height;
        }
        if row_top - PAD_TOP < goal {
            goal = row_top - PAD_TOP;
        }
        self.animate_scroll(goal.clamp(0.0, layout.max_scroll(true)), duration, now);
        cx.notify();
    }

    fn apply_tags(&mut self, album: usize, request: u64, tracks: &[Track], cx: &mut Context<Self>) {
        if request != self.open_request {
            return;
        }
        let lines = track_lines(tracks, &self.albums[album].artist);
        if let Some(panel) = self.panels.iter_mut().find(|panel| panel.album == album && !panel.closing)
            && panel.lines.len() == lines.len()
        {
            panel.lines = lines;
            cx.notify();
        }
    }

    /// Starts the closing animation of every open panel. Returns whether there was one.
    fn start_closing(&mut self, now: Instant) -> bool {
        let duration = self.scaled(PANEL_DURATION);
        let mut any = false;
        for panel in self.panels.iter_mut().filter(|panel| !panel.closing) {
            panel.closing = true;
            panel.height = Tween::new(panel.height.value(now), 0.0, now, duration);
            panel.fade = Tween::new(panel.fade.value(now), 0.0, now, duration);
            any = true;
        }
        any
    }

    pub(crate) fn close_panels(&mut self, cx: &mut Context<Self>) {
        self.open_request += 1;
        let now = Instant::now();
        if !self.start_closing(now) {
            return;
        }
        // Keep the first fully visible row where it is while the panel collapses.
        let layout = self.layout(now);
        let anchor = layout.first_row_starting_at(self.scroll);
        let goal = self.scroll + layout.row_top(anchor, true) - layout.row_top(anchor, false);
        self.animate_scroll(goal.clamp(0.0, layout.max_scroll(true)), self.scaled(PANEL_DURATION), now);
        cx.notify();
    }

    /// The album in the middle of the viewport, for the bench.
    pub(crate) fn album_at_viewport_center(&self) -> usize {
        let rows = &self.visible_rows;
        let row = (rows.start + rows.end.saturating_sub(1)) / 2;
        (row * self.cols + self.cols / 2).min(self.albums.len().saturating_sub(1))
    }

    // ---- per-frame work ------------------------------------------------------------

    /// Applies the `--select`, `--scroll-to` and `--open` flags on the first frame,
    /// when the window size and with it the column count are known.
    fn apply_startup_flags(&mut self, now: Instant, cx: &mut Context<Self>) {
        if self.startup_done {
            return;
        }
        self.startup_done = true;
        if let Some(row) = self.options.scroll_to {
            let layout = self.layout(now);
            let row = row.min(layout.rows.saturating_sub(1));
            self.set_scroll((layout.row_top(row, true) - PAD_TOP).min(layout.max_scroll(true)));
        } else {
            self.ensure_visible(self.selected, false, now);
        }
        if let Some(album) = self.options.open {
            self.open_album(album.min(self.albums.len() - 1), cx);
        }
    }

    /// Advances the running animations. Returns whether any is still running.
    fn advance(&mut self, now: Instant) -> bool {
        if let Some(tween) = self.scroll_tween {
            self.scroll = tween.value(now);
            if tween.done(now) {
                self.scroll_tween = None;
            }
        }
        self.panels.retain(|panel| !(panel.closing && panel.height.done(now)));
        self.scroll_tween.is_some() || self.panels.iter().any(|panel| !panel.height.done(now) || !panel.fade.done(now))
    }

    fn refresh_hud(&mut self, layout: &Layout, now: Instant, window: &Window, cx: &App) {
        if self.hud_refreshed.is_some_and(|at| now.duration_since(at) < HUD_REFRESH) {
            return;
        }
        self.hud_refreshed = Some(now);

        let intervals = Summary::of(self.stats.intervals.iter().copied());
        let work = Summary::of(self.stats.work.iter().copied());
        let refresh = window.refresh_interval(cx).map(metrics::millis);
        let refresh_ms = refresh.unwrap_or(intervals.p50);
        let dropped = metrics::dropped_frames(self.stats.intervals.iter().copied(), refresh_ms);
        let fps = if intervals.avg > 0.0 { 1000.0 / intervals.avg } else { 0.0 };
        let memory =
            metrics::resident_megabytes().map_or_else(|| "n/a".to_string(), |megabytes| format!("{megabytes:.0} MB"));

        self.hud_lines = vec![
            format!(
                "frame  avg {:5.2}  p99 {:5.2}  max {:5.2} ms  {:5.1} fps",
                intervals.avg, intervals.p99, intervals.max, fps
            ),
            format!("work   avg {:5.2}  p99 {:5.2}  max {:5.2} ms", work.avg, work.p99, work.max),
            format!(
                "last {} frames: {} dropped at {:.2} ms refresh{}",
                intervals.count,
                dropped,
                refresh_ms,
                if refresh.is_some() { "" } else { " (estimated)" }
            ),
            format!("memory {memory} resident"),
            format!(
                "thumbs {}/{} in memory, {} queued, {} evicted",
                self.thumbs.len(),
                self.options.mem_thumbs,
                self.loader.backlog(),
                self.counters.evicted
            ),
            format!(
                "loaded {} from cache, {} generated, {} failed",
                self.counters.from_cache, self.counters.generated, self.counters.failed
            ),
            format!(
                "{} albums, {} cols x {} rows, rows {}..{} built, scale {:.2}",
                self.albums.len(),
                layout.cols,
                layout.rows,
                self.visible_rows.start,
                self.visible_rows.end,
                window.scale_factor()
            ),
        ]
        .into_iter()
        .map(SharedString::from)
        .collect();
    }

    // ---- elements ------------------------------------------------------------------

    fn render_cell(
        &self,
        album_index: usize,
        cell_width: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let album = &self.albums[album_index];
        let ring = if album_index == self.selected { rgb(ACCENT) } else { rgba(0x00000000) };

        let mut cover = div().size(px(COVER)).rounded(px(CORNER)).bg(placeholder_color(self.colors[album_index]));
        if let Some(thumb) = self.thumbs.get(&album_index) {
            let image = img(ImageSource::Render(thumb.image.clone())).size(px(COVER)).rounded(px(CORNER));
            cover = if now.saturating_duration_since(thumb.loaded_at) < COVER_FADE {
                cover.child(image.with_animation(
                    ("cover-fade", album_index),
                    Animation::new(COVER_FADE),
                    |image, progress| image.opacity(progress),
                ))
            } else {
                cover.child(image)
            };
        }

        div()
            .id(("album", album_index))
            .w(px(cell_width))
            .h(px(ROW_HEIGHT))
            .flex()
            .flex_col()
            .items_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.activate(album_index, cx);
            }))
            .child(
                div()
                    .p(px(RING_GAP))
                    .border(px(RING))
                    .rounded(px(CORNER + RING_GAP + RING))
                    .border_color(ring)
                    .child(cover),
            )
            .child(
                div()
                    .w(px(COVER))
                    .h(px(TITLE_HEIGHT))
                    .mt(px(2.0))
                    .text_size(px(13.0))
                    .line_height(px(TITLE_HEIGHT))
                    .truncate()
                    .child(album.title.clone()),
            )
            .child(
                div()
                    .w(px(COVER))
                    .h(px(ARTIST_HEIGHT))
                    .text_size(px(12.0))
                    .line_height(px(ARTIST_HEIGHT))
                    .text_color(rgb(TEXT_DIM))
                    .truncate()
                    .child(album.artist.clone()),
            )
    }

    fn render_panel(&self, panel: &Panel, top: f32, height: f32, width: f32, now: Instant) -> AnyElement {
        let album = &self.albums[panel.album];
        let color = self.colors[panel.album];
        let subtitle: SharedString = match album.year {
            Some(year) => format!("{} ({year})", album.artist).into(),
            None => album.artist.clone(),
        };
        // The thumbnail stands in until the large cover is decoded.
        let cover_image =
            self.large.get(&panel.album).or_else(|| self.thumbs.get(&panel.album).map(|thumb| &thumb.image)).cloned();
        let mut cover = div().size(px(PANEL_COVER)).flex_none().rounded(px(CORNER + 2.0)).bg(placeholder_color(color));
        if let Some(image) = cover_image {
            cover = cover.child(img(ImageSource::Render(image)).size(px(PANEL_COVER)).rounded(px(CORNER + 2.0)));
        }

        let (left, right) = panel.lines.split_at(panel.lines.len().div_ceil(2));
        let column =
            |lines: &[Line]| div().flex_1().min_w_0().flex().flex_col().children(lines.iter().map(render_line));

        div()
            .absolute()
            .left_0()
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .child(
                div().w_full().h(px(panel.content_height)).flex_none().bg(panel_tint(color)).child(
                    div()
                        .size_full()
                        .flex()
                        .flex_row()
                        .gap(px(24.0))
                        .p(px(PANEL_PAD))
                        .opacity(panel.fade.value(now).clamp(0.0, 1.0))
                        .child(cover)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .h(px(PANEL_TITLE_HEIGHT))
                                        .text_size(px(22.0))
                                        .line_height(px(PANEL_TITLE_HEIGHT))
                                        .font_weight(FontWeight::BOLD)
                                        .truncate()
                                        .child(album.title.clone()),
                                )
                                .child(
                                    div()
                                        .h(px(PANEL_SUBTITLE_HEIGHT))
                                        .text_size(px(14.0))
                                        .line_height(px(PANEL_SUBTITLE_HEIGHT))
                                        .text_color(rgba(0xffffffb0))
                                        .truncate()
                                        .child(subtitle),
                                )
                                .child(
                                    div()
                                        .mt(px(PANEL_HEADER_GAP))
                                        .flex()
                                        .flex_row()
                                        .gap(px(32.0))
                                        .child(column(left))
                                        .child(column(right)),
                                ),
                        ),
                ),
            )
            .into_any_element()
    }

    fn render_hud(&self, refresh_ms: f32) -> impl IntoElement + use<> {
        const GRAPH_HEIGHT: f32 = 36.0;
        let intervals: Vec<f32> = self.stats.intervals.iter().copied().collect();
        let graph = canvas(
            |_, _, _| (),
            move |bounds: Bounds<gpui::Pixels>, _, window, _| {
                // One bar per frame; the full height is three refresh periods.
                let full = (refresh_ms * 3.0).max(1.0);
                for (index, interval) in intervals.iter().enumerate() {
                    let bar = (interval / full).min(1.0) * GRAPH_HEIGHT;
                    let color = if *interval > refresh_ms * 1.5 { rgb(0xff5c5c) } else { rgb(0x58d68d) };
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.origin.x + px(index as f32), bounds.origin.y + px(GRAPH_HEIGHT - bar)),
                            size(px(1.0), px(bar)),
                        ),
                        color,
                    ));
                }
            },
        )
        .w(px(metrics::WINDOW as f32))
        .h(px(GRAPH_HEIGHT));

        div()
            .absolute()
            .right(px(16.0))
            .bottom(px(12.0))
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(rgba(0x000000d0))
            .font_family(MONOSPACE)
            .text_size(px(11.0))
            .line_height(px(15.0))
            .text_color(rgb(0xd8f5d0))
            .flex()
            .flex_col()
            .children(self.hud_lines.iter().cloned())
            .child(div().mt(px(6.0)).child(graph))
    }
}

impl Render for GridView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.frame += 1;
        self.stats.frame_started(now, self.continuous);
        if let Some(work) = self.work_probe.take() {
            self.stats.work_measured(work);
        }

        let viewport = window.viewport_size();
        self.viewport = (f32::from(viewport.width), f32::from(viewport.height));
        let cols = columns_for(self.viewport.0);
        let cols_changed = cols != self.cols;
        self.cols = cols;

        if !self.startup_done {
            self.apply_startup_flags(now, cx);
        } else if cols_changed {
            self.ensure_visible(self.selected, false, now);
        }
        Bench::tick(self, now, window, cx);
        let animating = self.advance(now);

        let layout = self.layout(now);
        self.max_scroll_at_rest = layout.max_scroll(true);
        self.scroll = self.scroll.clamp(0.0, layout.max_scroll(false));
        let scroll = self.scroll;
        if (scroll - self.last_scroll).abs() > 0.01 {
            self.scrolling_down = scroll > self.last_scroll;
            self.last_scroll = scroll;
        }

        // Only what intersects the viewport becomes elements.
        let first_row = layout.first_row_ending_after(scroll);
        let mut end_row = first_row;
        while end_row < layout.rows && layout.row_top(end_row, false) < scroll + layout.height {
            end_row += 1;
        }
        self.visible_rows = first_row..end_row;

        self.request_thumbnails(&layout);
        self.evict_images(window);

        // Positions land on device pixels, so text and covers stay crisp mid-scroll.
        let scale = window.scale_factor();
        let snap = |value: f32| (value * scale).round() / scale;

        let mut fading = false;
        let mut content: Vec<AnyElement> = Vec::new();
        for row in first_row..end_row {
            let first = row * layout.cols;
            let last = (first + layout.cols).min(self.albums.len());
            fading |= (first..last).any(|album| {
                self.thumbs.get(&album).is_some_and(|thumb| now.saturating_duration_since(thumb.loaded_at) < COVER_FADE)
            });
            content.push(
                div()
                    .absolute()
                    .left(px(PAD_X))
                    .top(px(snap(layout.row_top(row, false) - scroll)))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .flex_row()
                    .children((first..last).map(|album| self.render_cell(album, layout.cell_width, now, cx)))
                    .into_any_element(),
            );
        }

        let mut panels_above = 0.0;
        for slot in &layout.panels {
            let top = PAD_TOP + (slot.row + 1) as f32 * ROW_HEIGHT + panels_above - scroll;
            panels_above += slot.height_now;
            if slot.height_now < 0.5 || top > layout.height || top + slot.height_now < 0.0 {
                continue;
            }
            content.push(self.render_panel(&self.panels[slot.panel], snap(top), slot.height_now, layout.width, now));
        }

        let max_scroll = layout.max_scroll(false);
        if max_scroll > 0.0 {
            let total = layout.total_height(false);
            let thumb = (layout.height * layout.height / total).max(32.0);
            let top = scroll / max_scroll * (layout.height - thumb);
            content.push(
                div()
                    .absolute()
                    .right(px(2.0))
                    .top(px(top))
                    .w(px(4.0))
                    .h(px(thumb))
                    .rounded(px(2.0))
                    .bg(rgba(0xffffff38))
                    .into_any_element(),
            );
        }

        if self.hud {
            self.refresh_hud(&layout, now, window, cx);
            let intervals = Summary::of(self.stats.intervals.iter().copied());
            let refresh_ms = window.refresh_interval(cx).map_or(intervals.p50, metrics::millis);
            content.push(self.render_hud(refresh_ms).into_any_element());
        }

        // Painted last: its paint callback marks the end of this frame's main thread
        // work (element building, layout and paint), measured from the top of `render`.
        let probe = self.work_probe.clone();
        content.push(
            canvas(|_, _, _| (), move |_, _, _, _| probe.set(Some(now.elapsed())))
                .absolute()
                .size(px(1.0))
                .into_any_element(),
        );

        // The HUD and the bench measure frame pacing, so they keep the frames coming.
        self.continuous = animating || fading || self.hud || self.bench.is_some();
        if self.continuous {
            window.request_animation_frame();
        }

        div()
            .id("album-grid")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::half_page_down))
            .on_action(cx.listener(Self::half_page_up))
            .on_action(cx.listener(Self::jump_to_start))
            .on_action(cx.listener(Self::jump_to_end))
            .on_action(cx.listener(Self::toggle_album))
            .on_action(cx.listener(Self::close_album))
            .on_action(cx.listener(Self::toggle_hud))
            .on_action(cx.listener(Self::toggle_frame_overlay))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .on_scroll(cx.listener(Self::on_scroll))
            .children(content)
    }
}

fn render_line(line: &Line) -> AnyElement {
    match line {
        Line::Disc(label) => div()
            .h(px(TRACK_LINE_HEIGHT))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgba(0xffffff90))
            .child(label.clone())
            .child(div().flex_1().h(px(1.0)).bg(rgba(0xffffff28)))
            .into_any_element(),
        Line::Track { number, title, duration } => div()
            .h(px(TRACK_LINE_HEIGHT))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .text_size(px(13.0))
            .child(
                div().w(px(22.0)).flex_none().flex().justify_end().text_color(rgba(0xffffff80)).child(number.clone()),
            )
            .child(div().flex_1().min_w_0().truncate().child(title.clone()))
            .child(div().flex_none().text_color(rgba(0xffffff80)).child(duration.clone()))
            .into_any_element(),
    }
}

/// The lines of the track list: a separator before each disc of a multi-disc album.
/// On a various-artists album the track artist goes in front of the title.
fn track_lines(tracks: &[Track], album_artist: &str) -> Vec<Line> {
    let multi_disc = tracks.first().is_some_and(|first| tracks.iter().any(|track| track.disc != first.disc));
    let mut lines = Vec::with_capacity(tracks.len() + 2);
    let mut disc = None;
    for track in tracks {
        if multi_disc && disc != Some(track.disc) {
            disc = Some(track.disc);
            lines.push(Line::Disc(format!("DISC {}", track.disc).into()));
        }
        let title = match &track.artist {
            Some(artist) if !artist.eq_ignore_ascii_case(album_artist) => format!("{artist} - {}", track.title).into(),
            _ => track.title.clone(),
        };
        lines.push(Line::Track {
            // Zero means the file name carried no position.
            number: if track.number > 0 { track.number.to_string().into() } else { SharedString::default() },
            title,
            duration: track.duration.map(library::format_duration).unwrap_or_default().into(),
        });
    }
    lines
}

fn panel_content_height(lines: usize) -> f32 {
    let header = PANEL_TITLE_HEIGHT + PANEL_SUBTITLE_HEIGHT + PANEL_HEADER_GAP;
    let list = lines.div_ceil(2) as f32 * TRACK_LINE_HEIGHT;
    2.0 * PANEL_PAD + (header + list).max(PANEL_COVER)
}

fn hsla_from(color: [u8; 3]) -> Hsla {
    Rgba { r: f32::from(color[0]) / 255.0, g: f32::from(color[1]) / 255.0, b: f32::from(color[2]) / 255.0, a: 1.0 }
        .into()
}

/// The flat color of a cell while its thumbnail is loading.
fn placeholder_color(color: Option<[u8; 3]>) -> Hsla {
    match color {
        Some(color) => {
            let mut color = hsla_from(color);
            color.s = color.s.min(0.6);
            color.l = color.l.clamp(0.14, 0.4);
            color
        }
        None => rgb(PLACEHOLDER).into(),
    }
}

/// The panel background: the cover's hue, dark enough for light text.
fn panel_tint(color: Option<[u8; 3]>) -> Hsla {
    match color {
        Some(color) => {
            let mut color = hsla_from(color);
            color.s = color.s.min(0.5);
            color.l = 0.13 + 0.1 * color.l;
            color
        }
        None => rgb(0x1e1e22).into(),
    }
}

fn thumbnail_cache_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(".cache").join("honeyamp-spike").join("thumbs")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1000 px wide, 600 px high viewport over 10 rows, with panels given as
    /// `(row, height now, height at rest)`.
    fn layout(panels: &[(usize, f32, f32)]) -> Layout {
        Layout {
            cols: 5,
            rows: 10,
            cell_width: 190.0,
            width: 1000.0,
            height: 600.0,
            panels: panels
                .iter()
                .enumerate()
                .map(|(panel, &(row, height_now, height_final))| PanelSlot { panel, row, height_now, height_final })
                .collect(),
        }
    }

    #[test]
    fn columns_follow_the_width() {
        assert_eq!(columns_for(100.0), 1);
        assert_eq!(columns_for(1280.0), 7);
        assert!(columns_for(1920.0) > columns_for(1280.0));
    }

    #[test]
    fn rows_below_a_panel_are_pushed_down() {
        let closed = layout(&[]);
        let open = layout(&[(2, 100.0, 300.0)]);
        assert_eq!(open.row_top(2, false), closed.row_top(2, false));
        assert_eq!(open.row_top(3, false), closed.row_top(3, false) + 100.0);
        assert_eq!(open.row_top(3, true), closed.row_top(3, true) + 300.0);
        assert_eq!(open.total_height(true), closed.total_height(true) + 300.0);
    }

    #[test]
    fn first_visible_row_accounts_for_panels() {
        let closed = layout(&[]);
        assert_eq!(closed.first_row_ending_after(0.0), 0);
        assert_eq!(closed.first_row_ending_after(PAD_TOP + ROW_HEIGHT - 1.0), 0);
        assert_eq!(closed.first_row_ending_after(PAD_TOP + ROW_HEIGHT), 1);
        assert_eq!(closed.first_row_ending_after(1.0e9), closed.rows);

        // Scrolled into the panel under row 0: row 0 still counts as the first row.
        let open = layout(&[(0, 400.0, 400.0)]);
        assert_eq!(open.first_row_ending_after(PAD_TOP + ROW_HEIGHT + 200.0), 0);
        assert_eq!(open.first_row_starting_at(PAD_TOP + ROW_HEIGHT + 200.0), 1);
        assert_eq!(open.first_row_starting_at(open.row_top(1, false)), 1);
    }

    #[test]
    fn tween_eases_from_start_to_end() {
        let start = Instant::now();
        let tween = Tween::new(10.0, 20.0, start, Duration::from_millis(200));
        assert_eq!(tween.value(start), 10.0);
        let middle = tween.value(start + Duration::from_millis(100));
        assert!(middle > 15.0 && middle < 20.0, "ease-out is past the midpoint halfway: {middle}");
        assert_eq!(tween.value(start + Duration::from_millis(200)), 20.0);
        assert!(tween.done(start + Duration::from_secs(1)));
        assert!(Tween::new(0.0, 1.0, start, Duration::ZERO).done(start));
    }

    #[test]
    fn disc_separators_only_on_multi_disc_albums() {
        let track = |disc, number, artist: Option<&str>| Track {
            disc,
            number,
            title: "Title".into(),
            artist: artist.map(|artist| artist.to_string().into()),
            duration: None,
            path: PathBuf::new(),
        };
        let single = track_lines(&[track(1, 1, None), track(1, 2, None)], "Artist");
        assert_eq!(single.len(), 2);

        let double = track_lines(&[track(1, 1, None), track(2, 1, None)], "Artist");
        assert_eq!(double.len(), 4);
        assert!(matches!(&double[2], Line::Disc(label) if label.as_ref() == "DISC 2"));

        let various = track_lines(&[track(1, 1, Some("Guest")), track(1, 2, Some("artist"))], "Artist");
        assert!(matches!(&various[0], Line::Track { title, .. } if title.as_ref() == "Guest - Title"));
        assert!(matches!(&various[1], Line::Track { title, .. } if title.as_ref() == "Title"));
    }

    #[test]
    fn panel_is_never_shorter_than_its_cover() {
        assert_eq!(panel_content_height(0), PANEL_COVER + 2.0 * PANEL_PAD);
        assert!(panel_content_height(60) > panel_content_height(10));
    }
}
