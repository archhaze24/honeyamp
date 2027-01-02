# Keyboard

The [command palette](commands.md) has two views. Press `?` to look up shortcuts or `:` to run a command.
Both work during [setup](getting-started.md#first-start). Finish setup before running commands that
change network access or act on a selected item.

During setup, `g` opens the language list. In the library, pause after `g` or `,` to see which keys can follow.

For actions on an item, press Shift+F10 or right-click it. [Context menus](#context-menus) skip unavailable actions.

When you open `?`, you see frequently used commands first, followed by shortcuts for the area with keyboard focus
and then shortcuts for other areas.

- Search by action, such as `shuffle`, or type the keys. `gp` and `g p` both find the playing playlist or album.
- Type `Space` or `Shift+Enter`. You can also paste a shortcut such as `<leader>f` from your [config file](configuration.md#keymap).
  To look up Control+J, type `ctrl+j`. Pressing Control+J moves the selection down. Type `Backspace` to look it up.
  System shortcuts can also run immediately.
- ↑, ↓, Control+J, Control+K, Tab and Shift+Tab move through the list.
- Enter or a click runs the selected command if it works where you opened `?`. Other rows are for reference.
  For example, from the grid, selecting the `open-folder` row marked **queue** shows **Not available here**.
  To use it, close the palette, press `g q` to focus the queue, select a track and press `o`.
- Shift+Enter keeps the palette open for playback controls such as shuffle. It closes for actions such
  as opening a folder, switching views or confirming a change.
- Esc clears the search. With an empty search, Esc or `?` closes the palette.

In the tables below, `<C-d>` means Control+D, `<S-Enter>` means Shift+Enter and `<A-1>` means Option+1 on macOS
or Alt+1 on Windows and Linux. `<D-q>` uses the app modifier. For `gg`, press `g` twice. Hold Shift for a capital letter, as in `G`.
The first key in shortcuts such as `,f` is called the leader. By default, `<leader>` means comma.
The Command column shows the command each key runs for [rebinding](#changing-the-keys).

The **app modifier** (`<D-…>`) is Command on macOS and Alt by default on Windows and Linux. On Windows and Linux
you can change it under [`[keymap]`](configuration.md#keymap). The Windows and Linux bindings also include
`<C-q>`, `<C-w>`, `<C-f>`, `<C-,>`, `<C-=>`, `<C-+>`, `<C-->` and `<C-0>`. `<C-…>` always means Control.

## Counts and sequences

- Type a number before a [command that takes a count](commands.md#counts). `5j` moves five rows down,
  `3]` skips three tracks and `3w` goes back 30 seconds.
- Press `gt` for the next tab or `gT` for the previous one. `3gt` opens tab three. `3gT` moves back three tabs,
  wrapping to the last tab when you pass the first.
  This works in the library and in [music services](https://archhaze24.github.io/honeyamp/journeys/#service/U02/focus).
  While a local track plays, press `gp` in a service to find its album in the library.
  The extra tab at the end takes you back to the service and counts like any other tab.
- On the keyboard, the default `g` and comma shortcuts wait as long as you need for the next key.
  If you assign a command to a key that also starts a longer sequence, honeyamp waits one second for the next key.
  If the next key doesn't continue the sequence, it runs the shorter command if there is one, then reads the new key
  on its own. For example, `gx` in the queue drops the `g` and runs `x`, which removes the selection.
- Hold a key to move, seek, skip tracks with `[` or `]`, or change the volume repeatedly. Holding Space toggles playback once.
  A sequence like `dd` in the queue needs two presses. Holding `d` won't remove anything.
- Esc cancels a sequence or count being typed.
- The [Gamepad plugin](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/gamepad)
  sends its own keystrokes. Switching between Gamepad and the keyboard cancels the previous
  sequence or count, including any command waiting for the timer. Other apps that emulate
  a keyboard count as keyboard input.
- With Gamepad, each key or digit restarts a one-second timer. If the controller
  disconnects after sending `g`, a keyboard press starts a new command. For example, `a`
  adds the selected album to the queue. Unplugging the controller leaves the plugin running.
  If you wait a full second, honeyamp runs any command you assigned to `g` and clears
  the sequence. Stopping the plugin cancels that command.
- On a keyboard layout without Latin letters (Russian, say) the letter keys still work: a key that means nothing as
  typed is read as the Latin letter on the same key.

## Everywhere

These work in the grid, the panels and the full-screen lyrics. App modifier+Shift+F and app modifier+Shift+P also
work while typing in the filter, command palette or search popup.

### Playback

| Key | Command | What it does |
|---|---|---|
| `<Space>` | `play-pause` | Play or pause |
| `]`, `<D-Right>` | `next` | Next track |
| `[`, `<D-Left>` | `previous` | Restart the track, or the previous track in its first seconds |
| `}`, `<D-S-Right>` | `next-album` | Next album in the queue |
| `{`, `<D-S-Left>` | `previous-album` | Restart the album, or the previous album |
| `w` or `<S-Left>` | `seek -10` | Go back 10 seconds |
| `e` or `<S-Right>` | `seek +10` | Go forward 10 seconds |
| `)`, `(` | `seek-line next`, `seek-line previous` | Next lyric line; back to the start of this line, or the line before in its first second and a half. Instrumental gaps and the start of the track count as lines |
| `+`, `=`, `<D-Up>` | `volume +5` | Volume up |
| `-`, `<D-Down>` | `volume -5` | Volume down |
| `m` | `mute` | Mute or unmute |
| `s` | `shuffle` | Shuffle: off, tracks, albums, in turn |
| `R` | `repeat` | Cycle through off, the whole queue, the current album or playlist, and one track |
| `r` | `queue-random-album` | Add a random local album to the queue. In [Playlists](#local-playlists), `r` renames the selected playlist |
| `<leader>x` | `stop` | Stop |
| `<leader>c` | `queue-clear` | Empty the queue |
| `u`, ⌘Z (macOS), Ctrl+Z (Windows and Linux) | `undo` | [Undo the last queue edit or song choice](browsing.md#the-queue). In [Playlists](#local-playlists), use `u` for the queue |

In text fields, `w` and `e` type letters and Shift+Left or Shift+Right selects text.
To keep a local library filter and seek, press Enter to return to the grid, then use `w` or `e`.

### Moving

| Key | Command | What it does |
|---|---|---|
| `h` `j` `k` `l`, arrows | `move` | Move the cursor |
| `L` | `like` | Like or unlike the selected track, album, artist or playlist when supported. In the queue, select a track. In lyrics, this acts on the playing track. |
| `<D-S-l>` | `like-playing` | Like or unlike the playing track without moving the cursor. |
| `W` | `track-wave` | [Start track radio](browsing.md#track-radio) for a selected service track. In lyrics, use the playing track. |
| `gg`, `<Home>` | `top` | First item |
| `G`, `<End>` | `bottom` | Last item |
| `<C-d>`, `<C-u>` | `half-page` | Half a page down, up |
| `<PageDown>`, `<PageUp>` | `page` | A page down, up |
| `zz` | `scroll-to-cursor` | Scroll back to the cursor |
| `<Enter>` | `activate` | Open or play what the cursor is on |
| `<Esc>` | `close` | Close what is open, one step at a time; in a panel, back to the grid |
| `<Tab>`, `<S-Tab>` | `focus-next`, `focus-previous` | Next or previous area: grid, queue, left panel |
| `<C-h>`, `<C-l>` | `focus left`, `focus right` | The left panel, the queue |
| `<C-j>`, `<C-k>` | `focus grid` | The grid |

### Going places (`g`)

| Key | Command | What it does |
|---|---|---|
| `gv` | `tab-list` | [Choose from all tabs](#choosing-a-tab) in the library or a service |
| `gt`, `gT` | `next-view`, `previous-view` | Next or previous tab in the library or service |
| `ga` `gr` `gy` `gn` `gd` `gh` | `view …` | Albums, Artists, Years, Genres, Recently added, Recently played |
| `gs` | `view Playlists` | Open Playlists |
| `<D-1>` to `<D-7>` | `view 1` to `view 7` | The library view or service tab at that position |
| `gp`, `<D-l>` | `goto-playing` | Select the source playlist or, outside a playlist, the album or its group |
| `gP` | `goto-playing-track` | Open the playlist or album and select the playing track |
| `gA` `gR` `gY` `gN` | `goto-playing album` … `genre` | The playing album in the Albums view, its artist, year, genre |
| `gca` `gcr` `gcy` `gcn` | `goto-cursor album` … `genre` | Show the selection's album, artist, year or genre |
| `gq` | `goto-queue` | The queue, at the playing track |
| `gl` | `goto-lyrics` | The lyrics, at the line sung now |
| `gb` | `back` | Back after following a link |
| `/`, `<D-f>`, also Ctrl+F on Windows and Linux | `filter` | The [live filter](browsing.md#the-live-filter) |
| `f` | `toggle-lyrics-fullscreen` | Full-screen lyrics |

With Ctrl as the app modifier, use `gp` for the playing playlist or album. Ctrl+L focuses the queue.

In Yandex Music, use `go` for Home, `gf` for Liked tracks, `ga` for Albums, `gr` for Artists,
`gs` for My playlists, `gu` for Public playlists and `gh` for Recently played.
A track appears in Recently played once playback starts. If the service refuses to play it, the list stays as it was.
Press `g` to see which destinations are available. Press `A` in a section marked **Show All** to see the full list.

Select an artist with the arrow keys in a service grid, a list or catalog search results.
Enter opens the profile. To play without leaving the page, press Shift+Enter or `p`,
or right-click and choose **Play artist**. The playable songs shown on the profile before
you choose **Show All** replace the queue. The first song starts immediately.
If none can play, the queue stays as it was.
**Play artist** is unavailable when a service controls another player, such as Spotify Connect.

In a [service track list](browsing.md#track-lists-in-music-services), use the arrows or
`h` (left), `j` (down), `k` (up) and `l` (right). Left and right stop at the edge of the row, even
when only one column fits. Press `o` to open the selected track's page if the service offers one.
This uses your `open-folder` binding. In the local library it still opens a folder.
Press Esc or `gb` to go back. Both clear an active filter first.

In a service list, Enter plays the selected track. If you scrolled it out of view, the first Enter
brings it back into view. On a track cover in a grid, Enter opens its page
if available and otherwise plays it. With that cover selected, `p` starts a new queue with just that track.
After opening an album, press ↓ until a track is highlighted. Enter plays the album from that track.

If the service lets you [keep music offline](browsing.md#listen-offline), press `d` to save
the selected track, album or playlist. Inside an album or playlist, press Shift+D for the whole list.
For example, select a song in **Recently played**, press `gca` and then Shift+D to save its album.
In the **Offline** tab, press F5 on the main list to update all saved music.

Press `M` or Shift+F10 to open the selected track's menu, or right-click a track.
If the track is out of view, press the shortcut once to show the selection and again to open
the menu. Press Esc to close it. You can also use shortcuts directly on a selected track.
Press `P` to [add the track to a playlist in your service account](browsing.md#edit-a-playlist-in-a-music-service).
This shortcut and **Add to playlist…** appear only on tracks the plugin lets you add.
To remove a track, open a playlist you can edit and choose **Remove from this playlist…** in the track menu.

With playback in honeyamp, press `i` to play the track next or `a` to add it to the queue.
When honeyamp controls [another device](playback.md#playback-on-another-device),
`a` adds a track from the same service to that device's queue. Play next is unavailable.

On an artist profile, press ↑ from the first track to focus a button above the list.
Press `M` there to open the artist's menu if the service offers one.

On a track page, press ↑ from the first row to reach the buttons above the list. Select **Play**
and press Enter to play the track at the top. With focus on a button, `i`, `a` and `P` also act
on that track when available. Press ↓ or Esc to return to the list.

When a service track is playing, `gp` opens its album or the track itself if it has no album.
If this switches sources, Esc takes you back. Use `gP` to open the track directly.

### The window

| Key | Command | What it does |
|---|---|---|
| `:`, `<D-S-p>` | `command-palette` | The [command palette](commands.md) |
| `?` | `help` | The palette in its keys mode |
| `I` | `toggle-format-info` | Format of the playing track in the player bar |
| `<leader>m` | `show-playing-details` | Show the full playing track title, artist and album above the player bar |
| `<leader>h`, `<leader>l` | `toggle-panel left`, `right` | Hide or show the left panel, the queue |
| `<leader>i` | `force-instrumental` | Mark the playing track as instrumental or restore its lyrics |
| `<leader>w` | `toggle-waveform` | Waveform in the seek bar |
| `<leader>v` | `toggle-spectrum` | Spectrum in the player bar |
| `<D-S-f>` | `search` | Search the local library or the entire service catalog |
| `<leader>f` | `search-popup` | Open or close search for the current music source inside the player |
| `<D-,>`, also Ctrl+, on Windows and Linux | `settings` | Open Settings |
| `<leader>o` | `open-config` | Open the config file |
| `<leader>r` | `reload-config` | Read the config file again |
| `<leader>R` | `rescan-library` | Scan the library again |
| `<leader>D` | `debug` | The [debug overlay](commands.md#the-debug-overlay) of frame times, CPU and memory |
| `<D-=>`, `<D-+>`, `<D-->`, `<D-0>` | `zoom in`, `out`, `reset` | Resize album covers or reset them to 100%. For the whole interface, use `:ui-scale 125`. |
| `<D-q>` | `quit` | Quit |
| `<D-w>` | `close-window` | Close the active window. By default, music keeps playing. On macOS Command+W always keeps it playing. |
| `<D-m>` | `minimize` | Minimize (macOS) |
| `<D-h>` | `hide` | Hide honeyamp (macOS) |
| `<C-D-f>` (macOS), `<F11>` (Windows and Linux) | `toggle-fullscreen` | Full screen |

## The grid

If you scroll past the cursor or a [tag warning](library.md#tag-warnings) covers the selected track, press Enter to reveal it.
With nothing marked, shortcuts to open, play, queue, mark or copy that item also reveal it first.
Release the key and press it again to act.
The same applies to opening the folder and fetching lyrics for an album (`:lyrics-fetch album`).
`v` and `V` first reveal a hidden cursor even if you have marks.

With items marked, Enter opens an album. Shift+Enter and `p` play the marked items in the order you chose.
Press Shift+Space (`selection-order`) in the grid or an open album to review the order.
Use the arrows or `j` and `k` to move through the list. Shift+↑ and Shift+↓ move the highlighted item.
`x` removes it from the selection. If you scroll the highlighted row out of view, the first press of `x`, Shift+↑ or Shift+↓
shows it again. Repeat the shortcut to edit. Press Shift+Enter or `p` to play the selection right from the list.
With the list open or closed, `i` plays the whole selection next in that order.
`a` appends it, shuffling tracks if track shuffle is on. Space still pauses or resumes playback.
Shift+Space or Esc closes the list and keeps your edits.
With the list closed, press Esc to clear marks before opening a folder or copying a single item.

| Key | Command | What it does |
|---|---|---|
| `v` | `visual` | [Mark or unmark](browsing.md#selecting-several-albums-or-tracks) one album or track |
| `V` | `visual-range` | Start or finish adding a range |
| `P` | `add-to-playlist` | Add to a [playlist](browsing.md#playlists) |
| `, n` | `new-playlist` | Create an empty playlist |
| `<Enter>` | `open` | Open an album or group, or follow a link. In an open album, use the [track controls](#an-open-albums-tracks) |
| `o`, ⌘⇧O (macOS), Ctrl+Shift+O (Windows and Linux) | `open-folder` | Open the selected album’s folder in the file manager |
| `p` | `play-album` | Play the marked items, or the whole album if nothing is marked |
| `<S-Enter>` | `play-selection` | Play the marked items. With no marks, play the whole album or group |
| `i` | `play-next` | Play the marked items next, or the album if nothing is marked |
| `a` | `queue-add` | Append the marked items, or the album if nothing is marked |
| `!` | `tag-warnings` | Show or hide the album's [tag warnings](library.md#tag-warnings) |

## An open album's tracks

If the [cursor is hidden](#the-grid), Enter reveals the track first, even with marks.
With the track visible and songs marked, Enter closes the album. Shift+Enter and `p` play
the entire selection in the order shown by Shift+Space. `i` plays them next in that order. `a` appends them, shuffling them if track shuffle is on.

| Key | Command | What it does |
|---|---|---|
| `v` | `visual` | [Mark or unmark](browsing.md#selecting-several-albums-or-tracks) one album or track |
| `V` | `visual-range` | Start or finish adding a range |
| `P` | `add-to-playlist` | Add to a [playlist](browsing.md#playlists) |
| `, n` | `new-playlist` | Create an empty playlist |
| `<Enter>` | `activate` | Play the album from this track, or close the album if there are marks |
| `o`, ⌘⇧O (macOS), Ctrl+Shift+O (Windows and Linux) | `open-folder` | Open the track’s folder |
| `p`, `<S-Enter>` | `play-album` | Play the whole album |
| `i` | `play-next` | Play this track next |
| `a` | `queue-add` | Add this track to the end of the queue |
| Command+Enter on macOS, Alt+Enter on Windows and Linux by default | `play-from-line` | Start at the selected track's [first matching lyric line](#the-filter-field), or at the beginning if it has no timed match |
| `!` | `tag-warnings` | Show or hide the album's [tag warnings](library.md#tag-warnings) |

## Local playlists

In the local library, press `g` then `s`. Use the arrow keys to select a cover.
Press Enter to open the playlist, then `j` or ↓ to select the first track.
[Playlist edits](browsing.md#playlists) save automatically. They leave the copy in the queue alone.
With a cover or track selected, only `u` undoes a queue edit. Command+Z or Ctrl+Z leaves the queue alone, even on a closed cover.

| Key | What it does |
|---|---|
| `n` | Create an empty playlist. Type a name and press Enter. In other library tabs, use `,` then `n` |
| `r` or F2 | Rename the playlist. Type to replace the selected name. Enter saves and Esc cancels. A custom F2 binding takes priority |
| Command+C on macOS, Ctrl+C on Windows and Linux | Copy the playlist name on a cover or `Title - Artist` on a track |
| Command+Shift+C on macOS, Ctrl+Shift+C on Windows and Linux | [Copy the playlist as a ZIP](#copying-music-files) on a cover or one audio file on a track |
| Command+Shift+D on macOS, Ctrl+Shift+D on Windows and Linux | [Save a service track](library.md#yandex-music) as an MP3 in your library. On the cover, save the playlist |
| `o` | Open the folder containing the selected local track |
| `v` | Mark or unmark a track |
| `V` | Start a range. Move to the last track and press `V` again |
| Shift+↑, Shift+↓ | Move a track or a group of adjacent marked tracks |
| `x`, Delete, Backspace | Remove the marked tracks or just the selected copy. On a closed playlist cover, ask to delete the playlist |
| Command+Z on macOS, Ctrl+Z on Windows and Linux | Undo a move or removal, even after removing the last track. Closing the playlist clears its undo history |
| `D` | Ask to delete the playlist. Enter cancels by default. Choose **Delete** and press Enter to confirm. Your music files stay in place |

Copying a track uses the row under the cursor. If that row is one of several marked tracks,
the player asks you to press Esc to clear the marks. The cursor stays in place. Repeat the shortcut to copy that track.
Press Esc with no marks to return to the cover.
Press Shift+Space to list your marked tracks. In `?`, look for **Selection order** next to the shortcuts for this list.
Here `x`, Delete and Backspace unmark a track without removing it from the playlist.
Shift+↑ and Shift+↓ reorder the selection without changing the playlist or the queue.
Press `a` to append the selection to the queue in that order, or Esc to return to the playlist.

## The queue

The Queue heading counts [marked albums](browsing.md#the-queue). If you mark individual tracks too, it counts tracks, including songs in marked albums.
Albums with individually marked tracks stay open. A marked header selects every track in that block.
With any marks, even off screen, Enter starts at the topmost marked track. The rest of the queue plays as usual,
including unmarked tracks.

With nothing marked, removing an album header removes its whole block, even when unfolded.
Removing the current track skips to the next remaining track or stops at the end. Your music files stay on disk.
If you scroll the cursor out of view with nothing marked, Enter, remove, move, mark, copy and open-folder commands
first scroll back to the same row. Release and press again to act. Holding a key never repeats removal.
For example, the first `dd` reveals a hidden row. A second `dd` removes it.
`v` and `V` first reveal a hidden cursor even if you have marks. Clear marks with Esc before copying or opening a folder.

Shift+Up or Shift+Down moves a track past one track, even inside a folded album. An album moves past the next or previous block, which can be a single track.
With shuffle off, Shift+Up and Shift+Down move adjacent marks together, even across the playing track.
The block stays marked after each move.

| Key | Command | What it does |
|---|---|---|
| `v` | `visual` | [Mark or unmark](browsing.md#selecting-several-albums-or-tracks) one album or track |
| `V` | `visual-range` | Start or finish adding a range |
| `<Enter>` | `activate` | With no marks, play the track or toggle the album under the cursor |
| `h`, `<Left>` | `move left` | Fold the album from its header or any track |
| `o`, ⌘⇧O (macOS), Ctrl+Shift+O (Windows and Linux) | `open-folder` | Open the selected album or track’s folder |
| `dd`, `x`, `<Del>` | `queue-remove` | Remove all marked entries, or the entry under the cursor if none are marked |
| `<S-Up>`, `<S-Down>` | `queue-move-up`, `queue-move-down` | Move a track or album with shuffle off |
| `<Esc>` | `close` | Clear all marks, otherwise return to the grid |

## The lyrics

| Key | Command | What it does |
|---|---|---|
| `<Enter>` | `activate` | Play from this synced line in the left panel |
| `f` | `toggle-lyrics-fullscreen` | Open or close full-screen lyrics |
| `L` | `like` | [Toggle the heart next to Back](https://archhaze24.github.io/honeyamp/journeys/#lyrics/T58/focus) for the playing track if the service supports likes. The list selection stays unchanged. |
| `>`, `<lt>` (`<`) | `lyrics-offset +0.1`, `-0.1` | Show synced lyrics 0.1 seconds later, earlier. Also works in the grid and an open album |
| `<BS>` (Backspace) | `lyrics-offset 0` | Reset the offset |
| `b` | `lyrics-bars` | In full-screen lyrics, show or hide the audio spectrum without changing the background |
| `v` | `lyrics-visual next` | Cycle through full-screen lyrics visuals, including off |
| `j`, `k` | `seek-line next`, `seek-line previous` | In full-screen lyrics, scroll plain text down or up. Once the lyrics follow the music, these keys seek like `)` and `(` |
| `<PageDown>`, `<PageUp>`, `<C-d>`, `<C-u>` | `page`, `half-page` | In full-screen lyrics, scroll a page or half a page without seeking, even with synced lyrics |
| `K` | `move up` | In full-screen lyrics, focus the track links if visible |
| `<Esc>` | `focus grid`, `close` | Leave the links, close full-screen lyrics or return from the panel to the grid, one step at a time |

Moving into the left panel (`<C-h>`, Tab) puts no cursor on the lyrics: they go on following the song. The first
arrow key or `h` `j` `k` `l` shows the cursor on the line sung now, and the lyrics stay with it until the panel loses the keyboard.
With plain lyrics, the cursor starts on the first line or near the middle of the visible text if you’ve scrolled.
Above the lyrics (`k` on the first line goes up to them), the cursor walks the links of the playing track (its
title, artists, album and year) and then the buttons of your [`[[links]]`](configuration.md#links): left and right go
through all of them, up and down between the rows as they are on screen (the links of the track, then each row of
buttons, which wrap when the panel is narrow), and Enter follows a link or opens the button's page.

Full-screen lyrics show links to the artists, album and year in narrow windows and on tracks without lyrics.
You can also add [link buttons](configuration.md#links). Press `K` or ↑ for the bottom row, or `h`, `l`, ← or → for the first link.
Once a link has focus, use `h` and `l` or Shift+Tab and Tab to move between links.
Press `j` and `k` to change rows. Enter opens a link. If you scrolled the selected button out of view,
the first Enter brings it back. Press Enter again to open it.

Esc leaves the links. Press Esc again to close full-screen lyrics, or press `f` to close them in one step.
If this reveals the queue, Enter starts the first marked track, or the highlighted track if none are marked.

## Context menus

Press `M` or Shift+F10 to open the highlighted item's menu. In the search popup, use Shift+F10.
In the library grid, opening the menu on a marked item targets the whole selection.
Opening it on an unmarked item clears the marks and targets only that item.

Press `j` or ↓ to move down and `k` or ↑ to move up. Home and End select the first and last available actions.
Press Enter to run the highlighted action or Esc to close the menu. If you scroll past the highlight with the mouse wheel,
press Enter once to bring it back and again to run the action.

## Choosing a tab

Press `g` then `v` outside a text field. If you're typing a library filter, press Enter first to keep the results
and return to the grid. The list opens on the current tab and shows every tab in the library or service.
Click **More** for just the hidden tabs. In a narrow window, click the down arrow on the current tab instead.

Use ↑ and ↓ or `k` and `j` to move. Pressing ↓ on the last tab takes you back to the first.
Home and End jump to the first and last tabs. Enter opens the highlighted tab. Esc closes the list without switching.
In the local library, switching between album views keeps your filter.
If you scroll past the highlight with the mouse wheel, press Enter once to reveal it and again to open the tab.

## Copying titles and lyrics

Press ⌘C on macOS or Ctrl+C on Windows and Linux to copy the item under the keyboard cursor.
With a context menu open, the shortcut copies the item you right-clicked, even if the cursor is elsewhere.
You can also click the title at the top of the menu. Albums and tracks copy as `Title - Artist`.
In full-screen lyrics, right-click a line and use either method to copy its text. For keyboard-only selection,
close full-screen lyrics with `f`. Widen the window if the left panel does not fit beside the grid.
Press `g` then `l`, select a line with the arrows and press ⌘C or Ctrl+C.

With the menu closed, search copies selected query text first. With no text selected, it copies the highlighted result.
A lyrics result copies only the matching line of text. The timestamp stays out of the clipboard.
The filter and command fields use the shortcut for text only.

## Copying music files

In [Yandex Music](library.md#yandex-music), select a track, album or playlist.
Press ⌘⇧D on Mac or Ctrl+Shift+D on Windows and Linux to download it to your library.
To copy directly without saving to your library, press ⌘⇧C or Ctrl+Shift+C. You get an MP3 for a track and a ZIP for an album or playlist.

For local files, press ⌘⇧C on macOS or Ctrl+Shift+C on Windows and Linux, or right-click a track and choose **Copy audio file**.
In search, close the menu before using the file shortcut. It acts on the highlighted result even when query
text is selected. On a lyric line it copies the song’s audio file.
For Opus, Ogg Vorbis, FLAC and MP3, honeyamp fills in missing artwork and lyrics in a temporary copy.
It uses the [album cover and matching lyrics file](library.md#files), for example `cover.jpg` and
`Song.lrc` beside `Song.flac`. It keeps existing artwork and lyrics and makes no network requests for the copy.
To copy the original track directly, press Command+Shift+Control+C on macOS or Ctrl+Shift+Alt+C on Windows and Linux.
When there is something to add, the menu also offers **Copy original audio file**.
If preparation fails, honeyamp tells you and uses the original.

Select an album and use ⌘⇧C or Ctrl+Shift+C or **Copy album as ZIP** to prepare a ZIP with the original
music, cover and lyrics from the library folder. A queue header offers this action only for a complete album.
In [Local playlists](#local-playlists), the same shortcuts work on individual tracks. If a service
allows MP3 downloads, you can copy a track or save it to a music folder without changing the playlist.
To copy the whole [playlist](browsing.md#playlists), press Esc to return to its cover. If you marked tracks, the first Esc clears the marks.
Press ⌘⇧C or Ctrl+Shift+C on the cover. The ZIP contains the original local files and MP3s for service tracks.
To play them in order, extract the ZIP and open `Playlist.m3u8` in a music player that supports M3U8.
A missing local file stops the copy. Check the track number in the error, reconnect the drive or add its folder and try again.
In the Artists view or search, use the same shortcut on an artist, or right-click and choose **Copy artist as ZIP**.
The ZIP includes full albums where the artist has an album credit, including collaborations. Guest appearances
credited only on a track are excluded. Releases with missing files or on disconnected drives are skipped and reported.
You can keep browsing while honeyamp prepares the copy. Press Esc to stop. For longer jobs, a **Cancel** button
appears at the bottom of the window.
ZIPs can fail when an album folder or track is a symbolic link. If yours are links, open the **⋯** menu and
choose **Add music folder…**. Select the folder containing the originals. To use those files in a playlist,
run `:open-config`, put that folder first in [`roots`](configuration.md#library), save and run `:reload-config`.
Try copying the same playlist again. Matching tracks keep their places, including repeats.

Watch the bottom of the window. On macOS and Windows, wait for the message that the file or ZIP was copied.
On Linux, or if you copied something else in the meantime, choose **Copy file** or **Copy ZIP** when it appears.
You can also repeat the shortcut on the same selection.
Paste into a file manager or an app that accepts attachments. A ZIP pastes as one file. If the clipboard is unavailable, choose **Show file** or **Show ZIP** to open the containing folder.
At startup honeyamp removes temporary copies and ZIPs older than 24 hours.

## The filter field

In a music service list, press Tab to switch between the current list and the entire catalog.
In catalog mode, Enter sends the query to the service. Shift+Enter only plays a match
in the [current list or library tab](browsing.md#the-live-filter). If nothing is highlighted, the queue stays as it is.

| Key | Command | What it does |
|---|---|---|
| `<Enter>` | `focus grid` | Keep the filter and go to the grid |
| `<S-Enter>` | `play-selection` | Play the highlighted match |
| `<Esc>` | `filter-clear` | Remove the filter |
| `<Down>`, `<Up>`, `<C-n>`, `<C-p>` | `filter-next`, `filter-previous` | Next or previous match |
| Command+Enter on macOS, Alt+Enter on Windows and Linux | `play-from-line` | Start at the [first matching lyric line](browsing.md#local-library) in the highlighted album or group |

With Super as the app modifier, use Super+Enter in the filter, on a track and in the search popup.
With Ctrl, keep using Alt+Enter in all three places.

## The command line

The `:` command palette, in the main window and in the search popup after a `:` typed first.

| Key | Command | What it does |
|---|---|---|
| `<Enter>` | `activate` | Run the selected suggestion, or a whole command as typed; a command that still needs an argument goes into the field |
| `<S-Enter>` | | Run the command. Keep the palette open for playback controls, close it for navigation, selection actions and confirmations (not rebindable) |
| `<Tab>`, `<Down>`, `<C-j>` | `move down` | Next suggestion |
| `<S-Tab>`, `<Up>`, `<C-k>` | `move up` | Previous suggestion |
| Command+S on macOS, Ctrl+S on Windows and Linux | | Hide the selected [`:dig` suggestion](commands.md#find-an-album-with-dig) for 30 days |
| Command+Shift+S on macOS, Ctrl+Shift+S on Windows and Linux | | Undo the last hide while `:dig` is open |
| `<Esc>` | `close` | Close the palette (and the popup) |
| `<BS>` | | In the popup, on an empty line: back to searching (not rebindable) |

If you scroll the selected suggestion out of view, press Enter to reveal it and again to run it.
Enter runs a suggested command with its defaults when the argument is optional.
For example, type `hist` and press Enter to set up history sync. To stop syncing, use `history-sync off`.

On Windows and Linux, Ctrl+C copies selected text. On macOS, Command+C copies and Control+C also closes the palette.

## The search popup

From any app, press [Option+Space on macOS or Ctrl+Alt+Space on Windows and Linux](#global-hotkeys).
In honeyamp, press comma then `f`. Both search the current music source.
Type `:source` in the empty popup. A check mark shows the current source.
Choose your service or **Local library** with the arrows, press Enter and reopen search.

In the table, `S` means Shift, `C` means Ctrl, `A` means Alt or Option and `D` means the
[app modifier](configuration.md#keymap). With Ctrl selected, `<D-o>` means Ctrl+O.

Number shortcuts start at the first fully visible result and skip section headings. For service results,
you can open a linked album or artist. The year and genre shortcuts apply only to local results.

Use `pick-result` and `open-in-window` as shortcuts while the results are visible.
Typing `:` first opens the command palette instead. To run a plugin action on a service result,
select it first, press `<D-S-p>` and choose the action. The service can change the actions
for `activate` and `play-from-line`. Check the labels below the results.

| Key | Command | What it does |
|---|---|---|
| `<Enter>` | `activate` | Run the [primary action](search.md#music-service-results), usually play or open |
| `<S-Enter>` | `queue-add` | Add it to the end of the queue |
| `<C-Enter>` | `play-next` | Play it next |
| `<C-S-Enter>` | `track-wave` | [Start track radio](browsing.md#track-radio) if the service offers it |
| Command+Enter or Option+Enter on macOS, Alt+Enter on Windows and Linux (Super+Enter if selected) | `play-from-line` | Play from a local lyric line or use the [alternate service action](search.md#the-popup), such as opening an album |
| ⌘⇧O (macOS), Ctrl+Shift+O (Windows and Linux) | `open-folder` | Open the folder for the selected album, track or lyric line |
| `<D-o>` | `open-in-window` | Show the result in the main window |
| 1 to 4 with Command on macOS, Alt on Windows and Linux (Super if selected) | `open-in-window album` … `genre` | Show its album, artist, year or genre in the main window |
| `<A-1>` to `<A-9>` (macOS), `<C-1>` to `<C-9>` (Windows and Linux) | `pick-result 1` … `9` | Act like Enter on that row |
| `<A-S-1>` to `<A-S-9>` (macOS), `<C-S-1>` to `<C-S-9>` (Windows and Linux) | `pick-result 1 queue` … | Add the result in that row to the queue |
| `<Down>`, `<C-n>`, `<C-j>` | `move down` | Next result |
| `<Up>`, `<C-p>`, `<C-k>` | `move up` | Previous result |
| `<PageUp>`, `<PageDown>` | `page up`, `page down` | Move one page through the results without wrapping |
| `<Esc>` | `close` | Close the popup |
| `?` typed first | | Look up shortcuts by key or action |
| `:` typed first | | Turn the popup into the [command palette](search.md#commands-in-the-popup) |

To use Ctrl+R on the second fully visible result, run `:open-config` in the main window.
Find or add [`[keymap.search]`](configuration.md#keymap) and put `"<C-r>" = "pick-result 2"` below it.
On Windows and Linux, Ctrl+2 still works unless you also add `"<C-2>" = ""` there.
Save the file and run `:reload-config` in the same window.

## Global hotkeys

| Key | Command | What it does |
|---|---|---|
| `<A-Space>` (macOS), `<C-A-Space>` (Windows and Linux) | `search-popup` | Open or close the search popup from any application |

Change the key or add other global shortcuts under [`[hotkeys]`](configuration.md#hotkeys).

## Changing the keys

Open **⋯ → Settings → Keyboard**, select **Leader key** and press Enter. Replace the comma with an unused
character such as `;` and press Tab to save. For a function key, type its name with the brackets, such as `<F8>`.
If the key is already in use, correct it in the field or press Esc to cancel. Press `r` on the row to restore the comma.

For other shortcuts, edit [config.toml](configuration.md#keymap). The example there moves play and pause to
`t` so you can use Space as the leader. Run `:reload-config` after saving. Changes to
[system-wide shortcuts](configuration.md#hotkeys) in `[hotkeys]` take effect after you restart honeyamp.
