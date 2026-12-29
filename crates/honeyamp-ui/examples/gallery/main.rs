//! A gallery of the honeyamp interface: the main window composed from the
//! components of this crate, fed with a made-up library and a simulated playback
//! position, plus a second window with the search popup.
//!
//! Run `cargo run -p honeyamp-ui --example gallery -- --help` for the options.

mod covers;
mod data;
mod library;
mod views;

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyView, App, AppContext, BorrowAppContext, Bounds, Context, Entity, Focusable, KeyBinding, Keystroke, RenderImage,
    Rgba, SharedString, Task, Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};
use honeyamp_ui::{
    album_grid::{
        self, AlbumDetails, AlbumGrid, AlbumKey, AlbumTrack, GridAlbum, GridEvent, GridMetrics, MetaPart, TrackMark,
    },
    format,
    images::{self, ImageStore},
    lyrics::{LyricLine, LyricsEvent, LyricsStyle, LyricsView},
    lyrics_screen::{LyricsScreen, LyricsScreenBack, ScreenTrack},
    motion::Clock,
    player_bar::{PlayerBar, PlayerBarEvent, PlayerTrack},
    queue::{QueueAlbum, QueueEvent, QueueTrack, QueueView},
    search_popup::{self, SearchMeta, SearchPopup, SearchPopupEvent, SearchRow, SearchSection},
    shell::{self, Shell, ShellSlots},
    text_input::{TextInput, TextInputEvent},
    theme::Theme,
    tint::{CoverColors, Palette, Rgb},
};

use data::Album;
use views::{CenterView, LeftView, LetterPicked, PopupWindow, TitleView};

const USAGE: &str = "\
Usage: cargo run --release -p honeyamp-ui --example gallery -- [options]

Shows the honeyamp main window with a made-up library. Playback is simulated:
the position advances, nothing is audible. On a Mac without full Xcode add
`--features runtime-shaders` before the `--`.

Albums are counted from 0 in the order `--list` prints.

Options:
  --covers <root>       show the albums and covers of a library folder instead
                        (<root>/<artist>/<YYYY> - <album>/cover.jpg); read-only
  --list                print the albums with their indices and exit
  --size <W>x<H>        window size in logical pixels (default 1440x900)
  --panels <which>      side panels shown at start: none, left, right, both (default)
  --open <index>        open this album at start (albums are sorted by title)
  --select <index>      select this album at start
  --play <index>        the album that plays at start
  --track <index>       the track of it that plays (counted from 0)
  --position <seconds>  playback position at start (default 122)
  --paused              start paused
  --command             start with the command line open
  --lyrics-fullscreen   start with full-screen lyrics
  --popup               also open the search popup window
  --query <text>        what is typed in the search popup at start
  --time-scale <f>      slow all animations down by this factor, to study them
                        (as does HONEYAMP_SLOW_MOTION=<f>; HONEYAMP_HUD=1 prints
                        frame times)
  --reduce-motion       skip animations that move things
  --no-tint             start with a neutral palette instead of the cover's colours
  --keys \"<keys>\"       replay keystrokes after start, e.g. \"j j l enter wait:500 g g\"

Keys: h j k l or arrows move (j from an open album's row enters its tracks),
g g / G jump to start / end, ctrl-d / ctrl-u half a page, Enter opens or closes
the album or plays the track, Esc closes. / search, : command line, [ and ]
toggle the panels, space play / pause, t play the selected album (the window
takes its tint), f full-screen lyrics, p search popup, shift-i format info,
m reduce motion, c tint on / off, ! tag notes, ctrl-q or cmd-q quit.
";

struct Options {
    list: bool,
    covers: Option<PathBuf>,
    size: (f32, f32),
    panels: (bool, bool),
    open: Option<usize>,
    select: Option<usize>,
    play: Option<usize>,
    track: Option<usize>,
    position: f32,
    paused: bool,
    command: bool,
    lyrics_fullscreen: bool,
    popup: bool,
    query: Option<String>,
    time_scale: f32,
    reduce_motion: bool,
    tint: bool,
    keys: Vec<String>,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            list: false,
            covers: None,
            size: (1440.0, 900.0),
            panels: (true, true),
            open: None,
            select: None,
            play: None,
            track: None,
            position: 122.0,
            paused: false,
            command: false,
            lyrics_fullscreen: false,
            popup: false,
            query: None,
            time_scale: 1.0,
            reduce_motion: false,
            tint: true,
            keys: Vec::new(),
        };

        fn value<T: std::str::FromStr>(flag: &str, args: &mut impl Iterator<Item = String>) -> Result<T, String> {
            let text = args.next().ok_or(format!("{flag} needs a value"))?;
            text.parse().map_err(|_| format!("{flag}: cannot read {text:?}"))
        }

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => return Err(String::new()),
                "--list" => options.list = true,
                "--covers" => options.covers = Some(value(&arg, &mut args)?),
                "--size" => {
                    let text: String = value(&arg, &mut args)?;
                    let parsed = text
                        .split_once('x')
                        .and_then(|(width, height)| Some((width.parse::<f32>().ok()?, height.parse::<f32>().ok()?)))
                        .filter(|(width, height)| {
                            (200.0..=16000.0).contains(width) && (200.0..=16000.0).contains(height)
                        });
                    options.size = parsed.ok_or(format!("--size: cannot read {text:?}"))?;
                }
                "--panels" => {
                    let which: String = value(&arg, &mut args)?;
                    options.panels = match which.as_str() {
                        "none" => (false, false),
                        "left" => (true, false),
                        "right" => (false, true),
                        "both" => (true, true),
                        _ => return Err(format!("--panels: expected none, left, right or both, not {which:?}")),
                    };
                }
                "--open" => options.open = Some(value(&arg, &mut args)?),
                "--select" => options.select = Some(value(&arg, &mut args)?),
                "--play" => options.play = Some(value(&arg, &mut args)?),
                "--track" => options.track = Some(value(&arg, &mut args)?),
                "--position" => options.position = value(&arg, &mut args)?,
                "--paused" => options.paused = true,
                "--command" => options.command = true,
                "--lyrics-fullscreen" => options.lyrics_fullscreen = true,
                "--popup" => options.popup = true,
                "--query" => options.query = Some(value(&arg, &mut args)?),
                "--time-scale" => options.time_scale = value(&arg, &mut args)?,
                "--reduce-motion" => options.reduce_motion = true,
                "--no-tint" => options.tint = false,
                "--keys" => {
                    let text: String = value(&arg, &mut args)?;
                    options.keys = text.split([' ', ',']).filter(|key| !key.is_empty()).map(str::to_string).collect();
                }
                other => return Err(format!("unknown option {other}")),
            }
        }
        if !(0.05..=200.0).contains(&options.time_scale) {
            return Err("--time-scale must be between 0.05 and 200".into());
        }
        Ok(options)
    }
}

actions!(
    gallery,
    [
        ToggleLeft,
        ToggleRight,
        PlaySelected,
        ToggleFormatInfo,
        PlayPause,
        FocusSearch,
        OpenCommand,
        ToggleLyricsScreen,
        TogglePopup,
        ToggleReduceMotion,
        ToggleTint,
        ToggleNotes,
        Back,
        Quit,
    ]
);

fn bind_keys(cx: &mut App) {
    // The player handles these through its configurable keymap.
    use honeyamp_ui::text_input::{AcceptCompletion, Cancel, KEY_CONTEXT, Submit};
    cx.bind_keys([
        gpui::KeyBinding::new("enter", Submit, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("escape", Cancel, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("tab", AcceptCompletion, Some(KEY_CONTEXT)),
    ]);
    album_grid::bind_default_keys(cx);
    search_popup::bind_default_keys(cx);
    // Single letters are bound where no text is typed: in the grid.
    let grid = Some(album_grid::KEY_CONTEXT);
    let lyrics = Some(LyricsScreen::KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("[", ToggleLeft, grid),
        KeyBinding::new("]", ToggleRight, grid),
        KeyBinding::new("t", PlaySelected, grid),
        KeyBinding::new("shift-i", ToggleFormatInfo, grid),
        KeyBinding::new("space", PlayPause, grid),
        KeyBinding::new("/", FocusSearch, grid),
        KeyBinding::new(":", OpenCommand, grid),
        KeyBinding::new("f", ToggleLyricsScreen, grid),
        KeyBinding::new("p", TogglePopup, grid),
        KeyBinding::new("m", ToggleReduceMotion, grid),
        KeyBinding::new("c", ToggleTint, grid),
        KeyBinding::new("!", ToggleNotes, grid),
        KeyBinding::new("escape", Back, lyrics),
        KeyBinding::new("f", ToggleLyricsScreen, lyrics),
        KeyBinding::new("space", PlayPause, lyrics),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
}

/// Commands the command line completes and understands.
const COMMANDS: [&str; 8] =
    ["queue random-album", "queue clear", "panels both", "panels none", "tint off", "tint on", "lyrics", "quit"];

/// Side of the covers of the grid, the queue and the player bar, in pixels.
const THUMB: u32 = 320;
/// Side of the large cover of the playing or open album.
const LARGE: u32 = 640;
/// Covers kept before those far from the viewport are released.
const COVERS_KEPT: usize = 240;

/// What a background job made from the playing album's cover.
struct Art {
    large: Option<Arc<RenderImage>>,
    hero: Option<Arc<RenderImage>>,
    backdrop: Option<Arc<RenderImage>>,
    colors: CoverColors,
}

/// The gallery: owns the views, plays the part of the application.
struct Gallery {
    albums: Vec<Album>,
    /// Folders and cover files of the albums when a library is shown.
    folders: Option<Vec<(PathBuf, PathBuf)>>,
    tint: bool,

    shell: Entity<Shell>,
    grid: Entity<AlbumGrid>,
    center: Entity<CenterView>,
    left: Entity<LeftView>,
    queue: Entity<QueueView>,
    player: Entity<PlayerBar>,
    panel_lyrics: Entity<LyricsView>,
    /// The lyrics of the full-screen view: beside the cover, and under the header of a
    /// narrow window.
    screen_lyrics: [Entity<LyricsView>; 2],
    screen: Entity<LyricsScreen>,
    /// The position shown in whole seconds, to follow the time left once a second.
    shown_second: String,
    search: Entity<TextInput>,
    command: Entity<TextInput>,

    covers: HashMap<usize, Arc<RenderImage>>,
    loading: HashSet<usize>,
    letter_starts: Vec<usize>,

    /// Albums in the queue, the playing one first.
    queued: Vec<usize>,
    playing_track: usize,
    position: f32,
    playing: bool,
    last_tick: Instant,
    ticker: Option<Task<()>>,
    peaks: Arc<[f32]>,
    /// Where the made-up track is and how loud, for the spectrum, while it plays.
    spectrum_feed: Rc<Cell<Option<(f32, f32)>>>,
    /// The lyrics of the playing track.
    lines: Vec<LyricLine>,
    /// The format of the playing track, and whether it is shown (hidden at first).
    format_line: SharedString,
    format_info: bool,

    /// The search popup, while its window is open, and what is typed in it.
    popup: Option<Entity<SearchPopup>>,
    popup_opening: bool,
    query: String,
    /// Albums shown in the popup whose covers have not arrived yet.
    popup_covers: HashSet<usize>,
}

/// The grid key of the album at `index` of the gallery's list.
fn key(index: usize) -> AlbumKey {
    AlbumKey(index as u64)
}

/// The tag notes of the album at `index`: the second album has some, to show the
/// warning on its tile and in its panel.
fn gallery_notes(index: usize) -> Vec<SharedString> {
    if index == 1 {
        vec!["No MusicBrainz release ID".into(), "2 of 9 tracks have no loudness tags".into()]
    } else {
        Vec::new()
    }
}

/// The id of a queue entry: its place and its album. Replacing the queue gives the
/// entries new ids, so a click on an entry that has moved since finds nothing.
fn queue_id(place: usize, album: usize) -> u64 {
    ((place as u64) << 32) | album as u64
}

fn to_rgb(color: Rgba) -> Rgb {
    let channel = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgb::new(channel(color.r), channel(color.g), channel(color.b))
}

/// The letters of the index and, for each, the first album under it.
fn letter_index(albums: &[Album]) -> (Vec<SharedString>, Vec<usize>) {
    let mut letters: Vec<SharedString> = vec!["#".into()];
    letters.extend(('A'..='Z').map(|letter| SharedString::from(letter.to_string())));
    letters.push("А–Я".into());
    let bucket = |album: &Album| match album.sort_key().chars().next() {
        Some(first) if first.is_ascii_alphabetic() => 1 + (first.to_ascii_uppercase() as usize - 'A' as usize),
        Some(first) if first.is_alphabetic() => 27,
        _ => 0,
    };
    let mut starts = vec![usize::MAX; letters.len()];
    for (index, album) in albums.iter().enumerate() {
        let bucket = bucket(album);
        starts[bucket] = starts[bucket].min(index);
    }
    // A letter without albums jumps to the next one that has some.
    let mut next = albums.len().saturating_sub(1);
    for start in starts.iter_mut().rev() {
        if *start == usize::MAX {
            *start = next;
        } else {
            next = *start;
        }
    }
    (letters, starts)
}

impl Gallery {
    fn new(options: &Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The spectra follow the made-up track while it plays, as decibels a little
        // below full scale.
        let spectrum_feed: Rc<Cell<Option<(f32, f32)>>> = Rc::new(Cell::new(None));
        let feed = spectrum_feed.clone();
        honeyamp_ui::spectrum::set_source(cx, move || {
            let (position, loudness) = feed.get()?;
            let levels = data::spectrum(position, loudness, honeyamp_ui::spectrum::BANDS);
            Some(std::array::from_fn(|band| -60.0 + 54.0 * levels[band]))
        });
        let (albums, folders) = match &options.covers {
            Some(root) => {
                let folders = library::scan(root);
                let paths = folders.iter().map(|folder| (folder.dir.clone(), folder.cover.clone())).collect();
                (folders.into_iter().map(|folder| folder.album).collect::<Vec<_>>(), Some(paths))
            }
            None => (data::albums(), None),
        };
        let folders = folders.filter(|_| !albums.is_empty());
        let albums = if albums.is_empty() { data::albums() } else { albums };
        let last = albums.len() - 1;
        let find = |title: &str| albums.iter().position(|album| album.title == title);
        let playing = options.play.map(|index| index.min(last)).or_else(|| find(data::PLAYING_TITLE)).unwrap_or(0);
        let next = find(data::NEXT_TITLE).filter(|next| *next != playing).unwrap_or((playing + 1).min(last));
        let (letters, letter_starts) = letter_index(&albums);
        // Before the shell exists, so that it starts with the right backdrop rule.
        Theme::set_tint_enabled(cx, options.tint);

        let grid = cx.new(|cx| {
            // The gallery's albums never change order, so their places serve as keys.
            let grid_albums = albums
                .iter()
                .enumerate()
                .map(|(index, album)| GridAlbum {
                    missing_cover: false,
                    key: key(index),
                    title: album.title.clone().into(),
                    artist: album.artist.clone().into(),
                    colors: album.colors,
                    collage: Vec::new(),
                    // One album with tag notes, for the warning in its corner.
                    notes: gallery_notes(index),
                })
                .collect();
            AlbumGrid::new(grid_albums, cx)
        });
        let search = cx.new(|cx| TextInput::new("Search", window, cx));
        let command = cx.new(|cx| TextInput::new("", window, cx));
        let panel_lyrics = cx.new(|cx| LyricsView::new(LyricsStyle::panel(), cx));
        let screen_lyrics = [
            cx.new(|cx| LyricsView::new(LyricsStyle::full_screen(), cx)),
            cx.new(|cx| LyricsView::new(LyricsStyle::stacked(), cx)),
        ];
        let colors = albums[playing].colors;
        let screen = cx.new(|cx| {
            let mut screen = LyricsScreen::new(screen_lyrics[0].clone(), screen_lyrics[1].clone(), cx);
            screen.set_back_shortcut(Some("esc".into()), cx);
            screen
        });
        let queue = cx.new(QueueView::new);
        let player = cx.new(PlayerBar::new);
        let title = cx.new(|cx| TitleView::new(search.clone(), cx));
        let center = cx.new(|cx| CenterView::new(grid.clone(), command.clone(), letters, cx));
        let left = cx.new(|cx| LeftView::new(panel_lyrics.clone(), colors, cx));
        let shell = cx.new(|cx| {
            let slots = ShellSlots {
                title: title.into(),
                left: left.clone().into(),
                center: center.clone().into(),
                right: queue.clone().into(),
                bottom: player.clone().into(),
            };
            let mut shell = Shell::new(slots, cx);
            shell.set_panels_immediately(options.panels.0, options.panels.1, cx);
            shell
        });
        let width_hint = shell.read(cx).width_hint();
        let obscured = shell.read(cx).obscured();
        player.update(cx, |player, _| player.set_obscured(obscured));
        grid.update(cx, |grid, cx| {
            grid.set_width_hint(width_hint);
            // The last row dissolves into the ground: keep the selection above that.
            grid.set_metrics(GridMetrics { bottom_inset: views::GRID_FADE - 24.0, ..GridMetrics::default() }, cx);
        });
        center.update(cx, |center, _| center.shell = shell.downgrade());

        cx.subscribe(&grid, Self::on_grid_event).detach();
        cx.subscribe(&center, |this, _, picked: &LetterPicked, cx| {
            let album = this.letter_starts[picked.0];
            this.grid.update(cx, |grid, cx| grid.scroll_to(album, cx));
        })
        .detach();
        cx.subscribe(&queue, |this, _, event: &QueueEvent, cx| {
            // The gallery's queue is not edited by keys.
            let QueueEvent::TrackActivated { entry, track } = *event else { return };
            let place = this.queued.iter().enumerate().position(|(place, album)| queue_id(place, *album) == entry);
            if let Some(place) = place {
                let queued = this.queued.split_off(place);
                this.play(queued, track, 0.0, cx);
            }
        })
        .detach();
        shell.update(cx, |shell, cx| shell.connect_cover(&player, &screen, cx));
        cx.subscribe_in(&player, window, |this, _, event: &PlayerBarEvent, window, cx| match event {
            PlayerBarEvent::ShowScreen => this.set_lyrics_screen(true, window, cx),
            PlayerBarEvent::ShowTrack => {
                if let Some(&index) = this.queued.first() {
                    this.grid.update(cx, |grid, cx| grid.select(index, cx));
                    this.open_album(index, cx);
                    this.grid.update(cx, |grid, cx| grid.put_track_cursor(this.playing_track, cx));
                }
            }
            other => this.on_player_event(*other, cx),
        })
        .detach();
        cx.subscribe(&screen, |this, _, event: &PlayerBarEvent, cx| this.on_player_event(*event, cx)).detach();
        cx.subscribe_in(&screen, window, |this, _, _: &LyricsScreenBack, window, cx| {
            this.set_lyrics_screen(false, window, cx);
        })
        .detach();
        for lyrics in [&panel_lyrics, &screen_lyrics[0], &screen_lyrics[1]] {
            cx.subscribe(lyrics, |this, _, event: &LyricsEvent, cx| {
                let LyricsEvent::LineActivated { time, .. } = *event else { return };
                this.seek(time, cx);
            })
            .detach();
        }
        cx.subscribe_in(&command, window, Self::on_command_event).detach();
        cx.subscribe_in(&search, window, |this, _, event: &TextInputEvent, window, cx| {
            if matches!(event, TextInputEvent::Submitted | TextInputEvent::Cancelled) {
                this.grid.read(cx).focus_handle(cx).focus(window, cx);
            }
        })
        .detach();

        let has_library = folders.is_some();
        let mut gallery = Self {
            albums,
            folders,
            tint: options.tint,
            shell,
            grid,
            center,
            left,
            queue,
            player,
            panel_lyrics,
            screen_lyrics,
            screen,
            shown_second: String::new(),
            search,
            command,
            covers: HashMap::new(),
            loading: HashSet::new(),
            letter_starts,
            queued: Vec::new(),
            playing_track: 0,
            position: 0.0,
            playing: false,
            last_tick: Instant::now(),
            ticker: None,
            peaks: Arc::from(Vec::new()),
            spectrum_feed,
            lines: Vec::new(),
            format_line: SharedString::default(),
            format_info: false,
            popup: None,
            popup_opening: false,
            // With a library there is no telling what it holds: start from a common word.
            query: options.query.clone().unwrap_or_else(|| if has_library { "the" } else { "harbour" }.to_string()),
            popup_covers: HashSet::new(),
        };

        let made_up_default = options.play.is_none() && gallery.folders.is_none();
        let track = options.track.unwrap_or(if made_up_default { data::PLAYING_TRACK } else { 0 });
        gallery.play(vec![playing, next], track, options.position, cx);
        gallery.set_playing(!options.paused, cx);
        gallery.grid.update(cx, |grid, cx| {
            grid.select(options.select.or(options.open).unwrap_or(playing).min(last), cx);
        });
        if let Some(open) = options.open {
            gallery.open_album(open.min(last), cx);
        }
        gallery.grid.read(cx).focus_handle(cx).focus(window, cx);
        if options.command {
            gallery.open_command("queue random", window, cx);
        }
        if options.lyrics_fullscreen {
            gallery.set_lyrics_screen(true, window, cx);
        }
        if !options.keys.is_empty() {
            Self::replay_keys(options.keys.clone(), window, cx);
        }
        gallery
    }

    /// Feeds the keystrokes of `--keys` through GPUI's key dispatch. `wait:<ms>`
    /// pauses.
    fn replay_keys(keys: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |_, cx| {
            let executor = cx.background_executor().clone();
            executor.timer(Duration::from_millis(1500)).await;
            for key in keys {
                if let Some(millis) = key.strip_prefix("wait:") {
                    executor.timer(Duration::from_millis(millis.parse().unwrap_or(0))).await;
                    continue;
                }
                executor.timer(Duration::from_millis(120)).await;
                // The parser wants a static string; a handful of debug keys may leak.
                let key: &'static str = Box::leak(key.into_boxed_str());
                match Keystroke::parse(key) {
                    Ok(keystroke) => {
                        if cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx)).is_err() {
                            return;
                        }
                    }
                    Err(error) => eprintln!("--keys: cannot parse {key:?}: {error}"),
                }
            }
        })
        .detach();
    }

    // ---- covers --------------------------------------------------------------------

    /// Makes the cover of an album in the background, unless it is there or on its way.
    fn want_cover(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.covers.contains_key(&index) || !self.loading.insert(index) {
            return;
        }
        let file = self.folders.as_ref().map(|folders| folders[index].1.clone());
        let colors = self.albums[index].colors;
        let job = cx.background_executor().spawn(async move {
            match file {
                Some(path) => covers::from_file(&path, THUMB).map(|picture| {
                    let colors = images::cover_colors(picture.width, picture.height, &picture.rgba);
                    (images::render_image(picture.width, picture.height, picture.rgba), colors)
                }),
                None => {
                    let picture = covers::painted(colors, index as u64, THUMB);
                    Some((images::render_image(picture.width, picture.height, picture.rgba), None))
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.loading.remove(&index);
                let Some((Some(image), colors)) = result else { return };
                if let Some(colors) = colors {
                    this.albums[index].colors = colors;
                    this.grid.update(cx, |grid, cx| grid.set_colors(key(index), colors, cx));
                }
                // One image for the grid, the queue and the player bar: its texture
                // is freed when the last of them lets go of it.
                this.covers.insert(index, image.clone());
                this.grid.update(cx, |grid, cx| grid.set_cover(key(index), image.clone(), cx));
                for place in (0..this.queued.len()).filter(|place| this.queued[*place] == index) {
                    let entry = queue_id(place, index);
                    this.queue.update(cx, |queue, cx| queue.set_cover(entry, image.clone(), cx));
                    if place == 0 {
                        let colors = this.albums[index].colors;
                        this.player.update(cx, |player, cx| player.set_cover(Some(image.clone()), colors, cx));
                    }
                }
                if this.popup_covers.contains(&index) {
                    this.refresh_popup(false, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Makes the large cover of an album and what derives from it: the cover that
    /// melts into the left panel, the window's backdrop, the tint.
    fn load_art(&mut self, index: usize, for_playing: bool, cx: &mut Context<Self>) {
        let file = self.folders.as_ref().map(|folders| folders[index].1.clone());
        let known = self.albums[index].colors;
        let job = cx.background_executor().spawn(async move {
            let (picture, colors) = match file {
                Some(path) => {
                    let picture = covers::from_file(&path, LARGE)?;
                    let colors = images::cover_colors(picture.width, picture.height, &picture.rgba).unwrap_or(known);
                    (picture, colors)
                }
                None => (covers::painted(known, index as u64, LARGE), known),
            };
            let (width, height) = (picture.width, picture.height);
            let (hero, backdrop) = if for_playing {
                let ground = to_rgb(Palette::tinted(colors).ground);
                (images::hero(width, height, &picture.rgba), images::backdrop(width, height, &picture.rgba, ground))
            } else {
                (None, None)
            };
            Some(Art { large: images::render_image(width, height, picture.rgba), hero, backdrop, colors })
        });
        cx.spawn(async move |this, cx| {
            let Some(art) = job.await else { return };
            this.update(cx, |this, cx| {
                // The full-screen lyrics draw the large cover themselves.
                ImageStore::track_option(cx, art.large.as_ref());
                if for_playing {
                    if this.queued.first() != Some(&index) {
                        return;
                    }
                    this.albums[index].colors = art.colors;
                    this.apply_tint(cx);
                    this.shell.update(cx, |shell, cx| shell.set_backdrop(art.backdrop, cx));
                    this.center.update(cx, |_, cx| cx.notify());
                    this.left.update(cx, |left, cx| {
                        left.cover = art.hero;
                        left.colors = art.colors;
                        cx.notify();
                    });
                    this.screen.update(cx, |screen, cx| screen.set_cover(art.large.clone(), art.colors, cx));
                }
                if let Some(large) = art.large
                    && this.grid.read(cx).open_album() == Some(key(index))
                {
                    this.grid.update(cx, |grid, cx| grid.set_large_cover(key(index), large, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_tint(&mut self, cx: &mut Context<Self>) {
        let colors = self.queued.first().map(|index| self.albums[*index].colors);
        Theme::set_tint(cx, colors);
    }

    // ---- the grid ------------------------------------------------------------------

    fn on_grid_event(&mut self, _: Entity<AlbumGrid>, event: &GridEvent, cx: &mut Context<Self>) {
        // Keys are places in the gallery's list; anything else is not ours.
        let index = |key: AlbumKey| usize::try_from(key.0).ok().filter(|index| *index < self.albums.len());
        match event {
            GridEvent::RangeChanged { top: visible, nearby, .. } => {
                let nearby: Vec<usize> = nearby.iter().filter_map(|key| index(*key)).collect();
                for album in &nearby {
                    self.want_cover(*album, cx);
                }
                // Covers far from the viewport give their memory back: the gallery
                // drops its copy and the grid lets go of its own.
                if self.covers.len() > COVERS_KEPT {
                    let far: Vec<usize> = self
                        .covers
                        .keys()
                        .copied()
                        .filter(|album| !nearby.contains(album) && !self.queued.contains(album))
                        .collect();
                    for album in far {
                        self.covers.remove(&album);
                        self.grid.update(cx, |grid, cx| grid.release_cover(key(album), cx));
                    }
                }
                let letter = self.letter_starts.iter().rposition(|start| *start <= visible.start);
                self.center.update(cx, |center, cx| center.set_letter(letter, cx));
            }
            GridEvent::OpenRequested(album) => {
                if let Some(album) = index(*album) {
                    self.open_album(album, cx);
                }
            }
            GridEvent::Play(album) | GridEvent::TrackActivated { album, track: _ } => {
                let Some(album) = index(*album) else { return };
                let track = if let GridEvent::TrackActivated { track, .. } = event { *track } else { 0 };
                let next = (album + 1).min(self.albums.len() - 1);
                self.play(vec![album, next], track, 0.0, cx);
                self.set_playing(true, cx);
            }
            // The gallery queues whole albums, also for a single track.
            GridEvent::PlayNext(album) | GridEvent::TrackPlayNext { album, .. } => {
                let Some(album) = index(*album) else { return };
                self.queued.insert(1.min(self.queued.len()), album);
                self.refresh_queue(cx);
            }
            GridEvent::Enqueue(album) | GridEvent::TrackEnqueue { album, .. } => {
                let Some(album) = index(*album) else { return };
                self.queued.push(album);
                self.refresh_queue(cx);
            }
            // The gallery shows albums only: it has no groups and nowhere to link to.
            GridEvent::Selected(_)
            | GridEvent::Closed(_)
            | GridEvent::ContextMenu { .. }
            | GridEvent::GroupAlbumOpenRequested { .. }
            | GridEvent::LinkActivated { .. } => {}
        }
    }

    fn open_album(&mut self, index: usize, cx: &mut Context<Self>) {
        let album = &self.albums[index];
        // The gallery has no other views to lead to: the links lead nowhere.
        let mut meta = vec![MetaPart::link(album.artist.clone(), 0)];
        if album.year > 0 {
            meta.push(MetaPart::link(album.year.to_string(), 1));
        }
        if !album.genre.is_empty() {
            meta.push(MetaPart::link(album.genre.clone(), 2));
        }
        meta.push(MetaPart::text(format!("{} tracks", album.tracks.len())));
        meta.push(MetaPart::text(format::duration(album.duration())));
        let details = AlbumDetails {
            layout: Default::default(),
            meta,
            tracks: album
                .tracks
                .iter()
                .map(|track| AlbumTrack {
                    explicit: false,
                    id: u128::from(track.number),
                    disc: track.disc,
                    number: track.number.to_string().into(),
                    title: track.title.clone().into(),
                    duration: format::duration(track.duration).into(),
                    mark: TrackMark::None,
                })
                .collect(),
            playing: (self.queued.first() == Some(&index)).then_some(self.playing_track),
            reasons: Vec::new(),
            notes: gallery_notes(index),
        };
        self.grid.update(cx, |grid, cx| grid.open(key(index), details, cx));
        self.load_art(index, false, cx);
    }

    // ---- playback ------------------------------------------------------------------

    fn track_duration(&self) -> f32 {
        self.queued
            .first()
            .and_then(|album| self.albums[*album].tracks.get(self.playing_track))
            .map_or(0.0, |track| track.duration)
    }

    /// Replaces the queue and starts a track of its first album.
    fn play(&mut self, queued: Vec<usize>, track: usize, position: f32, cx: &mut Context<Self>) {
        let Some(&index) = queued.first() else { return };
        let album_changed = self.queued.first() != Some(&index);
        self.queued = queued;
        let album = &self.albums[index];
        self.playing_track = track.min(album.tracks.len().saturating_sub(1));
        let Some(track) = album.tracks.get(self.playing_track).cloned() else { return };
        self.position = position.clamp(0.0, track.duration);
        self.last_tick = Instant::now();

        let lines: Vec<LyricLine> = match &self.folders {
            Some(folders) => library::lyrics(&folders[index].0, &track).unwrap_or_default(),
            None => data::lyrics(),
        };
        self.lines = lines.clone();
        let seed = (index * 131 + self.playing_track) as u64;
        self.peaks = data::waveform(seed, 480).into();
        let bitrate = 128 + (seed * 7) % 64;
        let (title, artist): (SharedString, SharedString) = (track.title.clone().into(), album.artist.clone().into());
        let album_line: SharedString =
            if album.year > 0 { format!("{} · {}", album.title, album.year) } else { album.title.clone() }.into();
        self.format_line = format!("Opus 48 kHz {bitrate} kbps").into();
        let format_line = self.shown_format();
        let colors = album.colors;
        let album_title: SharedString = album.title.clone().into();
        let duration = track.duration;
        let position = self.position;
        let peaks = self.peaks.clone();

        self.player.update(cx, |player, cx| {
            player.set_track(
                Some(PlayerTrack {
                    seek_mode: honeyamp_ui::waveform::SeekMode::Immediate,
                    title: title.clone(),
                    artist: artist.clone(),
                    album: album_title,
                    cover: self.covers.get(&index).cloned(),
                    colors,
                    codec: "Opus".into(),
                    detail: format!("48 kHz · {bitrate} kbps").into(),
                    duration,
                    no_gain: false,
                    explicit: false,
                    line: Vec::new(),
                }),
                cx,
            );
            player.set_peaks(peaks.clone(), cx);
            player.set_position(position, cx);
        });
        for lyrics in [&self.panel_lyrics, &self.screen_lyrics[0], &self.screen_lyrics[1]] {
            lyrics.update(cx, |lyrics, cx| lyrics.set_lines(lines.clone(), position, cx));
        }
        self.left.update(cx, |left, cx| {
            left.title = title.clone();
            left.artist = artist.clone();
            left.album = album_line.clone();
            left.format = format_line.clone();
            left.colors = colors;
            if album_changed {
                left.cover = None;
            }
            cx.notify();
        });
        self.screen.update(cx, |screen, cx| {
            let cover = if album_changed { None } else { screen.cover() };
            let track = ScreenTrack {
                seek_mode: honeyamp_ui::waveform::SeekMode::Immediate,
                title,
                artist,
                album: album_line,
                artists: Vec::new(),
                album_parts: Vec::new(),
                format: format_line,
                colors,
                cover,
                duration,
            };
            screen.set_track(Some(track), cx);
            screen.set_peaks(peaks, cx);
            screen.set_position(position, cx);
        });
        let playing_track = self.playing_track;
        self.grid.update(cx, |grid, cx| {
            grid.set_playing(Some(key(index)), None, cx);
            grid.set_playing_track(key(index), Some(playing_track), cx);
        });
        self.refresh_queue(cx);
        if album_changed {
            self.apply_tint(cx);
            self.load_art(index, true, cx);
        }
        self.want_cover(index, cx);
    }

    fn refresh_queue(&mut self, cx: &mut Context<Self>) {
        let albums: Vec<QueueAlbum> = self
            .queued
            .iter()
            .enumerate()
            .map(|(place, index)| {
                let album = &self.albums[*index];
                let mut detail = vec![album.date.clone()];
                if let Some(genre) = album.genre.split(';').next().filter(|genre| !genre.is_empty()) {
                    detail.push(genre.to_string());
                }
                detail.push(format::duration(album.duration()));
                QueueAlbum {
                    playlist: false,
                    collection: None,
                    missing_cover: false,
                    id: queue_id(place, *index),
                    title: album.title.clone().into(),
                    artist: album.artist.clone().into(),
                    detail: detail.join(" · ").into(),
                    colors: album.colors,
                    cover: self.covers.get(index).cloned(),
                    tracks: album
                        .tracks
                        .iter()
                        .enumerate()
                        .map(|(row, track)| QueueTrack {
                            explicit: false,
                            disc: 1,
                            artist: None,
                            upcoming: (place > 0 || row > self.playing_track).then_some(row),
                            id: (place as u64) << 32 | u64::from(track.number),
                            number: track.number.to_string().into(),
                            title: track.title.clone().into(),
                            duration: format::duration(track.duration).into(),
                        })
                        .collect(),
                    whole: true,
                }
            })
            .collect();
        let queued = self.queued.clone();
        for index in queued {
            self.want_cover(index, cx);
        }
        let playing = self.queued.first().map(|album| (queue_id(0, *album), self.playing_track));
        let remaining = self.remaining();
        self.queue.update(cx, |queue, cx| {
            queue.set_queue(albums, playing, true, cx);
            queue.set_remaining(remaining, cx);
        });
    }

    /// The time left in the queue, as the heading shows it.
    fn remaining(&self) -> String {
        let mut seconds = -self.position;
        for (place, index) in self.queued.iter().enumerate() {
            let skip = if place == 0 { self.playing_track } else { 0 };
            seconds += self.albums[*index].tracks.iter().skip(skip).map(|track| track.duration).sum::<f32>();
        }
        format!("{} left", format::duration(seconds))
    }

    fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.playing = playing;
        self.last_tick = Instant::now();
        self.player.update(cx, |player, cx| player.set_playing(playing, cx));
        self.screen.update(cx, |screen, cx| screen.set_playing(playing, cx));
        // The clock of the simulated player exists only while it plays: a paused
        // gallery has no timer at all.
        self.ticker = playing.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(33)).await;
                    if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        if !playing {
            self.spectrum_feed.set(None);
        }
        honeyamp_ui::spectrum::wake(cx);
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.position += now.duration_since(self.last_tick).as_secs_f32();
        self.last_tick = now;
        if self.position >= self.track_duration() {
            self.next_track(cx);
            return;
        }
        self.apply_position(false, cx);
    }

    fn next_track(&mut self, cx: &mut Context<Self>) {
        let Some(&album) = self.queued.first() else { return };
        if self.playing_track + 1 < self.albums[album].tracks.len() {
            let track = self.playing_track + 1;
            self.play(self.queued.clone(), track, 0.0, cx);
        } else if self.queued.len() > 1 {
            self.play(self.queued[1..].to_vec(), 0, 0.0, cx);
        } else {
            // The queue has ended: stop.
            self.position = self.track_duration();
            self.set_playing(false, cx);
        }
    }

    fn previous_track(&mut self, cx: &mut Context<Self>) {
        // A few seconds in, "previous" restarts the track.
        if self.position > 3.0 || self.playing_track == 0 {
            self.seek(0.0, cx);
        } else {
            let track = self.playing_track - 1;
            self.play(self.queued.clone(), track, 0.0, cx);
        }
    }

    fn seek(&mut self, position: f32, cx: &mut Context<Self>) {
        self.position = position.clamp(0.0, self.track_duration());
        self.last_tick = Instant::now();
        self.apply_position(true, cx);
    }

    /// Tells the views where playback is. They decide what that changes on screen.
    fn apply_position(&mut self, force: bool, cx: &mut Context<Self>) {
        let position = self.position;
        let duration = self.track_duration();
        let progress = if duration > 0.0 { position / duration } else { 0.0 };
        let second = format::position(position);
        self.player.update(cx, |player, cx| player.set_position(position, cx));
        let loudness = self.peaks.get((progress * self.peaks.len() as f32) as usize).copied().unwrap_or(0.0);
        self.spectrum_feed.set(self.playing.then_some((position, loudness)));
        self.panel_lyrics.update(cx, |lyrics, cx| lyrics.set_position(position, cx));
        for lyrics in &self.screen_lyrics {
            lyrics.update(cx, |lyrics, cx| lyrics.set_position(position, cx));
        }
        self.screen.update(cx, |screen, cx| screen.set_position(position, cx));
        if force || self.shown_second != second {
            let remaining = self.remaining();
            self.queue.update(cx, |queue, cx| queue.set_remaining(remaining, cx));
            self.shown_second = second;
        }
    }

    fn on_player_event(&mut self, event: PlayerBarEvent, cx: &mut Context<Self>) {
        match event {
            PlayerBarEvent::ShowTrack
            | PlayerBarEvent::TrackMenu(_)
            | PlayerBarEvent::ShowScreen
            | PlayerBarEvent::ShowSound
            | PlayerBarEvent::StopExternal
            | PlayerBarEvent::Shuffle
            | PlayerBarEvent::Repeat => {}
            PlayerBarEvent::PlayPause => self.set_playing(!self.playing, cx),
            PlayerBarEvent::Previous => self.previous_track(cx),
            PlayerBarEvent::Next => self.next_track(cx),
            PlayerBarEvent::Seek(position) => self.seek(position, cx),
            PlayerBarEvent::ToggleMute => {
                let muted = !self.player.read(cx).muted();
                self.player.update(cx, |player, cx| player.set_muted(muted, cx));
                self.screen.update(cx, |screen, cx| screen.set_muted(muted, cx));
            }
            PlayerBarEvent::Volume(volume) => {
                self.player.update(cx, |player, cx| player.set_volume(volume, cx));
                self.screen.update(cx, |screen, cx| screen.set_volume(volume, cx));
            }
        }
    }

    // ---- command line, lyrics screen, popup ----------------------------------------

    fn open_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.command.update(cx, |input, cx| {
            input.set_text(text, window, cx);
            input.set_completion(completion_for(text), cx);
        });
        self.center.update(cx, |center, cx| center.set_command_open(true, cx));
        self.command.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn on_command_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Changed | TextInputEvent::CompletionAccepted => {
                let text = input.read(cx).text().to_string();
                input.update(cx, |input, cx| input.set_completion(completion_for(&text), cx));
            }
            TextInputEvent::Submitted | TextInputEvent::Cancelled => {
                let command = input.read(cx).text().trim().to_string();
                self.center.update(cx, |center, cx| center.set_command_open(false, cx));
                self.grid.read(cx).focus_handle(cx).focus(window, cx);
                if *event == TextInputEvent::Submitted {
                    self.run_command(&command, window, cx);
                }
            }
        }
    }

    fn run_command(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            "queue random-album" => {
                let random = (self.position * 1000.0) as usize % self.albums.len();
                self.queued.push(random);
                self.refresh_queue(cx);
            }
            "queue clear" => {
                self.queued.truncate(1);
                self.refresh_queue(cx);
            }
            "panels both" | "panels none" => {
                let open = command == "panels both";
                self.shell.update(cx, |shell, cx| {
                    shell.set_left_open(open, cx);
                    shell.set_right_open(open, cx);
                });
            }
            "tint off" | "tint on" => self.set_tint(command == "tint on", cx),
            "lyrics" => self.set_lyrics_screen(true, window, cx),
            "quit" => cx.quit(),
            _ => {}
        }
    }

    /// Tint off also hides the backdrop: the theme and the shell see to both.
    fn set_tint(&mut self, tint: bool, cx: &mut Context<Self>) {
        self.tint = tint;
        Theme::set_tint_enabled(cx, tint);
    }

    /// The format line as the panels show it: empty while the format is hidden.
    fn shown_format(&self) -> SharedString {
        if self.format_info { self.format_line.clone() } else { SharedString::default() }
    }

    fn toggle_format_info(&mut self, cx: &mut Context<Self>) {
        self.format_info = !self.format_info;
        let (shown, line) = (self.format_info, self.shown_format());
        self.player.update(cx, |player, cx| player.set_format_shown(shown, cx));
        self.left.update(cx, |left, cx| {
            left.format = line.clone();
            cx.notify();
        });
        self.screen.update(cx, |screen, cx| screen.set_format_shown(shown, cx));
    }

    fn set_lyrics_screen(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        let view = shown.then(|| AnyView::from(self.screen.clone()));
        self.shell.update(cx, |shell, cx| shell.set_overlay(view, cx));
        if shown {
            self.screen.update(cx, |screen, cx| screen.reset_layout(cx));
            self.screen.read(cx).focus_handle(cx).focus(window, cx);
        } else {
            self.grid.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// Made-up search: plain substring matching over the gallery's albums. Returns
    /// the sections, the summary, and the albums whose covers the rows show.
    fn search_results(&self, query: &str) -> (Vec<SearchSection>, String, Vec<usize>) {
        let needle = query.trim().to_lowercase();
        let find = |text: &str| {
            let at = text.to_lowercase().find(&needle)?;
            // One matched range per text.
            Some(std::iter::once(at..at + needle.len()).collect::<Vec<_>>())
        };
        let row =
            |index: usize, title: &str, matches, subtitle: String, stacked: bool, meta: SearchMeta, action: &str| {
                let row = SearchRow {
                    explicit: false,
                    missing_cover: false,
                    // Given by the section below.
                    id: 0,
                    covers: vec![self.covers.get(&index).cloned()],
                    artist_picture: None,
                    colors: self.albums[index].colors,
                    round: false,
                    title: title.to_string().into(),
                    matches,
                    subtitle: subtitle.into(),
                    stacked,
                    meta,
                    action: action.to_string().into(),
                };
                (index, row)
            };
        let (mut albums, mut artists, mut tracks, mut lines) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if !needle.is_empty() {
            let mut seen_artists = HashSet::new();
            for (index, album) in self.albums.iter().enumerate() {
                if let Some(matches) = find(&album.title) {
                    let meta = SearchMeta::Text(format!("{} tracks", album.tracks.len()).into());
                    albums.push(row(
                        index,
                        &album.title,
                        matches,
                        format!("{} · {}", album.artist, album.year),
                        false,
                        meta,
                        "Play album",
                    ));
                }
                if let Some(matches) = find(&album.artist)
                    && seen_artists.insert(album.artist.clone())
                {
                    let count = self.albums.iter().filter(|other| other.artist == album.artist).count();
                    let meta = SearchMeta::Text(format!("{count} albums").into());
                    let (_, artist) = row(index, &album.artist, matches, String::new(), false, meta, "Show artist");
                    artists.push((index, SearchRow { round: true, ..artist }));
                }
                for track in &album.tracks {
                    if let Some(matches) = find(&track.title) {
                        let meta = SearchMeta::Text(format::duration(track.duration).into());
                        tracks.push(row(
                            index,
                            &track.title,
                            matches,
                            format!("{} · {}", album.artist, album.title),
                            false,
                            meta,
                            "Play track",
                        ));
                    }
                }
            }
            if let Some(&playing) = self.queued.first() {
                let album = &self.albums[playing];
                let title = album.tracks.get(self.playing_track).map_or("", |track| track.title.as_str());
                for line in &self.lines {
                    if let Some(matches) = find(&line.text) {
                        let meta = SearchMeta::Timestamp(format::position(line.time).into());
                        lines.push(row(
                            playing,
                            &line.text,
                            matches,
                            format!("{title} · {}", album.artist),
                            true,
                            meta,
                            "Play from line",
                        ));
                    }
                }
            }
        }
        let total = albums.len() + artists.len() + tracks.len() + lines.len();
        let mut shown = Vec::new();
        let mut section = |kind: u64, title: &str, unit: &str, mut rows: Vec<(usize, SearchRow)>| {
            let found = rows.len();
            rows.truncate(3);
            let count =
                if found > rows.len() { format!("{} of {found}{unit}", rows.len()) } else { format!("{found}") };
            shown.extend(rows.iter().map(|(index, _)| *index));
            // An id from the kind of result, its album and its place in the section.
            let rows = rows
                .into_iter()
                .enumerate()
                .map(|(place, (index, row))| SearchRow {
                    id: (kind << 48) | ((index as u64) << 8) | place as u64,
                    ..row
                })
                .collect();
            SearchSection { title: title.to_string().into(), count: count.into(), rows }
        };
        let sections = vec![
            section(1, "Albums", "", albums),
            section(2, "Artists", "", artists),
            section(3, "Tracks", "", tracks),
            section(4, "Lyrics", " lines", lines),
        ];
        let summary = if needle.is_empty() { String::new() } else { format!("{total} matches") };
        (sections, summary, shown)
    }

    /// Searches for what is typed in the popup and shows the results there. Covers
    /// that are missing are fetched; the results are shown again when they arrive.
    fn refresh_popup(&mut self, new_query: bool, cx: &mut Context<Self>) {
        let Some(popup) = self.popup.clone() else { return };
        let (sections, summary, shown) = self.search_results(&self.query.clone());
        popup.update(cx, |popup, cx| {
            if new_query {
                popup.set_results(sections, summary, cx);
            } else {
                popup.update_results(sections, summary, cx);
            }
        });
        self.popup_covers = shown.into_iter().filter(|index| !self.covers.contains_key(index)).collect();
        for index in self.popup_covers.clone() {
            self.want_cover(index, cx);
        }
    }

    /// Opens the second window with the search popup.
    fn open_popup(&mut self, cx: &mut Context<Self>) {
        if self.popup_opening {
            return;
        }
        self.popup_opening = true;
        let candidates = search_popup::window_candidates("honeyamp-gallery", false, cx);
        let query = self.query.clone();
        cx.spawn(async move |this, cx| {
            let mut failures = Vec::new();
            for (kind, options) in candidates {
                let gallery = this.clone();
                let query = query.clone();
                let opened = cx.open_window(options, move |window, cx| {
                    search_popup::prepare_window(window);
                    let popup = cx.new(|cx| SearchPopup::new(window, cx));
                    popup.update(cx, |popup, cx| {
                        popup.input().update(cx, |input, cx| input.set_text(&query, window, cx))
                    });
                    let handle = window.window_handle();
                    cx.subscribe(&popup, move |_, event: &SearchPopupEvent, cx| match event {
                        SearchPopupEvent::QueryChanged(query) => {
                            let _ = gallery.update(cx, |gallery, cx| {
                                gallery.query = query.clone();
                                gallery.refresh_popup(true, cx);
                            });
                        }
                        SearchPopupEvent::Dismissed => {
                            handle.update(cx, |_, window, _| window.remove_window()).ok();
                        }
                        SearchPopupEvent::Activated { .. }
                        | SearchPopupEvent::ContextMenu { .. }
                        | SearchPopupEvent::SelectionChanged(_)
                        | SearchPopupEvent::CommandPicked(_) => {}
                    })
                    .detach();
                    popup.read(cx).focus_handle(cx).focus(window, cx);
                    // On macOS the window opens hidden and shows once activated.
                    window.activate_window();
                    cx.new(|_| PopupWindow { popup })
                });
                match opened.await.and_then(|window| window.read_with(cx, |root, _| root.popup.clone())) {
                    Ok(popup) => {
                        let _ = this.update(cx, |gallery, cx| {
                            gallery.popup_opening = false;
                            gallery.popup = Some(popup);
                            gallery.refresh_popup(true, cx);
                        });
                        return;
                    }
                    Err(error) => failures.push(format!("{kind}: {error}")),
                }
            }
            let _ = this.update(cx, |gallery, _| gallery.popup_opening = false);
            eprintln!("gallery: cannot open the popup window: {}", failures.join("; "));
        })
        .detach();
    }
}

/// The rest of the first command that starts with what is typed.
fn completion_for(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    COMMANDS.iter().find_map(|command| command.strip_prefix(text)).unwrap_or_default().to_string()
}

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_action(cx.listener(|this, _: &ToggleLeft, _, cx| {
                this.shell.update(cx, |shell, cx| shell.set_left_open(!shell.left_open(), cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleRight, _, cx| {
                this.shell.update(cx, |shell, cx| shell.set_right_open(!shell.right_open(), cx));
            }))
            .on_action(cx.listener(|this, _: &PlaySelected, _, cx| {
                let selected = this.grid.read(cx).selected();
                let next = (selected + 1).min(this.albums.len() - 1);
                this.play(vec![selected, next], 0, 0.0, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFormatInfo, _, cx| this.toggle_format_info(cx)))
            .on_action(cx.listener(|this, _: &PlayPause, _, cx| this.set_playing(!this.playing, cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search.read(cx).focus_handle(cx).focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenCommand, window, cx| this.open_command("", window, cx)))
            .on_action(cx.listener(|this, _: &ToggleLyricsScreen, window, cx| {
                let shown = this.shell.read(cx).has_overlay();
                this.set_lyrics_screen(!shown, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Back, window, cx| this.set_lyrics_screen(false, window, cx)))
            .on_action(cx.listener(|this, _: &TogglePopup, _, cx| this.open_popup(cx)))
            .on_action(cx.listener(|_, _: &ToggleReduceMotion, _, cx| {
                cx.update_global::<Clock, _>(|clock, _| clock.set_reduce_motion(!clock.reduce_motion()));
            }))
            .on_action(cx.listener(|this, _: &ToggleTint, _, cx| this.set_tint(!this.tint, cx)))
            .on_action(cx.listener(|this, _: &ToggleNotes, _, cx| {
                this.grid.update(cx, |grid, cx| grid.toggle_notes(cx));
            }))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .child(self.shell.clone())
    }
}

fn main() -> ExitCode {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) if message.is_empty() => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("gallery: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    if options.list {
        let albums = match &options.covers {
            Some(root) => library::scan(root).into_iter().map(|folder| folder.album).collect(),
            None => data::albums(),
        };
        for (index, album) in albums.iter().enumerate() {
            println!("{index:4}  {} - {}", album.title, album.artist);
        }
        return ExitCode::SUCCESS;
    }

    honeyamp_ui::application().run(move |cx: &mut App| {
        honeyamp_ui::init(cx);
        bind_keys(cx);
        cx.update_global::<Clock, _>(|clock, _| {
            clock.set_time_scale(options.time_scale);
            clock.set_reduce_motion(options.reduce_motion);
        });
        honeyamp_ui::debug::from_env(cx);
        let (width, height) = options.size;
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("honeyamp-gallery".into()),
            ..shell::window_options("honeyamp gallery")
        };
        let with_popup = options.popup;
        let opened = cx.open_window(window_options, move |window, cx| cx.new(|cx| Gallery::new(&options, window, cx)));
        cx.spawn(async move |cx| {
            let result = opened.await;
            cx.update(|cx| {
                match result {
                    Ok(window) => {
                        if with_popup {
                            let _ = window.update(cx, |gallery, _, cx| gallery.open_popup(cx));
                        }
                    }
                    Err(error) => {
                        eprintln!("gallery: cannot open a window: {error}");
                        cx.quit();
                        return;
                    }
                }
                cx.on_window_closed(|cx, _| {
                    if cx.windows().is_empty() {
                        cx.quit();
                    }
                })
                .detach();
                cx.activate(true);
            });
        })
        .detach();
    });
    ExitCode::SUCCESS
}
