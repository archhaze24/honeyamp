//! Play files or album folders on the default output device, with a few commands on standard
//! input. A way to listen for gaps between the tracks of an album and to try the transport.
//!
//! ```sh
//! cargo run --release -p honeyamp-audio --example play -- "Music/Artist/1999 - Album"
//! ```
//!
//! `--help` lists the options and the commands.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use honeyamp_audio::output::DeviceOutput;
use honeyamp_audio::{DeviceChange, Engine, EngineConfig, Event, PlaybackState, Track, TrackId};

const EXTENSIONS: [&str; 3] = ["flac", "opus", "mp3"];

const HELP: &str = "\
play: listen to audio files through the honeyamp playback engine

Plays FLAC, Opus and MP3 files on the system's default output device, one after the other
and without gaps between them, as an album is meant to be heard. Use it to check that tracks
which flow into each other join without a click or a pause, and to try pausing, seeking and
skipping.

Usage: play [OPTIONS] <FILE or FOLDER>...

Folders are searched together with their subfolders, and their audio files play in file name
order. Files and folders play in the order they are given.

Options:
  --gain DB                 play every track this many decibels louder (negative: quieter)
  --volume PERCENT          the volume at the start; 100 is full level (the default)
  --pause-on-device-change  pause when the system switches to another output device, for
                            example when headphones are unplugged (default: keep playing)
  -h, --help                show this help

While it plays, type a command and press Enter:
  p            pause, or resume
  n            next track
  e            go to 10 seconds before the end of the track, to hear the change to the next
  s SECONDS    go to this position in the track
  + SECONDS    jump forward
  - SECONDS    jump back
  v PERCENT    set the volume
  i            show the track and the position
  q            quit

Checking a join is done by ear: play an album whose tracks flow into each other, press e
near the end of a track and listen. A clean join sounds exactly like the album; a click,
a dropout or a short pause at the change is a fault.

Every event (a track starting or finishing, a pause, a seek) is printed with the seconds
since the program started. When the program ends it prints \"underruns: N\": how many times
the output ran out of audio while playing. Each one is a moment of silence, so anything
above 0 means a gap was heard that is not in the files.";

const COMMANDS: &str = "commands: p, n, e, s SECONDS, + SECONDS, - SECONDS, v PERCENT, i, q";

enum Input {
    Event(Event),
    Line(String),
    StdinClosed,
}

struct Options {
    files: Vec<PathBuf>,
    gain_db: f64,
    volume: f32,
    pause_on_device_change: bool,
}

/// What the command line asks for.
enum Request {
    Play(Options),
    Help,
}

fn usage() -> &'static str {
    "usage: play [--gain DB] [--volume PERCENT] [--pause-on-device-change] <FILE or FOLDER>...\n\
     `play --help` explains the options and the commands."
}

fn parse_arguments() -> Result<Request, String> {
    let mut options = Options { files: Vec::new(), gain_db: 0.0, volume: 1.0, pause_on_device_change: false };
    let mut inputs = Vec::new();
    let mut arguments = std::env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = |name: &str| -> Result<f64, String> {
            let text = arguments.next().ok_or(format!("{name} needs a value"))?;
            text.to_string_lossy().parse::<f64>().map_err(|_| format!("{name}: not a number"))
        };
        match argument.to_str() {
            Some("--gain") => options.gain_db = value("--gain")?,
            Some("--volume") => options.volume = (value("--volume")? / 100.0) as f32,
            Some("--pause-on-device-change") => options.pause_on_device_change = true,
            Some("--help" | "-h") => return Ok(Request::Help),
            Some(option) if option.starts_with("--") => return Err(format!("unknown option {option}\n{}", usage())),
            _ => inputs.push(PathBuf::from(argument)),
        }
    }
    for input in inputs {
        if input.is_dir() {
            collect(&input, &mut options.files).map_err(|e| format!("{}: {e}", input.display()))?;
        } else if input.is_file() {
            options.files.push(input);
        } else {
            return Err(format!("{}: no such file or folder", input.display()));
        }
    }
    if options.files.is_empty() {
        return Err(format!("nothing to play\n{}", usage()));
    }
    Ok(Request::Play(options))
}

/// The audio files of a folder and its subfolders, in name order.
fn collect(folder: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder)?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.')) {
            continue;
        }
        if path.is_dir() {
            collect(&path, files)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.iter().any(|known| e.eq_ignore_ascii_case(known)))
        {
            files.push(path);
        }
    }
    Ok(())
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}.{:01}", seconds / 60, seconds % 60, time.subsec_millis() / 100)
}

fn show_position(engine: &Engine) {
    match engine.position() {
        Some(position) => {
            let length = position.duration().map_or("?".to_string(), clock);
            println!("  track {} at {} of {length}, {:?}", position.id.0, clock(position.time()), engine.state());
        }
        None => println!("  nothing is loaded"),
    }
}

fn main() -> ExitCode {
    let options = match parse_arguments() {
        Ok(Request::Play(options)) => options,
        Ok(Request::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let gain = 10f64.powf(options.gain_db / 20.0) as f32;
    let queue: Vec<Track> =
        options.files.iter().enumerate().map(|(n, path)| Track::new(n as u64 + 1, path).with_gain(gain)).collect();
    let names: HashMap<TrackId, String> = queue
        .iter()
        .map(|track| (track.id, track.path.file_name().unwrap_or_default().to_string_lossy().into_owned()))
        .collect();
    let name = |id: &TrackId| names.get(id).cloned().unwrap_or_default();

    let (inputs, input) = mpsc::channel();
    let config = EngineConfig {
        volume: options.volume,
        device_change: if options.pause_on_device_change { DeviceChange::Pause } else { DeviceChange::Continue },
        ..EngineConfig::default()
    };
    let for_events = inputs.clone();
    let engine = match Engine::start(config, DeviceOutput::new(), move |event| {
        let _ = for_events.send(Input::Event(event));
    }) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            match line {
                Ok(line) => {
                    if inputs.send(Input::Line(line)).is_err() {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = inputs.send(Input::StdinClosed);
    });

    println!("{} tracks. Type a command and press Enter; {COMMANDS}", queue.len());
    let begun = Instant::now();
    engine.play(queue);

    for input in input {
        match input {
            Input::Event(event) => {
                print!("[{:8.3}] ", begun.elapsed().as_secs_f64());
                match event {
                    Event::TrackStarted { id, info } => println!(
                        "started   {:3}  {}  ({:?}, {} Hz, {} ch, {})",
                        id.0,
                        name(&id),
                        info.codec,
                        info.sample_rate,
                        info.channels,
                        info.duration().map_or("length unknown".to_string(), clock),
                    ),
                    Event::TrackFinished { id } => println!("finished  {:3}  {}", id.0, name(&id)),
                    Event::TrackSkipped { id, position } => {
                        println!("skipped   {:3}  {} at {}", id.0, name(&id), clock(position));
                    }
                    Event::TrackError { id, error, .. } => println!("ERROR     {:3}  {}: {error}", id.0, name(&id)),
                    Event::Seeked { id, position, .. } => println!("seeked    {:3}  to {}", id.0, clock(position)),
                    Event::SeekFailed { id, error, .. } => println!("ERROR     {:3}  seek failed: {error}", id.0),
                    Event::QueueEnded => {
                        println!("the queue ended");
                        break;
                    }
                    Event::Paused => println!("paused"),
                    Event::Resumed => println!("resumed"),
                    Event::Stopped => println!("stopped"),
                    Event::OutputOpened { info } => {
                        println!("output: {}, {} Hz, {} channels", info.name, info.sample_rate, info.channels);
                    }
                    Event::DeviceChanged { info } => {
                        println!("DEVICE CHANGED: {}, {} Hz, {} channels", info.name, info.sample_rate, info.channels);
                    }
                    Event::DeviceLost { error } => println!("DEVICE LOST: {error} (p tries again)"),
                    Event::Underrun { count } => println!("UNDERRUN x{count}"),
                    other => println!("{other:?}"),
                }
            }
            Input::Line(line) => {
                let mut words = line.split_whitespace();
                let command = words.next().unwrap_or("");
                let number = words.next().and_then(|word| word.parse::<f64>().ok());
                let now = engine.position();
                let seek_to = |seconds: f64| match Duration::try_from_secs_f64(seconds.max(0.0)) {
                    Ok(target) => engine.seek(target),
                    Err(_) => println!("  not a position"),
                };
                let seek_by = |seconds: f64| {
                    if let Some(position) = now {
                        seek_to(position.time().as_secs_f64() + seconds);
                    }
                };
                match (command, number) {
                    ("p", _) if engine.state() == PlaybackState::Playing => engine.pause(),
                    ("p", _) => engine.resume(),
                    ("n", _) => engine.next(),
                    ("e", _) => match now.map(|position| position.duration()) {
                        Some(Some(length)) => engine.seek(length.saturating_sub(Duration::from_secs(10))),
                        Some(None) => println!("  the length of this track is unknown"),
                        None => println!("  nothing is loaded"),
                    },
                    ("s", Some(seconds)) => seek_to(seconds),
                    ("+", Some(seconds)) => seek_by(seconds),
                    ("-", Some(seconds)) => seek_by(-seconds),
                    ("v", Some(percent)) => engine.set_volume((percent / 100.0) as f32),
                    ("i", _) => show_position(&engine),
                    ("q", _) => break,
                    ("", _) => {}
                    _ => println!("  {COMMANDS}"),
                }
            }
            // Without a terminal the queue simply plays to its end.
            Input::StdinClosed => {}
        }
    }
    println!("underruns: {}", engine.underruns());
    ExitCode::SUCCESS
}
