# Search

The search popup finds albums, artists, tracks, playlists and lyric lines in your local library. When a music service is selected, the popup groups its results by category. An exact album match puts **Albums** first. If the service can search your saved music, those matches come first within each category.
Press Option+Space on macOS or Ctrl+Alt+Space on Windows and Linux to open or close it. Change the key under
[`[hotkeys]`](configuration.md#hotkeys), or see [Linux](linux.md#global-hotkeys) for desktop bindings on Wayland.

In the main window, press Command+Shift+F on macOS or Alt+Shift+F on Windows and Linux.
If you changed the [app modifier](configuration.md#keymap), press Ctrl+Shift+F or Super+Shift+F instead.
In the local library, you can also click the magnifying glass to open the popup inside the player.
In a music service, the magnifying glass opens the **Entire catalog** field on the service page.
In **Entire catalog**, type a query and press Enter. Focus moves to the results. Use the arrow keys to select a track.
If the service has category tabs, press Up from the first row, use Left or Right to select
**Tracks** and press Enter. Pressing Enter on a track starts it. In honeyamp this replaces
the service queue with the track list supplied by the service, starting at your selection.
If that list is already queued, honeyamp jumps to the track and keeps your edits.

To keep the current song playing, press `a` or right-click the track and choose **Add to queue**.
Press `i` to play it next if honeyamp handles playback. External players only allow adding to the
end of their queue.

If the service asks you to wait, press Enter in the search field after the wait to try again.
In the [popup](#the-popup), a service that supports catalog search receives the text so far
after a pause in typing. The delay is 180 ms, or 550 ms with **Data Saver** on in **Settings → Network**.

To [filter the current list](browsing.md#the-live-filter), press `/` or Command+F on macOS,
Ctrl+F on Windows and Linux. In a service list, press Tab to switch between the list and the
catalog without retyping your query. On the service's Home page, the field searches the catalog.
`honeyamp cmd filter slowdive` fills the same field. In a list, honeyamp matches the words locally.
In the catalog, press Enter to send them to the service.

In the main window, press comma then `f` to open the popup. Once the field has focus, those keys type `,f`.
Run `:search-popup` to open it. Running the command in the empty search field closes it.
The global shortcut and `honeyamp search-popup` open a separate window. Honeyamp requests the primary
display. On Wayland your desktop controls placement. For example, sway uses the display with keyboard focus.
With the [command line](cli.md#running-commands), `honeyamp cmd search slowdive` opens local results
in the popup. If you're browsing a music service, the same command opens the main window and sends
`slowdive` to that service for a catalog search.

## The popup

Type a query and use Down or Up to select a result. Press Esc or click outside to cancel.
The separate window also closes when it loses focus by default.

In honeyamp 0.6.0 or later with [Gamepad](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/gamepad#type-with-the-controller) 0.5.3 or later,
both search windows show your buttons for choosing results. If you typed with the controller,
click either stick to return to navigation first. The default **Play selection** button stays
inactive in search. To add a result to the queue, assign **Shortcut 1** to a button and set
the shortcut to `shift+enter`. Outside search the button also sends Shift+Enter,
which can replace the queue. Press a key on your keyboard to see keyboard shortcuts again.

You can still play or queue tracks from global search while a dialog or
[plugin panel](plugins.md#interactive-panels) is open in the main window.
If you try to open a result there, the popup keeps your query and explains why it can't open the result.
Esc closes global search and clears the query. To open the result, close the dialog or panel,
then type the query again in global search.

On Windows and Linux, the tables below assume the default Alt shortcuts.
If you chose Super (usually the Windows key), use it in place of Alt for Enter, O and the numbers 1 to 4.
If you chose Ctrl, use Ctrl+O but keep Alt+Enter and Alt+1 to 4. Ctrl+Enter still plays a song next.

See [local library results](#local-library-results) for shortcuts when searching your files.

### Music service results

To [start a station from a track](browsing.md#track-radio), select it and press Ctrl+Shift+Enter
or right-click it and choose **Start track radio**. These controls appear only in services that
support track radio.

In a service that supports [offline playback](browsing.md#listen-offline), press `,` then `f`
in the player or use the [desktop shortcut](#search). Click **Available offline** or press Tab
to search complete local copies. In a narrow window, the switch says **Offline**. It starts on
when you turn off network access in honeyamp. Type a title, artist or album. Enter replaces
the service queue with just the selected copy on this computer. Press Tab again to search the
service. If you assigned Tab to another action, click the switch.

If a copy expires or you clear the music cache, the results update without clearing your search.
If a track you selected disappears, the first remaining result takes its place. Check the title
before pressing Enter. To play offline copies, disconnect any [other device](playback.md#playback-on-another-device)
with the × button in the playback bar first.

Type `:source` in the empty popup. A check mark shows which source you're searching.
To switch, close any dialog or plugin panel in the main window first.
Select a service or **Local library**, press Enter and reopen search.
To see related actions, hold Command on macOS or Alt on Windows and Linux, even if you chose Ctrl.
If you chose Super, hold Super.

A service can choose what Enter and the alternate shortcut do for each result type.
For example, Enter may open an artist's profile and Alt+Enter may play their songs.
Check the labels at the bottom or right-click the result. Clicking a result or using
its number does the same as Enter. Your bindings stay the same in both popups.
Some services offer a link to a song in the browser. Opening it leaves playback in honeyamp unchanged.
For a station under **Radio**, Enter runs the action in the footer. To play the station,
open it in the service's own tab.

In online search, when honeyamp plays the music, Enter normally replaces that service's queue. The selected song
plays first, followed by songs from the artist's page when available. To keep the current song playing,
press Shift+Enter to append the track or Ctrl+Enter to play it next. Both shortcuts add to the active
queue, even if you're browsing a different service.

| Result | Default Enter action | Default Command+Enter or Alt+Enter action |
|---|---|---|
| Artist | Play popular tracks, or open the profile when using an external player | Open the profile if Enter plays tracks |
| Album | Play the album | Open the album on the artist profile when available |
| Track | Play the track | Open its page or, if unavailable, its album |
| Playlist | Play the playlist or open it on a browsing service | Play if supported |

**Play playlist** replaces the service queue when honeyamp handles playback.
Global search closes so you can keep working in the previous app.
To [restore the previous queue](browsing.md#the-queue), press `u` in the main window.
Shift+Enter appends the playable tracks to the active queue. Ctrl+Enter puts them next, in playlist order.
If you're listening to local music, both shortcuts add the songs to your local queue.
To open the playlist in the main window without playing it, press Command+O on macOS or Alt+O on Windows and Linux.

If the service only supports browsing, the label says **Open playlist**. Enter opens the page without playing it.
Command+Enter and Alt+Enter do nothing here.

When honeyamp controls [another device](playback.md#playback-on-another-device), the playback bar
shows a × button to disconnect. Enter starts the selected track, album or playlist on the device.
Shift+Enter adds a single track to the device's queue. Your paused queue in honeyamp stays intact.
You cannot insert a track next, queue a whole album or playlist, or send a track from a different service.

Press Command+1 on macOS or Alt+1 on Windows and Linux to open the selected result's album.
Use Command+2 or Alt+2 for the artist. These shortcuts require a link to the album or artist.

With **Data Saver** on in **Settings → Network**, the player requests only the first batch of matches in your collection.
The service decides which matches to send first. Other saved tracks can still appear in the catalog results.

### Local library results

Each section shows up to 20 results and highlights the matching text.
An empty search shows the current track followed by your most recently played albums.

Artist results show [artist pictures](browsing.md#artist-pictures) when available. Cached pictures appear with
the result, even offline. With the network on, a picture found while you search fades in over the cover.
The command `:artist-pictures off` (type `:` in the main window to open the [command palette](commands.md)) shows the
covers instead.

| macOS | Windows and Linux (default) | What it does |
|---|---|---|
| Enter | Enter | Play the selected result (see below) |
| Shift+Enter | Shift+Enter | Add it to the end of the queue |
| Ctrl+Enter | Ctrl+Enter | Play it next |
| Command+Enter or Option+Enter | Alt+Enter | Replace the queue with the song's album and play from the time shown beside the line. Without a time, play from the start of the song |
| Command+O | Alt+O | Show the result in the main window |
| Command+Shift+O | Ctrl+Shift+O | Open the folder for an album, track or lyric line in your file manager |
| Command+1 to 4 | Alt+1 to 4 | Show its album, artist, year or genre in the main window |
| Option+1 to 9 | Ctrl+1 to 9 | Play a numbered result. Count from 1 at the first fully visible result, skipping headings |
| Option+Shift+1 to 9 | Ctrl+Shift+1 to 9 | Add the numbered result to the queue |
| Down, Up, Ctrl+N, Ctrl+P, Ctrl+J, Ctrl+K | Same | Select the next or previous result |
| Page Down, Page Up | Same | Move one page through the results |
| Esc | Esc | Close the popup |

After opening a result or a related view in the library, press `g` then `b` to return to the item you left.

Hold Option on macOS or Ctrl on Windows and Linux to see the row numbers. The footer shows shortcuts for
the selected result. Right-click a result for its available actions and shortcuts.

If you scroll the highlighted result out of sight, Enter shortcuts and **Open folder** bring it back first.
Press the shortcut again to act on it. Clicking a result or using its number still works immediately.

Press ⌘C on macOS or Ctrl+C on Windows and Linux to copy selected text in the search field.
With no text selected, this copies the highlighted result. In **Lyrics**, you get just the matching line,
without a timestamp or track details.

To copy a title or line while keeping the query text selected, press Shift+F10 on the highlighted
result or right-click any result. Press the same copy shortcut or click the title at the top of the menu.
The highlight stays where it was.

Click a result or press Enter to replace the queue and close search. Inside the player, focus returns to the previous pane.
If you used the separate window, switch back to the player. Press `u` to restore the previous queue and playback position.
What plays depends on the result.

- an album: the album;
- a playlist: the whole playlist in its saved order;
- a track: its album, from that track;
- a lyric line: the track's album, from the start of that track;
- an artist: all of the artist's albums, oldest first.

Shift+Enter and Control+Enter queue a single track for a track or lyric line, the whole album for an album, and all
of the artist's albums for an artist. For a playlist, both shortcuts queue the whole list.

## Commands in the popup

Type `?` first to look up shortcuts by key or action. For example, try `?mute`. Backspace on an empty field returns to music search.

A `:` typed as the first character turns the popup into the [command palette](commands.md). You can also press
Command+Shift+P on macOS or Alt+Shift+P by default on Windows and Linux, even with text in the field. The palette
shows suggestions with their descriptions, shortcuts and current setting values. Tab or the arrows move through
the suggestions, and Enter runs the selected command. `open-folder` uses the main window’s selection.
To open a search result’s folder, use the shortcut in the results list.

- Commands that change playback, the volume, the queue or a setting (`next`, `volume 40`, `shuffle albums`,
  `lyrics-offset +0.2`, `launch-at-login on`…) run in place, and the popup closes. Shift+Enter runs the command and
  keeps the popup open for another one.
- Commands that move around the library or change what the window shows (`goto-playing`, `view Artists`, `filter`,
  `help`…) open the window first and run there. If a dialog or plugin panel is open there,
  navigation commands such as `:view Artists` fail immediately. Close the dialog or panel and try again.
- A command that cannot run says why in the popup, which stays open to correct it.
- Backspace on an empty line, over the `:`, goes back to searching. Esc closes the popup.

[Set close and quit shortcuts](configuration.md#close-and-quit-shortcuts) separately for
music search and the command line. In a separate window opened with `honeyamp search-popup`,
`close-window` closes only search. Inside the player, it closes the main window.

Only a `:` at the start counts: in `year:1997` or `genre:shoegaze` it is a [field filter](#field-filters).

## What matches

For a music service, the popup matches words in saved titles and subtitles. It ignores accents and tries
both Russian and US keyboard layouts when you type at least two letters. For example, `bjork` finds
Björk and `tkrf` finds Ёлка. The catalog receives your original query.

The following rules apply to the local library.

Letter case, diacritics and punctuation do not matter: `bjork` finds "Björk", `sigur ros` finds "Sigur Rós". Names
match word by word, in any order, and each word of the query must match:

- the beginning of a word: `souv` finds "Souvlaki";
- word beginnings in a row: `fcbjag` finds "Fake Can Be Just as Good", `halfli` finds "Half-Light";
- the inside of a word, for words of three letters or more: `head` finds "Radiohead";
- scattered letters, loosely, when nothing better matches.

A word of digits is a number and matches only the beginning of a number: `199` finds 1990 to 1999, `2020` never finds
"2016 2026".

Besides its name, an album matches by its artist, its year and its genres, and a track by its artist and album. A
track whose artist is not its album's artist, such as a guest or a track of a compilation, is found by its own artist.

**Wrong keyboard layout.** A query typed with the other layout active is read as typed on the right one, between US
QWERTY and Russian ЙЦУКЕН: `rbyj` finds "Кино".

**Transliteration.** Latin letters find Cyrillic names however they are romanised: `kino` finds "Кино", and `ya`,
`ja` and `ia` all stand for `я`, `kh` and `h` for `х`.

**Typos.** When a word matches nothing, it is corrected against the words of the library (one wrong letter in a
short word, two in a long one; two swapped letters count as one) and the search runs again. The search popup and the
live filter's field say what the query was corrected to.

Type a few words from a song into search. **Lyrics** lists matching lines from the version you would see during playback.
This includes
[cached LRCLIB lyrics](playback.md#lyrics-from-lrclib) for local tracks, even offline.
Searching never sends your query to LRCLIB. The search ignores case, diacritics and punctuation.
Right-click the lyrics during playback and choose **Use local lyrics** to search only that track's [files and tags](library.md#lyrics).
Choose **Use automatic lyrics** in the same menu to include cached versions again.
Turn on **Settings → Playback → Synced lyrics only** to hide untimed lines across your library
in search and the [tab filter](browsing.md#the-live-filter).
You can still find the track by title or artist.

### Field filters

In the command palette, use [`:dig`](commands.md#find-an-album-with-dig) to pick a local album. For example, `:dig 40 90s genre:rock` limits the search to the 1990s and 40 minutes or less.

Words of the form `field:value` narrow the results:

| Filter | Keeps |
|---|---|
| `year:1997` | the year 1997; `year:199` is the 1990s while you type |
| `year:1990-1999`, `year:1990s`, `year:1990-`, `year:-1999` | a range of years |
| `genre:shoegaze` | albums and tracks with that genre; a word of four letters or more may appear inside the genre: `genre:rock` finds "Post-Rock" and "Krautrock" |
| `artist:name` | items whose artist has words starting with these words |
| `album:title` | albums whose title has words starting with these words, and their tracks |

Put quotes around a value with spaces, as in `artist:"sigur ros"`. Inside quotes, type `\"` for a literal
quote and `\\` for a backslash. You can combine filters with each other and with free text.
For example, `year:1990s genre:"dream pop"` finds dream pop from the 1990s.

To find guest appearances, open **Albums** in the local library, press `/` and type an artist filter such as
`artist:"sigur ros"`. Press Enter to leave the field. Select an album and press Enter again to see which
tracks credit the artist. If a guest appears only in the track title, try their name without `artist:`.

## Order

Results come by how precisely they match: a whole field first, then a whole word, the beginning of a word, the inside
of a word, and last a loose guess. Within the same precision, a match in the name comes before one in another field.
Only then do your earlier choices and your play counts count: a result you chose for a similar query rises, and so do
albums and tracks you play often.

The usual order is albums, artists, tracks, playlists, then lyrics. An exact playlist name takes priority.
Otherwise, an exact artist or track name or a result you often pick for similar queries can move to the top.
Lyrics always come last.

Choices are remembered per query, including the queries a query begins with or continues (`lo` and `low` share what
was picked for `low`), and their weight halves every three weeks.
