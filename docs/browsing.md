# Browsing

The main window has the grid of covers in the middle, a panel on each side and the player bar at the bottom. The left
panel shows the playing track: its cover, its artists and album as links, and its lyrics. The right panel is the
queue. `,h` and `,l` hide and show the panels: `,` is the leader key, which starts the keys for switching parts of
the window on and off.

Click the magnifying glass in the title bar to [search the library](search.md). The ellipsis opens a menu with
**Filter this view**, **Clear filter**, **Add music folder…**, **Open config**, **Command palette**,
**Keyboard shortcuts** and **About honeyamp**. Menus show the current shortcut on the right where one is assigned.

## Views

The tabs at the top are the browse views. By default:

| View | Shows | Order |
|---|---|---|
| Albums | every album | by title |
| Artists | one tile per artist | artists by name; their albums by year |
| Years | one tile per year | newest year first; albums by artist |
| Genres | one tile per genre | genres by name; albums by artist |
| Recently added | every album | newest first, by the newest file of the album |
| Recently played | every album | last played first; albums never played at the end |

An album credited to two artists is in both artists' tiles, and an album with two genres is in both genres. Albums
without a year or genre come after the others.

Switch views with `gt` and `gT` (next and previous), Command+1 to 6 on macOS or Alt+1 to 6 by default on Windows
and Linux, a letter after `g`
(`ga` Albums, `gr` Artists, `gy` Years, `gn` Genres, `gd` Recently added, `gh` Recently played), or `:view` with a
name or number (`:` opens the [command palette](commands.md) in the main window). The views can be changed or
replaced in the [config file](configuration.md#views) (`:open-config` opens it); `g` and a letter
then reach the view at that place.

`3gt` selects the third view, while `3gT` goes back three views.

honeyamp remembers the view and where you were in it for the next start.

## The grid and open albums

Move with `h` `j` `k` `l` or the arrows, `gg` and `G` for the first and last tile, Control+D and Control+U for half a
page. A count repeats a move: `5j`. In views sorted by a name (albums by title or artist, artists, genres) a strip of
letters beside the grid jumps to a letter when clicked.

Click an album, or press Enter on it outside range selection, to open a panel under its row with the cover, the track list, and a line under the
title with the artist, the year, the genres, the number of tracks and the length. Genres that do not fit fold into a
`+N` chip. The cursor steps down from the tile into the panel: onto the links under the title, then the tracks. In
the panel:

- Enter on a track plays the album from that track;
- `p` or Shift+Enter plays the whole album;
- `i` plays the album, or the track under the cursor, next; `a` adds it to the end of the queue.

A group tile (an artist, a year, a genre) shows a few of its covers. Enter opens it into a row of its albums; Enter
on one of them opens it below. Shift+Enter on a group tile plays all of its albums: an artist's oldest first, a
year's or a genre's by release date.

Esc closes what is open, one step at a time. On a closed album tile, `p` or Shift+Enter plays the whole album
without opening it.

Right-click a tile or a track for actions on that item. An album or track menu can play it, queue it next or at the
end, show its artist, or open its folder. A group menu can open the group or play its albums.

### Artist pictures

In a view that groups by artist, an artist's tile shows a photo of the artist instead of their covers, when one can be
found, while the [network](configuration.md#network) is on. honeyamp looks for the pictures of the artists on screen
first, in the background: by the artist's MusicBrainz ID it finds the artist on Wikidata and the picture there on
Wikimedia Commons. An artist without an ID (a library not tagged with MusicBrainz) is first looked up on MusicBrainz
by name, and only a single, unambiguous match is taken: two artists of the same name get no picture rather than the
wrong one. The photo fades in over the covers, cropped to a square from its upper part, where faces are.

Pictures are kept in honeyamp's cache ([The cache](library.md#the-cache)) and shown from there, also with the network
off; they are looked up again after half a year. An artist without a picture keeps the tile of covers and is looked up
again after a month. MusicBrainz is asked at most once a second.

`:artist-pictures off` turns the pictures off: the tiles go back to the covers at once, the
[search popup](search.md#the-popup) shows covers for artists too, and honeyamp looks up no picture, also not for
[`build-caches`](commands.md#building-the-caches). The pictures already in the cache stay on disk, and come back with
`:artist-pictures on`. honeyamp remembers the choice across restarts; `appearance.artist_pictures` in the
[config](configuration.md#appearance) only sets it until you first switch.

On macOS, pinch on the trackpad to zoom. On Windows and Linux, pinch on a supported trackpad or use Ctrl+scroll.
The [app modifier](keyboard.md) with `=` or `-` changes zoom in 10% steps, from 50% to 200%, and with `0` resets
it to 100%. Ctrl with those keys also works on Windows and Linux. Zoom scales the whole interface.

## Selecting several albums or tracks

Move to the first album and press `v`. Use the arrows or `h`, `j`, `k`, `l` to extend
the selection in either direction, including every item between the two ends. You can also Shift-click the last album from your
current position. In a grouped view, open a group first and move down to its albums.
To select tracks, move down into one open album’s track list before pressing `v`.

- Press `a` to add the selection to the end of the queue or `i` to play it next.
- Press Enter, Shift+Enter or `p` to replace the queue and play just the selection.
- Right-click a selected item for the same actions. Space still pauses or resumes playback.

Even with just one item in the selection bar, Enter plays it. Playing or queuing the selection clears it and leaves the cursor in place. Press Esc or `v` to cancel.
Changing the view or filter also clears the selection.

## Links

The artist, year and genres under an album's title, and the artists and album of the playing track in the left panel,
are links. Following one (click, or Enter with the cursor on it) switches to the view of that kind with that group
open, in the first view that groups that way (a year without a Years view opens its decade, when a view groups by
decade). An artist who has no albums of their own, such as a guest on a track, opens the filter for
`artist:Name` instead. `gb` or Esc goes back to where you were.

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

`gp` selects the playing album in the current view. `gA`, `gR`, `gY` and `gN` go to the playing album in Albums,
or to its artist, year or genre. Use `gca`, `gcr`, `gcy` and `gcn` for the item under the cursor. On a track in an
open album or the queue, `gcr` follows that track's artist, including a guest artist on a compilation.

## The live filter

`/`, Command+F on macOS, Ctrl+F on Windows and Linux, or **Filter this view** in the title-bar ellipsis opens
the filter field. As you type, the view keeps only what
matches, each tile whole. An album matches when its title, artist, year or a genre, a track title, a track's own
artist or a line of its lyrics matches; a group matches by its name or by any of its albums. Matching follows the
rules of [search](search.md#what-matches): letter case, diacritics and punctuation do not matter, typos are corrected,
a query typed in the wrong keyboard layout or in Latin letters for a Cyrillic name still finds it, and `year:`,
`genre:`, `artist:` and `album:` narrow the results. The field shows how many tiles match.

The best matches come first. `:filter-order view` keeps the order of the view instead; `:filter-order` switches back,
and the choice is kept. An open album shows why it matched: small chips under the title (`artist`, `year 1993`,
`genre Shoegaze`) and a mark on each matching track.

In the field:

| Key | What it does |
|---|---|
| Enter | Keep the filter and go to the grid, at the first match. Nothing opens. |
| Esc | Remove the filter. |
| Down, Up (Control+N, Control+P) | Select the next or previous match. |
| Command+Enter (macOS), Alt+Enter (default on Windows and Linux, also with Ctrl as the app modifier) | Play from the matching lyric line. |

The palette commands `filter-next` and `filter-previous` move between matches. Esc in the grid closes what is open
first, then removes the filter. Choose **Clear filter** in the title-bar ellipsis or run `:filter-clear` to remove it
at once.

## Moving between areas

The keyboard is in one area at a time: the grid, the queue or the left panel. The arrow keys and `hjkl` stay in that area. Switching areas clears a range selection.

| Key | Goes to |
|---|---|
| Control+H, Control+L | The left panel, the right panel (Control on every system) |
| Control+J, Control+K | The grid |
| Tab, Shift+Tab | The next or previous area |
| Esc | Back to the grid, from a panel |
| `gq` | The queue, at the playing track |
| `gl` | The lyrics, at the line sung now |
| `zz` | Scroll back to the cursor |

When the window is too narrow for a side panel next to the grid, the panel takes the grid's place, and the keyboard
with it, however it was opened. The left panel then becomes the [full-screen lyrics](playback.md#lyrics), with the
cover and the track at the top; the queue shows as it does beside the grid. Esc, the panel's toggle or its key
(Control+H, `,h`) brings the grid back, and so does anything that shows something of the grid: `gp`, `gA` and the
other `g` keys to the playing album, a link followed, a view switched to, the filter.

Narrowing the window while the left panel is open beside the grid turns the panel into the full-screen lyrics;
widening it again puts the panel back beside the grid, with the keyboard where it was.

Right-click a synced lyric line to seek to it, adjust lyric timing or switch full-screen lyrics.

## The queue

The queue panel lists the albums that will play, each with its tracks. An album queued whole is folded into one row
(its cover, title, artist, number of tracks and length), except the album that is playing, which always shows its
tracks. Enter or a click unfolds it. An album queued in part always shows its tracks.

Enter on a track plays it. `dd`, `x` or Delete removes the entry under the cursor; `,c` clears the queue. More in
[Playback](playback.md#playing-and-the-queue).

Queue reordering is available in builds after 0.2.0. Turn shuffle off (`:shuffle off`), then drag an upcoming
track or the header of an entirely upcoming album to the line where you want it to play. Unfold an
album to drop a track between its songs. Hold near the top or bottom to scroll. Press Esc or drop outside the
queue to cancel. The playing track and earlier tracks stay in place.

You can also press Shift+↑ or Shift+↓, or right-click and choose **Move up** or **Move down**. A track moves
by one song even across the edge of a folded album. An album header moves the whole block past the next or previous block.

Right-click a queue entry to play it, show its album, open its folder or remove it. Right-click the queue panel
background to go to the playing track, add a random album or clear the queue.
