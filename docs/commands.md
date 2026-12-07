# Commands

Everything honeyamp does is a command. Type `:` in the main window to open the command line, type a command and
press Enter. The same commands are what [key bindings](configuration.md#keymap) and [hotkeys](configuration.md#hotkeys)
run, and what `honeyamp cmd` sends from a terminal ([Command line](cli.md)).

While you type, the command line suggests commands that match the name, its initials (`tp` for `toggle-panel`) or
the words of its description, with the keys bound to each; after the name and a space, it suggests the values the
argument takes (`left`, `right`, the names of the views). Tab and Shift+Tab (or Down and Up) move through the
suggestions, Enter runs the line, Esc or Control+C closes it.

In a usage, `<…>` is a required argument and `[…]` an optional one; `a|b` means one of them. Names are lower case.
Aliases are shorter names for the same command. `:help` shows the keys; `:help seek` shows the usage of one command;
`honeyamp commands` prints this list in a terminal.

## Playback

| Command | Aliases | What it does |
|---|---|---|
| `play-pause` | `toggle` | Pause when playing, play otherwise |
| `play` | | Start or resume playback |
| `pause` | | Pause playback |
| `stop` | | Stop playback |
| `next` | | Go to the next track |
| `previous` | `prev` | Restart the track, or go to the previous one in its first seconds |
| `next-album` | | Go to the first track of the next album in the queue |
| `previous-album` | `prev-album` | Restart the album, or go to the previous album in the queue near its start |
| `seek <+SECS\|-SECS\|[H:]M:SS>` | | Jump within the track: `seek +10` ahead, `seek -10` back, `seek 1:30` or `seek 90` to a position |
| `volume <0-100\|+N\|-N>` | `vol` | Set the volume in percent, or change it by +N or -N |
| `mute` | | Mute or unmute |
| `shuffle [off\|tracks\|albums]` | | Set the shuffle mode; without an argument, go to the next one (off, tracks, albums) |

## Queue

| Command | Aliases | What it does |
|---|---|---|
| `play-album` | | Play the selected album now, replacing the queue; on a group tile, all of its albums |
| `play-next` | | Play the selected album or track after the current track |
| `queue-add` | `add` | Add the selected album or track to the end of the queue |
| `play-from-line` | | Play the track of the selected lyric line from that line |
| `queue-random-album` | `random` | Add a random album to the end of the queue |
| `queue-remove` | | Remove the selected entry from the queue |
| `queue-clear` | | Empty the queue |

## Navigation

| Command | Aliases | What it does |
|---|---|---|
| `move <left\|down\|up\|right>` | | Move the selection one step |
| `top` | | Select the first item |
| `bottom` | | Select the last item |
| `page <up\|down>` | | Move the selection by a page |
| `half-page <up\|down>` | | Move the selection by half a page |
| `open` | | Open the selected album |
| `close` | | Close what is on top, one step at a time: the full-screen lyrics, a panel in the grid's place, the view a link led to, an open album, the filter; from the queue or the lyrics, go back to the grid; also the popup or the command line |
| `activate` | | Play or open the selection: what Enter does |
| `search-next` | | Select the next match of the filter |
| `search-previous` | `search-prev` | Select the previous match of the filter |
| `focus <grid\|queue\|lyrics\|left\|right>` | | Move the keyboard focus to an area or a side panel |
| `reveal-cursor` | | Scroll the view back to the keyboard cursor |
| `goto-queue-current` | | Go to the queue, at the playing track |
| `goto-lyrics-current` | | Go to the lyrics, at the line sung now |
| `back` | | Go back one step after following a link |
| `focus-next` | | Move the keyboard focus to the next area |
| `focus-previous` | `focus-prev` | Move the keyboard focus to the previous area |
| `goto-playing [artist\|year\|genre\|album]` | | Select the playing album in the view, or go to its artist, year, genre or album |

## Panels and views

| Command | Aliases | What it does |
|---|---|---|
| `tag-notes` | | Show or hide the [tag warnings](library.md#tag-warnings) of the selected album |
| `toggle-panel <left\|right>` | `panel` | Show or hide a side panel |
| `toggle-format-info` | | Show or hide the format of the playing track in the player bar |
| `toggle-lyrics-fullscreen` | | Show the lyrics over the whole window, or go back |
| `lyrics-visual [next\|off\|glow]` | | Switch the glow behind the full-screen lyrics off or on; without an argument or with `next`, go to the next one |
| `toggle-waveform` | `waveform` | Show or hide the waveform in the seek bar |
| `toggle-spectrum` | `spectrum` | Show or hide the spectrum visualiser |
| `zoom <in\|out\|reset>` | | Make the interface larger or smaller by 10 %, or reset it to 100 % (50 % to 200 %) |
| `view <NAME\|N>` | | Switch to the browse view with this name (any letter case) or number, from 1: `view Recently added`, `view 2` |
| `next-view` | | Switch to the next browse view |
| `previous-view` | `prev-view` | Switch to the previous browse view |

## Search and lyrics

| Command | Aliases | What it does |
|---|---|---|
| `search [QUERY]` | | In the main window, filter the view (as `filter`); from anywhere else, open the search popup, optionally with a query |
| `toggle-search-popup` | | Open the search popup, or close it when it is open |
| `filter [TEXT]` | | Filter the view as you type, optionally starting with a text |
| `filter-clear` | | Remove the filter of the view |
| `filter-order [relevance\|view]` | | Order what the filter keeps by relevance or as the view; without an argument, switch between them |
| `lyrics-offset <+SECS\|-SECS\|SECS>` | | Shift the lyrics of the current track: `+0.5` later, `-0.5` earlier, `0` to reset |

## App

| Command | Aliases | What it does |
|---|---|---|
| `command-line` | | Open the command line |
| `help [COMMAND]` | | Show the keys (in the window) or the commands (from a terminal), or the usage of one command |
| `show-window` | | Bring the main window to the front |
| `show-in-window [artist\|year\|genre\|album]` | | Close the search popup and show the selected result, or its artist, year, genre or album, in the main window |
| `pick-result <ROW> [queue]` | | Choose the search result in this row of the popup, counted from 1 across the sections, or add it to the queue |
| `close-window` | | Close the main window; the music goes on |
| `minimize` | | Minimize the main window |
| `hide` | | Hide the application (macOS) |
| `toggle-fullscreen` | `fullscreen` | Switch the main window to full screen and back |
| `open-config` | `config` | Open the config file in the system's editor, writing the default file first when there is none |
| `reload-config` | `reload` | Read the config file again |
| `rescan` | | Scan the library folders again for changes |
| `library-add <PATH>` | | Add a folder to the library in the config file and scan it |
| `library-remove <PATH>` | | Remove a folder from the library in the config file and rescan |
| `quit` | `q` | Quit the player |

## Counts

A count typed before a key repeats commands that move or change something by a step: `5j` moves five down, `3]`
skips three tracks. It applies to `move`, `page`, `half-page`, `next`, `previous`, `zoom in` and `zoom out`, and to
`seek`, `volume` and `lyrics-offset` with `+` or `-`. Other commands run once.
