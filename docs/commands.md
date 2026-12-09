# Commands

Everything honeyamp does is a command. Type `:` in the main window to open the command palette, type a command and
press Enter. The same commands are what [key bindings](configuration.md#keymap) and [hotkeys](configuration.md#hotkeys)
run, and what `honeyamp cmd` sends from a terminal ([Command line](cli.md)). In the
[search popup](search.md#commands-in-the-popup), a `:` typed first turns the popup into the same palette.

The palette opens in the upper part of the window, over everything, the full-screen lyrics included. While you type,
it suggests commands that match the name, its initials (`tp` for `toggle-panel`) or the words of its description.
Each suggestion shows what it does, the keys bound to it and, for a command that changes a setting, its current value:
`45%` beside `volume`, `on` beside `toggle-waveform`, the offset of the playing track beside `lyrics-offset`. After the
name and a space, the palette suggests the values the argument takes (`left`, `right`, the names of the views) and
marks the one in use as `current`.

Suggestions that match alike are ordered by how often and how lately you ran them from the palette, so the commands
you use come up first; with nothing typed, the commands you run most (with the arguments you gave them) come first,
then the rest. A command you stop using sinks over a few weeks. What you typed exactly always comes first.

Unless what you typed is already a whole command, the best suggestion is selected as you type, and Enter runs it:
`pp` runs `play-pause`. Arguments typed after a name go to that command: `vol 30` runs `volume 30`. Tab and
Shift+Tab (or Down and Up, Control+J and Control+K) choose another suggestion; typing again selects the best one
again. When the chosen command still needs an argument, Enter puts it in the field instead. Shift+Enter runs it and
keeps the palette open for another command. Esc, Control+C or a click outside closes the palette. A command that
cannot run says why under the field.

In a usage, `<…>` is a required argument and `[…]` an optional one; `a|b` means one of them. Names are lower case.
Aliases are shorter names for the same command. `?` (or `:help`) turns the palette to its keys mode, which lists the
commands with their keys and finds them by what they do or by a key you press ([Keyboard](keyboard.md)); `:help seek`
shows the usage of one command; `honeyamp commands` prints this list in a terminal.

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
| `seek-line <next\|previous>` | | Jump to the next line of the synced lyrics; `previous` goes back to the start of the line sung now, or to the line before in its first second and a half. An instrumental gap counts as a line, and so does the start of the track before the first line; at either end nothing moves |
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
| `close` | | Close what is on top, one step at a time: the full-screen lyrics, a panel in the grid's place, the view a link led to, an open album, the filter; from the queue or the lyrics, go back to the grid; also the popup, the command palette or the About card |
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
| `lyrics-visual [next\|off\|glow\|aurora\|halo\|drift]` | | Choose the [visual behind the full-screen lyrics](playback.md#lyrics), or switch it off; without an argument or with `next`, go to the next one |
| `toggle-waveform` | `waveform` | Show or hide the waveform in the seek bar |
| `toggle-spectrum` | `spectrum` | Show or hide the spectrum visualiser |
| `power [next\|auto\|full\|saver]` | | How often what moves with the music draws: `auto` follows the power source, `full` always draws at the display's rate, `saver` keeps what would move with the music still and hides the spectrum (see [Frame rates and battery](playback.md#frame-rates-and-battery)); without an argument or with `next`, go to the next one |
| `fps [ANIMATION default\|vsync\|1-240]` | | How many frames a second an animation draws: `spectrum`, `visual`, `marquee`, `markers` or `gap` (see [Frame rates and battery](playback.md#frame-rates-and-battery)). `default` is honeyamp's own rate, `vsync` every refresh of the display. Without arguments, show the rates of all. The choice is kept |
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
| `output-delay <+MS\|-MS\|MS\|reset>` | | Correct the [output delay](playback.md#output-delay) of the output device in use, in milliseconds: `+20` shows lyrics and the spectrum later, `-20` earlier, `reset` back to what the system reports. Kept per device |
| `lyrics-fetch [album]` | | Ask [LRCLIB](playback.md#lyrics-from-lrclib) again for the lyrics of the playing track, even if it found none before; with `album`, for every track of the selected album that has no `.lrc` file. Needs the network on |

## App

| Command | Aliases | What it does |
|---|---|---|
| `command-line` | | Open the command palette |
| `about` | | Show the version of honeyamp, its links and its thanks |
| `launch-at-login [on\|off\|toggle]` | | Start honeyamp at login, in the menu bar or tray without its window, or stop doing so; without an argument, switch. See [macOS](macos.md#launch-at-login), [Linux](linux.md#launch-at-login) and [Windows](windows.md#launch-at-login) |
| `network [on\|off\|toggle]` | | Let honeyamp use the network ([lyrics from LRCLIB](playback.md#lyrics-from-lrclib), [artist pictures](browsing.md#artist-pictures)), or keep it entirely offline; without an argument, switch. The choice is kept and wins over `network.enabled` in the config. See [The network](configuration.md#network) |
| `musicbrainz-warnings [on\|off\|toggle]` | | Show or hide the [tag notes](library.md#tag-warnings) about missing MusicBrainz IDs, for a library that was never tagged with them; the other notes stay. Without an argument, switch. The choice is kept and wins over `library.musicbrainz_warnings` in the config |
| `artist-pictures [on\|off\|toggle]` | | Show [artist pictures](browsing.md#artist-pictures) on the artists' tiles and in the search popup, or covers instead; off, honeyamp looks up no pictures. Without an argument, switch. The choice is kept and wins over `appearance.artist_pictures` in the config |
| `help [COMMAND]` | | Show the keys (the palette's keys mode, in the window) or the commands (from a terminal), or the usage of one command |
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
| `cache-build [start\|pictures\|lyrics\|stop]` | | Build library caches in the background. `start` starts without asking, `pictures` and `lyrics` fetch only that kind, and `stop` stops the build. See [Building the caches](#building-the-caches) |
| `library-add <PATH>` | | Add a folder to the library in the config file and scan it |
| `library-remove <PATH>` | | Remove a folder from the library in the config file and rescan |
| `merge-data <PATH>` | | Merge plays, lyric offsets and display settings from another computer's copy of your data. See [Where honeyamp keeps its files](getting-started.md#where-honeyamp-keeps-its-files) |
| `debug [on\|off\|toggle\|trace] [1-120]` | | Show or hide the [debug overlay](#the-debug-overlay); `debug trace 10` records a trace for 10 seconds (5 without a number) |
| `quit` | `q` | Quit the player |

## Building the caches

honeyamp makes the waveform of a track when the track first plays, and the thumbnails and colours of a cover when the
cover first shows (see [The cache](library.md#the-cache)). `:cache-build` makes all of them ahead of time, for the
whole library, so that every seek bar shows its waveform at once and every album plays at its exact
[loudness](playback.md#loudness) from the first time.

With the [network](configuration.md#network) on, the same build also looks up the missing
[artist pictures](browsing.md#artist-pictures) and [synced lyrics from LRCLIB](playback.md#lyrics-from-lrclib)
while the waveforms and covers are being made. Both go into the cache, never into your music folders. It skips
artists that have a picture or were looked up lately without one, and tracks that have an `.lrc` file or an answer
from LRCLIB already. To go easy on LRCLIB, the build sends it at most one request every two seconds, so lyrics for a
large library take hours. With [`artist-pictures off`](browsing.md#artist-pictures) the build leaves the pictures
out, and its estimate does not count them.

First a card above the player bar says what is missing, about how much room it takes, where it goes and about how
long it takes, for example "Missing: waveforms of 9,120 tracks and 40 covers. About 120 MB in
~/Library/Caches/honeyamp. About 25 min in the background." The time is measured: honeyamp makes the first missing
waveform and cover while it works out the estimate. Enter (or Start) starts the build, Esc (or Cancel) leaves
it. The card gives a separate estimate for the online part, with the number of artists and tracks to look up.
When nothing is missing, a message says so instead.

The build runs in the background below the window, so the music, the window and the covers on screen always come
first. On mains power it uses half of the processor's cores (two to six) at a priority just below the window's; on
battery, in Low Power Mode and with `power = "saver"` it slows down to one or two threads at the lowest priority (on
a Mac, the efficiency cores), and it follows a change of the power source while it runs. It takes the
copies of the albums that play now (see
[the same album in two folders](library.md#the-same-album-in-two-library-folders)). While it runs, a chip in the
player bar says how far it is and about how long it still takes; the menu bar (or tray) panel says the same beside
"Up next", and the palette shows it beside `cache-build`. A click on the chip or `:cache-build stop` stops it.
The chip and palette show online progress separately. Turning the network off stops the online lookups for that
build while the waveforms and covers continue. The next build skips work already cached. A message says when
the build is done.

`:cache-build pictures` and `:cache-build lyrics` fetch only the missing pictures or only the lyrics, without the
waveforms and covers. Both start without asking and need the network on; `pictures` also needs artist pictures on,
and says so when they are off. From a terminal, `honeyamp cmd cache-build` prints the estimate.
`honeyamp cmd cache-build start`, `honeyamp cmd cache-build pictures`, `honeyamp cmd cache-build lyrics` and
`honeyamp cmd cache-build stop` work as they do in the palette ([Command line](cli.md)).

## Work in the background

The chip in the player bar (left of the volume) shows any long-running work: a rescan of the library that takes more
than a moment, and the cache build. It opens its room and fades in when the work starts, and fades out when it ends;
the line along its bottom fills as the work goes on, and hovering it tells the whole story. The window must be wide
enough to show the volume for the chip to show.

## The debug overlay

`:debug` (or `,D` in the main window) shows a small panel in the top right corner of the main window, for when
something feels slow or the fans spin up. It is updated four times a second and shows:

- the version, as `honeyamp --version` prints it;
- for each window (`main`, `popup`, `panel`): the frames drawn in the last second, their mean and worst interval,
  how many took longer than 20 ms, and, for the main window, how long a frame took to lay out and paint, with a graph
  of the latest frame intervals (the line marks 60 frames a second);
- what the frames of the last second were drawn for: the animation that asked for each (`grid`, `toast`, `panels`,
  `marquee`, `spectrum`, `playing marker`, `lyrics line`…), `playback feed` for the position while music plays,
  `other` for a view that changed for another reason;
- the CPU used by honeyamp, as a share of one core, and by each kind of thread (UI, audio engine and decoding, audio
  output, waveform, covers, search, library scan, cache build…), the memory it holds (RSS) and the images of the
  views;
- the audio engine: how much audio is decoded ahead of the device, underruns, and the output's latency and delay;
- how long the last search, filter and library scan took.

What to look for: with nothing moving on screen and the music paused, the main window should draw almost no frames
and the CPU should be near zero; an animation name that keeps drawing then, or a thread that keeps working, is the
culprit worth reporting. While music plays, `playback feed` frames are expected.

`:debug trace 10` records the same for 10 seconds (up to 120), with every frame, how long each step of drawing it
took and what asked for it: start it, then do what stutters. It saves a trace file in the `traces` folder of
honeyamp's cache (see [Getting started](getting-started.md) for where that is); a message shows the full path. Open
it in [Perfetto](https://ui.perfetto.dev) or `chrome://tracing`.

In Perfetto each window has a row of its frames, and the `UI thread work` row shows what else the app did between
frames: key presses, clicks, timers, animation wake-ups. The end of the file, readable in any text editor, has two
summaries:

- `frame_intervals`: every late frame, with the work that ran just before it, and a total per kind of work. When the
  picture stutters, this shows what held it up. A frame is late when it comes more than one and a half times later
  than expected: on a 60 Hz screen, after 25 ms. Some animations, such as the spectrum, draw only 60 frames a second
  on purpose, even on a faster screen; their frames are expected at that rate, so they do not count as late. Each
  entry's `expected_us` is the interval it was expected in, in microseconds.
- `energy`: average power over the trace, in milliwatts. On macOS it is honeyamp's own CPU power, with the share
  spent on the fast (performance) cores. On Linux it is the power of the whole CPU, all programs together, and only
  where the system lets programs read it. Elsewhere it says `unavailable`.

A trace holds timings and the names of the app's own parts, not what you typed or which music played. To report a
stutter, attach it to an [issue](https://github.com/archhaze24/honeyamp/issues).

## Counts

A count typed before a key repeats commands that move or change something by a step: `5j` moves five down, `3]`
skips three tracks, `3)` three lyric lines. It applies to `move`, `page`, `half-page`, `next`, `previous`,
`seek-line`, `zoom in` and `zoom out`, and to `seek`, `volume`, `lyrics-offset` and `output-delay` with `+` or `-`.
Other commands run once.
