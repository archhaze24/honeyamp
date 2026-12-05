//! Throwaway prototype of the honeyamp main screen: a dense, virtualized album grid
//! with an album that opens inline, keyboard navigation and frame time measurement.

mod bench;
mod grid;
mod library;
mod metrics;
mod thumbs;

use std::{path::PathBuf, process::ExitCode, time::Instant};

use gpui::{App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

use grid::GridView;

const USAGE: &str = "\
Usage: ui-grid-spike [options] <library root>

The library root holds <album artist>/<YYYY> - <album>/ folders with a cover.jpg each.

Options:
  --bench-scroll        scroll the whole grid for about 10 seconds, opening and closing
                        a few albums on the way, print a report to stdout and exit
  --bench-seconds <n>   length of the bench run (default 10)
  --hud                 start with the frame time HUD shown
  --size <W>x<H>        window size in logical pixels (default 1280x800)
  --mem-thumbs <n>      thumbnails kept in memory (default 160)
  --workers <n>         cover decoding threads (default: cores - 1, at most 4)

Debug options, for checking states without a keyboard:
  --select <index>      select the album with this index (albums are sorted by title)
  --open <index>        open this album at startup
  --scroll-to <row>     start with this grid row at the top
  --keys \"<keys>\"       replay keystrokes after startup, e.g. \"j j l enter wait:500 g g\"
  --anim-scale <f>      stretch all animations by this factor (20 = slow motion)

Keys: h j k l or arrows move, g g / G jump to start / end, ctrl-d / ctrl-u half a page,
Enter opens or closes the album, Esc closes, f toggles the HUD, F cycles GPUI's own
frame time overlay, cmd-q / ctrl-q quits.
";

#[derive(Clone)]
pub struct Options {
    pub root: PathBuf,
    pub bench: bool,
    pub bench_seconds: f32,
    pub hud: bool,
    pub size: (f32, f32),
    pub mem_thumbs: usize,
    pub workers: usize,
    pub select: Option<usize>,
    pub open: Option<usize>,
    pub scroll_to: Option<usize>,
    pub keys: Vec<String>,
    pub anim_scale: f32,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let cores = std::thread::available_parallelism().map_or(2, |cores| cores.get());
        let mut options = Self {
            root: PathBuf::new(),
            bench: false,
            bench_seconds: 10.0,
            hud: false,
            size: (1280.0, 800.0),
            mem_thumbs: 160,
            workers: cores.saturating_sub(1).clamp(1, 4),
            select: None,
            open: None,
            scroll_to: None,
            keys: Vec::new(),
            anim_scale: 1.0,
        };
        let mut root = None;

        fn value<T: std::str::FromStr>(flag: &str, args: &mut impl Iterator<Item = String>) -> Result<T, String> {
            let text = args.next().ok_or(format!("{flag} needs a value"))?;
            text.parse().map_err(|_| format!("{flag}: cannot read {text:?}"))
        }

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => return Err(String::new()),
                "--bench-scroll" => options.bench = true,
                "--bench-seconds" => options.bench_seconds = value(&arg, &mut args)?,
                "--hud" => options.hud = true,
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
                "--mem-thumbs" => options.mem_thumbs = value(&arg, &mut args)?,
                "--workers" => options.workers = value(&arg, &mut args)?,
                "--select" => options.select = Some(value(&arg, &mut args)?),
                "--open" => options.open = Some(value(&arg, &mut args)?),
                "--scroll-to" => options.scroll_to = Some(value(&arg, &mut args)?),
                "--keys" => {
                    let text: String = value(&arg, &mut args)?;
                    options.keys = text.split([' ', ',']).filter(|key| !key.is_empty()).map(str::to_string).collect();
                }
                "--anim-scale" => options.anim_scale = value(&arg, &mut args)?,
                flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
                _ if root.is_none() => root = Some(PathBuf::from(arg)),
                _ => return Err(format!("unexpected argument {arg:?}")),
            }
        }

        options.root = root.ok_or("missing <library root>")?;
        if !(1.0..=600.0).contains(&options.bench_seconds) {
            return Err("--bench-seconds must be between 1 and 600".into());
        }
        if !(0.0..=1000.0).contains(&options.anim_scale) {
            return Err("--anim-scale must be between 0 and 1000".into());
        }
        options.mem_thumbs = options.mem_thumbs.max(16);
        Ok(options)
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
            eprintln!("ui-grid-spike: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let scan_started = Instant::now();
    let albums = library::scan(&options.root);
    eprintln!("found {} albums in {:.1} ms", albums.len(), metrics::millis(scan_started.elapsed()));
    if albums.is_empty() {
        eprintln!("ui-grid-spike: no album folders under {:?}", options.root);
        return ExitCode::FAILURE;
    }

    Application::with_platform(gpui_platform::current_platform(false)).run(move |cx: &mut App| {
        grid::bind_keys(cx);
        let (width, height) = options.size;
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("honeyamp ui-grid spike".into()), ..Default::default() }),
                window_min_size: Some(size(px(420.0), px(320.0))),
                app_id: Some("honeyamp-ui-grid-spike".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| GridView::new(albums, options, window, cx)),
        );
        if let Err(error) = window {
            eprintln!("ui-grid-spike: cannot open a window: {error}");
            cx.quit();
            return;
        }
        // The spike is a single window: closing it ends the process on every platform.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
