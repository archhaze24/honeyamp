//! The table of commands, and parsing, completion and help built on it.

use std::fmt::Write as _;

use super::args::{self, Choices};
use super::sound::{self, SoundCommand};
use super::{
    Animation, CacheBuildAction, Command, DebugAction, Facet, FilterOrder, FrameRate, Instrumental, LyricsChoice,
    LyricsFetchScope, LyricsSync, PowerSetting, Switch,
};
use crate::queue::{Repeat, Shuffle};

/// What a group of commands is about, for help screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// Transport, volume and shuffle.
    Playback,
    /// Changing the queue.
    Queue,
    /// Moving around the grid and lists.
    Navigation,
    /// Panels and browse views.
    Layout,
    /// Search and lyrics.
    SearchAndLyrics,
    /// The application itself.
    App,
}

impl Category {
    /// The heading of the category in help text.
    pub fn title(self) -> &'static str {
        honeyamp_i18n::tr(match self {
            Category::Playback => "key-category-playback",
            Category::Queue => "key-category-queue",
            Category::Navigation => "key-category-navigation",
            Category::Layout => "key-category-panels-and-views",
            Category::SearchAndLyrics => "key-category-search-and-lyrics",
            Category::App => "key-category-app",
        })
    }
}

/// One argument of a command, for usage lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArgSpec {
    /// What the argument is, as used in error messages: "position", "panel".
    pub name: &'static str,
    /// The accepted forms, as shown in usage lines: `+SECS|-SECS|[H:]M:SS`, `left|right`.
    pub forms: &'static str,
    /// Whether the argument may be left out.
    pub optional: bool,
}

impl std::fmt::Display for ArgSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (open, close) = if self.optional { ('[', ']') } else { ('<', '>') };
        write!(f, "{open}{}{close}", self.forms)
    }
}

/// A command as the registry knows it: its names, its arguments and how to read them.
#[derive(Clone, Copy)]
pub struct CommandSpec {
    /// The name the command is written with.
    pub name: &'static str,
    /// Other names accepted for it, mostly short forms for the command line.
    pub aliases: &'static [&'static str],
    /// One line saying what the command does.
    pub description: &'static str,
    /// Where the command belongs in help screens.
    pub category: Category,
    /// The arguments, in order. A text argument is always last and takes the rest of the
    /// line.
    pub args: &'static [ArgSpec],
    build: fn(&mut Args<'_>) -> Result<Command, ArgProblem>,
}

impl std::fmt::Debug for CommandSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSpec").field("name", &self.name).finish_non_exhaustive()
    }
}

impl CommandSpec {
    /// Description in the active interface language.
    pub fn localized_description(&self) -> &'static str {
        honeyamp_i18n::lookup(&format!("command-{}", self.name)).unwrap_or(self.description)
    }

    /// The usage line: `seek <+SECS|-SECS|[H:]M:SS>`, `shuffle [off|tracks|albums]`.
    pub fn usage(&self) -> String {
        let mut usage = self.name.to_string();
        for arg in self.args {
            // Listing every EQ action here would widen every row of `honeyamp commands`.
            let forms = match (self.name, arg.name) {
                ("eq", "action") => "on|off|graphic|parametric|ACTION",
                ("compressor", "action") => "on|off|PARAMETER",
                _ => arg.forms,
            };
            let _ = write!(usage, " {}", ArgSpec { forms, ..*arg });
        }
        usage
    }

    /// These commands can open a page or take an action with its own arguments.
    pub fn has_actions(&self) -> bool {
        matches!(self.name, "eq" | "dsp" | "speed" | "compressor")
    }

    /// One syntax per action in terminal help.
    pub fn action_usages(&self) -> impl Iterator<Item = String> + '_ {
        let actions = self.args.first().filter(|_| self.has_actions());
        actions.into_iter().flat_map(|arg| arg.forms.split('|')).map(|action| {
            let mut line = format!("{} {action}", self.name);
            if let Some(setting) = sound::setting(self.name, action) {
                let _ = write!(line, " {setting}");
            }
            line
        })
    }

    /// Whether `name` is this command's name or one of its aliases.
    fn answers_to(&self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }
}

/// Why the arguments of a command could not be read; [`parse`] adds the command.
enum ArgProblem {
    Missing(&'static ArgSpec),
    MissingSetting(String, &'static ArgSpec),
    Invalid(&'static ArgSpec, String),
    Unexpected(String),
}

/// The argument text of one command being read.
struct Args<'a> {
    spec: &'static CommandSpec,
    rest: &'a str,
    next_arg: usize,
}

/// Stands in for the spec of an argument the table does not describe.
static UNDESCRIBED: ArgSpec = ArgSpec { name: "argument", forms: "", optional: true };

impl<'a> Args<'a> {
    /// The spec of the argument read next.
    fn current_spec(&self) -> &'static ArgSpec {
        self.spec.args.get(self.next_arg).unwrap_or(&UNDESCRIBED)
    }

    /// The spec of the next argument and its token, if one was given.
    fn token(&mut self) -> (&'static ArgSpec, Option<&'a str>) {
        let spec = self.current_spec();
        self.next_arg += 1;
        let trimmed = self.rest.trim_start();
        if trimmed.is_empty() {
            return (spec, None);
        }
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        self.rest = &trimmed[end..];
        (spec, Some(&trimmed[..end]))
    }

    fn required<T>(&mut self, read: impl Fn(&str) -> Option<T>) -> Result<T, ArgProblem> {
        match self.token() {
            (spec, None) => Err(ArgProblem::Missing(spec)),
            (spec, Some(token)) => read(token).ok_or_else(|| ArgProblem::Invalid(spec, token.to_string())),
        }
    }

    fn optional<T>(&mut self, read: impl Fn(&str) -> Option<T>) -> Result<Option<T>, ArgProblem> {
        match self.token() {
            (_, None) => Ok(None),
            (spec, Some(token)) => read(token).map(Some).ok_or_else(|| ArgProblem::Invalid(spec, token.to_string())),
        }
    }

    fn choice<T: Copy>(&mut self, choices: Choices<T>) -> Result<T, ArgProblem> {
        self.required(|token| args::choice(choices, token))
    }

    /// The rest of the line, trimmed; `None` when it is empty.
    fn text(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.rest).trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    fn required_text(&mut self) -> Result<String, ArgProblem> {
        let spec = self.current_spec();
        self.text().ok_or(ArgProblem::Missing(spec))
    }

    fn finish(self) -> Result<(), ArgProblem> {
        match self.rest.trim() {
            "" => Ok(()),
            extra => Err(ArgProblem::Unexpected(extra.to_string())),
        }
    }
}

/// A command line that is not a valid command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Nothing but whitespace.
    Empty,
    /// The first word is no command's name or alias.
    UnknownCommand {
        /// The word as written.
        name: String,
        /// Command names close to it, best first.
        suggestions: Vec<&'static str>,
    },
    /// A required argument is missing.
    MissingArgument {
        /// The command's name.
        command: &'static str,
        /// The missing argument's name.
        argument: &'static str,
        /// The command's usage line.
        usage: String,
    },
    /// An argument has a value the command does not accept.
    InvalidArgument {
        /// The command's name.
        command: &'static str,
        /// The argument's name.
        argument: &'static str,
        /// The value as written.
        value: String,
        /// The accepted forms.
        expected: &'static str,
    },
    /// Text after the last argument.
    UnexpectedArgument {
        /// The command's name.
        command: &'static str,
        /// The extra text.
        extra: String,
        /// The command's usage line.
        usage: String,
    },
}

impl std::error::Error for ParseError {}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use honeyamp_i18n::format;

        let argument_label = |name: &'static str| {
            let key = name.replace(' ', "-");
            honeyamp_i18n::lookup(&format!("key-arg-{key}"))
                .or_else(|| honeyamp_i18n::lookup(&format!("sound-{key}")))
                .unwrap_or(name)
        };
        let text = match self {
            Self::Empty => return f.write_str(honeyamp_i18n::tr("key-empty")),
            Self::UnknownCommand { name, suggestions } => {
                let key = match suggestions.len() {
                    0 => "key-unknown",
                    1 => "key-suggest",
                    _ => "key-suggest-many",
                };
                let names = suggestions.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(", ");
                format(key, &[("name", name.as_str().into()), ("names", names.into())])
            }
            Self::MissingArgument { command, argument, usage } => format(
                "key-missing",
                &[
                    ("command", (*command).into()),
                    ("argument", argument_label(argument).into()),
                    ("usage", usage.as_str().into()),
                ],
            ),
            Self::InvalidArgument { command: "eq" | "dsp", argument: "name", .. } => {
                return f.write_str(honeyamp_i18n::tr("sound-name-error"));
            }
            Self::InvalidArgument { command, argument, value, expected } => format(
                "key-invalid",
                &[
                    ("command", (*command).into()),
                    ("argument", argument_label(argument).into()),
                    ("value", value.as_str().into()),
                    ("expected", (*expected).into()),
                ],
            ),
            Self::UnexpectedArgument { command, extra, usage } => format(
                "key-extra",
                &[("command", (*command).into()), ("extra", extra.as_str().into()), ("usage", usage.as_str().into())],
            ),
        };
        f.write_str(&text)
    }
}

const NO_ARGS: &[ArgSpec] = &[];
const SEEK_ARG: &[ArgSpec] = &[ArgSpec { name: "position", forms: "+SECS|-SECS|[H:]M:SS", optional: false }];
const VOLUME_ARG: &[ArgSpec] = &[ArgSpec { name: "volume", forms: "0-100|+N|-N", optional: false }];
const SOUND_VALUE: ArgSpec = ArgSpec { name: "argument", forms: "VALUE", optional: true };
const EQ_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "action",
        forms: "on|off|graphic|parametric|preamp|band|gain|freq|q|filter|add|remove|reset|undo|redo|preset|autoeq|save|assign|import|export",
        optional: true,
    },
    SOUND_VALUE,
];
const DSP_ARGS: &[ArgSpec] =
    &[ArgSpec { name: "action", forms: "equalizer|dynamics|speed|info|mono|save|export", optional: true }, SOUND_VALUE];
const SPEED_ARGS: &[ArgSpec] = &[
    ArgSpec { name: "action", forms: "link|remember|nightcore|daycore|reset", optional: true },
    ArgSpec { name: "switch", forms: "on|off", optional: true },
];
const RATE_ARG: &[ArgSpec] = &[ArgSpec { name: "tempo", forms: "0.5-2", optional: false }];
const PITCH_ARG: &[ArgSpec] = &[ArgSpec { name: "pitch", forms: "-12..12", optional: false }];
const COMPRESSOR_ARGS: &[ArgSpec] =
    &[ArgSpec { name: "action", forms: "on|off|threshold|ratio|attack|release|makeup", optional: true }, SOUND_VALUE];
const LINE_ARG: &[ArgSpec] = &[ArgSpec { name: "direction", forms: "next|previous", optional: false }];
const SHUFFLE_ARG: &[ArgSpec] = &[ArgSpec { name: "shuffle mode", forms: "off|tracks|albums", optional: true }];
const REPEAT_ARG: &[ArgSpec] = &[ArgSpec { name: "repeat mode", forms: "off|all|block|one", optional: true }];
const DIRECTION_ARG: &[ArgSpec] = &[ArgSpec { name: "direction", forms: "left|down|up|right", optional: false }];
const VERTICAL_ARG: &[ArgSpec] = &[ArgSpec { name: "direction", forms: "up|down", optional: false }];
const AREA_ARG: &[ArgSpec] = &[ArgSpec { name: "area", forms: "grid|queue|lyrics|left|right", optional: false }];
const ORDER_ARG: &[ArgSpec] = &[ArgSpec { name: "order", forms: "relevance|view", optional: true }];
const LYRICS_SYNC_ARG: &[ArgSpec] = &[ArgSpec { name: "mode", forms: "words|lines", optional: true }];
const INSTRUMENTAL_ARG: &[ArgSpec] = &[ArgSpec { name: "animation", forms: "pulse|strings|none", optional: true }];
const VISUAL_ARG: &[ArgSpec] =
    &[ArgSpec { name: "visualization", forms: "next|off|glow|aurora|halo|drift", optional: true }];
const POWER_ARG: &[ArgSpec] = &[ArgSpec { name: "setting", forms: "next|auto|full|saver", optional: true }];
const FPS_ARGS: &[ArgSpec] = &[
    ArgSpec { name: "animation", forms: "spectrum|visual|marquee|markers|gap", optional: true },
    ArgSpec { name: "frame rate", forms: "default|vsync|vsync/N|1-240", optional: true },
];
const PANEL_ARG: &[ArgSpec] = &[ArgSpec { name: "panel", forms: "left|right", optional: false }];
const VIEW_ARG: &[ArgSpec] = &[ArgSpec { name: "view name", forms: "NAME|N", optional: false }];
const QUERY_ARG: &[ArgSpec] = &[ArgSpec { name: "query", forms: "QUERY", optional: true }];
const FACET_ARG: &[ArgSpec] = &[ArgSpec { name: "facet", forms: "artist|year|genre|album", optional: true }];
const CURSOR_FACET_ARG: &[ArgSpec] =
    &[ArgSpec { name: "destination", forms: "album|artist|year|genre", optional: false }];
const PICK_ARGS: &[ArgSpec] = &[
    ArgSpec { name: "row", forms: "ROW", optional: false },
    ArgSpec { name: "queue", forms: "queue", optional: true },
];
const ZOOM_ARG: &[ArgSpec] = &[ArgSpec { name: "zoom", forms: "in|out|reset", optional: false }];
const OFFSET_ARG: &[ArgSpec] = &[ArgSpec { name: "offset", forms: "+SECS|-SECS|SECS", optional: false }];
const HELP_ARG: &[ArgSpec] = &[ArgSpec { name: "command", forms: "COMMAND", optional: true }];
const FOLDER_ARG: &[ArgSpec] = &[ArgSpec { name: "folder", forms: "PATH", optional: false }];
const FILE_ARG: &[ArgSpec] = &[ArgSpec { name: "file", forms: "PATH", optional: false }];
const DELAY_ARG: &[ArgSpec] = &[ArgSpec { name: "correction", forms: "+MS|-MS|MS|reset", optional: false }];
const SWITCH_ARG: &[ArgSpec] = &[ArgSpec { name: "switch", forms: "on|off|toggle", optional: true }];
const CACHE_BUILD_ARG: &[ArgSpec] = &[ArgSpec { name: "action", forms: "start|pictures|lyrics|stop", optional: true }];
const CACHE_BUILD_ACTIONS: Choices<CacheBuildAction> = &[
    ("start", CacheBuildAction::Start),
    ("pictures", CacheBuildAction::Pictures),
    ("lyrics", CacheBuildAction::Lyrics),
    ("stop", CacheBuildAction::Stop),
];
const LYRICS_FETCH_ARG: &[ArgSpec] = &[ArgSpec { name: "scope", forms: "album", optional: true }];
const LYRICS_FETCH_SCOPES: Choices<LyricsFetchScope> = &[("album", LyricsFetchScope::Album)];
const LYRICS_SOURCE_ARG: &[ArgSpec] = &[ArgSpec { name: "source", forms: "local|auto", optional: false }];
const PLUGIN_ARGS: &[ArgSpec] = &[
    ArgSpec { name: "plugin ID", forms: "ID", optional: false },
    ArgSpec { name: "action", forms: "ACTION", optional: false },
];
const DEBUG_ARGS: &[ArgSpec] = &[
    ArgSpec { name: "action", forms: "on|off|toggle|trace", optional: true },
    ArgSpec { name: "seconds", forms: "1-120", optional: true },
];

const fn spec(
    name: &'static str,
    aliases: &'static [&'static str],
    category: Category,
    args: &'static [ArgSpec],
    description: &'static str,
    build: fn(&mut Args<'_>) -> Result<Command, ArgProblem>,
) -> CommandSpec {
    CommandSpec { name, aliases, description, category, args, build }
}

use Category::{App, Layout, Navigation, Playback, Queue, SearchAndLyrics};

fn sound_command(args: &mut Args<'_>) -> Result<Command, ArgProblem> {
    let name = args.spec.name;
    let read = |text: &str| SoundCommand::parse(name, text).map(Command::Sound);
    if !args.current_spec().optional {
        return args.required(read);
    }
    let text = args.rest.trim();
    let (spec, action) = args.token();
    let action = action.unwrap_or_default();
    let Some(setting) = sound::setting(name, action) else {
        return read(action).ok_or_else(|| ArgProblem::Invalid(spec, action.to_string()));
    };
    let value = std::mem::take(&mut args.rest).trim();
    if value.is_empty() && !setting.optional {
        return Err(ArgProblem::MissingSetting(action.to_string(), setting));
    }
    if !matches!(action, "filter" | "save" | "preset")
        && let Some((_, extra)) = value.split_once(char::is_whitespace)
    {
        return Err(ArgProblem::Unexpected(extra.trim_start().to_string()));
    }
    read(text).ok_or_else(|| ArgProblem::Invalid(setting, value.to_string()))
}

static COMMANDS: &[CommandSpec] = &[
    spec("play-pause", &["toggle"], Playback, NO_ARGS, "Pause or resume playback", |_| Ok(Command::PlayPause)),
    spec("play", &[], Playback, NO_ARGS, "Start or resume playback", |_| Ok(Command::Play)),
    spec("resume-library", &[], Playback, NO_ARGS, "Resume the selected library's queue", |_| {
        Ok(Command::ResumeLibrary)
    }),
    spec("pause", &[], Playback, NO_ARGS, "Pause playback", |_| Ok(Command::Pause)),
    spec("stop", &[], Playback, NO_ARGS, "Stop playback", |_| Ok(Command::Stop)),
    spec("next", &[], Playback, NO_ARGS, "Go to the next track", |_| Ok(Command::Next)),
    spec(
        "previous",
        &["prev"],
        Playback,
        NO_ARGS,
        "Restart the track, or skip to the previous track if near the start",
        |_| Ok(Command::Previous),
    ),
    spec("next-album", &[], Playback, NO_ARGS, "Go to the first track of the next album in the queue", |_| {
        Ok(Command::NextAlbum)
    }),
    spec(
        "previous-album",
        &["prev-album"],
        Playback,
        NO_ARGS,
        "Restart the album, or skip to the previous album in the queue if near the start",
        |_| Ok(Command::PreviousAlbum),
    ),
    spec("seek", &[], Playback, SEEK_ARG, "Jump to a time in the track or skip ahead or back by seconds", |a| {
        a.required(args::seek).map(Command::Seek)
    }),
    spec(
        "seek-line",
        &[],
        Playback,
        LINE_ARG,
        "Jump to the next line of synced lyrics or back to the start of this line or the previous one",
        |a| a.choice(args::LINE_STEPS).map(Command::SeekLine),
    ),
    spec("volume", &["vol"], Playback, VOLUME_ARG, "Set the volume from 0 to 100 or adjust it with + or -", |a| {
        a.required(args::volume).map(Command::Volume)
    }),
    spec("mute", &[], Playback, NO_ARGS, "Mute or unmute", |_| Ok(Command::ToggleMute)),
    spec("mono", &[], Playback, SWITCH_ARG, "Turn mono audio on or off", sound_command),
    spec("eq", &[], Playback, EQ_ARGS, "Open or adjust the equalizer", sound_command),
    spec("dsp", &[], Playback, DSP_ARGS, "Open Sound or save and export the full sound chain", sound_command),
    spec("speed", &[], Playback, SPEED_ARGS, "Open speed controls, link tempo and pitch or reset both", sound_command),
    spec("rate", &[], Playback, RATE_ARG, "Set playback speed and pitch together", sound_command),
    spec("tempo", &[], Playback, RATE_ARG, "Set playback speed without changing pitch", sound_command),
    spec("pitch", &[], Playback, PITCH_ARG, "Set the pitch in semitones without changing speed", sound_command),
    spec("compressor", &[], Playback, COMPRESSOR_ARGS, "Open or adjust the compressor", sound_command),
    spec("shuffle", &[], Playback, SHUFFLE_ARG, "Set or cycle between track shuffle, album shuffle and off", |a| {
        a.optional(Shuffle::from_name).map(Command::Shuffle)
    }),
    spec("repeat", &[], Playback, REPEAT_ARG, "Repeat the queue, current album or playlist, or one track", |a| {
        a.optional(Repeat::from_name).map(Command::Repeat)
    }),
    spec("play-album", &[], Queue, NO_ARGS, "Replace the queue and play the selected album from the start", |_| {
        Ok(Command::PlayAlbum)
    }),
    spec("play-selection", &[], Queue, NO_ARGS, "Replace the queue and play the selected album or group", |_| {
        Ok(Command::PlaySelection)
    }),
    spec("like", &[], Playback, NO_ARGS, "Like or unlike a track, album or artist on a music service", |_| {
        Ok(Command::Like)
    }),
    spec("track-wave", &[], Playback, NO_ARGS, "Start a station from the selected track", |_| Ok(Command::TrackWave)),
    spec("like-playing", &[], Playback, NO_ARGS, "Like or unlike the playing track on a music service", |_| {
        Ok(Command::LikePlaying)
    }),
    spec("play-next", &[], Queue, NO_ARGS, "Queue the selected album or track to play next", |_| Ok(Command::PlayNext)),
    spec("queue-add", &["add"], Queue, NO_ARGS, "Add the selected album or track to the end of the queue", |_| {
        Ok(Command::QueueAdd)
    }),
    spec("play-from-line", &[], Queue, NO_ARGS, "Start playback at the selected lyric line", |_| {
        Ok(Command::PlayFromLine)
    }),
    spec("queue-random-album", &["random"], Queue, NO_ARGS, "Add a random album to the end of the queue", |_| {
        Ok(Command::QueueRandomAlbum)
    }),
    spec("queue-remove", &[], Queue, NO_ARGS, "Remove all marked entries or the entry under the cursor", |_| {
        Ok(Command::QueueRemove)
    }),
    spec("queue-move-up", &[], Queue, NO_ARGS, "Move the selected track or album up in the queue", |_| {
        Ok(Command::QueueMoveUp)
    }),
    spec("queue-move-down", &[], Queue, NO_ARGS, "Move the selected track or album down in the queue", |_| {
        Ok(Command::QueueMoveDown)
    }),
    spec("queue-clear", &[], Queue, NO_ARGS, "Empty the queue", |_| Ok(Command::QueueClear)),
    spec("undo", &[], Queue, NO_ARGS, "Undo the last queue change or song choice", |_| Ok(Command::Undo)),
    spec("move", &[], Navigation, DIRECTION_ARG, "Move the selection one step", |a| {
        a.choice(args::DIRECTIONS).map(Command::Move)
    }),
    spec("top", &[], Navigation, NO_ARGS, "Select the first item", |_| Ok(Command::Top)),
    spec("bottom", &[], Navigation, NO_ARGS, "Select the last item", |_| Ok(Command::Bottom)),
    spec("page", &[], Navigation, VERTICAL_ARG, "Move the selection by a page", |a| {
        a.choice(args::VERTICALS).map(Command::Page)
    }),
    spec("half-page", &[], Navigation, VERTICAL_ARG, "Move the selection by half a page", |a| {
        a.choice(args::VERTICALS).map(Command::HalfPage)
    }),
    spec("visual", &[], Navigation, NO_ARGS, "Mark or unmark one album or track", |_| Ok(Command::Visual)),
    spec("selection-order", &[], Navigation, NO_ARGS, "Show or hide the play order of marked items", |_| {
        Ok(Command::SelectionOrder)
    }),
    spec("add-to-playlist", &[], Navigation, NO_ARGS, "Add selected music to a playlist", |_| {
        Ok(Command::AddToPlaylist)
    }),
    spec("new-playlist", &[], Navigation, NO_ARGS, "Create a playlist", |_| Ok(Command::NewPlaylist)),
    spec("visual-range", &[], Navigation, NO_ARGS, "Start or finish a range of albums or tracks", |_| {
        Ok(Command::VisualRange)
    }),
    spec("open", &[], Navigation, NO_ARGS, "Open the selected album or group", |_| Ok(Command::Open)),
    spec("close", &[], Navigation, NO_ARGS, "Dismiss the popup or palette, or step back in the main window", |_| {
        Ok(Command::Close)
    }),
    spec("activate", &[], Navigation, NO_ARGS, "Play or open the selection", |_| Ok(Command::Activate)),
    spec("filter-next", &["search-next"], Navigation, NO_ARGS, "Select the next search result in this view", |_| {
        Ok(Command::SearchNext)
    }),
    spec(
        "filter-previous",
        &["filter-prev", "search-previous", "search-prev"],
        Navigation,
        NO_ARGS,
        "Select the previous search result in this view",
        |_| Ok(Command::SearchPrevious),
    ),
    spec("focus", &[], Navigation, AREA_ARG, "Move keyboard focus to the grid, queue, lyrics or a side panel", |a| {
        a.required(args::focus)
    }),
    spec(
        "scroll-to-cursor",
        &["reveal-cursor"],
        Navigation,
        NO_ARGS,
        "Scroll the keyboard selection into view",
        |_| Ok(Command::RevealCursor),
    ),
    spec(
        "goto-queue",
        &["goto-queue-current"],
        Navigation,
        NO_ARGS,
        "Focus the queue and select the playing track",
        |_| Ok(Command::GotoQueueCurrent),
    ),
    spec(
        "goto-lyrics",
        &["goto-lyrics-current"],
        Navigation,
        NO_ARGS,
        "Focus the lyrics and select the line being sung",
        |_| Ok(Command::GotoLyricsCurrent),
    ),
    spec("back", &[], Navigation, NO_ARGS, "Go back one step after following a link", |_| Ok(Command::Back)),
    spec("focus-next", &[], Navigation, NO_ARGS, "Move the keyboard focus to the next area", |_| {
        Ok(Command::FocusNext)
    }),
    spec(
        "focus-previous",
        &["focus-prev"],
        Navigation,
        NO_ARGS,
        "Move the keyboard focus to the previous area",
        |_| Ok(Command::FocusPrevious),
    ),
    spec("goto-playing-track", &[], Navigation, NO_ARGS, "Select the playing track in its playlist or album", |_| {
        Ok(Command::GotoPlayingTrack)
    }),
    spec(
        "goto-playing",
        &[],
        Navigation,
        FACET_ARG,
        "Find the playing playlist or album, open the album, or go to its artist, year or genre",
        |a| Ok(a.optional(Facet::from_name)?.map_or(Command::GotoPlaying, Command::GotoPlayingIn)),
    ),
    spec(
        "goto-cursor",
        &[],
        Navigation,
        CURSOR_FACET_ARG,
        "Go to the selected item's album, artist, year or genre",
        |a| a.required(Facet::from_name).map(Command::GotoCursor),
    ),
    spec("tag-warnings", &["tag-notes"], Layout, NO_ARGS, "Show or hide tag warnings for the selected album", |_| {
        Ok(Command::TagNotes)
    }),
    spec("toggle-panel", &["panel"], Layout, PANEL_ARG, "Show or hide a side panel", |a| {
        a.choice(args::PANELS).map(Command::TogglePanel)
    }),
    spec(
        "toggle-format-info",
        &[],
        Layout,
        NO_ARGS,
        "Show or hide the format of the playing track in the player bar",
        |_| Ok(Command::ToggleFormatInfo),
    ),
    spec("toggle-lyrics-fullscreen", &[], Layout, NO_ARGS, "Open or close full-screen lyrics", |_| {
        Ok(Command::ToggleLyricsFullscreen)
    }),
    spec(
        "language",
        &[],
        Layout,
        &[ArgSpec { name: "language", forms: "CODE", optional: false }],
        "Choose the interface language",
        |a| a.required(honeyamp_i18n::Language::parse).map(Command::Language),
    ),
    spec(
        "ui-scale",
        &[],
        Layout,
        &[ArgSpec { name: "percent", forms: "75-150", optional: false }],
        "Set the interface size in percent",
        |a| a.required(|s| s.parse::<u16>().ok().filter(|n| (75..=150).contains(n))).map(Command::UiScale),
    ),
    spec(
        "lyrics-bars",
        &[],
        Layout,
        &[ArgSpec { name: "bars", forms: "on|off|toggle|12-48", optional: true }],
        "Show, hide or set the number of spectrum bars in full-screen lyrics",
        |a| {
            Ok(a.optional(|name| {
                args::choice(args::SWITCHES, name)
                    .map(Command::LyricsBars)
                    .or_else(|| name.parse().ok().filter(|n| (12..=48).contains(n)).map(Command::LyricsBarCount))
            })?
            .unwrap_or(Command::LyricsBars(Switch::Toggle)))
        },
    ),
    spec("lyrics-visual", &[], Layout, VISUAL_ARG, "Choose or cycle the full-screen lyrics visual", |a| {
        Ok(a.optional(|name| {
            if name.eq_ignore_ascii_case("bars") {
                Some(Command::LyricsBars(Switch::On))
            } else {
                args::lyrics_visual(name).map(Command::LyricsVisual)
            }
        })?
        .unwrap_or(Command::LyricsVisual(None)))
    }),
    spec("lyrics-sync", &[], Layout, LYRICS_SYNC_ARG, "Highlight lyrics by word or by line", |a| {
        a.optional(LyricsSync::from_name).map(Command::LyricsSync)
    }),
    spec("instrumental", &[], Layout, INSTRUMENTAL_ARG, "Choose the animation for instrumental tracks", |a| {
        a.optional(Instrumental::from_name).map(Command::Instrumental)
    }),
    spec("toggle-waveform", &["waveform"], Layout, NO_ARGS, "Show or hide the waveform in the seek bar", |_| {
        Ok(Command::ToggleWaveform)
    }),
    spec("toggle-spectrum", &["spectrum"], Layout, NO_ARGS, "Show or hide the spectrum visualiser", |_| {
        Ok(Command::ToggleSpectrum)
    }),
    spec(
        "power-mode",
        &["power"],
        Layout,
        POWER_ARG,
        "Choose or cycle power modes for animations and battery life",
        |a| {
            a.optional(|name| {
                if name.eq_ignore_ascii_case(args::NEXT) { Some(None) } else { PowerSetting::from_name(name).map(Some) }
            })
            .map(|setting| Command::Power(setting.flatten()))
        },
    ),
    spec("fps", &[], Layout, FPS_ARGS, "Set the frame rate of an animation or list all frame rates", |a| {
        match a.optional(Animation::from_name)? {
            None => Ok(Command::Fps(None)),
            Some(animation) => {
                let spec = a.current_spec();
                let rate = a.required_text()?;
                let rate = FrameRate::from_name(&rate).ok_or(ArgProblem::Invalid(spec, rate))?;
                Ok(Command::Fps(Some((animation, rate))))
            }
        }
    }),
    spec("zoom", &[], Layout, ZOOM_ARG, "Resize library covers or reset grid zoom to 100 %", |a| {
        a.choice(args::ZOOMS).map(Command::Zoom)
    }),
    spec("view", &[], Layout, VIEW_ARG, "Switch tabs by name or number", |a| a.required_text().map(Command::View)),
    spec("tab-list", &[], Layout, NO_ARGS, "List all tabs in the library or service", |_| Ok(Command::TabList)),
    spec("next-view", &[], Layout, NO_ARGS, "Switch to the next tab", |_| Ok(Command::NextView)),
    spec("previous-view", &["prev-view"], Layout, NO_ARGS, "Switch to the previous tab", |_| Ok(Command::PreviousView)),
    spec(
        "search",
        &[],
        SearchAndLyrics,
        QUERY_ARG,
        "Open or focus the library search popup, optionally with a query",
        |a| Ok(Command::Search(a.text())),
    ),
    spec(
        "search-popup",
        &["toggle-search-popup", "toggle-popup"],
        SearchAndLyrics,
        NO_ARGS,
        "Open or close the library search popup",
        |_| Ok(Command::ToggleSearchPopup),
    ),
    spec(
        "filter",
        &[],
        SearchAndLyrics,
        QUERY_ARG,
        "Search the current view as you type, optionally with a starting query",
        |a| Ok(Command::Filter(a.text())),
    ),
    spec("filter-clear", &[], SearchAndLyrics, NO_ARGS, "Clear the search in the current view", |_| {
        Ok(Command::FilterClear)
    }),
    spec(
        "filter-order",
        &[],
        SearchAndLyrics,
        ORDER_ARG,
        "Sort search results by relevance or keep the view's order",
        |a| a.optional(FilterOrder::from_name).map(Command::FilterOrder),
    ),
    spec(
        "lyrics-offset",
        &[],
        SearchAndLyrics,
        OFFSET_ARG,
        "Shift lyrics for the current track (+0.5 seconds later, -0.5 earlier, 0 to reset)",
        |a| a.required(args::seconds).map(Command::LyricsOffset),
    ),
    spec(
        "output-delay",
        &[],
        SearchAndLyrics,
        DELAY_ARG,
        "Correct audio output delay in milliseconds (+20 shows lyrics and spectrum later)",
        |a| a.required(args::delay).map(Command::OutputDelay),
    ),
    spec(
        "force-instrumental",
        &[],
        SearchAndLyrics,
        NO_ARGS,
        "Mark the playing track as instrumental or restore its lyrics",
        |_| Ok(Command::ForceInstrumental),
    ),
    spec(
        "lyrics-source",
        &[],
        SearchAndLyrics,
        LYRICS_SOURCE_ARG,
        "Use local lyrics for this track (local) or prefer synced lyrics, including LRCLIB (auto)",
        |a| a.required(LyricsChoice::from_name).map(Command::LyricsSource),
    ),
    spec(
        "lyrics-fetch",
        &[],
        SearchAndLyrics,
        LYRICS_FETCH_ARG,
        "Look up synced lyrics again for the playing track or the selected album",
        |a| Ok(Command::LyricsFetch(a.optional(|word| args::choice(LYRICS_FETCH_SCOPES, word))?.unwrap_or_default())),
    ),
    spec("command-palette", &["command-line"], App, NO_ARGS, "Open the command palette", |_| Ok(Command::CommandLine)),
    spec("help", &[], App, HELP_ARG, "Find keyboard shortcuts or see how to run a command", |a| {
        Ok(Command::Help(a.text()))
    }),
    spec("show-window", &[], App, NO_ARGS, "Bring the main window to the front", |_| Ok(Command::ShowWindow)),
    spec("show-playing-details", &[], App, NO_ARGS, "Show the full track title, artist and album", |_| {
        Ok(Command::ShowPlayingDetails)
    }),
    spec("copy-selection", &[], App, NO_ARGS, "Copy the item under the keyboard cursor", |_| {
        Ok(Command::CopySelection)
    }),
    spec("open-folder", &[], App, NO_ARGS, "Open the folder containing the selected album or track", |_| {
        Ok(Command::OpenFolder)
    }),
    spec("context-menu", &[], App, NO_ARGS, "Open the menu for the item under the cursor", |_| {
        Ok(Command::ContextMenu)
    }),
    spec("copy-original", &[], App, NO_ARGS, "Copy the original audio file without adding tags", |_| {
        Ok(Command::CopyOriginal)
    }),
    spec("copy-file", &[], App, NO_ARGS, "Copy a track file, album ZIP, or artist ZIP to the clipboard", |_| {
        Ok(Command::CopyFile)
    }),
    spec("keep-offline", &[], App, NO_ARGS, "Keep the selected track, album or playlist offline", |_| {
        Ok(Command::KeepOffline)
    }),
    spec("keep-list-offline", &[], App, NO_ARGS, "Keep the open album or playlist offline", |_| {
        Ok(Command::KeepListOffline)
    }),
    spec("download", &[], App, NO_ARGS, "Download a track, album or playlist to the library", |_| {
        Ok(Command::Download)
    }),
    spec(
        "open-in-window",
        &["show-in-window"],
        App,
        FACET_ARG,
        "Use a search shortcut to open the result or a related view in the main window",
        |a| Ok(Command::ShowInWindow(a.optional(Facet::from_name)?)),
    ),
    spec("pick-result", &[], App, PICK_ARGS, "Use a search shortcut to play, open or queue a numbered result", |a| {
        let row = a.required(|text| text.parse::<u8>().ok().filter(|row| *row >= 1))?;
        let queue = a.optional(|text| text.eq_ignore_ascii_case("queue").then_some(()))?.is_some();
        Ok(Command::PickResult { row, queue })
    }),
    spec("close-window", &[], App, NO_ARGS, "Close the active window", |_| Ok(Command::CloseWindow)),
    spec("minimize", &[], App, NO_ARGS, "Minimize the main window", |_| Ok(Command::Minimize)),
    spec("hide", &[], App, NO_ARGS, "Hide honeyamp on macOS", |_| Ok(Command::Hide)),
    spec("toggle-fullscreen", &["fullscreen"], App, NO_ARGS, "Enter or leave full screen", |_| {
        Ok(Command::ToggleFullscreen)
    }),
    spec("open-config", &["config"], App, NO_ARGS, "Open the config file in the system's editor", |_| {
        Ok(Command::OpenConfig)
    }),
    spec("crash-logs", &[], App, NO_ARGS, "Open the folder with local crash reports", |_| Ok(Command::CrashLogs)),
    spec("reload-config", &["reload"], App, NO_ARGS, "Reload settings and shortcuts from the config file", |_| {
        Ok(Command::ReloadConfig)
    }),
    spec("rescan-library", &["rescan"], App, NO_ARGS, "Scan music folders for new, changed or removed files", |_| {
        Ok(Command::Rescan)
    }),
    spec(
        "build-caches",
        &["cache-build"],
        App,
        CACHE_BUILD_ARG,
        "Prepare waveforms and covers in the background, and fetch artist pictures and lyrics when online",
        |a| Ok(Command::CacheBuild(a.optional(|word| args::choice(CACHE_BUILD_ACTIONS, word))?.unwrap_or_default())),
    ),
    spec("library-add", &[], App, FOLDER_ARG, "Add a music folder to the library and scan it", |a| {
        a.required_text().map(Command::LibraryAdd)
    }),
    spec(
        "history-sync",
        &[],
        App,
        &[ArgSpec { name: "action", forms: "off", optional: true }],
        "Set up or check listening history sync through a music folder",
        |a| {
            Ok(a.optional(|word| word.eq_ignore_ascii_case("off").then_some(Command::HistorySyncOff))?
                .unwrap_or(Command::HistorySync))
        },
    ),
    spec(
        "merge-data",
        &[],
        App,
        FILE_ARG,
        "Import play history, lyric offsets and display settings from a data file",
        |a| a.required_text().map(Command::MergeData),
    ),
    spec("library-remove", &[], App, FOLDER_ARG, "Remove a music folder from the library and rescan", |a| {
        a.required_text().map(Command::LibraryRemove)
    }),
    spec(
        "launch-at-login",
        &[],
        App,
        SWITCH_ARG,
        "Set whether honeyamp starts at login in the menu bar or tray",
        |a| Ok(Command::LaunchAtLogin(a.optional(|name| args::choice(args::SWITCHES, name))?.unwrap_or_default())),
    ),
    spec("network", &[], App, SWITCH_ARG, "Toggle network access in honeyamp", |a| {
        Ok(Command::Network(a.optional(|name| args::choice(args::SWITCHES, name))?.unwrap_or_default()))
    }),
    spec("data-saver", &[], App, SWITCH_ARG, "Reduce background streaming and search traffic", |a| {
        Ok(Command::DataSaver(a.optional(|name| args::choice(args::SWITCHES, name))?.unwrap_or_default()))
    }),
    spec("sync", &[], App, NO_ARGS, "Refresh the active music service collection", |_| Ok(Command::Sync)),
    spec("musicbrainz-warnings", &[], App, SWITCH_ARG, "Show or hide warnings about missing MusicBrainz tags", |a| {
        Ok(Command::MusicbrainzWarnings(a.optional(|name| args::choice(args::SWITCHES, name))?.unwrap_or_default()))
    }),
    spec(
        "artist-pictures",
        &[],
        App,
        SWITCH_ARG,
        "Choose between artist pictures and album covers on artist tiles and search results",
        |a| Ok(Command::ArtistPictures(a.optional(|name| args::choice(args::SWITCHES, name))?.unwrap_or_default())),
    ),
    spec("settings", &[], App, NO_ARGS, "Open settings", |_| Ok(Command::Settings)),
    spec("plugin", &[], App, PLUGIN_ARGS, "Run a plugin action", |a| {
        Ok(Command::Plugin { id: a.required(args::plugin_identifier)?, action: a.required(args::plugin_identifier)? })
    }),
    spec("about", &[], App, NO_ARGS, "Show the app version, project links and credits", |_| Ok(Command::About)),
    spec("check-updates", &[], App, NO_ARGS, "Check GitHub for a newer stable version", |_| Ok(Command::CheckUpdates)),
    spec("debug", &[], App, DEBUG_ARGS, "Show performance statistics or record a performance trace", |a| {
        let action = a.optional(|word| match word.to_ascii_lowercase().as_str() {
            "trace" => Some(None),
            other => args::choice(args::SWITCHES, other).map(Some),
        })?;
        Ok(Command::Debug(match action {
            None => DebugAction::Overlay(Switch::Toggle),
            Some(Some(switch)) => DebugAction::Overlay(switch),
            Some(None) => {
                let seconds = a.optional(|text| {
                    text.parse::<u32>().ok().filter(|s| (1..=DebugAction::MAX_TRACE_SECONDS).contains(s))
                })?;
                DebugAction::Trace(seconds.unwrap_or(DebugAction::DEFAULT_TRACE_SECONDS))
            }
        }))
    }),
    spec("quit", &["q"], App, NO_ARGS, "Quit the player", |_| Ok(Command::Quit)),
];

/// Every command, grouped by category in the order help screens show them.
pub fn commands() -> &'static [CommandSpec] {
    COMMANDS
}

/// The command with this name or alias.
pub fn find(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|spec| spec.answers_to(name))
}

/// Reads a command line such as `seek +10` or `view Recently added`.
///
/// The command name is matched exactly (names are lower case). Arguments are separated by
/// whitespace; a text argument (a view name, a search query) takes the rest of the line.
pub fn parse(text: &str) -> Result<Command, ParseError> {
    let text = text.trim();
    let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    if name.is_empty() {
        return Err(ParseError::Empty);
    }
    let spec = find(name)
        .ok_or_else(|| ParseError::UnknownCommand { name: name.to_string(), suggestions: suggestions(name) })?;
    let mut args = Args { spec, rest, next_arg: 0 };
    let result = (spec.build)(&mut args).and_then(|command| args.finish().map(|()| command));
    result.map_err(|problem| match problem {
        ArgProblem::Missing(arg) => {
            ParseError::MissingArgument { command: spec.name, argument: arg.name, usage: spec.usage() }
        }
        ArgProblem::MissingSetting(action, arg) => ParseError::MissingArgument {
            command: spec.name,
            argument: arg.name,
            usage: format!("{} {action} {arg}", spec.name),
        },
        ArgProblem::Invalid(arg, value) => {
            ParseError::InvalidArgument { command: spec.name, argument: arg.name, value, expected: arg.forms }
        }
        ArgProblem::Unexpected(extra) => {
            ParseError::UnexpectedArgument { command: spec.name, extra, usage: spec.usage() }
        }
    })
}

/// Command names and aliases that start with `prefix`, sorted, for completion on the
/// command line. An empty prefix lists them all.
pub fn complete(prefix: &str) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = COMMANDS
        .iter()
        .flat_map(|spec| std::iter::once(spec.name).chain(spec.aliases.iter().copied()))
        .filter(|name| name.starts_with(prefix))
        .collect();
    names.sort_unstable();
    names
}

/// Names to suggest for a misspelt command: those it is a prefix of, else those within
/// two edits of it.
fn suggestions(name: &str) -> Vec<&'static str> {
    let by_prefix: Vec<&'static str> =
        COMMANDS.iter().map(|spec| spec.name).filter(|candidate| candidate.starts_with(name)).collect();
    if !by_prefix.is_empty() {
        return by_prefix;
    }
    let mut close: Vec<(usize, &'static str)> = COMMANDS
        .iter()
        .flat_map(|spec| std::iter::once(spec.name).chain(spec.aliases.iter().copied()))
        .map(|candidate| (edit_distance(name, candidate), find(candidate).map_or(candidate, |spec| spec.name)))
        .filter(|&(distance, _)| distance <= 2)
        .collect();
    close.sort();
    let mut names: Vec<&'static str> = close.into_iter().map(|(_, name)| name).collect();
    names.dedup();
    names
}

/// Levenshtein distance over characters.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, &cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != cb);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        previous = current;
    }
    previous[b.len()]
}

/// Help for every command, one line each, grouped by category:
///
/// ```text
/// Playback
///   play-pause (toggle)                Pause or resume playback
///   seek <+SECS|-SECS|[H:]M:SS>        Jump to a time in the track …
/// ```
pub fn help_text() -> String {
    let rows: Vec<(String, &CommandSpec)> = COMMANDS
        .iter()
        .map(|spec| {
            let mut left = spec.usage();
            if !spec.aliases.is_empty() {
                let _ = write!(left, " ({})", spec.aliases.join(", "));
            }
            (left, spec)
        })
        .collect();
    let width = rows.iter().map(|(left, _)| left.chars().count()).max().unwrap_or(0);
    let mut text = String::new();
    let mut category = None;
    for (left, spec) in rows {
        if category != Some(spec.category) {
            if category.is_some() {
                text.push('\n');
            }
            category = Some(spec.category);
            let _ = writeln!(text, "{}", spec.category.title());
        }
        let _ = writeln!(text, "  {left:width$}  {}", spec.localized_description());
        for action in spec.action_usages() {
            let _ = writeln!(text, "    {action}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Area, Change, Direction, FilterOrder, LyricsVisual, Panel, Switch, Vertical};

    #[test]
    fn lyrics_sync() {
        assert_eq!(complete("lyrics-sy"), ["lyrics-sync"]);
        assert_eq!(ok("lyrics-sync"), Command::LyricsSync(None));
        assert_eq!(ok("lyrics-sync Words"), Command::LyricsSync(Some(LyricsSync::Words)));
        assert_eq!(ok("lyrics-sync lines"), Command::LyricsSync(Some(LyricsSync::Lines)));
        assert!(matches!(parse("lyrics-sync auto"), Err(ParseError::InvalidArgument { .. })));
    }

    #[test]
    fn instrumental_animation() {
        assert_eq!(complete("instru"), ["instrumental"]);
        assert_eq!(ok("instrumental"), Command::Instrumental(None));
        assert_eq!(ok("instrumental Pulse"), Command::Instrumental(Some(Instrumental::Pulse)));
        assert_eq!(ok("instrumental strings"), Command::Instrumental(Some(Instrumental::Strings)));
        assert_eq!(ok("instrumental none"), Command::Instrumental(Some(Instrumental::None)));
        assert_eq!(Instrumental::None.toggled(), Instrumental::Pulse);
        assert!(matches!(parse("instrumental glow"), Err(ParseError::InvalidArgument { .. })));
    }

    #[test]
    fn lyrics_visuals_go_round() {
        let mut visual = LyricsVisual::default();
        let mut seen = Vec::new();
        for _ in 0..LyricsVisual::ALL.len() {
            seen.push(visual);
            visual = visual.next();
        }
        assert_eq!(visual, LyricsVisual::default(), "back to the start");
        assert_eq!(seen.len(), LyricsVisual::ALL.len());
        for visual in LyricsVisual::ALL {
            assert_eq!(LyricsVisual::from_name(&visual.name().to_uppercase()), Some(visual));
            assert!(seen.contains(&visual));
        }
        assert_eq!(LyricsVisual::from_name("next"), None);
        // Names of earlier visualizations read from the user data as a glow.
        assert_eq!(LyricsVisual::from_stored("Spectrum"), Some(LyricsVisual::Glow));
        assert_eq!(LyricsVisual::from_stored("waveform"), Some(LyricsVisual::Glow));
        assert_eq!(LyricsVisual::from_stored("off"), Some(LyricsVisual::Off));
        assert_eq!(ok("lyrics-visual bars"), Command::LyricsBars(Switch::On));
        assert_eq!(ok("lyrics-bars"), Command::LyricsBars(Switch::Toggle));
        for n in 12..=48 {
            let cmd = Command::LyricsBarCount(n);
            assert_eq!(ok(&cmd.to_string()), cmd);
        }
        assert!(parse("lyrics-bars 11").is_err());
        assert!(parse("lyrics-bars 49").is_err());
        assert_eq!(ok("ui-scale 125"), Command::UiScale(125));
        assert!(parse("ui-scale 74").is_err());
        assert!(parse("ui-scale 151").is_err());
        assert_eq!(LyricsVisual::from_stored("unknown"), None);
        assert_eq!(FilterOrder::Relevance.toggled().toggled(), FilterOrder::Relevance);
        assert_eq!(FilterOrder::from_name("VIEW"), Some(FilterOrder::View));
    }

    fn ok(text: &str) -> Command {
        parse(text).unwrap_or_else(|e| panic!("{text:?}: {e}"))
    }

    #[test]
    fn plugin_requires_exactly_two_manifest_identifiers() {
        assert_eq!(
            ok("plugin org.example2  library.save-track"),
            Command::Plugin { id: "org.example2".into(), action: "library.save-track".into() }
        );
        for line in ["plugin", "plugin org.example"] {
            assert!(matches!(parse(line), Err(ParseError::MissingArgument { .. })));
        }
        assert!(matches!(parse("plugin a b c"), Err(ParseError::UnexpectedArgument { .. })));
        assert!(parse(&format!("plugin a {}", "a".repeat(96))).is_ok());
        for bad in ["A", "a..b", "a.2b", "-a", "a/b", "a_", "é", "\"a\"", &"a".repeat(97)] {
            for line in [format!("plugin {bad} b"), format!("plugin a {bad}")] {
                assert!(matches!(parse(&line), Err(ParseError::InvalidArgument { .. })), "{line}");
            }
        }
    }

    #[test]
    fn repeat_modes_cycle_and_round_trip() {
        assert_eq!(ok("repeat"), Command::Repeat(None));
        let mut mode = Repeat::default();
        for name in ["all", "block", "one", "off"] {
            mode = mode.cycled();
            let command = Command::Repeat(Some(mode));
            let text = format!("repeat {name}");
            assert_eq!(ok(&text), command);
            assert_eq!(command.to_string(), text);
        }
        assert!(parse("repeat sometimes").is_err());
    }

    #[test]
    fn parses_the_examples() {
        assert_eq!(ok("seek +10"), Command::Seek(Change::By(10_000)));
        assert_eq!(ok("seek 1:30"), Command::Seek(Change::To(90_000)));
        assert_eq!(ok("volume -5"), Command::Volume(Change::By(-5)));
        assert_eq!(ok("play-pause"), Command::PlayPause);
        assert_eq!(ok("next"), Command::Next);
        assert_eq!(ok("previous"), Command::Previous);
        assert_eq!(ok("queue-random-album"), Command::QueueRandomAlbum);
        assert_eq!(ok("search"), Command::Search(None));
        assert_eq!(ok("search  the tin foxes "), Command::Search(Some("the tin foxes".into())));
        assert_eq!(ok("view Recently added"), Command::View("Recently added".into()));
        assert_eq!(ok("toggle-panel left"), Command::TogglePanel(Panel::Left));
        assert_eq!(ok("lyrics-offset +0.5"), Command::LyricsOffset(Change::By(500)));
        assert_eq!(ok("move down"), Command::Move(Direction::Down));
        assert_eq!(ok("page UP"), Command::Page(Vertical::Up));
        assert_eq!(ok("focus queue"), Command::Focus(Area::Queue));
        assert_eq!(ok("focus left"), Command::FocusPanel(Panel::Left));
        assert_eq!(ok("focus RIGHT"), Command::FocusPanel(Panel::Right));
        assert_eq!(ok("scroll-to-cursor"), Command::RevealCursor);
        assert_eq!(ok("play-selection"), Command::PlaySelection);
        assert_eq!(ok("open-folder"), Command::OpenFolder);
        assert!(matches!(parse("open-folder album"), Err(ParseError::UnexpectedArgument { .. })));
        assert_eq!(ok("copy-file"), Command::CopyFile);
        assert_eq!(ok("download"), Command::Download);
        assert_eq!(ok("keep-offline"), Command::KeepOffline);
        assert_eq!(ok("keep-list-offline"), Command::KeepListOffline);
        assert!(matches!(parse("download album"), Err(ParseError::UnexpectedArgument { .. })));
        assert!(matches!(parse("copy-file album"), Err(ParseError::UnexpectedArgument { .. })));
        assert_eq!(ok("play-from-line"), Command::PlayFromLine);
        assert_eq!(ok("lyrics-visual next"), Command::LyricsVisual(None));
        assert_eq!(ok("lyrics-visual"), Command::LyricsVisual(None));
        assert_eq!(ok("lyrics-visual glow"), Command::LyricsVisual(Some(LyricsVisual::Glow)));
        assert_eq!(ok("seek-line next"), Command::SeekLine(crate::command::LineStep::Next));
        assert_eq!(ok("seek-line prev"), Command::SeekLine(crate::command::LineStep::Previous));
        assert!(parse("seek-line").is_err());
        assert_eq!(ok("next-album"), Command::NextAlbum);
        assert_eq!(ok("prev-album"), Command::PreviousAlbum);
        assert_eq!(ok("goto-queue"), Command::GotoQueueCurrent);
        assert_eq!(ok("goto-lyrics"), Command::GotoLyricsCurrent);
        assert_eq!(ok("back"), Command::Back);
        assert_eq!(ok("goto-playing"), Command::GotoPlaying);
        assert_eq!(ok("goto-playing Artist"), Command::GotoPlayingIn(Facet::Artist));
        assert_eq!(ok("goto-playing genre"), Command::GotoPlayingIn(Facet::Genre));
        assert!(matches!(parse("goto-playing label"), Err(ParseError::InvalidArgument { argument: "facet", .. })));
        assert_eq!(ok("goto-cursor Artist"), Command::GotoCursor(Facet::Artist));
        assert!(matches!(parse("goto-cursor"), Err(ParseError::MissingArgument { argument: "destination", .. })));
        assert_eq!(ok("open-in-window"), Command::ShowInWindow(None));
        assert_eq!(ok("open-in-window album"), Command::ShowInWindow(Some(Facet::Album)));
        assert_eq!(ok("open-in-window Genre"), Command::ShowInWindow(Some(Facet::Genre)));
        assert_eq!(ok("pick-result 3"), Command::PickResult { row: 3, queue: false });
        assert_eq!(ok("pick-result 9 queue"), Command::PickResult { row: 9, queue: true });
        assert!(parse("pick-result 0").is_err());
        assert!(parse("pick-result 2 later").is_err());
        assert_eq!(ok("rescan-library"), Command::Rescan);
        assert_eq!(ok("history-sync"), Command::HistorySync);
        assert_eq!(ok("history-sync off"), Command::HistorySyncOff);
        assert!(parse("history-sync on").is_err());
        assert_eq!(ok("build-caches"), Command::CacheBuild(CacheBuildAction::Ask));
        assert_eq!(ok("build-caches start"), Command::CacheBuild(CacheBuildAction::Start));
        assert_eq!(ok("build-caches pictures"), Command::CacheBuild(CacheBuildAction::Pictures));
        assert_eq!(ok("build-caches LYRICS"), Command::CacheBuild(CacheBuildAction::Lyrics));
        assert_eq!(ok("build-caches lyrics").to_string(), "build-caches lyrics");
        assert_eq!(ok("build-caches pictures").to_string(), "build-caches pictures");
        assert_eq!(ok("build-caches STOP"), Command::CacheBuild(CacheBuildAction::Stop));
        assert_eq!(ok("cache-build stop").to_string(), "build-caches stop");
        assert_eq!(ok("build-caches").to_string(), "build-caches");
        assert_eq!(ok("fps"), Command::Fps(None));
        assert_eq!(ok("fps spectrum 60"), Command::Fps(Some((Animation::Spectrum, FrameRate::Fps(60)))));
        assert_eq!(ok("fps Marquee VSYNC"), Command::Fps(Some((Animation::Marquee, FrameRate::Vsync))));
        assert_eq!(ok("fps marquee Vsync / 2"), Command::Fps(Some((Animation::Marquee, FrameRate::VsyncDivided(2)))));
        assert_eq!(ok("fps marquee vsync/2").to_string(), "fps marquee vsync/2");
        assert!(parse("fps marquee vsync/0").is_err());
        assert!(parse("fps marquee 144/2").is_err());
        assert_eq!(ok("fps gap default").to_string(), "fps gap default");
        assert!(matches!(parse("fps markers"), Err(ParseError::MissingArgument { argument: "frame rate", .. })));
        assert!(matches!(parse("fps markers 0"), Err(ParseError::InvalidArgument { .. })));
        assert!(matches!(parse("fps markers 241"), Err(ParseError::InvalidArgument { .. })));
        assert!(matches!(parse("fps waveform 30"), Err(ParseError::InvalidArgument { argument: "animation", .. })));
        assert_eq!(ok("filter-order"), Command::FilterOrder(None));
        assert_eq!(ok("filter-order View"), Command::FilterOrder(Some(FilterOrder::View)));
        assert!(matches!(parse("filter-order random"), Err(ParseError::InvalidArgument { .. })));
        assert!(matches!(parse("lyrics-visual spectrum"), Err(ParseError::InvalidArgument { .. })));
        assert_eq!(ok("shuffle"), Command::Shuffle(None));
        assert_eq!(ok("shuffle albums"), Command::Shuffle(Some(Shuffle::Albums)));
        assert_eq!(ok("  q  "), Command::Quit);
        assert_eq!(ok("prev"), Command::Previous);
        assert_eq!(ok("help seek"), Command::Help(Some("seek".into())));
        assert_eq!(ok("launch-at-login"), Command::LaunchAtLogin(Switch::Toggle));
        assert_eq!(ok("launch-at-login ON"), Command::LaunchAtLogin(Switch::On));
        assert_eq!(ok("launch-at-login off"), Command::LaunchAtLogin(Switch::Off));
        assert!(matches!(parse("launch-at-login maybe"), Err(ParseError::InvalidArgument { argument: "switch", .. })));
        assert_eq!(ok("about"), Command::About);
        assert_eq!(ok("check-updates"), Command::CheckUpdates);
        assert_eq!(ok("network"), Command::Network(Switch::Toggle));
        assert_eq!(ok("network OFF"), Command::Network(Switch::Off));
        assert_eq!(ok("data-saver"), Command::DataSaver(Switch::Toggle));
        assert_eq!(ok("data-saver on"), Command::DataSaver(Switch::On));
        assert_eq!(ok("data-saver off"), Command::DataSaver(Switch::Off));
        assert_eq!(ok("sync"), Command::Sync);
        assert_eq!(ok("musicbrainz-warnings off"), Command::MusicbrainzWarnings(Switch::Off));
        assert_eq!(ok("artist-pictures"), Command::ArtistPictures(Switch::Toggle));
        assert_eq!(ok("artist-pictures Off"), Command::ArtistPictures(Switch::Off));
        assert!(matches!(parse("artist-pictures maybe"), Err(ParseError::InvalidArgument { argument: "switch", .. })));
        assert_eq!(ok("lyrics-fetch"), Command::LyricsFetch(LyricsFetchScope::Current));
        assert_eq!(ok("lyrics-fetch album"), Command::LyricsFetch(LyricsFetchScope::Album));
        assert_eq!(ok("lyrics-source local"), Command::LyricsSource(LyricsChoice::Local));
        assert_eq!(ok("lyrics-source AUTO"), Command::LyricsSource(LyricsChoice::Auto));
        assert!(parse("lyrics-source").is_err());
        assert!(matches!(parse("lyrics-source web"), Err(ParseError::InvalidArgument { argument: "source", .. })));
        assert!(matches!(parse("lyrics-fetch artist"), Err(ParseError::InvalidArgument { argument: "scope", .. })));
        assert_eq!(ok("power-mode"), Command::Power(None));
        assert_eq!(ok("power-mode next"), Command::Power(None));
        assert_eq!(ok("power-mode Full"), Command::Power(Some(PowerSetting::Full)));
        assert!(matches!(parse("power-mode turbo"), Err(ParseError::InvalidArgument { .. })));
        assert_eq!(PowerSetting::Saver.next(), PowerSetting::Auto);
        assert_eq!(ok("debug"), Command::Debug(DebugAction::Overlay(Switch::Toggle)));
        assert_eq!(ok("debug off"), Command::Debug(DebugAction::Overlay(Switch::Off)));
        assert_eq!(ok("debug trace"), Command::Debug(DebugAction::Trace(DebugAction::DEFAULT_TRACE_SECONDS)));
        assert_eq!(ok("debug Trace 12"), Command::Debug(DebugAction::Trace(12)));
        assert!(matches!(parse("debug trace 0"), Err(ParseError::InvalidArgument { argument: "seconds", .. })));
        assert!(matches!(parse("debug trace 500"), Err(ParseError::InvalidArgument { .. })));
        assert!(matches!(parse("debug on 5"), Err(ParseError::UnexpectedArgument { .. })));
        assert!(matches!(parse("debug loud"), Err(ParseError::InvalidArgument { argument: "action", .. })));
        assert_eq!(ok("output-delay +20"), Command::OutputDelay(Change::By(20)));
        assert_eq!(ok("output-delay -40"), Command::OutputDelay(Change::By(-40)));
        assert_eq!(ok("output-delay 120"), Command::OutputDelay(Change::To(120)));
        assert_eq!(ok("output-delay =-30"), Command::OutputDelay(Change::To(-30)));
        assert_eq!(ok("output-delay Reset"), Command::OutputDelay(Change::To(0)));
        assert!(parse("output-delay 5000").is_err());
        assert!(parse("output-delay soon").is_err());
    }

    #[test]
    fn readable_errors() {
        assert_eq!(parse("   "), Err(ParseError::Empty));
        let unknown = parse("nxt").expect_err("unknown");
        assert_eq!(unknown, ParseError::UnknownCommand { name: "nxt".into(), suggestions: vec!["next"] });
        assert_eq!(unknown.to_string(), "unknown command `nxt`; did you mean `next`?");
        let prefix = parse("queue").expect_err("unknown");
        assert!(
            matches!(&prefix, ParseError::UnknownCommand { suggestions, .. } if suggestions == &[
                "queue-add", "queue-random-album", "queue-remove", "queue-move-up", "queue-move-down", "queue-clear"
            ]),
            "{prefix}"
        );
        assert_eq!(
            parse("zzzzzz").expect_err("unknown"),
            ParseError::UnknownCommand { name: "zzzzzz".into(), suggestions: vec![] }
        );

        let missing = parse("seek").expect_err("missing");
        assert_eq!(missing.to_string(), "`seek` requires an argument for position. Usage: seek <+SECS|-SECS|[H:]M:SS>");
        let invalid = parse("volume loud").expect_err("invalid");
        assert_eq!(invalid.to_string(), "`volume`: `loud` is not a valid volume; expected 0-100|+N|-N");
        assert!(matches!(parse("toggle-panel middle"), Err(ParseError::InvalidArgument { argument: "panel", .. })));
        let focus = parse("focus middle").expect_err("invalid");
        assert_eq!(focus.to_string(), "`focus`: `middle` is not a valid area; expected grid|queue|lyrics|left|right");
        assert!(matches!(parse("lyrics-visual fireworks"), Err(ParseError::InvalidArgument { .. })));
        assert!(matches!(parse("shuffle sometimes"), Err(ParseError::InvalidArgument { .. })));
        let extra = parse("next please").expect_err("extra");
        assert_eq!(extra.to_string(), "`next` does not take `please`: next");
        assert!(matches!(parse("seek +10 +20"), Err(ParseError::UnexpectedArgument { .. })));
        assert!(matches!(parse("view"), Err(ParseError::MissingArgument { argument: "view name", .. })));
        assert!(matches!(parse("Next"), Err(ParseError::UnknownCommand { .. })));
    }

    #[test]
    fn display_reads_back() {
        let samples = [
            Command::PlayPause,
            Command::Seek(Change::By(-2_500)),
            Command::Seek(Change::To(3_723_000)),
            Command::Volume(Change::To(40)),
            Command::Volume(Change::By(5)),
            Command::Shuffle(None),
            Command::Shuffle(Some(Shuffle::Tracks)),
            Command::Move(Direction::Left),
            Command::HalfPage(Vertical::Down),
            Command::Focus(Area::Lyrics),
            Command::FocusPanel(Panel::Left),
            Command::RevealCursor,
            Command::PlayFromLine,
            Command::LyricsVisual(None),
            Command::LyricsSync(None),
            Command::LyricsSync(Some(LyricsSync::Lines)),
            Command::Instrumental(None),
            Command::Instrumental(Some(Instrumental::Strings)),
            Command::LyricsVisual(Some(LyricsVisual::Off)),
            Command::Power(None),
            Command::Power(Some(PowerSetting::Saver)),
            Command::NextAlbum,
            Command::PreviousAlbum,
            Command::SeekLine(crate::command::LineStep::Next),
            Command::SeekLine(crate::command::LineStep::Previous),
            Command::GotoQueueCurrent,
            Command::GotoLyricsCurrent,
            Command::Back,
            Command::GotoPlaying,
            Command::GotoPlayingTrack,
            Command::GotoPlayingIn(Facet::Year),
            Command::GotoPlayingIn(Facet::Album),
            Command::GotoCursor(Facet::Artist),
            Command::ShowInWindow(None),
            Command::ShowInWindow(Some(Facet::Artist)),
            Command::PickResult { row: 2, queue: false },
            Command::PickResult { row: 5, queue: true },
            Command::FilterOrder(None),
            Command::FilterOrder(Some(FilterOrder::Relevance)),
            Command::TogglePanel(Panel::Right),
            Command::View("By year".into()),
            Command::Search(Some("лето".into())),
            Command::LyricsOffset(Change::To(-300)),
            Command::LyricsOffset(Change::By(100)),
            Command::Help(None),
            Command::Zoom(crate::command::Zoom::Out),
            Command::UiScale(125),
            Command::LyricsBars(Switch::Toggle),
            Command::Filter(Some("year:1997 water".into())),
            Command::Filter(None),
            Command::LaunchAtLogin(Switch::On),
            Command::LaunchAtLogin(Switch::Toggle),
            Command::About,
            Command::CheckUpdates,
            Command::Settings,
            Command::Debug(DebugAction::Overlay(Switch::On)),
            Command::Debug(DebugAction::Trace(30)),
            Command::Plugin { id: "org.example".into(), action: "save-track".into() },
            Command::OutputDelay(Change::By(-20)),
            Command::OutputDelay(Change::To(-30)),
            Command::OutputDelay(Change::To(140)),
            Command::LyricsFetch(LyricsFetchScope::Current),
            Command::LyricsFetch(LyricsFetchScope::Album),
            Command::LyricsSource(LyricsChoice::Auto),
            Command::ForceInstrumental,
            Command::LyricsSource(LyricsChoice::Local),
            Command::Network(Switch::Off),
            Command::Network(Switch::Toggle),
            Command::DataSaver(Switch::Toggle),
            Command::DataSaver(Switch::On),
            Command::Sync,
            Command::MusicbrainzWarnings(Switch::On),
            Command::ArtistPictures(Switch::Off),
            Command::ArtistPictures(Switch::Toggle),
        ];
        for command in samples {
            assert_eq!(parse(&command.to_string()), Ok(command.clone()), "{command}");
        }
    }

    #[test]
    fn every_command_parses_and_names_itself() {
        let examples = [
            "+1", "50", "off", "down", "up", "grid", "left", "in", "Albums", "query", "0", "seek", "next", "album",
            "local", "100", "system", "echo run",
        ];
        let mut seen = std::collections::HashSet::new();
        for spec in commands() {
            for name in std::iter::once(spec.name).chain(spec.aliases.iter().copied()) {
                assert!(seen.insert(name), "duplicate name {name}");
            }
            let command = if spec.name == "dsp" {
                // Bare `dsp` and `eq` both open the equalizer.
                assert_eq!(ok("dsp"), ok("eq"));
                ok("dsp info")
            } else if spec.args.iter().all(|arg| arg.optional) {
                ok(spec.name)
            } else {
                examples
                    .iter()
                    .find_map(|arg| parse(&format!("{} {arg}", spec.name)).ok())
                    .unwrap_or_else(|| panic!("no example parses for {}", spec.name))
            };
            assert_eq!(command.name(), spec.name);
            let canonical = command.to_string();
            let arguments = canonical.strip_prefix(spec.name).expect("command name");
            for name in std::iter::once(spec.name).chain(spec.aliases.iter().copied()) {
                assert_eq!(parse(&format!("{name}{arguments}")), Ok(command.clone()), "{name}");
            }
            assert!(!spec.description.is_empty() && !spec.description.ends_with('.'));
        }
    }

    #[test]
    fn the_popup_toggle_has_one_name_and_two_aliases() {
        assert_eq!(ok("search-popup"), Command::ToggleSearchPopup);
        assert_eq!(ok("toggle-popup").to_string(), "search-popup");
        assert_eq!(complete("toggle-popup"), vec!["toggle-popup"]);
        assert!(help_text().contains("search-popup (toggle-search-popup, toggle-popup)"));
    }

    #[test]
    fn completion() {
        assert_eq!(complete("queue-r"), vec!["queue-random-album", "queue-remove"]);
        assert_eq!(
            complete("se"),
            vec![
                "search",
                "search-next",
                "search-popup",
                "search-prev",
                "search-previous",
                "seek",
                "seek-line",
                "selection-order",
                "settings"
            ]
        );
        assert!(complete("xyz").is_empty());
        assert_eq!(complete("").len(), commands().iter().map(|s| 1 + s.aliases.len()).sum::<usize>());
    }

    #[test]
    fn help_lists_every_command() {
        let help = help_text();
        for spec in commands() {
            assert!(help.contains(&spec.usage()), "{}", spec.name);
        }
        for usage in [
            "eq assign <on|off>",
            "eq add [20-20000]",
            "dsp mono <on|off>",
            "speed reset",
            "compressor attack <0.1-200>",
        ] {
            assert!(help.lines().any(|line| line.trim() == usage), "{usage}");
        }
        assert!(help.starts_with("Playback\n"));
        assert!(help.contains("quit (q)"));
        assert_eq!(find("vol").map(|s| s.name), Some("volume"));
    }
}
