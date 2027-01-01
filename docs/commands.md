# Commands

Press `:` in the main window to open the command palette. Type a command and press Enter to run it. You can also
run commands with [key bindings](configuration.md#keymap), [hotkeys](configuration.md#hotkeys) or `honeyamp cmd`
in a terminal. In the search popup, type `:` into the empty field to switch to the palette.
[Command line](cli.md) · [Local JSON API](api.md) · [Commands in the search popup](search.md#commands-in-the-popup)

The palette opens in the upper part of the window, over everything, the full-screen lyrics included. While you type,
it suggests commands that match the name, its initials (`tp` for `toggle-panel`) or the words of its description.
Each suggestion shows what it does, the keys bound to it and, for a command that changes a setting, its current value:
`45%` beside `volume`, `on` beside `toggle-waveform`, the offset of the playing track beside `lyrics-offset`. After the
name and a space, the palette suggests the values the argument takes (`left`, `right`, the names of the views) and
marks the one in use with a check mark. When you control [another device](playback.md#playback-on-another-device),
the palette lists the available shuffle and repeat modes.

In the palette, type `source` to list your local library and enabled music sources. Select one and press Enter.
Browsing another source leaves the current track playing. To use `resume-library`, disconnect any
[other device](playback.md#playback-on-another-device) first. **Resuming a saved local queue can drop missing tracks.**
[Reconnect your drives and rescan first](browsing.md#playlists).
Use `sync` to refresh the selected service's collection after you change it on another device.
Use `data-saver on` to skip preloading upcoming tracks and reduce searches as you type.
The current track can still download in full for its waveform. The [audio cache](configuration.md#network)
can evict tracks to make room, so it cannot guarantee offline playback. Use `data-saver off` to resume preloading.

An exact match comes first. For similar matches, the palette favors commands you use often or ran recently.
With the field empty, it shows your frequent commands with their arguments first.

Enter runs the highlighted suggestion. For example, `pp` runs `play-pause` and `vol 30` runs `volume 30`.
If you finish typing the suggested command, it stays highlighted. A complete command with no highlighted match runs as typed.
When the footer says **Complete**, Enter puts the suggestion in the field so you can finish typing.

Move through suggestions with Tab and Shift+Tab, Down and Up, or Control+J and Control+K.
Typing again selects the best match. Shift+Enter keeps the palette open for playback commands such as `volume 30` or `shuffle`.
Navigation, actions on selected items and confirmation dialogs close the palette.
Press Esc or click outside to close it yourself. Errors appear under the field.

If you scroll the selected suggestion out of sight, Enter or Shift+Enter brings it back first.
Press the shortcut again to use it.

In the tables, `<…>` marks a required argument and `[…]` marks an optional one. `a|b` means either value.
Command names and their alternate spellings (aliases) are lower case. `?` or `:help` opens keyboard help, where you
can find commands by typing what they do or by pressing a key. `:help seek` shows how to use `seek`.
`honeyamp commands` prints the command list in a terminal. [Keyboard shortcuts](keyboard.md)

## Find an album with :dig

If you're browsing a service, type `:source`, choose **Local library** and press Enter.
Type `:dig` in the main window or an empty search popup. You'll see up to three suggestions,
excluding the album already playing. Use Up or Down to choose one.
Press Enter to play it or Esc to cancel. After starting an album, press `u` in the main window to restore
the previous queue and playback position.

Already heard an album? Choose **Hide for 30 days** on its row or press Command+S on macOS
or Ctrl+S on Windows and Linux. It stays out of all `:dig` results, even after a restart.
Choose **Undo** or add Shift to the same shortcut to bring it back. Repeat to undo earlier
hides. Closing `:dig` clears the undo list. Hiding an album leaves your library, play history,
play counts and queue unchanged. It sends nothing to Last.fm.

| Type | Find |
|---|---|
| `:dig` | Albums of any length |
| `:dig 70` | Albums up to 70 minutes long |
| `:dig post-rock` | Matches for post-rock in artist, album and track names or genres |
| `:dig emo post-hardcore` | Matches for both terms |
| `:dig 1997` | Albums released in 1997 |
| `:dig 90s` or `:dig 1990s` | Albums released from 1990 through 1999 |
| `:dig 40 90s post-rock` | Matches for post-rock from the 1990s, up to 40 minutes long |

You can put the time limit, date and search terms in any order. For example, `:dig 90s post-rock 40`
gives the same results as `:dig 40 90s post-rock`. Use one positive whole number for minutes.
Four digits always mean a release year. To search an album title for a number, use `album:70` or `album:1997`.
Short decades run from `30s` for the 1930s through `20s` for the 2020s. Use all four digits for other
decades, such as `1920s`. You can also use [field filters](search.md#field-filters) like `genre:post-rock` to search by genre alone.

Exact matches rank above partial ones. Among equal matches, honeyamp suggests unplayed albums first,
then those you heard longest ago. A play of any track counts for its album.
With a time limit, the longest album that fits breaks a tie. Without one, honeyamp shuffles
tied albums once a day at midnight UTC.

## Playback

| Command | Aliases | What it does |
|---|---|---|
| `play-pause` | `toggle` | Pause or resume playback |
| `play` | | Start or resume playback |
| `resume-library` | | Resume the selected library's saved queue. [Disconnect other players and check for missing files first](browsing.md#playlists) |
| `like` | | Like or unlike the selected track, album, artist or playlist when supported. In lyrics this affects the playing track. |
| `like-playing` | | Like or unlike the playing track, regardless of the selection. |
| `track-wave` | | [Start track radio](browsing.md#track-radio) for the selected service track. In lyrics, use the playing track. |
| `pause` | | Pause playback |
| `stop` | | Stop playback or disconnect the device you control |
| `next` | | Go to the next track |
| `previous` | `prev` | Restart the track, or skip to the previous track if near the start |
| `next-album` | | Go to the first track of the next album in the queue |
| `previous-album` | `prev-album` | Restart the album, or skip to the previous album in the queue if near the start |
| `seek <SECS\|+SECS\|-SECS\|[H:]M:SS>` | | `seek +10` jumps 10 seconds ahead and `seek -10` jumps 10 seconds back. `seek 1:30` and `seek 90` both jump to 1:30 |
| `seek-line <next\|previous>` | | Jump to the next line of synced lyrics. `previous` jumps to the start of the current line, or to the previous line within its first 1.5 seconds. Instrumental gaps and the start of the track also count as lines. In full-screen lyrics without timestamps, scroll down or up instead |
| `volume <0-100\|+N\|-N>` | `vol` | Set the volume in percent, or change it by +N or -N |
| `mute` | | Mute or unmute |
| `shuffle [off\|tracks\|albums]` | | Choose track shuffle, album shuffle or no shuffle. Without an argument, cycle through the modes |
| `repeat [off\|all\|block\|one]` | | Turn repeat off, loop the queue, loop the queued part of the current album or playlist, or repeat one track. Without an argument, cycle through these modes |

## Sound

In the main window, type `:eq` and press Enter to open [Sound](playback.md#sound).
To change a setting without opening the window, type a space after `:eq` and choose an action.
For example, type `:eq band 2`, press Shift+Enter to keep the palette open, then type `eq gain -2.5` and press Enter.
This sets the second band's gain to −2.5 dB. Decimal commas work too.
Your adjustments leave saved presets unchanged. Use `eq save My EQ` to keep a copy before switching presets.
To try several presets, select a name after `eq preset` and press Shift+Enter.
The palette clears the field. Type `eq preset` and a space again for the next one.
On the **Equalizer** tab in Sound, press `p`, type part of a name and use `Ctrl+j` or `Ctrl+k` to select a preset.
Press Enter to apply it or Esc to close the list. `Ctrl+d` asks you to confirm deletion of a saved preset and keeps your search open.

Type `:help eq`, `:help dsp`, `:help compressor` or `:help speed` to browse actions in the palette.
In a terminal, `honeyamp cmd help eq` lists each action and its arguments.
You can [bind a command to a key](configuration.md#keymap) or use the [shortcuts in Sound](playback.md#sound-shortcuts).

| Command | What it does |
|---|---|
| `eq`, `dsp`, `dsp equalizer` | Open Sound at the equalizer |
| `dsp dynamics`, `dsp speed` | Open Dynamics or Speed & pitch |
| `eq on`, `eq off` | Enable or bypass the current EQ |
| `eq reset` | Restore the five original filters in Parametric or zero the existing sliders in Graphic. Both turn off automatic preamp adjustment and set the preamp to 0 dB |
| `eq graphic`, `eq graphic 15`, `eq parametric` | Use the current set of sliders, choose a count from 3 to 32 or switch to individual filters |
| `eq band 2`, `eq band off`, `eq band on` | Select a band by number, disable it or enable it. In Parametric, find its number below the graph |
| `eq gain -2.5`, `eq freq 1200`, `eq q 1.4` | Set gain in dB, frequency in Hz or filter width. Higher Q narrows the range. Frequency and Q need Parametric |
| `eq add`, `eq add 300`, `eq remove` | Add a filter in the widest gap or at 300 Hz, or remove the selected filter. Keep at least one filter |
| `eq filter bell` | Adjust gain around the chosen frequency with `bell`, below it with `low shelf` or above it with `high shelf`. The [filters](playback.md#equalizer) `low cut`, `high cut` and `notch` have no gain control. `peak` also selects Bell |
| `eq preamp -4`, `eq preamp auto` | Set the preamp in dB or leave room for boosts automatically |
| `eq undo`, `eq redo` | Undo or redo a sound edit |
| `eq autoeq` | Preview a matching headphone profile or search the AutoEq list |
| `eq preset`, `eq preset Warm bass` | Open the [preset browser](playback.md#presets-and-headphones) or apply a preset by name. Type a space after `preset` to see names in the palette |
| `eq save My EQ`, `dsp save Night ride` | Save the equalizer or all effects. Omit the name to enter it in Sound. If the name is taken, check the message for the new name |
| `eq import`, `eq export`, `dsp export` | Import a preset, export the EQ or export all effects |
| `eq assign on`, `eq assign off` | Remember this output's EQ. Turning the assignment off discards its edits and restores the shared EQ |
| `compressor`, `compressor on`, `compressor off` | Open Dynamics, enable compression or bypass it |
| `compressor threshold -18`, `compressor ratio 3` | Set the starting level and ratio. Here, every 3 dB above −18 dB becomes 1 dB |
| `compressor attack 10`, `compressor release 100`, `compressor makeup 2` | Set [compression](playback.md#dynamics) timing in milliseconds or gain after compression in dB |
| `mono`, `mono toggle` | Switch between mono and stereo |
| `mono on`, `mono off` | Mix both channels into each ear or restore stereo. `dsp mono on` and `dsp mono off` also work |
| `speed nightcore`, `speed daycore` | Toggle 1.25× or 0.8× speed with matching pitch. Repeat to restore the previous settings |
| `speed`, `speed reset` | Open Speed & pitch or restore normal speed and pitch |
| `rate 1.25` | Change speed and pitch together. Use a multiplier between 0.5 and 2 |
| `tempo 1.2`, `pitch +3` | Change only speed or only pitch. Pitch ranges from −12 to +12 semitones |
| `speed link on`, `speed link off` | Match pitch to the speed multiplier or adjust them separately |
| `speed remember on`, `speed remember off` | Keep speed and pitch after quitting or reset them on the next launch |
| `dsp info` | Show the signal path and output delay |

## Queue

With items marked in the library, `play-album` and `play-selection` replace the queue and play them in the order shown by `selection-order`, including any changes you made.
`play-next` and `queue-add` queue all marked items. In the [queue](browsing.md#the-queue), `activate` plays from the topmost marked track.

| Command | Aliases | What it does |
|---|---|---|
| `visual` | | [Mark or unmark](browsing.md#selecting-several-albums-or-tracks) an album, a track or a whole library group |
| `visual-range` | | Start or finish adding a range to the selection |
| `add-to-playlist` | | Add the selected albums or tracks to a [playlist](browsing.md#playlists) |
| `new-playlist` | | Create an empty playlist |
| `selection-order` | | Show or hide the [play order of marked albums and tracks](browsing.md#selecting-several-albums-or-tracks) |
| `play-album` | | Replace the queue and play the selected album from the start |
| `play-selection` | | Replace the queue and play the selected album or all the albums in the selected group |
| `play-next` | | Queue the selected album or track to play next |
| `queue-add` | `add` | Add the selected album or track to the end of the queue |
| `play-from-line` | | Start playback at the selected lyric line |
| `queue-random-album` | `random` | Add a random album to the end of the queue |
| `queue-remove` | | Remove all marked entries, or the entry under the cursor if none are marked |
| `queue-move-up` | | Move the selected track, album or continuous block of tracks up in the queue |
| `queue-move-down` | | Move the selected track, album or continuous block of tracks down in the queue |
| `queue-clear` | | Empty the queue |
| `undo` | | Restore the queue before the last edit or song choice. [What undo restores](browsing.md#the-queue) |

## Navigation

| Command | Aliases | What it does |
|---|---|---|
| `move <left\|down\|up\|right>` | | Move the cursor one step |
| `top` | | Select the first item |
| `bottom` | | Select the last item |
| `page <up\|down>` | | Move the selection by a page |
| `half-page <up\|down>` | | Move the selection by half a page |
| `open` | | Open the selected album or group, keeping your marks |
| `close` | | Dismiss the popup or palette, or step back in the main window. For example, it closes an open album or clears the filter |
| `activate` | | Play or open the selection, as Enter does |
| `filter-next` | `search-next` | Select the next filter match in this view |
| `filter-previous` | `filter-prev`, `search-previous`, `search-prev` | Select the previous filter match in this view |
| `focus <grid\|queue\|lyrics\|left\|right>` | | Move keyboard focus to the grid, queue, lyrics or a side panel |
| `scroll-to-cursor` | `reveal-cursor` | Scroll the keyboard selection into view |
| `goto-queue` | `goto-queue-current` | Focus the queue and select the playing track |
| `goto-lyrics` | `goto-lyrics-current` | Focus the lyrics and select the line being sung |
| `back` | | Go back one step after following a link |
| `focus-next` | | Move the keyboard focus to the next area |
| `focus-previous` | `focus-prev` | Move the keyboard focus to the previous area |
| `goto-playing [artist\|year\|genre\|album]` | | Find the playing playlist or album, open the album, or go to its artist, year or genre |
| `goto-playing-track` | | Select the playing track in its playlist or album |
| `goto-cursor <album\|artist\|year\|genre>` | | Go to the album, artist, year or genre of the keyboard selection in the library or queue. On a track row, `artist` follows the track's artist credit |

## Panels and views

| Command | Aliases | What it does |
|---|---|---|
| `tag-warnings` | `tag-notes` | Show or hide [tag warnings](library.md#tag-warnings) for the selected album |
| `toggle-panel <left\|right>` | `panel` | Show or hide a side panel |
| `toggle-format-info` | | Show or hide the format of the playing track in the player bar |
| `toggle-lyrics-fullscreen` | | Open or close full-screen lyrics |
| `language <CODE>` | | Switch languages without restarting. Try `language ru` or `language system` to follow your device. Type `:language ` to see the choices. |
| `ui-scale <75-150>` | | Set the interface size in percent. Use `ui-scale 100` to reset it. |
| `lyrics-bars [on\|off\|toggle\|12-48]` | | Toggle the spectrum in full-screen lyrics. A number shows that many bars and saves the count. The default is 36. |
| `lyrics-visual [next\|off\|glow\|aurora\|halo\|drift]` | | Choose the full-screen lyrics visual, or switch it off. Without an argument or with `next`, go to the next animation. [Lyrics](playback.md#lyrics) |
| `instrumental [pulse\|strings\|none]` | | Choose bars (`pulse`), strings (default) or just the label (`none`) for [No lyrics and Instrumental](playback.md#lyrics). Omit the argument to switch between animations. Honeyamp remembers your choice |
| `toggle-waveform` | `waveform` | Show or hide the waveform in the seek bar |
| `toggle-spectrum` | `spectrum` | Show or hide the spectrum in the player bar |
| `power-mode [next\|auto\|full\|saver]` | `power` | `auto` follows the power source, `full` uses the chosen animation rates without power-saving limits, and `saver` limits motion and hides the spectrum. Without an argument or with `next`, cycle modes. [Frame rates and battery](playback.md#frame-rates-and-battery) |
| `fps [ANIMATION default\|vsync\|vsync/N\|1-240]` | | Set the frame rate of `spectrum`, `visual`, `marquee`, `markers` or `gap`. `vsync/2` draws every other refresh. Without arguments, show all rates. [Frame rates and battery](playback.md#frame-rates-and-battery) |
| `zoom <in\|out\|reset>` | | Adjust cover size in the library grid from 50% to 200% in steps of 10 percentage points, or reset to 100% |
| `view <NAME\|N>` | | Select a tab by number starting at 1, as in `view 2`. In the library use the original view name, as in `view Recently added`. In a service use the displayed title, as in `view Liked tracks` |
| `tab-list` | | [List every tab](keyboard.md#choosing-a-tab) in the library or service, with the current one highlighted |
| `next-view` | | Switch to the next tab in the library or service |
| `previous-view` | `prev-view` | Switch to the previous tab in the library or service |

## Search and lyrics

| Command | Aliases | What it does |
|---|---|---|
| `search [QUERY]` | | Open local search or the service catalog. In a service, [send `QUERY`](cli.md#running-commands) without waiting for Enter |
| `search-popup` | `toggle-search-popup`, `toggle-popup` | Open or close the search popup for the current music source |
| `filter [QUERY]` | | Filter the current list or local view. On a service's Home page, press Enter to submit the [catalog search](search.md) |
| `filter-clear` | | Clear the filter in the current view |
| `filter-order [relevance\|view]` | | Sort filter matches by relevance or keep the view's order. Without an argument, switch between them |
| `lyrics-offset <+SECS\|-SECS\|SECS>` | | Shift the lyrics of the current track: `+0.5` later, `-0.5` earlier, `0` to reset |
| `output-delay <+MS\|-MS\|MS\|reset>` | | Correct the [output delay](playback.md#output-delay) of the output device in use, in milliseconds: `+20` shows lyrics and the spectrum later, `-20` earlier, `reset` back to what the system reports. Kept per device |
| `force-instrumental` | | Hide [lyrics](playback.md#lyrics) and skip LRCLIB for the playing track. Run again to restore the previous source |
| `lyrics-source <local\|auto>` | | Remember which [lyrics](playback.md#lyrics) to show for this track. Use `local` for the file or its tags and `auto` to allow LRCLIB again |
| `lyrics-sync [words\|lines]` | | Choose [word highlighting or whole lines](playback.md#lyrics) for all tracks. The default is `lines`. Without an argument, switch between the two |
| `lyrics-fetch [album]` | | Ask [LRCLIB](playback.md#lyrics-from-lrclib) again for the lyrics of the playing track in automatic mode, even if it found none before; with `album`, for tracks without synced local lyrics. Both skip tracks you marked instrumental. Requires network access |

## App

Choose **Local library** with `:source` to add or remove folders, rescan, start a cache build,
sync listening history or merge a database.

| Command | Aliases | What it does |
|---|---|---|
| `command-palette` | `command-line` | Open the command palette |
| `sync` | | Refresh the collection in the selected music service |
| `data-saver [on\|off\|toggle]` | | [Reduce streaming and search traffic](configuration.md#reduce-data-use). Omit the argument to toggle. |
| `about` | | Show the app version, project links, update check and credits. Press `h` then Enter to open **Thanks**. Press Esc to return, or press `k` on the first link and Enter on the back arrow. |
| `check-updates` | | Ask GitHub for a [newer stable version](getting-started.md#check-for-updates). Requires network access. |
| `launch-at-login [on\|off\|toggle]` | | Start honeyamp in the background at login. Omit the argument to toggle. In Flatpak, a pending reply means you still need to check **Settings → General** for the result. See [macOS](macos.md#launch-at-login), [Linux](linux.md#launch-at-login) and [Windows](windows.md#launch-at-login) |
| `network [on\|off\|toggle]` | | Allow or block network access for honeyamp and its sandboxed plugins. [Disable plugins marked External](configuration.md#go-offline) under **Permissions and details** separately. Omit the argument to toggle. |
| `musicbrainz-warnings [on\|off\|toggle]` | | Toggle warnings about missing MusicBrainz IDs and artist matches by name. Off by default. Updates `library.musicbrainz_warnings` in the config. [Tag warnings](library.md#tag-warnings) |
| `artist-pictures [on\|off\|toggle]` | | Show [artist pictures](browsing.md#artist-pictures) on the artists' tiles and in the search popup, or covers instead; off, honeyamp looks up no pictures. Without an argument, switch. Updates `appearance.artist_pictures` in the config |
| `help [COMMAND]` | | Find shortcuts in the window, list commands in a terminal, or see how to run a specific command |
| `show-window` | | Bring the main window to the front |
| `show-playing-details` | | Show or hide the full track title, artist and album above the player bar |
| `copy-selection` | | Copy the item under the keyboard cursor or the highlighted search result. In search, selected query text takes priority |
| `open-folder` | | Open the folder containing the album or track selected in the main window |
| `context-menu` | | [Open the menu at the keyboard cursor](keyboard.md#context-menus) |
| `copy-original` | | Copy the original track file without adding artwork or lyrics |
| `copy-file` | | [Copy a track](keyboard.md#copying-music-files) with missing artwork and lyrics added where possible, or prepare a ZIP of the selected album, artist or [playlist](browsing.md#playlists) |
| `download` | | [Save a streaming track, album or playlist](library.md#yandex-music) to the local library |
| `keep-offline` | | [Keep the selected track, album or playlist offline](browsing.md#listen-offline) in a music service |
| `keep-list-offline` | | Keep the entire open album or playlist offline, even with a track selected |
| `open-in-window [artist\|year\|genre\|album]` | `show-in-window` | Use a [search shortcut](keyboard.md#the-search-popup) to open the result or its artist, year, genre or album. Outside search, the form without arguments brings the main window to the front |
| `pick-result <ROW> [queue]` | | The [search shortcut](keyboard.md#the-search-popup) acts like Enter on that row, or Shift+Enter with `queue`. Count from 1 at the first fully visible result, skipping section headings |
| `close-window` | | Close the active window. See [window shortcuts](keyboard.md#the-window) |
| `minimize` | | Minimize the main window |
| `hide` | | Hide the application (macOS) |
| `toggle-fullscreen` | `fullscreen` | Switch the main window to full screen and back |
| `plugin ID ACTION` |  | Run an enabled [plugin action](plugins.md#actions-and-shortcuts) |
| `settings` | | Open [Settings](configuration.md) in the main window |
| `open-config` | `config` | Open the config file in the system's editor, writing the default file first when there is none |
| `reload-config` | `reload` | Reload settings and shortcuts from the config file |
| `rescan-library` | `rescan` | Scan music folders for new, changed or removed files |
| `build-caches [start\|pictures\|lyrics\|stop]` | `cache-build` | Check the estimate or progress. `start` skips the estimate, `pictures` and `lyrics` fetch only that kind, and `stop` stops the build. [Building the caches](#building-the-caches) |
| `library-add <PATH>` | | Add a folder to the library in the config file and scan it |
| `library-remove <PATH>` | | Remove a folder from the library in the config file and rescan |
| `history-sync [off]` | | Set up or check [listening history sync](playback.md#sync-listening-history). Use `off` to pause it on this computer |
| `merge-data <PATH>` | | Merge plays, lyric offsets and display settings from another computer's copy of your data. See [Where honeyamp keeps its files](getting-started.md#where-honeyamp-keeps-its-files) |
| `crash-logs` | | Open the [crash reports](#crash-reports) folder |
| `debug [on\|off\|toggle\|trace] [1-120]` | | Show or hide the [debug overlay](#the-debug-overlay); `debug trace 10` records a trace for 10 seconds (5 without a number) |
| `quit` | `q` | Quit the player |

## Building the caches

Run `:build-caches` in **Local library** for a new estimate. During a build the same command
shows progress, even after you switch to a service.

honeyamp makes the waveform of a track when the track first plays, and the thumbnails and colours of a cover when the
cover first shows (see [The cache](library.md#the-cache)). `:build-caches` makes all of them ahead of time, for the
whole local library after you confirm the estimate. It also measures [loudness](playback.md#loudness).
It does not download streaming albums.

Turn on **Settings → Library → Build caches automatically** to fill gaps at startup. Later scans
check only changed albums, including online lookups. Local work continues offline. When you allow network access or turn off
**Settings → Network → Data Saver**, honeyamp checks the library for missing lyrics and photos again.
If an automatic lookup fails, background builds skip that track or artist for 24 hours, even after a restart.
There is no timer. Restart honeyamp after the wait to check the whole library, including unchanged albums.
To retry sooner, run `:build-caches lyrics` or `:build-caches pictures` when you reconnect.
The 24-hour wait applies only to automatic builds. Playback and the Artists tab can retry sooner.

On battery, automatic builds pause if at least 100 items were missing at the start. Each waveform, cover, lyrics
lookup and artist photo counts separately. Plug in to resume. To build on battery, run `:build-caches` and press Enter on the estimate.
Manual builds use the network even with Data Saver on if you granted access.

After you stop a build, later changes queue just the affected albums.
Restart honeyamp to check the whole library again.
Turning off automatic builds also stops the current automatic build.

With [network access](configuration.md#network) and the corresponding plugins enabled, the build also looks up
missing [artist pictures](browsing.md#artist-pictures) and [Lyricsfiles from LRCLIB](playback.md#lyrics-from-lrclib).
A Lyricsfile can time individual words. The build looks for one even if you have a local `.lrc` file with line timings.
The build leaves your files alone and skips tracks with a synced Lyricsfile in the cache.
If **Synced lyrics only** is off, a Lyricsfile without timestamps can supply plain text offline.
If LRCLIB returns only line timings in LRC format or plain text, the build saves it for offline use and [search](search.md).
Playback can still fetch a better version later. Plain text never replaces synced lyrics.
Open **Settings → Plugins → Installed**. Under **Built in**, open **LRCLIB** or **Artist Pictures**
and choose **Permissions** to review access. The build sends LRCLIB at most one request every two seconds,
so lyrics for a large library can take hours. Turn off [**Artist photos**](browsing.md#artist-pictures) to skip photos.

A completed lookup with no match does not count as a failure.
The build [checks again after a week](playback.md#lyrics-from-lrclib)
for missing lyrics, plain text and synced LRC. It waits 90 days for instrumental tracks and
[30 days for missing artist photos](browsing.md#artist-pictures).
To retry missing or plain lyrics sooner, select an album and run `:lyrics-fetch album`.
Opening **Artists** or starting a manual build also respects that 30-day wait.

The card above the player bar lists the missing waveforms and covers, their estimated size and where they go.
For an estimate in the window or terminal, honeyamp caches a sample waveform and cover if available.
Canceling leaves those files in the cache.
With the network on, the card also shows how many artists and tracks it will look up. Online lookups
run alongside local work. The space estimate covers only the local build. Allow about 50 KB per [artist photo](library.md#the-cache).

Press Enter or click Start to begin. To skip online lookups, press Esc or click Cancel, run `:network off`
and open `:build-caches` again. The network stays off until you run `:network on`.
When nothing is missing, a message says so instead.

The build slows down when [power saving](playback.md#frame-rates-and-battery) is active. It uses the
copies of the albums that play now (see
[the same album in two folders](library.md#the-same-album-in-two-library-folders)). While it runs, a chip in the
player bar says how far it is and about how long it still takes; the menu bar (or tray) panel says the same beside
"Up next", and the palette shows it beside `build-caches`. To stop, click the chip or run `:build-caches stop`.
Both work even after you switch to a music service.
The chip and palette show online progress separately. Turning the network off stops the online lookups for that
build while the waveforms and covers continue. The next build skips work already cached.
Manual builds show a summary when they finish. Automatic builds only report failures.
For example, "Lyrics · 1 online lookup failed" means you can retry with `:build-caches lyrics`.
The notice gives no track or artist names. Run the command once to retry all failed lookups of that kind.
If it finishes with no failures, the service answered each request. To check a particular song,
run `:network off`, play it and press `gl`. Open **Artists** to check photos. Run `:network on` to reconnect.

For online lookups only, run `:build-caches pictures` for missing [artist photos](browsing.md#artist-pictures)
or `:build-caches lyrics` for missing [lyrics](playback.md#lyrics-from-lrclib). Both commands start
immediately. Each needs [network access and permission for its plugin](configuration.md#network).
Turn on **Artist photos** in **Settings → Network** for pictures.

Leave honeyamp running while you build the caches. You can close the terminal that sent the command.
Run `honeyamp cmd build-caches` for an estimate before the build or a progress report during it.
Use `honeyamp cmd build-caches start` to begin and `honeyamp cmd build-caches stop` to stop.
For just the online tasks, use `honeyamp cmd build-caches pictures` or `honeyamp cmd build-caches lyrics`.
See [Command line](cli.md).

## Work in the background

The progress indicator beside the volume control shows long library scans, cache builds and plugin jobs.
Hover for details. In narrow windows it disappears with the volume slider.

## Crash reports

Reopen honeyamp, type `:crash-logs` in the main window and press Enter. If the player won't
open, find `crashes` inside the [cache folder](getting-started.md#where-honeyamp-keeps-its-files).
A missing folder means there are no reports there. Each `--demo` run uses its own temporary
`honeyamp-demo-*/cache/crashes` folder. Quitting normally deletes it. A new demo cannot reopen it.

Sort by date modified. Find a `honeyamp-panic-*.txt` file that matches the local time of the failure.
Open it in a text editor and check the version. The report also lists the time in UTC, the platform
and, when available, the line of code that failed.

Honeyamp keeps up to ten reports and sends nothing. They omit error messages, library paths and
sign-in details. [GitHub issues](../CONTRIBUTING.md#start-with-an-issue) are public. Attach a report
only if it matches the problem and you're comfortable sharing it.

These reports cover one type of internal error called a Rust panic. A background task can fail this
way while the player stays open. Other failures and forced quits can leave the folder empty.

## The debug overlay

`:debug` (or `,` then `D` in the main window) shows a small panel in the top right corner of the main window, for when
something feels slow or the fans spin up. It is updated four times a second and shows:

- the version;
- for each window (`main`, `popup`, `panel`): the frames drawn in the last second, their mean and worst interval,
  how many took longer than 20 ms, and, for the main window, how long a frame took to lay out and paint, with a graph
  of the latest frame intervals (the line marks 60 frames a second);
- what the frames of the last second were drawn for: the animation that asked for each (`grid`, `toast`, `panels`,
  `marquee`, `spectrum`, `playing marker`, `lyrics line`…), `playback position` for the elapsed time,
  `other` for a view that changed for another reason;
- the CPU used by honeyamp, as a share of one core, and by each kind of thread (UI, audio engine and decoding, audio
  output, waveform, covers, search, library scan, cache build…). The memory figures show resident memory (RSS)
  and the count and size of cached images. They can overlap, so don't add them together.
- the audio engine: how much audio is ready to play, how often the buffer ran dry (`underruns`), and output delay;
- how long the last search, filter and library scan took.

What to look for: with nothing moving on screen and the music paused, the main window should draw almost no frames
and the CPU should be near zero; an animation name that keeps drawing then, or a thread that keeps working, is the
culprit worth reporting. During playback, position updates are normal.

### Report a stutter

In the main window press `:`, type `debug trace 10` and press Enter. The overlay can stay closed.
Reproduce the stutter during the next ten seconds. For a longer recording, replace `10` with a number up to
`120`. When the recording ends, a message shows the file path. Look for the newest JSON file in the
`traces` folder of [honeyamp's cache](getting-started.md#where-honeyamp-keeps-its-files).
On macOS the default folder is `~/Library/Caches/honeyamp/traces/`.

Attach the file to an [issue](https://github.com/archhaze24/honeyamp/issues). Say what you did and how many
seconds into the recording you noticed the stutter. If the sound cut out, include the name of the output
device, such as your USB headphones. One recording that captures the problem is enough. The trace contains
timings and the names of player components. It includes no audio, track names or typed text.

### Read a trace

The 0.5.0 release records frame times and audio buffer levels. It lacks the `main_redraw` summary.
To compare redraws, record playback without input and scrolling while paused in separate traces.

If the sound cut out, open the JSON file in a text editor. Check whether the `underruns` count rose in the `audio` readings.
A rise means the player ran out of audio to send to the device. Each `ts` gives microseconds since recording
began. For a cut five seconds in, look near `ts` 5,000,000.

To see the timeline, open the file in [Perfetto](https://ui.perfetto.dev) or `chrome://tracing`. In Perfetto each
window has a row of frames. The `UI thread work` row shows key presses, clicks, timers and animation wakeups
between frames. Search for these three summaries near the end of the JSON file in your text editor.

- `frame_intervals` lists gaps longer than one and a half times the expected frame interval. At 60 Hz that means
  gaps over 25 ms. Animations such as the spectrum can draw at 60 FPS on a faster display, so their expected
  interval uses that rate. `after_pause` marks a gap over 100 ms between frame starts, even if the music
  kept playing. A gap while nothing was moving is normal. A gap during scrolling can indicate a stall.
- `main_redraw` counts main window frames painted in full (`full_frames`), in part (`partial_frames`) or
  copied from the previous frame (`copied_frames`). Divide `redrawn_pixels` by `window_pixels` to get the
  share painted across the recording. For example, 0.04 means 4% of the window on average. Copying the rest
  of the window also takes GPU time. If the summary is `null`, try scrolling during the trace. If it stays
  `null`, the trace has no repaint data. Check `frame_intervals` for stalls instead.
  `full_reasons` groups full frames by cause. The player redraws the whole window when more than 80% needs
  repainting (`area_limit`) or it can't group the changes into 12 rectangles or fewer (`region_limit`).
  A resize (`new_frame`) or a reset of the shared textures for text and images (`atlas`) also requires a full
  redraw. You'll also see `atlas` if the window missed too many texture updates to track them individually.
  When small updates resume, one full frame (`warmup`) saves a copy for the next update.
  Fullscreen lyrics and transitions use full frames (`disabled`).
  Windows above 16,777,216 physical pixels or with embedded video or native views need full frames
  (`unsupported`). The GPU may also be unable to copy the frame (`no_copy`).
- `energy` records power and activity during the trace. `average_mw` is the average CPU power in milliwatts.
  On macOS it covers honeyamp alone. On Linux it covers the entire CPU, including other programs. A status of
  `unavailable` means the system did not report power. The time counters can still be available.

In Perfetto, select a `redraw plan` in the `Main window redraw` row. Look for `reason` in its arguments.
Any value except `partial` or `copy` means a full redraw. For `area_limit` and `region_limit`, `limit_at`
identifies the first group of items that took the frame over a limit. For example, `quads` includes bars and
rectangles. To find a specific cause, search the JSON for a pair such as `"reason":"atlas"`. Use the
event's `ts` to locate it on the timeline.

For a slow frame, check how long the UI thread took to get a drawing buffer (`acquire_us`), prepare drawing
commands after planning (`encode_us`) and hand off the frame for display (`present_us`). These times include
waits and use microseconds. On macOS, `metal_gpu_ns` gives the time in nanoseconds from the start to the end
of GPU work on the frame, including copies. Don't add these times because the GPU and CPU can work in parallel.
Missing or `null` values mean the timing wasn't available.

On the `main window` row, find the last `frame` that ended before the plan started. Its start markers show
which animations requested it. Full redraws can be normal while scrolling. If every frame needs a full redraw while
only small indicators or titles move, include that in your report. If `dropped_plans` under `main_redraw` is above
zero, the totals include plans missing from the timeline. Record a shorter trace to see them.

Under `energy`, `process_cpu_time_ns` adds up CPU time across the player's threads. Divide by 1,000,000 to get
milliseconds. For example, 500,000,000 nanoseconds of CPU time in a ten-second trace is half a second, or 5% of
one core. `process_interval_us` gives the start and end of the measurement in microseconds since recording began.

On macOS, `gpu_time_ns` measures GPU time for honeyamp alone. Some Macs only report `coalition_gpu_time_ns`,
which can include other processes grouped with the player. Both use nanoseconds. Compare the same counter for
the same task and recording length. A `null` counter was unavailable.

When checking battery use on an idle Mac, compare `interrupt_wakeups` and `platform_idle_wakeups` in recordings
of equal length. The first counts how often signals from hardware woke a player thread.
The second counts how often the player woke an idle system. Frequent wakeups can shorten battery life.

In the trace, `memory MB` shows how much memory decoded images use. `active grid covers` measures the memory
used by the current view's covers. `other grid covers` measures covers kept only for other views or clearing a filter.
`images awaiting first sweep` shows MB of unused images waiting for the next draw. `images pending other windows`
shows MB retained until other windows redraw or close. These four figures explain parts of `decoded image buffers`.
The total also includes other images, such as queue thumbnails, and excludes GPU textures.

## Counts

A count repeats a step. `5j` moves down five items, `3]` skips three tracks, and `3)` skips three lyric lines.
Counts work with `move`, `page`, `half-page`, `next`, `previous`, `seek-line`, `zoom in`, `zoom out`, and with
`seek`, `volume`, `lyrics-offset` and `output-delay` when given a `+` or `-` amount.

For views, `3gt` selects the third view and `3gT` steps back three views. Without a count, `gt` and `gT` move
to the next or previous view.
