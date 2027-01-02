# Browsing

The main window has the grid of covers in the middle, a panel on each side and the player bar at the bottom. The left
panel shows the playing track: its cover, its artists and album as links, and its lyrics. The right panel is the
queue. `,h` and `,l` hide and show the panels: `,` is the leader key, which starts the keys for switching parts of
the window on and off.

In the main window, type `:source`, choose **Local library** or a music service and press Enter.
Click the magnifying glass in the title bar to [search](search.md). It opens the search popup in your library
or **Entire catalog** in a service, where you can find songs you haven't saved. The ellipsis opens a menu with
**Search this view**, **Clear search**, **Add music folder…**, **Open config**, **Command palette**,
**Keyboard shortcuts** and **About honeyamp**. Menus show the current shortcut on the right where one is assigned.

Press `/` or choose **Search this view** to [filter the current view](#the-live-filter). Press Esc to clear the filter.
In a service list, press Enter to keep the matches and restore any buttons the field hid in a narrow window.

To [update saved music](#listen-offline), open **Offline** in the tabs at the top. If you're typing a list filter,
press Enter first. Then press F5 or click the circular arrow. This updates all saved music for that service,
even with a filter applied or Data Saver on.

## Views

The tabs at the top are the browse views. By default:

| View | Shows | Order |
|---|---|---|
| Albums | every album | by title |
| Artists | one tile per artist | artists by name; their albums by year |
| Years | one tile per year | newest year first; albums by artist |
| Genres | one tile per genre | genres by name; albums by artist |
| [Playlists](#playlists) | your saved playlists | tracks in the order you set |
| Recently added | every album | newest first, by the newest file of the album |
| Recently played | every album | last played first; albums never played at the end |

An album credited to two artists is in both artists' tiles, and an album with two genres is in both genres. Albums
without a year or genre come after the others.

If you're typing a filter, press Enter to keep the results and return to the grid.
Press `gv` to [choose from all tabs](keyboard.md#choosing-a-tab). Use ↑ and ↓ to move, Enter to switch and Esc to cancel.
Switching between album views keeps your filter. Click **More** to see hidden tabs. In a narrow window,
use the down arrow on the current tab instead.

* `gt` selects the next tab and `gT` the previous one. `3gt` selects the third tab and `3gT` goes back three tabs.
* Press Command+1 through Command+7 on macOS or Alt+1 through Alt+7 on Windows and Linux to select a tab by position.
  If you changed the [app modifier](configuration.md#keymap), use it in place of Alt.
* Jump to Albums with `ga`, Artists with `gr`, Years with `gy`, Genres with `gn`, Playlists with `gs`,
  Recently added with `gd` or Recently played with `gh`.
* Press `:` to open the [command palette](commands.md). Type `view` followed by a name or number and press Enter.

Use `:open-config` to [rename or replace views](configuration.md#views).
`gr` looks for Artists by name. If you rename Artists, `gr` opens the second album view, skipping Playlists.

honeyamp remembers the view and where you were in it for the next start.

## The grid and open albums

Use the arrows or `h`, `j`, `k` and `l` to move left, down, up and right.
Hold `j` or `k` to scroll through rows. Type `5j` to move down five rows.
As you scroll, the outline around the selected cover can slip past the edge. Release the key to see the full cover and its caption.
Press `gg` or `G` for the first or last tile. Ctrl+D and Ctrl+U move half a page down or up.
If the grid is sorted by album title, artist or genre, click a letter beside it to jump to that letter.

If you see numbered marks, click × on the selection bar or press Esc until the marks disappear.
Click an album or press Enter on its cover to open it below the row.
Press Down to reach its tracks. Use Left and Right to switch columns.
Down past the last track in a column takes you to the next row of covers. Press Up to return to the bottom track.
Up on the first track in a column reaches the artist, year and genre links under the title. Press Up again to return to the cover.
If the genres do not fit, expand `+N` to see the rest.

- Press Enter on a track to replace the queue and play the album from there.
- To play just one track, mark it with `v` and press Shift+Enter. Press `u` to restore the previous queue.
- Press `i` on a track or cover to play that track or album next. Press `a` to add it to the end of the queue.
- Press `p` or Shift+Enter with no marks to play the whole album, even with its cover closed.

In Artists, Years or Genres, select a group and press Enter. Press Down to reach its albums.
Left and Right move along a row. If there are more groups below, Down past the last row reaches them.
Click an album or press Enter to open it. Down then moves into its tracks. Esc closes one level at a time.

With no marks, Shift+Enter on a group replaces the queue with its albums and starts playback.
An artist's oldest album plays first. Years and genres use release date order.
With [marks](#selecting-several-albums-or-tracks), Shift+Enter plays only the selection.

Right-click a tile or a track for actions on that item. An album or track menu can play it, queue it next or at the
end, show its artist, or open its folder. A group menu can open the group or play its albums.

### Artist pictures

In your library, press `g` then `r` to open **Artists**. Each tile shows album covers until a photo fades in.

1. Open **⋯ → Settings → Network**. Turn on **Network access** and **Artist photos**.
2. Open **Settings → Plugins → Installed**. Under **Built in**, open **Artist Pictures**.
   Choose **Permissions**, review the sites and select **Allow and enable** if needed.
3. Close Settings. To save photos for offline listening, type [`:build-caches pictures`](commands.md#building-the-caches)
   in the library and press Enter. Downloads start immediately for all artists missing a photo.

If the final message reports failed lookups, run `:build-caches pictures` again. It skips saved photos.
The message gives a count without naming artists. If there are no failures and a tile still shows
covers, honeyamp found no photo or couldn't identify the artist. It checks again after 30 days.

Without a MusicBrainz artist ID, honeyamp sends the name to MusicBrainz and skips ambiguous matches.
If two artists share a name, check [`MUSICBRAINZ_ARTISTID` and `MUSICBRAINZ_ALBUMARTISTID`](library.md#tags)
in your files. After adding the correct ID in a tag editor, run `:rescan` and wait for it to finish.
Run `:build-caches pictures` again. A new ID gets a fresh lookup on Wikidata and Wikimedia Commons
without the 30-day wait.

[Saved photos](library.md#the-cache) work offline. With network access, honeyamp checks for updates after 180 days.
`:artist-pictures off` turns off **Artist photos**, stops lookups and hides photos in the grid and
[search popup](search.md#the-popup). Your choice survives a restart. Run `:artist-pictures on` to show saved photos again.

### Grid zoom

Zoom changes the size of covers in the library grid. Text and controls keep their size. The grid fits whole
columns across the window, so it may take several steps to see a change.

Hold Command on macOS or Ctrl on Windows and Linux. Press `=` to enlarge covers, `-` to shrink them
or `0` to reset to 100%. The range is 50% to 200%. You can also pinch on a supported trackpad.
On Windows and Linux, Ctrl+scroll works too.

## Selecting several albums or tracks

In Yandex Music, add tracks one at a time with `a`. In [the queue](#the-queue),
marks help you move or remove tracks. Enter starts at the first marked track and plays
through the queue, including unmarked songs. Esc clears the queue marks. Press Esc again
to return to the album.

In the local library, you can mark albums and tracks to play just those songs.

Press `v` to mark the album under the cursor. Move freely with the arrows or
`h`, `j`, `k`, `l` and press `v` again on each album you want. Marking the same
album twice removes it from the selection.

Press `v` on an artist, genre, year or other group to mark all its albums.
Albums already marked keep their place. If the entire group is marked, pressing
`v` removes all its albums, including any shared with other groups.
Open the group to mark individual albums.

Click an album or press Enter to open it. Press `j` or ↓ to reach the first track.
Press `v` on a track to add or remove it. If you marked the whole album,
pressing `v` on a track leaves that track out. Esc closes the album and
keeps your picks. Open another album to keep adding tracks. Marking a partly
selected cover with `v` puts the whole album at the position of its first pick.

Press `V` to start a range. While **Range** is visible, moving the cursor
includes everything between the starting point and the cursor. Press `V` again
to keep the range and move freely. Earlier marks stay selected.

With the mouse, ⌘-click on macOS or Ctrl-click on Windows and Linux toggles one
item. Shift-click adds a range from the highlighted item. If the highlight is still on the
cover, Shift-click the first track, then Shift-click the last.

Numbers on marked covers show the play order. Marking alone leaves the queue unchanged. A range adds new items in display
order, even if you selected it backwards. For example, mark track 8, then select
tracks 5 through 3 to play 8, 3, 4, 5.

- Press `a` to add the selection to the end of the queue or `i` to play it next.
  With track shuffle on, `a` shuffles the new tracks. Play and Play next keep your order without turning shuffle off.
- Press Shift+Enter or `p` to replace the queue and play just the selection.
- Right-click a marked item for the same actions. Right-clicking elsewhere in the grid clears the marks. Space still pauses or resumes playback.

Press Shift+Space or click the covers below the grid to see the full playing order.
Drag a row to the insertion line. Hold near the top or bottom to scroll. Esc cancels a drag.
You can also click a row or use ↑ and ↓ or `k` and `j`. Shift+↑ and Shift+↓ move that item. Press `x` to remove it
from the selection. These edits leave the current queue alone.

Marks stay in play order when you switch tabs, leave a group, edit the filter or
open a search result. In search, press ⌘+O on macOS or Alt+O by default on Windows and Linux
to show the result in the grid. Press `v` there to change its mark.
Esc closes the list, backs out of open albums and groups and clears the filter
before clearing the marks. Click × on the selection bar to clear them in one step.
Playing or queuing the selection leaves the cursor in place and clears the marks.

## Playlists

Type `:source` and choose **Local library**. Press `gs` to see the playlists saved on this computer,
including lists you saved while browsing a service in earlier builds.
To change a playlist in your account, [open the service](#edit-a-playlist-in-a-music-service) instead.

Each music source has its own saved queue. Switching sources leaves playback alone.
**Play next** and **Add to queue** change the queue you are listening to.
If you control [another device](playback.md#playback-on-another-device), disconnect with `:stop`
before you resume a saved queue.

**Running `:resume-library` in the local library drops missing tracks without a preview.** Connect all your drives first,
run `:rescan-library` and wait for the scan in the player bar to finish. Check your albums in the library.
A later scan can find missing files again, but you need to add them back to the queue yourself.

Type `:source`, choose **Local library** or an [enabled service](plugins.md#open-a-plugin) and press Enter.
Run `:resume-library` to continue its queue at the saved position. If you have no saved queue there,
play a track to start one.

If the saved track is unavailable or less than half the queue remains, honeyamp keeps the saved queue
intact. Your current music keeps playing and you can retry later.

Press `P` on an album cover to add the whole album. On a track row, `P` adds just that song.
If you [marked any items](#selecting-several-albums-or-tracks), even one, `P` uses the marks instead of the cursor.

**New playlist** starts selected. Press Enter, type a name and press Enter again to save your selection in it.
To add to an existing playlist, press ↓ to choose it and Enter to add the tracks in selection order, including duplicates.
You can also right-click an album or track and choose **Add to playlist…**. On a marked item this adds
all marked items. Right-clicking an unmarked item clears the marks and selects only that item.
Clicking a playlist saves immediately. Clicking the **Add to playlist** heading hides the outline.
The selected playlist stays shaded. To restore the outline without saving, press ↓ then ↑.
On the last playlist, ↓ moves to **Cancel** and ↑ takes you back.

With nothing marked, the first `P` brings a track or album you scrolled past back into view.
Press `P` again to choose a playlist. If you scroll past the highlighted playlist,
press ↓, ↑, `j`, `k`, Tab or Enter to bring it back into view. Release the key before moving
on. Once the playlist you want is highlighted, press Enter to add the tracks.

Press Esc to cancel. Marks you made with `v` before `P` stay in place.
If you move to another track or tab while the list loads, the picker stays closed.

To start with an empty playlist, press `,` then `n` in the grid. In the local **Playlists** tab, `n` alone also works.

For a smart playlist, [choose a rules plugin](plugins.md#smart-playlists) first. In the Local grid, press `,` then `n` and choose **Smart playlist**.
Enter a name and a value. Click a field or comparison to change it. All conditions in a group must match.
Choose **Add group** for an alternative. Wait for the match count and choose **Save**. To edit rules, right-click the cover and choose **Smart playlist**.
If a rule won't load, check that the plugin that saved it is still enabled and selected, then reopen the editor. If the rule still won't load, keep the playlist and create a separate one for new rules.

The Playlist Rules example stops updating a smart playlist when you manually add, move or remove tracks. To keep automatic updates, edit the conditions instead.

Press `gs` to open **Playlists**. With the default tab order, Command+5 on macOS or Alt+5 on Windows and Linux also works. Press Enter to open a playlist. The cursor stays on its cover.
Press `j` or ↓ to move to the first track.
Esc clears marks first. With no marks, Esc closes the playlist. Browsing leaves the queue alone.
Press `gp` to select the playing playlist's cover without changing whether it's open.

To share a playlist, select its cover in the library or service where you saved it.
Press ⌘⇧C on Mac or Ctrl+Shift+C on Windows and Linux.
You can also right-click the cover and choose **Copy playlist as ZIP**.
If **Copy ZIP** appears, click it or repeat the shortcut on the same cover. Paste into a folder.
If the clipboard fails, click **Show ZIP** to open the folder that holds the archive.
Extract the ZIP and open `Playlist.m3u8` to play the tracks in order, including repeats.
If a local file is missing, reconnect its drive and try again. All service tracks in one ZIP must
come from the same [enabled plugin](plugins.md#music-sources) with [MP3 downloads](library.md#yandex-music).
If another service is selected, type `:source` and choose **Local library** to copy a local playlist.
This keeps the service enabled. Playlists you created in a service stay there.

To copy just one track, move the cursor to its row and use the same shortcut.
To save a service track in your library instead, press ⌘⇧D on Mac or Ctrl+Shift+D on Windows and Linux.
If you have several music folders, choose one and press Enter. Esc cancels the choice.

With the cursor on the cover, press `M` or right-click it, then select **Choose cover…**.
Pick a JPEG or PNG up to 8 MiB and 4096 pixels per side. The player saves a copy.
**Remove custom cover** restores the latest image supplied by a plugin or, if there’s none, the album collage.

Press Enter on a track to play from there to the end, replacing the queue. If that row is in the copy now playing,
Enter jumps to it and keeps the queue. Each occurrence of a song counts separately. If you queued the playlist
twice, press `gq` to see which copy is playing. To keep the queue intact, select a track there and press Enter.

Press `p` to play the whole playlist. On the cover, press `a` to append the playlist or `i` to play it next.
On a track, `a` and `i` queue just that copy. If you marked tracks, Enter, `p`, `a` and `i` use the marks.
The **Play** button in the playlist header always plays the whole list.

Right-click a track or press `M`. Check the heading at the top of the menu before choosing **Remove from playlist**.
A row number and title mean only that copy will go, even if other tracks are marked. A count means the whole
selection will go. **Unmark** clears the mark on the indicated row. Esc closes the menu and keeps your marks.

- Drag a track to the insertion line to move it.
- On a local track, press `gca`, `gcr`, `gcy` or `gcn` to see its album, artist, year or genre. Press `gb` to return.
- Mark with `v` or select a range with `V`. Shift+↑ and Shift+↓ move a track or a continuous
  block in the playlist. Moves and removals are saved automatically. To change only the order of the marked tracks,
  press Shift+Space, use Shift+↑ or Shift+↓, then press Esc. Press Esc again to clear the marks.
- Press `x` to remove all marked tracks. To remove one copy, clear the marks with Esc if there are any.
  Move to the row with ↑ or ↓ and press `x`.
  If you scrolled that track out of view, the first press shows it. Press again to remove it. Undo a move or removal with
  Command+Z on macOS or Ctrl+Z elsewhere. This still works when the playlist is empty and its panel is visible below the cover.
- Press `r` or F2 on the cover or a track to rename the playlist. Type to replace the selected name.
  Enter saves and Esc cancels. Your marks stay in place. If you assigned F2 to another action, use `r`.
- Press `D` to delete the playlist. On a closed cover, `x`, Delete and Backspace also open the confirmation.
  Choose **Delete** and press Enter. Your music files stay in place.

See [playlist shortcuts](keyboard.md#local-playlists) for the difference between editing a playlist and its selection.

Turning off [playlists](configuration.md#library) hides the tab and keeps your lists.

## Links

Click the artist, year or genre under an album title to open its group, or select the link and press Enter.
If several views group your library that way, the first one opens. If you group by decade but have no Years view,
a year opens its decade. An artist with no album of their own opens a filter such as `artist:"Blue Sky"`.
Press `g` then `b` or Esc to go back.

The playing track also links to its artists and album. If the names don't fit, click the count beside them
to see every artist. For example, `+2` means two more names. Click a name or use Up, Down and Enter.
Esc closes the list.

In the bottom bar and mini player, opening the list takes a click. With just the keyboard, press Ctrl+H
in the main window to focus the left panel. Press `k` until you reach the artist row above the lyrics.
Use `h` and `l` to move between names and Enter to open one. Hidden names come into view as you select them.

Links to pages elsewhere, such as the artist on RateYourMusic or the lyrics on Genius, are small buttons under the
playing track in the left panel. You define them under [`[[links]]`](configuration.md#links) in the config, with the
track's artist, album artist, album, title, year or genre filled into the address; a click opens the page in the
browser. With the keyboard, the left panel's cursor reaches them after the links of the track: `l` or `j` gets there,
Enter opens the page. A link that needs a tag the track lacks is not shown. For example:

```toml
[[links]]
label = "Lyrics on Genius"
url = "https://genius.com/search?q={artist}%20{title}"
```

`gp` selects the playlist you started playback from. For music played outside a playlist, it selects the album or its group in the current view. If the filter hides it, `gp` clears the filter first.
Press `gP` to open the playlist or album and select the playing track.
`gA`, `gR`, `gY` and `gN` go to the playing album in Albums,
or to its artist, year or genre. Use `gca`, `gcr`, `gcy` and `gcn` for the item under the cursor. On a track in an
open album or the queue, `gcr` follows the first artist listed for that track. To pick another guest on the playing
track, use the links above the lyrics.

## Track lists in music services

Select a track and press `M` or Shift+F10 to open its menu. In a list, the menu
opens next to the selected row. If you scrolled that row out of view, the first press
brings it back. Press again to open the menu. Right-clicking opens it at the pointer.

If the page lists only tracks, choose **Track view**, then **Columns**.
With the keyboard, use ↑ or ↓ and press Enter for each choice.
You can also click **…** in the top bar and choose **Track view**. Honeyamp remembers your
choice for that service. Choose **List** for one column or **Follow plugin** to let the
service suggest a view. If it has no preference, you get a list.

The number of columns depends on the space between the sidebars. A narrow list still has
one column. With two or three columns, read across each row from left to right. New tracks
appear at the bottom. Changing the view keeps your selection and the order of the queue.
Album pages, cover grids, lists with other items and pages with sections keep their own layout.

Use the [arrow keys](keyboard.md#going-places-g) to select a track. Left and right stop at the
edges of a row. If the last row is short, ↓ lands on the last track in place of a missing cell.
Press Enter to play a track. A triangle appears beside the duration of the playing song.
The song also has a bold title and a shaded background. When you pause, the triangle changes to a pause icon.
The outline stays on your selection. Shift+L toggles the heart on the selected song, even if another song plays.

If the track has its own page, its menu includes **Open**.
Press `o` to open that page directly. Press Esc or `gb` to go back.

### Track radio

In a service that supports it, select a track in a list, album, playlist or queue and press
`W` or run `:track-wave`. After filtering a list with `/`, press Enter to leave the field,
select a track and press `W`. Use `W` on a track in **Entire catalog** too.
In the queue, clear any marks with Esc before choosing a track.
In the [search popup](search.md#music-service-results) inside the player or on the desktop,
press Ctrl+Shift+Enter instead. You can also right-click the track and choose **Start track radio**.
To use the playing track, right-click its title in the player bar or press `W` in lyrics.

The service replaces the queue with its recommendations. The first song can be the one you picked.
If you chose the playing or paused track, it keeps its position. Recommendations replace
the rest of the queue.
A failed start leaves the queue alone. To leave the station, play a different album or track.
Track radio needs network access. Local files and offline results do not offer it.

### Listen offline

While connected, open [Settings → Plugins](plugins.md#open-a-plugin). Select your service
or install it from **Find plugins**. Sign in if asked and choose **Open service**.
Offline playback requires honeyamp 0.6.0 or a [development build](getting-started.md#development-builds).
[Yandex Music](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/yandex-music#listen-offline)
supports downloads with plugin 0.6.0-beta.33 or later. For other plugins, check the plugin's guide.
The **Offline** tab means the service allows offline playback for your account.
Right-click a song. **Keep offline** means you can save it beyond the ordinary cache.
To return to it without internet, type `:source`, select the service and press Enter.
Open **Offline**.

Some services only let you replay complete songs in the [music cache](configuration.md#clear-streamed-music-and-covers).
Play a song through while connected, then check **Offline**. Clearing the cache or making room
for new songs can remove these copies. Use **Keep offline** when available to protect a song
from cache cleanup.

You can play a saved track directly from its online album or playlist.
If the service identifies it as the same recording and the copy is still valid,
honeyamp plays it without downloading the audio again. To listen without a connection,
start playback in **Offline**.

Before a trip, connect to the internet and open the main **Offline** list.
If you've used **Keep offline**, press F5 or click the circular arrow beside the filter
to **Update offline music**. The service checks your account and decides whether to extend access.
Honeyamp can't show how many days are left. Even saving a song again can't guarantee
it will play for the whole trip.

[Daily update checks](getting-started.md#check-for-updates) never install anything.
Updating honeyamp leaves installed service plugins in place.
Updating a service plugin makes its previous downloads unavailable. Install plugin updates before
downloading music for a trip. Choose **Keep offline** again for each album, playlist or song
you want. **Update offline music** cannot recover downloads from a previous plugin version.

**Save without changing playback**

- To save an album from **Recently played**, use the arrows to highlight a song.
  Press `g`, then `c`, then `a`.
  On the album page, press Shift+D or click **Keep offline** beside **Shuffle**.
  Inside a playlist the same controls save the whole playlist.
- To save one item, press `d` on the highlighted track, album or playlist, or right-click
  and choose **Keep offline**.

The playback bar counts downloaded tracks, then shows when honeyamp saves covers or looks up lyrics.
You can play the music while the lyrics load. Click the progress indicator to stop.
Completed tracks stay available. Choose **Resume download** on the album or playlist to continue.
To retry a single song, select it in the service and press `d`.
If the item never appeared in **Offline**, reconnect and choose **Keep offline** again.

**Check your downloads**

Open **Offline** and look for the **Album** or **Playlist** label and the track count.
The count includes songs that can disappear when the cache fills up. Check protection
one item at a time. Open the album or playlist in its online tab. **Saved offline** means
all its tracks are protected from cache cleanup. **Resume download** means some still need saving.
For a song you saved on its own, right-click it in **Offline** and look for **Remove from offline**.
Press Enter on an album or playlist in **Offline** to check its tracks without playing them.
Dimmed songs are unavailable. A blank duration means the length is unknown.
Press Esc to return to **Offline**, even if you reconnected while the list was open.

**Update offline music** retries missing downloads and checks all saved songs without changing
the queue. It replaces expired downloads. Valid files keep their original expiry dates
even if the service extends access for your account.
To stop, click the square that replaces the circular arrow or click the progress indicator.
Open the album or playlist to see messages below individual tracks.
**File exceeds 256 MiB** and **No copy available to save** mean the current file cannot
be saved. You can listen online in another tab of the service. When the service offers
a smaller file or allows saving, choose **Update offline music** to try again.

Saved covers appear in **Offline**, search and the queue. When you reconnect, honeyamp tries
to fill gaps even for older tracks in the music cache. The service can limit how long a cover stays available.

With [LRCLIB lyrics lookup](playback.md#lyrics-from-lrclib) enabled, **Keep offline** saves any lyrics it finds.
This includes songs in albums and playlists you save. Playing a song in **Offline** uses lyrics already
on your computer. To fill gaps in saved songs, reconnect or choose **Update offline music**.
You can still play a song if the service has no cover or LRCLIB has no match.

When you reconnect, honeyamp resumes downloads, including ones you stopped, and checks saved playlists for new songs.
It skips restricted files until their details change, for example the format or bitrate.
If the connection drops during an update, the previous list stays available.

Before switching to mobile data, stop any active download in the playback bar.
Turn on **Settings → Network → Data Saver** before reconnecting to prevent automatic downloads.
Honeyamp still checks access but waits to fetch missing covers and lyrics for your downloads.
A manual update still fetches playlist changes, covers and lyrics and retries missing
songs, including restricted ones.

**Play a saved list**

Start a new list with **Play** or press Enter on a song. This replaces the queue with the
available songs. If some are missing, confirm
the count or press Esc to keep your queue. If a copy expires during confirmation, choose
**Play** again to see the new count. Play the list again to include restored songs.

To start at a particular track, press `/` in the saved list, type its title and press
Shift+Enter. Confirm the count if asked. The queue includes available tracks hidden by the filter.
If you select a missing song and confirm, playback starts at the next available one or wraps
to the first.

Click another track in the same list or select it and press Enter to jump to it in the queue.
This keeps your edits and shuffle order. If the available tracks change, honeyamp starts a new queue.

If a copy expires after it joins the queue, playback pauses when it reaches that song.
Losing access during a song also pauses playback. The player keeps your queue and position.
It never switches to streaming. Press `]` to skip a song or stay on it and reconnect.

- If **Unavailable offline** replaces the list, press F5 or click **Try again**.
  If access is still denied, open your account on the service's website. Check the
  account name and its offline permissions.
- If the list opens, look for the song in **Offline**, including inside saved albums
  and playlists. An expired copy you chose to keep stays listed as **Unavailable offline**.
  Choose **Update offline music**. If a row is still dimmed without an explanation,
  check whether the service still offers that song. Saving a different version
  won't restore the one in your queue.
- If the song is missing even from saved albums and playlists, its only copy may have
  expired in the ordinary cache. Find the same track in the service and choose **Keep offline**
  if offered. This leaves your queue intact.

Press `,` then `f`, choose [Available offline](search.md#music-service-results) and look for the song.
Once it appears, press Esc to close search and Space to resume at the saved position.

If the song is missing and its menu in the online tab offers neither **Keep offline**
nor **Remove from offline**, check the service's website before starting over.
Some services allow only caching. To cache a song again, play it through online.
Starting it in another tab replaces your queue and starts the song from the beginning.
Press `u` outside text fields to undo the replacement and return to the paused queue.

To like a song or add it to a playlist, connect and open the song in another tab of the service.
Press `L` to like it or `P` to pick a playlist. The player does not queue offline edits.

Choose **Remove from offline** in the item menu to stop keeping a copy.
If a playlist is updating, honeyamp removes it when the update finishes.
Tracks kept by another album or playlist stay on disk. A track can still appear in **Offline** while a complete copy
remains in the ordinary cache. **Settings → Network** shows separate sizes for the cache and
the downloads you chose to keep.

To sign out, open **Settings → Plugins → Installed**, choose the service and select **Sign out**.
If you have saved downloads, **Cancel** is selected first. You can check your choices and press Esc
to stay signed in.

- **Keep copies** saves only tracks you marked **Keep offline**, including those in saved albums
  and playlists. These items have **Remove from offline** in their menus. To play them again, sign
  in online with the same account before updating the plugin.
- **Remove copies** signs you out and deletes the downloads. If this is the only action besides
  **Cancel**, the service doesn't currently allow you to keep them.

Signing out always clears the service's ordinary music cache. Files you exported to **Local**
stay in your music folders.

If offline access expires while you're deciding, choose **Close**. You're still signed in.
Reconnect and open the service online. The player requests access again. If **Offline** lists
your downloads, you can also choose **Update offline music** there to repeat the request.
Return to **Sign out** and check for **Keep copies** before you confirm.

### Edit a playlist in a music service

Select a track in the service. Press `P` or open the track menu with `M` or a right-click
and choose **Add to playlist…**. You only see playlists you can edit in that account.
If the list is empty, create a playlist in the service's app or on its website, then reopen the picker.
If the plugin doesn't offer this action on the track, the menu item and shortcut are unavailable.
The service can still edit playlists when [local playlists](configuration.md#library) are off.

- To add the track, select a playlist and press Enter or click its name.
  **Load more playlists** shows more choices. Esc closes the list without adding the track.
- To remove one copy, open the playlist in the service and select that copy.
  Choose **Remove from this playlist…**, check the playlist name and choose **Remove**.
  The dialog starts on **Cancel**. Press → then Enter to confirm with the keyboard.

These actions change the playlist in your account. The queue stays as it was.
If the service doesn't confirm the change, run `:sync` to refresh your collection.
Reopen the playlist and check whether the edit went through before trying again.
If the service limits requests, wait before trying again.

## The live filter

In a music service, press `/`, Command+F on macOS or Ctrl+F on Windows and Linux.
Type words from the title or the line below it in any order. The service chooses what appears
there, often the artist or album. Matches appear as honeyamp loads the list.
For example, `bjork` finds Björk. If you type at least two letters, the filter also tries the same
keys on the other keyboard layout, Russian or US English.

The number beside the match count shows how many tracks honeyamp has checked. When only
the match count remains, the search is complete. **Try again** means results are incomplete.
**No results** means the search finished without a match.

While typing, use Down for the next match in reading order and Up for the previous one.
Press Shift+Enter to play the highlighted match and move the keyboard to the list.
This works for tracks and for albums, artists and playlists the service lets you play
from the list. To check, press Enter, then `M` and look for a play action.
Esc closes the menu. If playback is unavailable, Shift+Enter leaves the filter and queue alone.

Playing a whole album or playlist replaces the queue with its tracks. Choosing an artist
replaces it with the tracks the service features on the artist's page.
You can play a match while the list loads. Honeyamp normally replaces the queue with
the album, playlist or liked tracks in the original order, including tracks the filter hid.
If the service supplies the full order up front, more liked tracks join the queue as
you listen. Otherwise honeyamp loads the rest before starting. Neither case requires
you to scroll, even with Data Saver on.

Honeyamp keeps queue edits if you pick a stream already queued from that list.
For example, with shuffle off, move the second A in A B A C down one row with
Shift+Down. Playing the second A from the original list now starts at the end of
A B C A. This shortcut to a queued copy works only for streams. Playing a local file
from the list starts a new queue.

The queue doesn't label identical copies. To choose by what plays next, press Enter
to leave the field, then `gq`. In [the queue](#the-queue), select the row before the song
you want next and press Enter. An external device manages its own queue.

Press Enter to move to the results without playing anything. Use the arrows to move
between rows and columns. Press Enter again to play the selected track. Press `/` to edit
the same filter. Esc clears it and returns you to your place in the list.

If the next page fails to load, you can still filter the tracks you have. Click **Try again**
or press Enter in the field to retry the page and move to the results. Once there, Enter plays
the selected track. If there are no matches yet, Enter retries the failed page.
If a track or album fails to open, press F5 or click **Try again** in the notification.

To [search the catalog](search.md), press Tab in the field or click **Entire catalog**.
In a narrow window, the buttons read **List** and **Catalog**. Tab only switches where
to search. Press Enter to submit or Tab again to return to the list with the same words.
On the Home tab, you always search the catalog. If the player asks you to shorten your
search when you switch categories, edit the words and try again. Your results stay in place.

If the first page is too large to load and the service offers catalog search, press `/` on the
error page. This opens **Entire catalog** directly. Type a track or album name and press Enter.

Once the filter has loaded all your liked tracks, honeyamp can reuse their titles, artists
and track lengths for up to a day, even after a restart. The service supplies the current list
and its order. If any tracks are missing from the cache, the filter loads more pages. The cache for this filter
stores no audio or cover links, so some rows may appear without artwork.

### Local library

`/`, Command+F on macOS, Ctrl+F on Windows and Linux, or **Search this view** in the title-bar ellipsis opens
the filter field. As you type, the view keeps only what
matches, each tile whole. An album matches when its title, artist, year or a genre, a track title, a track's own
artist or a line of its lyrics matches; a group matches by its name or by any of its albums. Matching follows the
rules of [search](search.md#what-matches): letter case, diacritics and punctuation do not matter, typos are corrected,
a query typed in the wrong keyboard layout or in Latin letters for a Cyrillic name still finds it, and `year:`,
`genre:`, `artist:` and `album:` narrow the results. The field shows how many tiles match.

Press `:` in the grid to open the [command palette](commands.md).
Matches in an album title or group name come before matches inside it. In Artists, for example,
`radio` finds Radiohead before artists with a track called "Radio".
`:filter-order view` keeps the order of the view instead; `:filter-order` switches back,
and the choice is kept. An open album shows matching details under its title, such as `year 1993` or `genre Shoegaze`.
A quotation mark beside a track means its lyrics match. A dot means only its title or artist matches.

In the field:

| Key | What it does |
|---|---|
| Enter | Keep the filter and move to the highlighted result. Nothing opens. |
| Shift+Enter | Play the highlighted album or playlist from the start, or all albums for the selected artist, year or genre. This replaces the queue and ignores items marked with `v`. |
| Esc | Remove the filter. |
| Down, Up (Control+N, Control+P) | Select the next or previous match. |
| Command+Enter on macOS, Alt+Enter on Windows and Linux | Start at the first matching lyric line in the highlighted album or group. |

If you set the [app modifier](configuration.md#keymap) to Super, use Super+Enter.
Super is usually the Windows key. If you chose Ctrl, keep using Alt+Enter.
The player queues the matching song's album and starts at that song. For lyrics without timestamps, it starts
at the beginning of the song. If only the title or tags match, the queue stays as it is.

To pick a specific song in **Albums**, press Enter to leave the field. If you have marked items with `v`,
press Shift+Space and remove each with `x`, or click × on the selection bar to clear them all.
Press Enter to open the album and use the arrows to select a track.

* Press Enter to replace the queue with the album and start at the selected track.
* Press Command+Enter on macOS or Alt+Enter on Windows and Linux to start at that track's matching line.
  If you chose Super, use Super+Enter. With a track selected, this plays it from the start if no timed line matches.
* To play only that track, mark it with `v` and press Shift+Enter.

Use `:filter-next` and `:filter-previous` to move between matches. If an album is open, press Esc to close it,
then Esc again to clear the filter. To clear it immediately, click **×** at the left of the field, choose **Clear search**
in the title-bar menu (…), or run `:filter-clear`.

## Moving between areas

The keyboard is in one area at a time: the grid, the queue or the left panel. The arrow keys and `hjkl` stay in that area. Switching areas clears the marks you made with `v`.

A click hides the keyboard cursor. The open album keeps its outline. Press `j` to move to its first track.
Using the slider or speaker hides the keyboard cursor but keeps your selection and marks. Enter still acts on
the selected item if it's in view. Press `zz` to check the selection first. Playback keys and the
[side mouse buttons](playback.md#playing-and-the-queue) keep the outline as it was.

Arrow keys, `h`, `j`, `k`, `l` and Tab show the cursor and move it. If you scrolled it out of view,
press once to bring it back, then again to move. Press `ga` to show the cursor in Albums.

| Key | Goes to |
|---|---|
| Control+H, Control+L | Focus the left panel or the queue. Open it if hidden. Use Control on every system. |
| Control+J, Control+K | The grid |
| Tab, Shift+Tab | The next or previous area |
| Esc | Return to the grid. If you marked queue items with `v`, clear the marks first. |
| `gq` | The queue, at the playing track |
| `gp` | The playing playlist or album |
| `gl` | The lyrics, at the line sung now |
| `zz` | Show the cursor and scroll to it |

In a narrow window, a panel can cover the grid. The keyboard then controls the visible panel.
Press comma then `h` to toggle [full-screen lyrics](playback.md#lyrics). Press comma then `l` to switch to the queue.
Esc closes the panel. If you marked tracks or selected a track link, press Esc twice.
Switching views, following a library link, filtering or jumping to the playing album also brings the grid back.

If you opened full-screen lyrics with `f`, you can open the queue underneath with `,l`.
Press `f` again or Esc to reveal the queue. Choose a track with ↑ or ↓ and press Enter to play it.

With a track loaded and the left panel open, narrow the window until the panel no longer fits.
Lyrics fill the window unless you're typing, controlling the queue or have items marked in the grid.
To keep the grid visible, close the left panel first with comma then `h`.
Widen the window to return to the same area and keep your selected lyric line.
Press Esc instead to close lyrics and clear that selection.

Right-click a synced lyric line to seek to it, adjust lyric timing or switch full-screen lyrics.

## The queue

Press `gq` to open the queue at the playing track. Ctrl+L moves focus to the queue.
Use ↓ or `j` to move down and ↑ or `k` to move up. The cursor skips disc headings.
If the queue is empty, press Enter or click **Browse library** to return to the grid.

Each time you play or queue a playlist, its tracks appear together under the playlist name. Editing the saved playlist leaves the queue unchanged.

Whole albums start folded. The playing album and albums with only some tracks queued start open.
Click the arrow or the space
beside the album details to show or hide the tracks. With nothing marked, Enter on a header does the same.
Press ← or `h` on a track to fold its album. Albums with individually marked tracks stay open.
A folded playing album shows the current song. Click its title to find that track in the library.

Click an album cover, title, artist or year in the queue to open it in the library. Click the playing song's
title in the queue header, left panel or bottom bar to find its row in the album. Click the cover in the
bottom bar to open full-screen lyrics.

**Undo one action.** Outside text fields, press `u`, ⌘Z on macOS or Ctrl+Z on Windows and Linux.
You can also run `:undo` from the command palette. The queue's right-click menu has no Undo item.
If you started another album by mistake or picked a different song, the previous queue returns at the
position you left, paused if it was paused. Undoing an addition, move, removal or clear restores the queue
without rewinding a song that kept playing. Volume, pause, seeking and skipping tracks leave this step
available. Quitting discards it.

With nothing marked, Enter on a track plays it and `dd`, `x` or Delete removes the entry under the cursor; `,c` clears the queue. More in
[Playback](playback.md#playing-and-the-queue).

Press `v` to mark or unmark a row. With the mouse, use ⌘-click on macOS or Ctrl-click on Windows and Linux.
Mark an album or playlist header to select all its tracks. You can mix headers and individual tracks.

- **Mouse.** Mark the first row, then Shift-click the last while both are visible. If the first row
  already has the keyboard outline, just Shift-click the last. Marked rows stay shaded when the outline fades.
  For a longer range, scroll until the last row you clicked is near the top but still visible.
  Shift-click farther down and repeat to add more tracks.
- **Keyboard.** On the first row, press `V`. Use ↑ and ↓ or `k` and `j` to extend the range.
  Press `V` again to keep the marks and move freely. Track ranges open each album so you can stop on any track.
- **Switch to the keyboard.** After a Shift-click, press `V` to start a new range at that
  row. Use the arrows to extend or shrink it. Earlier marks stay selected.

Enter plays from the topmost marked track (the first song of a marked album), even with shuffle on. It keeps the queue.
`x`, `dd` or Delete removes all marked entries, even if the cursor is elsewhere. Removing the playing track
advances to the next surviving song. Shift+↑ or Shift+↓ moves the selection only
if it forms one continuous block of tracks and shuffle is off.
Dragging is disabled while items are marked. Right-click a marked item for the
same actions, or outside the selection to act on a single item. Playing or removing clears the marks.
Moving keeps them, so you can move the same block again. Esc clears the marks.
If you remove the track under the cursor, the cursor moves to the next surviving track, or the previous one at the end.
Removing whole albums works the same way with album headers.

In the main window press `:` to open the command palette, type `shuffle off` and press Enter.
Drag a track or album header to the insertion line. Unfold an album
to drop a track between its songs. Hold near the top or bottom to scroll. Press Esc or drop outside the queue to cancel.

Dragging keeps keyboard focus where it was. To remove an item with the mouse, right-click it and choose **Remove from queue**.
To use Delete, focus the queue first with `g` then `q` or Ctrl+L. The keyboard outline follows the item you drag.
With nothing marked, Delete removes the outlined item. Without that outline, Delete acts in the area that has focus.

Moving the playing track keeps your place in the song. Playback continues in the new order.
Move a song above the playing track to skip it, or move an earlier song below it to hear it again.

You can also press Shift+↑ or Shift+↓, or right-click and choose **Move up** or **Move down**.
Press ↑ from the first song to reach its album header. Shift+↑ or Shift+↓ on that header moves the whole album past its neighbor. Several adjacent marked headers move together.
A track or a mix of headers and tracks moves by one song, even across the edge of a folded album.

Right-click a queue entry to play it, show its album, open its folder or remove it. Right-click the queue panel
background to go to the playing track, add a random album or clear the queue.
