//! The command line: starting the app, and controlling the running one.

mod completions;

use std::path::Path;

use clap::{Parser, Subcommand};
use honeyamp_core::command::{self, Command, ParseError};

use crate::app::StartOptions;
use crate::instance::Request;

const ABOUT: &str = "honeyamp, an album-centric, keyboard-first music player";

const LONG_ABOUT: &str = "\
honeyamp, an album-centric, keyboard-first music player.

Run without a command, `honeyamp` starts the player. Only one player runs per user: when one \
is already running, `honeyamp` brings its window to the front instead, and the commands \
below control it. Closing the window keeps the player running in the menu bar (macOS) or \
the system tray (Linux, Windows); quit it from there or with `honeyamp quit`.";

const AFTER_HELP: &str = "\
Examples:
  honeyamp                  start the player, or show its window
  honeyamp --background     start the player in the menu bar or tray only
  honeyamp play-pause       pause or resume playback
  honeyamp cmd seek +30     skip 30 seconds ahead
  honeyamp cmd -w goto-playing
                            show the window at the playing album
  honeyamp commands         list every command `cmd` accepts

Global hotkeys:
  Option+Space on macOS and Ctrl+Alt+Space on Windows and Linux show the search \
popup. Where the desktop does not let applications register global hotkeys (many Wayland \
compositors), bind keys to \
these commands in the desktop's own keyboard settings instead, for example \
`honeyamp search-popup` and `honeyamp play-pause`.

Files:
  The config file is ~/.config/honeyamp/config.toml; `honeyamp default-config` prints \
one with every setting explained.";

/// The arguments of `honeyamp`.
#[derive(Debug, Parser)]
#[command(name = "honeyamp", bin_name = "honeyamp", version = crate::build_info::VERSION, about = ABOUT, long_about = LONG_ABOUT, after_long_help = AFTER_HELP)]
pub struct Cli {
    /// Keep the search popup open when it loses the keyboard focus; for testing. Only
    /// has an effect when this command starts the player.
    #[arg(long, global = true)]
    no_autohide: bool,

    /// Show made-up albums with simulated playback instead of a music library, to try
    /// the interface. Only has an effect when this command starts the player.
    #[arg(long, global = true)]
    demo: bool,

    /// Play into nothing, at the pace of a sound card, instead of the sound card: for
    /// machines without one. Only has an effect when this command starts the player.
    #[arg(long, global = true)]
    null_audio: bool,

    /// Start in the menu bar (macOS) or the tray (Linux, Windows) without opening the window, as
    /// at login (see `:launch-at-login`). A player already running is left as it is.
    #[arg(long)]
    background: bool,

    #[command(subcommand)]
    command: Option<CliCommand>,
}

/// The commands of `honeyamp`.
#[derive(Debug, PartialEq, Eq, Subcommand)]
enum CliCommand {
    /// Start the player, or bring the window of the running one to the front (the same as
    /// no command)
    Show,
    /// Show or hide the search popup of the running player
    #[command(name = "search-popup", alias = "toggle-search-popup", alias = "toggle-popup")]
    ToggleSearchPopup,
    /// Pause when playing, play otherwise
    PlayPause,
    /// Go to the next track
    Next,
    /// Restart the track, or go to the previous one in its first seconds
    Previous,
    /// Turn the volume up
    VolumeUp {
        /// Percentage points to add
        #[arg(default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=100))]
        step: u8,
    },
    /// Turn the volume down
    VolumeDown {
        /// Percentage points to take away
        #[arg(default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=100))]
        step: u8,
    },
    /// Run a command in the running player, written as on its `:` command line, for
    /// example `honeyamp cmd seek -10` (see `honeyamp commands`)
    Cmd {
        /// Bring the main window to the front first, opening it if it is closed, so that
        /// commands of the window (moving the cursor, `goto-playing`) work while it is
        /// closed. Written before the command
        #[arg(short = 'w', long)]
        show_window: bool,
        /// The command and its arguments
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true, value_name = "COMMAND")]
        words: Vec<String>,
    },
    /// List the commands that `cmd`, the `:` command line and key bindings accept
    Commands,
    /// Print a shell completion script or a Fig JSON spec for Lig
    Completions {
        #[arg(value_enum, value_name = "FORMAT")]
        shell: completions::Shell,
    },
    /// Print a config file with every setting at its default, to start from
    DefaultConfig,
    /// Quit the running player
    Quit,
}

/// What this run of `honeyamp` does.
#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    /// Start the player, or show the running one.
    Start {
        /// How the app starts.
        options: StartOptions,
        /// Whether the made-up library of the demo plays instead of a real one.
        demo: bool,
        /// Whether the real player plays into nothing.
        null_audio: bool,
    },
    /// Send a request to the running player.
    Send(Request),
    /// Print text and exit.
    Print(String),
}

/// A command for the running player that is not a valid command.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    /// The command line could not be parsed.
    #[error("{0}\nRun `honeyamp commands` to see every command.")]
    Command(#[from] ParseError),
    /// A relative merge path could not be made absolute.
    #[error("cannot resolve the merge file: {0}")]
    ResolvePath(#[from] std::io::Error),
    /// The merge path cannot be represented in the command protocol.
    #[error("the merge file path cannot be sent to the running player")]
    InvalidMergePath,
}

impl Cli {
    /// What the arguments ask for. A command for `cmd` is checked here already, so
    /// that a typo gets its message without a running player.
    pub fn invocation(self) -> Result<Invocation, CliError> {
        #[cfg(target_os = "linux")]
        let activation_token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
        #[cfg(not(target_os = "linux"))]
        let activation_token = None;
        self.invocation_with_token(activation_token)
    }

    fn invocation_with_token(self, activation_token: Option<String>) -> Result<Invocation, CliError> {
        let options = StartOptions { autohide: !self.no_autohide, background: self.background };
        let send = |text: String| Invocation::Send(Request::Command(text));
        Ok(match self.command {
            None | Some(CliCommand::Show) => {
                Invocation::Start { options, demo: self.demo, null_audio: self.null_audio }
            }
            Some(CliCommand::ToggleSearchPopup) => {
                match activation_token.filter(|token| crate::instance::protocol::valid_activation_token(token)) {
                    Some(token) => Invocation::Send(Request::TogglePopupWithToken(token)),
                    None => Invocation::Send(Request::TogglePopup),
                }
            }
            Some(CliCommand::Quit) => Invocation::Send(Request::Quit),
            Some(CliCommand::PlayPause) => send("play-pause".into()),
            Some(CliCommand::Next) => send("next".into()),
            Some(CliCommand::Previous) => send("previous".into()),
            Some(CliCommand::VolumeUp { step }) => send(format!("volume +{step}")),
            Some(CliCommand::VolumeDown { step }) => send(format!("volume -{step}")),
            Some(CliCommand::Cmd { show_window, words }) => {
                let text = words.join(" ");
                let text = if let Command::MergeData(file) = command::parse(&text)? {
                    let path = std::path::absolute(honeyamp_core::paths::expand_home(Path::new(&file)))?;
                    let path =
                        path.to_str().filter(|path| !path.contains(['\n', '\r'])).ok_or(CliError::InvalidMergePath)?;
                    Command::MergeData(path.to_string()).to_string()
                } else {
                    text.trim().to_string()
                };
                if show_window { Invocation::Send(Request::ShowAndCommand(text)) } else { send(text) }
            }
            Some(CliCommand::Commands) => Invocation::Print(command::help_text()),
            Some(CliCommand::Completions { shell }) => Invocation::Print(shell.script()),
            Some(CliCommand::DefaultConfig) => Invocation::Print(honeyamp_core::config::default_config_text()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invocation(args: &[&str]) -> Invocation {
        let cli = Cli::try_parse_from(std::iter::once("honeyamp").chain(args.iter().copied())).expect("valid");
        cli.invocation_with_token(None).expect("valid command")
    }

    fn command(text: &str) -> Invocation {
        Invocation::Send(Request::Command(text.into()))
    }

    #[test]
    fn no_command_and_show_start_the_player() {
        let start = |autohide, demo| Invocation::Start {
            options: StartOptions { autohide, background: false },
            demo,
            null_audio: false,
        };
        assert_eq!(invocation(&[]), start(true, false));
        assert_eq!(invocation(&["show"]), start(true, false));
        assert_eq!(invocation(&["--no-autohide"]), start(false, false));
        assert_eq!(invocation(&["show", "--no-autohide", "--demo"]), start(false, true));
        assert!(matches!(invocation(&["--null-audio"]), Invocation::Start { null_audio: true, .. }));
        assert!(matches!(
            invocation(&["--background"]),
            Invocation::Start { options: StartOptions { background: true, autohide: true }, .. }
        ));
    }

    #[test]
    fn popup_spellings_use_the_request_older_instances_understand() {
        let request = Invocation::Send(Request::TogglePopup);
        assert_eq!(invocation(&["search-popup"]), request);
        assert_eq!(invocation(&["toggle-search-popup"]), request);
        assert_eq!(invocation(&["toggle-popup"]), request);
        let help = Cli::try_parse_from(["honeyamp", "--help"]).expect_err("help output").to_string();
        assert!(help.contains("search-popup"));
        assert!(!help.contains("toggle-search-popup"));
        assert!(!help.contains("toggle-popup"));
    }

    #[test]
    fn the_popup_command_forwards_a_launcher_token() {
        let cli = Cli::try_parse_from(["honeyamp", "toggle-search-popup"]).expect("valid");
        assert_eq!(
            cli.invocation_with_token(Some("example-token".into())).expect("valid command"),
            Invocation::Send(Request::TogglePopupWithToken("example-token".into()))
        );
    }

    #[test]
    fn control_commands_become_requests() {
        assert_eq!(invocation(&["quit"]), Invocation::Send(Request::Quit));
        assert_eq!(invocation(&["play-pause"]), command("play-pause"));
        assert_eq!(invocation(&["next"]), command("next"));
        assert_eq!(invocation(&["previous"]), command("previous"));
        assert_eq!(invocation(&["volume-up"]), command("volume +5"));
        assert_eq!(invocation(&["volume-down", "10"]), command("volume -10"));
    }

    #[test]
    fn resolves_merge_copy_path_in_the_invoking_process() {
        let relative = "backups/my other #1.sqlite";
        let expected = Command::MergeData(std::path::absolute(relative).unwrap().to_str().unwrap().to_string());
        assert_eq!(invocation(&["cmd", "merge-data", relative]), command(&expected.to_string()));
    }

    #[test]
    fn cmd_takes_the_rest_of_the_line() {
        assert_eq!(invocation(&["cmd", "seek", "-10"]), command("seek -10"));
        assert_eq!(invocation(&["cmd", "view", "Recently", "added"]), command("view Recently added"));
        assert_eq!(invocation(&["cmd", "toggle-panel left"]), command("toggle-panel left"));
        assert_eq!(invocation(&["cmd", "cache-build", "pictures"]), command("cache-build pictures"));
        assert_eq!(invocation(&["cmd", "cache-build", "lyrics"]), command("cache-build lyrics"));
    }

    #[test]
    fn cmd_can_bring_the_window_up_first() {
        let shown = |text: &str| Invocation::Send(Request::ShowAndCommand(text.into()));
        assert_eq!(invocation(&["cmd", "--show-window", "goto-playing"]), shown("goto-playing"));
        assert_eq!(invocation(&["cmd", "-w", "seek", "-10"]), shown("seek -10"));
        assert_eq!(invocation(&["cmd", "-w", "view", "Recently", "added"]), shown("view Recently added"));
        // After the command it is the command's own word, which fails as one.
        let cli = Cli::try_parse_from(["honeyamp", "cmd", "next", "-w"]).expect("parses as arguments");
        assert!(cli.invocation().is_err());
        // Without it, nothing changes.
        assert_eq!(invocation(&["cmd", "goto-playing"]), command("goto-playing"));
        assert!(Cli::try_parse_from(["honeyamp", "cmd", "-w"]).is_err(), "a command is still needed");
    }

    #[test]
    fn a_bad_command_is_reported_before_sending() {
        let cli = Cli::try_parse_from(["honeyamp", "cmd", "dance"]).expect("parses as arguments");
        let error = cli.invocation().expect_err("unknown command");
        assert!(error.to_string().starts_with("unknown command `dance`"), "{error}");
        let cli = Cli::try_parse_from(["honeyamp", "cmd", "seek"]).expect("parses as arguments");
        assert!(cli.invocation().is_err());
    }

    #[test]
    fn invalid_arguments_are_rejected() {
        assert!(Cli::try_parse_from(["honeyamp", "cmd"]).is_err());
        assert!(Cli::try_parse_from(["honeyamp", "volume-up", "0"]).is_err());
        assert!(Cli::try_parse_from(["honeyamp", "volume-up", "101"]).is_err());
        assert!(Cli::try_parse_from(["honeyamp", "dance"]).is_err());
    }

    #[test]
    fn printing_commands_need_no_player() {
        assert!(matches!(invocation(&["commands"]), Invocation::Print(text) if text.contains("play-pause")));
        assert!(matches!(invocation(&["default-config"]), Invocation::Print(text) if text.contains("[library]")));
    }

    #[test]
    fn completions_include_the_player_registry() {
        for shell in ["bash", "zsh", "fish"] {
            let Invocation::Print(script) = invocation(&["completions", shell]) else {
                panic!("expected a script");
            };
            for spec in command::commands() {
                assert!(script.contains(spec.name), "{shell} is missing {}", spec.name);
            }
        }
        assert!(Cli::try_parse_from(["honeyamp", "completions"]).is_err());
        assert!(Cli::try_parse_from(["honeyamp", "completions", "unknown"]).is_err());
    }

    #[test]
    fn help_is_complete() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
