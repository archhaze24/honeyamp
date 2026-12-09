# Command line

The `honeyamp` command starts the player and controls the running one. Only one player runs per user: when one is
running, `honeyamp` brings its window to the front, and the commands below are sent to it.

```text
honeyamp [OPTIONS] [COMMAND]
```

| Command | What it does |
|---|---|
| (none), `show` | Start the player, or bring the running one's window to the front |
| `toggle-search-popup` | Show or hide the search popup |
| `play-pause` | Pause when playing, play otherwise |
| `next` | Go to the next track |
| `previous` | Restart the track, or go to the previous one in its first seconds |
| `volume-up [STEP]` | Turn the volume up by STEP percent, 5 by default (1 to 100) |
| `volume-down [STEP]` | Turn the volume down by STEP percent, 5 by default (1 to 100) |
| `cmd [-w] <COMMAND>…` | Run any command of the `:` command line, with its arguments; `-w` shows the window first |
| `commands` | List every command `cmd` accepts |
| `default-config` | Print a config file with every setting at its default, explained |
| `quit` | Quit the running player |
| `help` | Print help; `honeyamp help <command>` for one command |

| Option | What it does |
|---|---|
| `--demo` | Show made-up albums with simulated playback instead of your library, to try the interface |
| `--null-audio` | Play into nothing, at the pace of a sound card, for machines without one |
| `--no-autohide` | Keep the search popup open when it loses the keyboard focus |
| `--background` | Start in the menu bar (macOS) or the tray (Linux, Windows) without opening the window; a running player is left as it is |
| `-h`, `--help` | Print help (`--help` prints more than `-h`) |
| `-V`, `--version` | Print the version; a build from source adds its commit, as in `0.1.0-dev+a3b75ad` |

`--demo`, `--null-audio`, `--no-autohide` and `--background` only matter when the command starts the player.
`--background` is how honeyamp starts at login once `:launch-at-login on` is set (see [macOS](macos.md#launch-at-login),
[Linux](linux.md#launch-at-login) and [Windows](windows.md#launch-at-login)).

## Running commands

`cmd` takes a command exactly as typed in the `:` command palette (press `:` in the window to open it); the words after
it are joined with spaces, so quotes are not needed:

```sh
honeyamp cmd seek +30
honeyamp cmd view Recently added
honeyamp cmd shuffle albums
honeyamp cmd search slowdive
honeyamp cmd help seek
```

The command is checked before it is sent: a typo gets its message without a running player. Every command is listed
in [Commands](commands.md). Commands that act on the window (moving the cursor, switching views, opening panels, the
filter) fail while the window is closed; playback, volume and queue commands always work. Add `--show-window` (`-w`)
before the command to bring the window to the front first, opening it if it is closed, as `honeyamp show` does.

```sh
honeyamp cmd -w goto-playing
honeyamp cmd --show-window view Artists
```

`honeyamp cmd cache-build` prints the estimate that the window shows before starting.
`cache-build start` starts the full build, including online lookups if the network is on.
`cache-build pictures` and `cache-build lyrics` fill just those caches, and `cache-build stop` stops the build.
See [Building the caches](commands.md#building-the-caches).

```sh
honeyamp cmd cache-build
honeyamp cmd cache-build start
```

When honeyamp is not running, `honeyamp` and `honeyamp show` start it; every other command fails with "honeyamp is
not running" (exit code 1); `quit` says so and succeeds. A command the player cannot carry out prints its reason and exits with 1. Invalid arguments
exit with 2.

## Binding keys in the desktop

On macOS, honeyamp registers its own global hotkeys (the `[hotkeys]` table of the
[config file](configuration.md), Option+Space for the search popup by default) and answers the media keys, so nothing
else is needed. Where the desktop does not let applications register global hotkeys (many Wayland compositors), bind keys to these
commands in the desktop's own keyboard settings: `honeyamp toggle-search-popup`, `honeyamp play-pause`, `honeyamp next`,
`honeyamp previous`, `honeyamp volume-up`, `honeyamp volume-down`, or any `honeyamp cmd …`. See
[Linux](linux.md#global-hotkeys).
