//! A text-mode front end for the honeyamp player: opens a music folder, plays an album and
//! takes commands typed on standard input. Run with `--help` for the details.

use std::io::BufRead;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use honeyamp_core::command::{self, Command};
use honeyamp_core::config::Config;
use honeyamp_core::player::{
    OutputChoice, Player, PlayerEvent, PlayerOptions, PlayerState, Request, SearchHit, SearchResponse, SectionKind,
    Target, Update,
};
use honeyamp_core::queue::Placement;
use honeyamp_core::{paths, player};

const HELP: &str = "\
player: try the honeyamp music player in a terminal

USAGE:
    player [OPTIONS] <MUSIC FOLDER>...

Opens the music in the given folders, including covers and lyrics from .lrc files
and tags. Prints what it found, starts playing an album and reads one command per
line from standard input. Nothing is ever written into the music folders.

OPTIONS:
    --null           Play into nothing at real-time pace instead of the sound card
    --album <TEXT>   Play the first album whose title contains TEXT (default: the first
                     album by title)
    --no-play        Do not start playing; continue the last session paused if there is one
    --cache <DIR>    Where the library cache and waveforms go (default: the folder
                     honeyamp/example in the system's cache folder, such as
                     ~/Library/Caches on macOS and ~/.cache on Linux)
    --data <FILE>    The play counts and session database
                     (default: user-data.sqlite in that cache folder)
    --watch          Rescan folders when files in them change
    -h, --help       Show this help

COMMANDS (type them and press Enter):
    play-pause, play, pause, stop, next, previous
    seek +10 | seek -10 | seek 1:30     jump within the track (seconds, or m:ss)
    volume 50 | volume +5 | mute        volume in percent
    shuffle [off|tracks|albums]
    queue-random-album, queue-clear
    lyrics-offset +0.5                  show synced lyrics 0.5 seconds later (-0.5 earlier)
    view <name>, next-view              change the album order used by 'albums'; the
                                        views are Albums, Artists, Years, Genres,
                                        Recently added and Recently played
    search <text>                       search albums, artists, tracks and lyrics; the
                                        results are numbered from 1
    play-result <N>                     play search result N. For a track or lyric line,
                                        start the album at that track
    queue-result <N>                    add search result N to the end of the queue
    play-next-result <N>                play search result N after the current track
    jump <N>                            play entry N of the list printed by 'queue'
    status, queue, albums, lyrics       print the playback state, the queue, the
                                        albums of the current view, the lyrics
    rescan                              look for changes in the music folders
    help                                list every command of the player
    quit                                save the session and leave
";

struct Args {
    folders: Vec<PathBuf>,
    null: bool,
    album: Option<String>,
    play: bool,
    cache: Option<PathBuf>,
    data: Option<PathBuf>,
    watch: bool,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut args =
        Args { folders: Vec::new(), null: false, album: None, play: true, cache: None, data: None, watch: false };
    let mut raw = std::env::args_os().skip(1);
    while let Some(arg) = raw.next() {
        let mut value = |name: &str| raw.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(None),
            Some("--null") => args.null = true,
            Some("--no-play") => args.play = false,
            Some("--watch") => args.watch = true,
            Some("--album") => args.album = Some(value("--album")?.to_string_lossy().into_owned()),
            Some("--cache") => args.cache = Some(PathBuf::from(value("--cache")?)),
            Some("--data") => args.data = Some(PathBuf::from(value("--data")?)),
            Some(flag) if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            _ => args.folders.push(paths::expand_home(&PathBuf::from(arg))),
        }
    }
    if args.folders.is_empty() {
        return Err("give at least one music folder".to_string());
    }
    Ok(Some(args))
}

enum Message {
    Update(Update),
    Line(String),
    End,
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(problem) => {
            eprintln!("player: {problem}\n\n{HELP}");
            return ExitCode::FAILURE;
        }
    };
    let Some(cache) = args.cache.clone().or_else(|| paths::cache_dir().map(|dir| dir.join("example"))) else {
        eprintln!("player: no cache folder; pass --cache");
        return ExitCode::FAILURE;
    };
    let data = args.data.clone().unwrap_or_else(|| cache.join("user-data.sqlite"));
    let mut config = Config::default();
    config.library.roots = args.folders.clone();
    let mut options = PlayerOptions::with_paths(config, cache.clone(), data);
    options.watch = args.watch;
    options.restore_session = !args.play;
    if args.null {
        options.output = OutputChoice::Null;
    }

    let (sender, messages) = mpsc::channel();
    let updates = sender.clone();
    let started = Instant::now();
    let player = match Player::start(options, move |update| {
        let _ = updates.send(Message::Update(update));
    }) {
        Ok(player) => player,
        Err(error) => {
            eprintln!("player: {error}");
            return ExitCode::FAILURE;
        }
    };
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send(Message::Line(line)).is_err() {
                return;
            }
        }
        let _ = sender.send(Message::End);
    });
    println!("cache: {}", cache.display());
    let mut app = App {
        player,
        args,
        started,
        state: Arc::default(),
        view: None,
        results: Vec::new(),
        searched_at: None,
        lyrics: None,
        position: Duration::ZERO,
        first_view: true,
        first_play: true,
    };
    for message in messages {
        let go_on = match message {
            Message::Update(update) => {
                app.update(update);
                true
            }
            Message::Line(line) => app.line(line.trim()),
            Message::End => false,
        };
        if !go_on {
            break;
        }
    }
    println!("saving the session");
    app.player.shutdown();
    ExitCode::SUCCESS
}

struct App {
    player: Player,
    args: Args,
    started: Instant,
    state: Arc<PlayerState>,
    view: Option<Arc<honeyamp_core::browse::ArrangedView>>,
    results: Vec<SearchHit>,
    searched_at: Option<(String, Instant)>,
    lyrics: Option<Arc<player::CurrentLyrics>>,
    position: Duration,
    first_view: bool,
    first_play: bool,
}

impl App {
    fn update(&mut self, update: Update) {
        match update {
            Update::State(state) => {
                let old = std::mem::replace(&mut self.state, state);
                // Positions arrive on their own only while playing.
                self.position = self.state.position;
                let now = self.state.now_playing.as_ref();
                if now.map(|n| n.entry) != old.now_playing.as_ref().map(|n| n.entry)
                    && let Some(now) = now
                {
                    let gain = self.state.gain.map_or(String::new(), |gain| {
                        let warning = if gain.missing_tags { ", no gain tags" } else { "" };
                        format!(" [{:?} gain {:+.1} dB{warning}]", gain.mode, gain.db)
                    });
                    println!("> {} - {} ({}){gain}\n  {}", now.artist, now.title, now.album_title, now.format);
                }
                if self.state.playback != old.playback {
                    println!("  {:?}", self.state.playback);
                }
            }
            Update::Position { position, .. } => self.position = position,
            Update::View(view) => {
                let first = std::mem::take(&mut self.first_view);
                let albums = view.albums().count();
                if first || self.view.as_ref().is_some_and(|old| old.albums().count() != albums) {
                    let library = view.catalog.library();
                    println!(
                        "library: {albums} albums, {} tracks, {} artists, {} unreadable files ({} ms after start)",
                        library.tracks.len(),
                        library.artists.len(),
                        library.unreadable.len(),
                        self.started.elapsed().as_millis()
                    );
                }
                self.view = Some(view);
                self.start_playing();
            }
            Update::Lyrics(lyrics) => self.lyrics = lyrics,
            Update::ExternalLyrics(..) => {}
            Update::Waveform(_) => {}
            Update::Search(response) => self.results(&response),
            Update::Filter(_) => {}
            Update::Event(event) => self.event(event),
            Update::Task(progress) if progress.finished => println!("  {}: done", progress.kind.label()),
            Update::Task(_) => {}
            Update::CacheEstimate(Ok(estimate)) => println!("  {}", estimate.describe()),
            Update::CacheEstimate(Err(error)) => eprintln!("  {error}"),
            Update::AudioCacheTrimmed | Update::ArtistPicture { .. } => {}
        }
    }

    fn start_playing(&mut self) {
        if !self.args.play || !self.first_play {
            return;
        }
        let Some(view) = &self.view else { return };
        let library = view.catalog.library();
        let wanted = self.args.album.as_ref().map(|text| text.to_lowercase());
        let album = view
            .albums()
            .filter_map(|id| library.album(id))
            .find(|album| wanted.as_ref().is_none_or(|text| album.title.to_lowercase().contains(text.as_str())));
        if let Some(album) = album {
            self.first_play = false;
            println!("playing {} - {}", album.artist, album.title);
            self.player.send(Request::Play(Target::Album(album.key)));
        }
    }

    fn event(&mut self, event: PlayerEvent) {
        match event {
            PlayerEvent::TrackFailed { path, error } => println!("! skipped {}: {error}", path.display()),
            PlayerEvent::PlayCounted { .. } => println!("  (play counted)"),
            PlayerEvent::LibraryScanned(summary) => println!(
                "rescan: {} albums added, {} changed, {} removed, {} problems, {} ms",
                summary.albums_added,
                summary.albums_changed,
                summary.albums_removed,
                summary.problems,
                summary.elapsed.as_millis()
            ),
            PlayerEvent::SearchReady { generation } => {
                println!("search index {generation} ready ({} ms after start)", self.started.elapsed().as_millis());
            }
            PlayerEvent::Notice(text) | PlayerEvent::SeekLimited(text) => println!("note: {text}"),
            PlayerEvent::Error(text) => println!("error: {text}"),
            PlayerEvent::Stream(_) => {}
        }
    }

    fn results(&mut self, response: &SearchResponse) {
        let latency = match &self.searched_at {
            Some((query, at)) if *query == response.query => format!(" in {:.1} ms", at.elapsed().as_secs_f64() * 1e3),
            _ => return,
        };
        self.results.clear();
        println!("results for {:?}{latency}:", response.query);
        for section in &response.sections {
            let name = match section.kind {
                SectionKind::Albums => "Albums",
                SectionKind::Artists => "Artists",
                SectionKind::Tracks => "Tracks",
                SectionKind::Lyrics => "Lyrics",
                SectionKind::Recent => "Recent",
            };
            println!("  {name} ({} of {})", section.hits.len().min(5), section.total);
            for hit in section.hits.iter().take(5) {
                self.results.push(hit.clone());
                println!("   {:>3}. {}  {}", self.results.len(), hit.title, hit.subtitle);
            }
        }
        if response.sections.is_empty() {
            println!("  nothing");
        }
    }

    /// Runs a typed line; `false` to quit.
    fn line(&mut self, line: &str) -> bool {
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let number = || rest.trim().parse::<usize>().ok().filter(|&n| n > 0);
        match word {
            "" => {}
            "play-result" | "queue-result" | "play-next-result" => match number().and_then(|n| self.results.get(n - 1))
            {
                Some(hit) => {
                    let target = hit.target.clone();
                    self.player.send(match word {
                        "play-result" => Request::Play(target),
                        "queue-result" => Request::Enqueue(target, Placement::End),
                        _ => Request::Enqueue(target, Placement::Next),
                    });
                }
                None => println!("no such result; search first"),
            },
            "jump" => {
                let entries: Vec<_> = self.state.queue.albums.iter().flat_map(|a| &a.tracks).map(|t| t.entry).collect();
                match number().and_then(|n| entries.get(n - 1)) {
                    Some(&entry) => self.player.send(Request::JumpTo(entry)),
                    None => println!("no such queue entry; see 'queue'"),
                }
            }
            "status" => self.status(),
            "queue" => self.queue(),
            "albums" => self.albums(),
            "lyrics" => self.show_lyrics(),
            "rescan" => self.player.send(Request::Rescan),
            _ => return self.registry_command(line),
        }
        true
    }

    fn registry_command(&mut self, line: &str) -> bool {
        match command::parse(line) {
            Ok(Command::Quit) => return false,
            Ok(Command::Search(text)) => {
                let text = text.unwrap_or_default();
                self.searched_at = Some((text.clone(), Instant::now()));
                self.player.search(&text);
            }
            Ok(Command::Help(None)) => print!("{}", command::help_text()),
            Ok(command) => {
                if let Err(command) = self.player.command(command) {
                    println!("`{command}` is a command of the window, not of the player");
                }
            }
            Err(error) => println!("{error}"),
        }
        true
    }

    fn status(&self) {
        let state = &self.state;
        match &state.now_playing {
            Some(now) => {
                let length = now.duration.map_or(String::new(), |d| format!(" / {}", clock(d)));
                println!("{:?}: {} - {} at {}{length}", state.playback, now.artist, now.title, clock(self.position));
            }
            None => println!("{:?}", state.playback),
        }
        let mute = if state.muted { " (muted)" } else { "" };
        println!("volume {}%{mute}, shuffle {}, view {}", state.volume, state.shuffle.name(), state.view);
    }

    fn queue(&self) {
        let mut number = 0;
        for album in &self.state.queue.albums {
            println!("  {} - {}", album.artist, album.title);
            for track in &album.tracks {
                number += 1;
                let mark = if track.current { ">" } else { " " };
                println!("  {mark}{number:>3}. {} ({})", track.title, clock(track.duration));
            }
        }
        if number == 0 {
            println!("  the queue is empty");
        }
    }

    fn albums(&self) {
        let Some(view) = &self.view else { return };
        let library = view.catalog.library();
        for group in &view.groups {
            if !group.title.is_empty() {
                println!("  [{}]", group.title);
            }
            for album in group.albums.iter().take(30).filter_map(|&id| library.album(id)) {
                let year = album.year.map_or(String::new(), |year| format!(" ({year})"));
                println!("    {} - {}{year}", album.artist, album.title);
            }
        }
    }

    fn show_lyrics(&self) {
        let Some(lyrics) = &self.lyrics else {
            println!("  no lyrics for this track");
            return;
        };
        let current = lyrics.line_at(self.position);
        for (index, line) in lyrics.lines.iter().enumerate() {
            if !lyrics.is_synced() {
                println!("  {}", line.text);
                continue;
            }
            let mark = if Some(index) == current { ">" } else { " " };
            println!("  {mark}[{}] {}", clock(line.time), line.text);
        }
    }
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
