# Command line

Run `honeyamp` to start the player or bring its window to the front. Closing the window keeps the
player running. Use `honeyamp quit` to stop it. On Linux, see [Controlling the desktop player](linux.md#controlling-the-desktop-player)
if you use Flatpak or a separate terminal session.

```text
honeyamp [OPTIONS] [COMMAND]
honeyamp [OPTIONS] PACKAGE.hamp
```

Run `honeyamp ./plugin.hamp` to [review a plugin](plugins.md#open-a-plugin) in the player.
You decide whether to install it. Open one file at a time without `--background` or a separate command.
In Flatpak, open **Settings → Plugins → Install from file…** and choose the package in the file picker.
This gives honeyamp access to the selected file.

| Command | What it does |
|---|---|
| (none), `show` | Start the player, or bring the running one's window to the front |
| `search-popup` | Show or hide the search popup in the running player |
| `play-pause` | Pause when playing, play otherwise |
| `next` | Go to the next track |
| `previous` | Restart the track, or go to the previous one in its first seconds |
| `volume-up [STEP]` | Turn the volume up by STEP percent, 5 by default (1 to 100) |
| `volume-down [STEP]` | Turn the volume down by STEP percent, 5 by default (1 to 100) |
| `cmd [-w] <COMMAND>…` | Run a [player command](commands.md) without the leading `:`. Use `-w` to show the window first. |
| `commands` | List commands and their arguments, including commands for keyboard shortcuts |
| `api METHOD [PARAMS]` | Call the [local JSON API](api.md). Try `honeyamp api player.state` or use `honeyamp api -` to read one request from standard input. |
| `completions <FORMAT>` | Print a Bash, Zsh or Fish completion script, or a Fig JSON spec for Lig |
| `default-config` | Print a config file with every setting at its default, explained |
| `quit` | Quit the running player |
| `help` | Print help; `honeyamp help <command>` for one command |

| Option | What it does |
|---|---|
| `--demo` | Try sample albums silently in a temporary profile |
| `--null-audio` | Play without a local audio device. Your usual library and settings stay in use |
| `--no-autohide` | Keep the search popup open when it loses the keyboard focus |
| `--background` | Start in the menu bar (macOS) or the tray (Linux, Windows) without opening the window; a running player is left as it is |
| `-h`, `--help` | Print help (`--help` prints more than `-h`) |
| `-V`, `--version` | Print the version. A build from source includes its commit ID |

If honeyamp is running, `--demo`, `--null-audio` and `--no-autohide` bring its window to the front
without changing modes. Run `honeyamp quit` before switching modes.

With `--null-audio`, honeyamp still saves your queue, volume and
[listening history](playback.md#play-counts). If you share your history, silent plays sync too.
This option does not silence [devices you control through a plugin](playback.md#playback-on-another-device),
such as a phone running Spotify.

To preview a [development build](getting-started.md#development-builds), quit honeyamp and run the new
executable with `--demo`. In the folder containing the Linux executable, check `./honeyamp --version`,
then run `./honeyamp --demo`. Demo plays never reach your history or shared folder.
The demo leaves the desktop search shortcut free and cannot change launch at login.
Quit the demo and reopen your old version to keep using it.
[Back up your files](getting-started.md#where-honeyamp-keeps-its-files) before running the new version without
`--demo`. Even `--null-audio` upgrades your database. Version 0.4.0 cannot read it afterward.
[Restore your backup](configuration.md#upgrading-honeyamp) to go back.

`--background` is how honeyamp starts at login once `:launch-at-login on` is set (see [macOS](macos.md#launch-at-login),
[Linux](linux.md#launch-at-login) and [Windows](windows.md#launch-at-login)).

`toggle-search-popup` and `toggle-popup` still work as aliases for `search-popup`.

## Tab completion

With `honeyamp` on your `PATH`, add the line for your shell to its startup file.

| Shell | File | Line to add |
|---|---|---|
| Bash | `~/.bashrc` | `eval "$(honeyamp completions bash)"` |
| Zsh | `~/.zshrc`, after `compinit` | `source <(honeyamp completions zsh)` |
| Fish | `~/.config/fish/config.fish` | `honeyamp completions fish \| source` |

If Zsh completion is off, add `autoload -Uz compinit && compinit` before the line above.
Open a new terminal or run the line in your current shell. Type `honeyamp cmd -w goto-p` and press Tab
to complete `goto-playing`. The shell also completes top-level commands and options. You can try it
with the player closed.

### Lig

For a popup with command descriptions in [Lig](https://github.com/KevenGoncalves/lig), generate a JSON file in Fig format.
Only Lig and honeyamp are needed. On macOS and Linux, run these commands after installation and each honeyamp upgrade.
They replace `honeyamp.json`. If `lig specs path` shows a different user specs folder, use it in both paths below.

```sh
mkdir -p ~/.config/lig/specs
honeyamp completions fig > ~/.config/lig/specs/honeyamp.json
lig complete "honeyamp cmd -w goto-p"
```

Look for `goto-playing` and its description. In a terminal with Lig enabled, type `honeyamp cmd shuffle` and a space
to see the available modes.

## Running commands

Run `honeyamp show` and type `:source` in the main window to see the current source highlighted.
Press Esc to keep it or select another source and press Enter. You can't switch sources with `honeyamp cmd`.

Where `honeyamp cmd search QUERY` sends your query depends on what you're browsing.

- In **Local library**, it opens the search popup and searches your files. The main window can stay closed.
- In a music service, it opens the main window and submits the query to that service as soon as the catalog
  is ready. Press Esc in the main window to return to the service tab. If the service doesn't support catalog search,
  the player tells you and sends no query.

`popup shown` confirms that the player accepted the command. It doesn't tell you whether the service
received the query. Pressing Esc or switching sources cancels a query still waiting to go out. The new source never receives it.

Omit `QUERY` to open the field without submitting anything. In a script, pass the query directly.
On Wayland, `popup shown` doesn't guarantee that the window has keyboard focus.

A script can't lock `cmd search` to the local library. To search only local files, even with a service
selected, run `honeyamp api library.tracks '{"query":"slowdive"}'`. This returns
[matching tracks](api.md#playback-and-library) as JSON without opening a window or sending the query to a service.

`cmd` joins its arguments with spaces. In a shell, preserve the quotes in a local search with
`honeyamp cmd search 'artist:"sigur ros"'`.

```sh
honeyamp cmd seek +30
honeyamp cmd view Recently added
honeyamp cmd shuffle albums
honeyamp cmd help seek
```

`honeyamp cmd view 2` selects the second tab. You can also use the original tab name in the local library
or the displayed title in a service. See [Panels and views](commands.md#panels-and-views).

Use `honeyamp cmd filter slowdive` to [filter the current tab](browsing.md#the-live-filter) just as you would with `/`.
Run `honeyamp cmd filter-clear` to clear the filter. In a service list, `cmd filter` switches back to the list
even if you selected **Entire catalog**. On the service's Home page, it fills the catalog search field.
Press Enter to send the query or Esc to clear it.

While a dialog or [plugin panel](plugins.md#interactive-panels) is open in the main window,
`honeyamp cmd` exits with code 1 if you try to change tabs, move keyboard focus, filter a list or
search a service. Finish the dialog or close the panel before trying again. Esc cancels a dialog
or stops the plugin task. With `-w`, honeyamp asks the desktop to bring the window to the front
before it checks the command.

Playback, volume and the separate search popup still work. In **Local library**, `cmd search` opens that popup.

If you're browsing a [local playlist](browsing.md#playlists) with no dialog open, `honeyamp cmd view 2`
switches tabs. The player saves moves and removals automatically.

`honeyamp search-popup` opens or closes the [search popup](search.md#the-popup). In a service with catalog
search, a pause in typing sends the text so far to the service. Without catalog search, the popup shows
**Not available here**. It sends no query and doesn't switch to your local files.

`honeyamp cmd` checks for typos even when the player is closed. Every command is listed
in [Commands](commands.md). Commands that act on the window (moving the cursor, switching views, opening panels, the
filter) need an open window. So do queue commands that act on a selection, such as `queue-add` and `queue-remove`.
To pick a search result or open its album, use a [shortcut in the results list](keyboard.md#the-search-popup).
`cmd` has no access to the selected result.

Playback and volume controls work with the window closed. Add `--show-window` (`-w`)
before the command to bring the window to the front first, opening it if it is closed, as `honeyamp show` does.

```sh
honeyamp cmd -w goto-playing
honeyamp cmd --show-window view Artists
```

Select **Local library** to estimate cache disk space, start a cache build or merge a database.
Cache commands work with the window closed. Leave honeyamp running. `honeyamp cmd build-caches`
prints an estimate or the progress of a running build. The estimate can cache a sample waveform and cover.
`build-caches start` prepares waveforms and cover images and runs any online lookups you've enabled.
`build-caches pictures` and `build-caches lyrics` fill just those caches.
You can check progress or run `honeyamp cmd build-caches stop` even after switching to a music service.
See [Building the caches](commands.md#building-the-caches).

```sh
honeyamp cmd build-caches
honeyamp cmd build-caches start
```

If honeyamp isn't running, `honeyamp quit` still succeeds. `default-config` and `commands` print without opening
the player. Commands that need a running player exit with 1 and explain why they could not run.
Invalid arguments exit with 2.

## Binding keys in the desktop

Start honeyamp first. Use `honeyamp --background` to start it without opening a window.

Press Option+Space on macOS or Ctrl+Alt+Space on Windows and Linux to toggle the search popup.
Change the shortcut in [`[hotkeys]`](configuration.md#hotkeys). On Wayland you may need to
[bind the shortcut yourself](linux.md#global-hotkeys). Use `honeyamp search-popup` as the command.
If the popup doesn't take keyboard focus, switch to honeyamp with your usual window switcher
and press comma then `f`. If you closed the main window, reopen it with `honeyamp show` first.

You can also bind `honeyamp play-pause`, `honeyamp next`, `honeyamp previous`,
`honeyamp volume-up`, `honeyamp volume-down` or any `honeyamp cmd …` in your desktop settings.
