# Search and commands

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Search results, the command palette and the desktop popup.

[Open the map](search.canvas)

### F01

**Open search**

`⌘+Shift+F / Alt+Shift+F`

**Start** Main window.

**Event** The user clicks the magnifying glass or presses the search shortcut.

**Response** Local search opens the library. A service offers its catalog.

**Check** Esc closes search. In a service list, Tab switches search scope.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#search) · [search](commands.md#search) · [Route 03](routes.md#route-03)

### F02

**Search over the player**

`,f · :search-popup`

**Start** Main window.

**Event** The user opens the search popup.

**Response** The search field and results appear over the player. The main window stays open.

**Check** Repeating the command, pressing Esc or clicking outside closes the popup.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#search) · [search-popup](commands.md#search-popup) · [Route 02](routes.md#route-02)

- GIF · [The selection moves through results after a search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-open.gif)

### F03

**Search from the desktop**

`⌥+Space / Ctrl+Alt+Space`

**Start** Desktop.

**Event** The user invokes global search.

**Response** A separate window opens on the primary display. Esc closes it.

**Check** Losing focus closes the window by default. On Wayland the compositor may assign the shortcut. Demo mode registers no global shortcuts.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#search) · [search-popup](commands.md#search-popup) · [Window and focus](window.md)

### F04

**Open an empty search**

**Start** Empty local query.

**Event** The user opens local search without typing.

**Response** The player shows the current song and recent albums.

**Check** Typing shows results. Esc closes search.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#search)

- GIF · [The selection moves through results after a search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-open.gif)

### F05

**Search by text**

**Start** Search field.

**Event** The user types a title, artist or lyrics.

**Response** Matches appear in groups of up to 20 rows each.

**Check** Lyrics require a local index. The user changes the query if no results appear.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [Route 02](routes.md#route-02) · [Route 03](routes.md#route-03)

- GIF · [The selection moves through results after a search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-open.gif)

### F06

**Combine search fields**

`year: · genre: · artist: · album:`

**Start** Search field.

**Event** The user combines field filters with text and quotes phrases.

**Response** Results include only records matching every condition.

**Check** Quoted artist names can include escaped quotes and backslashes. Removing a condition broadens results. Search ignores case and diacritics.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#field-filters) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-search/src/query.rs#L529) · [Route 03](routes.md#route-03)

### F07

**Select a result**

`↑ ↓ · Ctrl+N/P · Ctrl+J/K`

**Start** Search results.

**Event** The user moves between rows.

**Response** The highlight moves and the list keeps the selected row visible. The footer shows assigned gamepad buttons in either search window.

**Check** If the selection is out of view, Enter reveals it first. A second press performs the action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [move](commands.md#move) · [Route 03](routes.md#route-03)

- GIF · [The selection moves through results after a search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-open.gif)

### F08

**Page through results**

`Page Up · Page Down`

**Start** Many results.

**Event** The user pages through a long list.

**Response** The list and highlight advance by a page. Visible numbers update.

**Check** Navigation stops at either end.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [page](commands.md#page)

- GIF · [Visible row numbers change as the results scroll by page](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-page.gif)

### F09

**Play a numbered result**

`⌥/Ctrl + 1…9`

**Start** While an album plays, press comma then f in the local library. Type the title of another song on it.

**Event** Hold Option on macOS or Ctrl on Windows and Linux to show numbers. Press a digit from 1 to 9.

**Response** Numbers start at the first fully visible result. Search closes. The album replaces the queue and playback starts at the chosen song.

**Check** The album opens without briefly folding. Press u to restore the previous queue. Add Shift to the number shortcut to append just the song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [pick-result](commands.md#pick-result) · [Playback and audio](playback.md)

- GIF · [Visible row numbers change as the results scroll by page](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-page.gif)

### F10

**Play a collection**

`Enter`

**Start** Album, artist or playlist result.

**Event** The user confirms an album, artist or playlist.

**Response** The player starts the album, the artist's discography oldest first or the playlist in saved order.

**Check** In the main window, u undoes the action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [activate](commands.md#activate) · [Playback and audio](playback.md)

### F11

**Play a song or line**

`Enter · ⌘/Alt+Enter`

**Start** Track or lyric result.

**Event** The user confirms a song or matching lyric line.

**Response** Enter plays the song. Modified Enter jumps to the line's timestamp when available.

**Check** Without a timestamp, playback starts at the beginning.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [activate](commands.md#activate) · [play-from-line](commands.md#play-from-line) · [Lyrics and Now Playing](lyrics.md) · [Route 02](routes.md#route-02) · [Route 03](routes.md#route-03)

### F12

**Queue a result**

`Shift+Enter · Ctrl+Enter`

**Start** Local results.

**Event** The user confirms a result with Shift or Ctrl.

**Response** Shift appends the result. Ctrl inserts it next.

**Check** A song or lyric adds one track. A playlist adds every track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [play-next](commands.md#play-next) · [queue-add](commands.md#queue-add) · [Queue](queue.md) · [Route 03](routes.md#route-03)

### F13

**Open a related item**

`⌘/Alt+O · ⌘/Alt + 1…4`

**Start** Search result.

**Event** The user jumps to a result or related view.

**Response** The main window shows the selected item, album, artist, year or genre.

**Check** Outside search, the number shortcuts select tabs.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [open-in-window](commands.md#open-in-window) · [Library](library.md)

### F14

**Reveal a file**

`⌘/Ctrl+Shift+O`

**Start** Album, song or lyric result.

**Event** The user requests the location of an album, track or matching lyric.

**Response** The file manager opens the corresponding folder.

**Check** The shortcut first reveals a hidden row. The palette command uses the main window selection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [open-folder](commands.md#open-folder) · [Files and history](files.md)

### F15

**Copy a result**

`⌘/Ctrl+C`

**Start** Search field and selected row.

**Event** The user copies with a result selected.

**Response** The player copies selected query text if present. Otherwise it copies the result title or lyric line.

**Check** Copying the result from the row menu preserves the query selection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [copy-selection](commands.md#copy-selection)

### F16

**Open a result menu**

`Shift+F10 · Right-click`

**Start** Result row.

**Event** The user opens a row's menu.

**Response** The menu lists available commands and shortcuts.

**Check** Clicking the heading copies its text. Esc closes the menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [context-menu](commands.md#context-menu)

- GIF · [The keyboard opens a search result's menu](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-menu.gif)

### F17

**Open the command palette**

`: · ⌘/Alt+Shift+P`

**Start** Main window, including lyrics.

**Event** The user opens the palette from the main window or lyrics.

**Response** The input field receives focus and frequent commands appear.

**Check** Gamepad navigation leaves the field empty. Esc or a click outside closes the palette.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-command-line) · [command-palette](commands.md#command-palette)

- GIF · [Shift+Enter sets the volume and keeps the command palette open](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-command.gif)

### F18

**Find a command**

`Tab · Shift+Tab`

**Start** Palette field.

**Event** The user types a name prefix, initials or description.

**Response** The palette filters commands and shows the current value. Tab and Shift+Tab move the selection.

**Check** Gamepad hints follow button assignments. Enter fills in names that need arguments. Errors stay below the field.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-command-line)

- GIF · [Shift+Enter sets the volume and keeps the command palette open](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-command.gif)

### F19

**Run a command**

`Enter · Shift+Enter`

**Start** Selected command.

**Event** The user presses Enter or Shift+Enter.

**Response** Enter closes the palette. For playback commands, Shift+Enter runs the command, clears the field and keeps the palette open.

**Check** Gamepad hints omit Shift+Enter. Try :seek +1 with Shift+Enter, then seek +1 with Enter. Esc before confirmation cancels the seek.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-command-line) · [activate](commands.md#activate)

- GIF · [Shift+Enter sets the volume and keeps the command palette open](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-command.gif)

### F20

**Switch search modes**

`: · ? · Backspace`

**Start** Search window.

**Event** The user types : or ? first.

**Response** Commands or help appear. Backspace in an empty field returns to search.

**Check** A navigation command opens the main window.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#commands-in-the-popup) · [command-palette](commands.md#command-palette) · [help](commands.md#help)

- GIF · [Search switches to help and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-switch.gif)

### F21

**Find a shortcut**

`? · :help`

**Start** Any pane.

**Event** The user searches for an action or shortcut such as gp.

**Response** Help lists shortcuts by context. After gamepad input it shows assigned buttons. The next keystroke restores keyboard shortcuts.

**Check** Unavailable commands explain why. Esc clears the field first, then closes help.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#keyboard) · [help](commands.md#help) · [Window and focus](window.md)

- GIF · [A search for gp in shortcut help closes in two steps](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-help.gif)

### F22

**Find albums by duration**

`:dig 40 → Enter`

**Start** Local command palette.

**Event** The user enters :dig 40 and optionally adds a filter.

**Response** Up to three albums lasting at most 40 minutes appear. Enter plays the current result.

**Check** Changing the duration or removing the filter refreshes the list. Esc closes the palette without starting playback.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#commands) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/palette/dig.rs#L179) · [Playback and audio](playback.md)

- GIF · [A duration limit narrows the choice to three albums](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-dig.gif)
