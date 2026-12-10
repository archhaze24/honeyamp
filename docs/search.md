# Search

The search popup finds albums, artists, tracks and lyric lines in the whole library, from any application.
Option+Space on macOS, Ctrl+Alt+Space on GNOME and Windows, and Alt+Space on other Linux desktops open it.
Change the key under [`[hotkeys]`](configuration.md#hotkeys). In the main window `,f` opens it too, and from a terminal
`honeyamp toggle-search-popup` or `honeyamp cmd search <query>`.

To narrow the current view instead of searching everywhere, use the [live filter](browsing.md#the-live-filter)
(`/`). It matches by the same rules.

## The popup

The popup opens in the upper part of the screen over whatever you are doing, and goes away on Esc, after a choice,
when it loses the keyboard focus, or on a click around it. Results come as you type, in sections: albums, artists,
tracks and lyrics, up to 20 in each, with the matched parts marked. With nothing typed it shows what you listened to
lately: the playing track first, then the albums played last.

Artist results show [artist pictures](browsing.md#artist-pictures) when available. Cached pictures appear with
the result, even offline. With the network on, a picture found while you search fades in over the cover.
The command `:artist-pictures off` (type `:` in the main window to open the [command palette](commands.md)) shows the
covers instead.

| Key | What it does |
|---|---|
| Enter | Play the selected result (see below) |
| Shift+Enter | Add it to the end of the queue |
| Control+Enter | Play it next |
| Command+Enter, Option+Enter | On a lyric line: play the track from that line |
| Command+O | Show the result in the main window |
| Command+1, 2, 3, 4 | Show its album, artist, year or genre in the main window |
| Option+1 to Option+9 | Choose the result in that row without moving to it; hold Option to see the numbers |
| Option+Shift+1 to 9 | Add the result in that row to the queue |
| Down, Up, Control+N, Control+P, Control+J, Control+K | Select the next or previous result |
| Esc | Close the popup |

On Linux, read Option as Alt and Command as Control, with one exception: Control+Enter is taken by "play next",
so playing from a lyric line is Alt+Enter there (or Super+Enter). The footer of the popup shows the keys that apply
to the selected result.

What Enter plays:

- an album: the album;
- a track: its album, from that track;
- a lyric line: the track's album, from the start of that track (Command+Enter starts at the line);
- an artist: all of the artist's albums, oldest first.

Shift+Enter and Control+Enter queue a track or a lyric line's track alone, and an album whole.

## Commands in the popup

A `:` typed as the first character turns the popup into the [command palette](commands.md), the same one `:` opens
in the main window: suggestions with what they do, their keys and the current value of what they change. Tab or the
arrows walk the suggestions, and Enter runs the command without the main window.

- Commands that change playback, the volume, the queue or a setting (`next`, `volume 40`, `shuffle albums`,
  `lyrics-offset +0.2`, `launch-at-login on`…) run in place, and the popup closes. Shift+Enter runs the command and
  keeps the popup open for another one.
- Commands that move around the library or change what the window shows (`goto-playing`, `view Artists`, `filter`,
  `help`…) open the window first and run there.
- A command that cannot run says why in the popup, which stays open to correct it.
- Backspace on an empty line, over the `:`, goes back to searching. Esc closes the popup.

Only a `:` at the start counts: in `year:1997` or `genre:shoegaze` it is a [field filter](#field-filters).

## What matches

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

**Lyrics** match the query as a piece of text anywhere in a line, after the same folding of case, diacritics and
punctuation.

### Field filters

Words of the form `field:value` narrow the results:

| Filter | Keeps |
|---|---|
| `year:1997` | the year 1997; `year:199` is the 1990s while you type |
| `year:1990-1999`, `year:1990s`, `year:1990-`, `year:-1999` | a range of years |
| `genre:shoegaze` | albums and tracks with that genre; a word of four letters or more may appear inside the genre: `genre:rock` finds "Post-Rock" and "Krautrock" |
| `artist:name` | items whose artist has words starting with these words |
| `album:title` | albums whose title has words starting with these words, and their tracks |

A value ends at the next space; quote a value with spaces: `artist:"sigur ros"`. Filters combine with each other
and with free text: `year:1990s genre:"dream pop"` keeps the dream pop of the 1990s.

## Order

Results come by how precisely they match: a whole field first, then a whole word, the beginning of a word, the inside
of a word, and last a loose guess. Within the same precision, a match in the name comes before one in another field.
Only then do your earlier choices and your play counts count: a result you chose for a similar query rises, and so do
albums and tracks you play often. Popularity never lifts a result above a more precise one.

The sections keep their order (albums, artists, tracks, lyrics), with two exceptions that put another section first:
an artist or track whose own name equals the query, and a result you picked often for queries like this one. Typing
an artist's whole name therefore puts the artist first, and Enter plays them. Lyrics always come last.

Choices are remembered per query, including the queries a query begins with or continues (`lo` and `low` share what
was picked for `low`), and their weight halves every three weeks.
