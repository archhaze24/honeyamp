# Search and commands

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Search results, the command palette and the desktop popup.

[Open the map](search.canvas)

### F01

**Open search**

`⌘+Shift+F / Alt+Shift+F`

**Start** Main window.

**Event** Click the magnifying glass or use the search shortcut.

**Response** Search opens in the current source. In a service list, Tab switches between the list and the entire catalog.

**Check** Esc closes search. Switching sources discards a pending query. Enter it again to search the new source.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#search) · [search](commands.md#search) · [Route 03](routes.md#route-03)

### F02

**Search over the player**

`,f · :search-popup`

**Start** Main window.

**Event** Press comma then f, or type :search-popup and press Enter.

**Response** Search opens over the player. Holding the final `f` leaves the field empty. Type `,f` again to use it as search text.

**Check** Esc or a click outside closes search. Clicking Play while search is open leaves playback alone. With an empty query, :search-popup also closes search. Press comma then f during the fade to reopen it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#search) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3605) · [search-popup](commands.md#search-popup) · [Route 02](routes.md#route-02)

- GIF · [Typing ,f edits the query. Running :search-popup in the empty field closes search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-toggle.gif)
- GIF · [A right click opens a result menu. Esc closes the menu and a click outside closes search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-pointer.gif)
- GIF · [The selection moves through results after a search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-open.gif)
- GIF · [Search reopens over the same paused track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/897e8a9523c4b144f0fdbfd7bc7b80af6d1304eb/clips/search-popup-reopen.gif)

### F03

**Search from the desktop**

`⌥+Space / Ctrl+Alt+Space`

**Start** Honeyamp is running with Local library selected. Another app has focus.

**Event** Use the global shortcut or run `honeyamp search-popup`.

**Response** Search fades in above the desktop. Type when the field has focus. Press Esc to close it.

**Check** Type an unmatched word and keep typing. The bottom shortcuts stay still. Reopen while closing. On Wayland the desktop chooses the screen. If focus stays behind, open the player and press comma then f. In demo mode use comma then f.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#search) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup.rs#L1293) · [search-popup](commands.md#search-popup) · [Window and focus](window.md) · [First launch](start.md)

- GIF · [Open desktop search, find Blue in the local library and press Esc](https://raw.githubusercontent.com/archhaze24/honeyamp-media/065d9866f9abacb6db0f82708c966b6c4f796f8d/clips/search-desktop.gif)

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

**Response** Matches appear in groups of up to 20 rows each. With no matches in the library, quick edits keep the same footer until the results change.

**Check** For local tracks, search includes cached LRCLIB lines selected for playback. Synced lyrics only hides untimed hits. Try the title or artist instead.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [Route 02](routes.md#route-02) · [Route 03](routes.md#route-03)

- GIF · [The selection moves through results after a search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-open.gif)

### F06

**Combine search fields**

`year: · genre: · artist: · album:`

**Start** Search field.

**Event** The user combines field filters with text and quotes phrases.

**Response** Results include only records matching every condition.

**Check** Quoted artist names can include escaped quotes and backslashes. Removing a condition broadens results. Search ignores case and diacritics.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#field-filters) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-search/src/query.rs#L561) · [Route 03](routes.md#route-03)

### F07

**Select a result**

`↑ ↓ · Ctrl+N/P · Ctrl+J/K`

**Start** Search results.

**Event** Move with the arrow keys, then scroll the selected row out of sight.

**Response** The selection stays on that result. Enter brings it back into view. Press Enter again to use it.

**Check** Try in-player and global search. With Gamepad 0.5.3, the default Start action stays hidden. Assign Shift+Enter to LB and check that the hint shows LB and the result joins the queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/search_popup.rs#L1075) · [move](commands.md#move) · [Route 03](routes.md#route-03)

- GIF · [After scrolling, Enter reveals the selected song and a second press plays it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-wheel.gif)
- GIF · [The selection moves through results after a search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-open.gif)

### F08

**Page through results**

`Page Up · Page Down`

**Start** Many results.

**Event** Press Page Down twice, then Page Up.

**Response** The list and highlight move by one page at a time.

**Check** Hold Option on macOS or Ctrl on Windows and Linux while scrolling. Numbers follow the visible results. Paging stops at both ends.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/search_popup.rs#L1133) · [page](commands.md#page)

- GIF · [Page Down scrolls the results. Ctrl reveals the numbers and Ctrl+3 plays Amber song 2](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-page.gif)
- GIF · [Search reopens during its fade, switches modes and reverses a page turn](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-reverse.gif)

### F09

**Play a numbered result**

`⌥/Ctrl + 1…9`

**Start** While an album plays, press comma then f in the local library. Type the title of another song on it.

**Event** Hold Option on macOS or Ctrl on Windows and Linux. Press the number beside the song in Tracks.

**Response** Numbers start at the first fully visible result. Search closes. The album replaces the queue and playback starts at the chosen song.

**Check** The album in the queue stays expanded. Press u to undo. To append a single song instead of playing it, hold Shift with the number shortcut.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/search_popup.rs#L1104) · [pick-result](commands.md#pick-result) · [Playback and audio](playback.md)

- GIF · [Page Down scrolls the results. Ctrl reveals the numbers and Ctrl+3 plays Amber song 2](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-page.gif)
- GIF · [Ctrl+Shift+1 adds Grain song 1 to the end of the paused queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-append.gif)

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

**Response** Enter plays the song. Command+Enter on Mac or Alt+Enter on PC jumps to a timed line, including the track's timing adjustment.

**Check** Look for the time beside the line. Without it, playback starts at the beginning. With Super selected, use Super+Enter. With Ctrl selected, keep Alt+Enter.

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

**Response** The main window shows the selected item, album, artist, year or genre. If a dialog or plugin panel is open there, global search keeps the result and explains why.

**Check** Use gb to return. On PC with Ctrl selected, Ctrl+O opens the result and Alt+1 through 4 open related views. With Super selected use Super for both.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#local-library-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup.rs#L759) · [open-in-window](commands.md#open-in-window) · [back](commands.md#back) · [Library](library.md)

### F14

**Reveal a file**

`⌘/Ctrl+Shift+O`

**Start** Album, song or lyric result.

**Event** Press Command+Shift+O on macOS or Ctrl+Shift+O on Windows and Linux. Or choose Open folder in the result menu.

**Response** The file manager opens the corresponding folder.

**Check** If the row is out of sight, press the shortcut twice. The first press brings the row back. The open-folder command uses the main window selection.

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

**Event** Right-click a result or press Shift+F10.

**Response** The menu lists available actions and shortcuts. Right-click a second service result and choose Start track radio. The station uses the clicked track.

**Check** Click the heading to copy the result. Reopen the menu during the fade. Its bottom rows stay visible. If a dialog blocks Open, the results stay visible.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#music-service-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup.rs#L652) · [context-menu](commands.md#context-menu) · [Music services](service.md)

- GIF · [The keyboard opens a search result's menu](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-menu.gif)
- GIF · [The result menu reopens before it finishes fading out](https://raw.githubusercontent.com/archhaze24/honeyamp-media/0820a0a99cf275b8fe096b8b7048b121a10b3768/clips/search-menu-resume.gif)
- GIF · [A right click opens a result menu. Esc closes the menu and a click outside closes search](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-pointer.gif)

### F17

**Open the command palette**

`: · ⌘+Shift+P on macOS · Alt+Shift+P elsewhere`

**Start** Main window, lyrics or setup. For the click test, pause a local track in the main window.

**Event** Press and hold `:`, then release it.

**Response** The palette shows frequent commands. Type a name without the colon, or press Esc to close.

**Check** Up and Down on the keyboard or gamepad move the highlight and leave the field empty. Only active buttons appear below the field. Click Play on the bar to dismiss. A second click during the fade resumes playback.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-command-line) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3910) · [command-palette](commands.md#command-palette) · [First launch](start.md)

- GIF · [Clicks on Play dismiss the command palette and keyboard help while the track stays paused](https://raw.githubusercontent.com/archhaze24/honeyamp-media/0820a0a99cf275b8fe096b8b7048b121a10b3768/clips/search-dismiss.gif)
- GIF · [Shift+Enter sets the volume and keeps the command palette open](https://raw.githubusercontent.com/archhaze24/honeyamp-media/37011b45a1e556af93df8ceb0ab48c2f3b7f72ea/clips/search-command.gif)
- GIF · [The command palette starts to close, reopens and fades out](https://raw.githubusercontent.com/archhaze24/honeyamp-media/897e8a9523c4b144f0fdbfd7bc7b80af6d1304eb/clips/search-palette-reopen.gif)
- GIF · [Open commands and shortcut help during setup. Esc returns to Add music folder.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/01e3c67543b390637441efaaa11386b7edfd69bd/clips/settings-intro-shortcuts.gif)

### F18

**Find a command**

`Tab · Shift+Tab`

**Start** The command palette is open.

**Event** Type part of a name, its initials or a description. Try `network of`.

**Response** Tab and Shift+Tab select matches. In `network of`, type the last `f`. The `off` row stays highlighted. Enter runs `network off`.

**Check** Backspace keeps `off` highlighted. Type `see`. With Complete beside Enter, press Enter to insert `seek`. An external player only lists supported repeat modes. Search hides unavailable item actions. Try the main window and search popup. Type `eq` and a space to list actions. Tab moves the highlight and shows the action syntax. `help eq` opens the same list. Check the current gain, band number and active mode. On a fresh line, type `eq` and press Enter to open Sound.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-command-line) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/command_palette.rs#L391) · [Playback and audio](playback.md)

- GIF · [Shift+Enter sets the volume and keeps the command palette open](https://raw.githubusercontent.com/archhaze24/honeyamp-media/37011b45a1e556af93df8ceb0ab48c2f3b7f72ea/clips/search-command.gif)
- GIF · [Network access turns off for this session. Repeating the command after fixing config.toml saves the change.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/37011b45a1e556af93df8ceb0ab48c2f3b7f72ea/clips/network-save-session.gif)
- GIF · [Open :repeat on a device. When the device stops reporting repeat mode, a message replaces the choices.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/2aeae15a6a6224da1fecbbff41291e863240925c/clips/search-device-controls.gif)

### F19

**Run a command**

`Enter · Shift+Enter`

**Start** The palette shows Run beside Enter.

**Event** Press Enter or Shift+Enter.

**Response** Enter runs a command. Plugin actions and :track-wave use the result selected before the palette opened. Shift+Enter keeps playback controls open. Esc cancels.

**Check** Try `seek +1` twice with Shift+Enter and Enter. `pick-result 1` shows the shortcut without changing music or history. During a dialog, `:view 2` shows an error in global search. In both palettes, use Shift+Enter on `eq graphic 3`. Run `eq band 4`. The error leaves the number in place. Correct it to 2, press Shift+Enter and set `eq gain -2,5`. Check the second slider in Sound.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-command-line) · [activate](commands.md#activate) · [Music services](service.md)

- GIF · [Shift+Enter sets the volume and keeps the command palette open](https://raw.githubusercontent.com/archhaze24/honeyamp-media/37011b45a1e556af93df8ceb0ab48c2f3b7f72ea/clips/search-command.gif)

### F20

**Switch search modes**

`: · ? · Backspace`

**Start** Empty search field.

**Event** In empty search, press `?` for shortcuts or `:` for commands. Hold the key. The new field stays empty.

**Response** Backspace in the empty field returns to search. The current song and recent albums stay visible during the refresh.

**Check** Switch twice during the transition. Return to a service result. Remap close-window and quit under [keymap.command-line]. Press : in each search window and try both shortcuts.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#commands-in-the-popup) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup.rs#L281) · [command-palette](commands.md#command-palette) · [help](commands.md#help) · [close-window](commands.md#close-window) · [quit](commands.md#quit) · [Window and focus](window.md)

- GIF · [Backspace returns to the recent song from keyboard help and commands](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-switch.gif)
- GIF · [Search reopens during its fade, switches modes and reverses a page turn](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-reverse.gif)
- GIF · [Running :goto-queue from search moves focus to the queue. The previous row plays on Enter](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3abab37bc7ff5759ab33388de0e1f239626e8fc5/clips/search-command-queue.gif)

### F21

**Find a shortcut**

`? · :help`

**Start** Any pane or either setup step.

**Event** Press `?` and type an action, `gp`, `g p`, `Space` or `<leader>f`.

**Response** Current keys first. In Playlists, `r` finds Rename. File actions follow the cursor. Gamepad hints follow your last input and the context listed for each shortcut.

**Check** Hold ? to open help once. Try `pick-result` for numbered keys or `w` on a device with no track length. Esc clears the search, then closes help. Clicking outside dismisses help without another action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#keyboard) · [help](commands.md#help) · [Window and focus](window.md) · [First launch](start.md) · [Selections and playlists](playlists.md) · [Playback and audio](playback.md)

- GIF · [A search for gp in shortcut help closes in two steps](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/search-help.gif)
- GIF · [Clicks on Play dismiss the command palette and keyboard help while the track stays paused](https://raw.githubusercontent.com/archhaze24/honeyamp-media/0820a0a99cf275b8fe096b8b7048b121a10b3768/clips/search-dismiss.gif)
- GIF · [Open commands and shortcut help during setup. Esc returns to Add music folder.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/01e3c67543b390637441efaaa11386b7edfd69bd/clips/settings-intro-shortcuts.gif)
- GIF · [On a playlist track, the shortcut guide finds Rename for r. Enter opens the name field, and the new name appears on the cover and the open playlist.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/201a298ae3247a6641b74a0d89f73420c8f827e1/clips/search-playlist-rename.gif)

### F22

**Pick a local album**

`:dig → Enter`

**Start** Local library selected.

**Event** Type :dig, a space and 40 90s post-rock.

**Response** Up to three picks narrow to matches from the 1990s lasting at most 40 minutes. Enter plays the selection.

**Check** Try :dig 90s post-rock 40 for the same picks. Esc cancels a search. Without a time limit, ties keep their order for the day.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#find-an-album-with-dig) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/palette/dig.rs#L315) · [Playback and audio](playback.md)

- GIF · [Limit the picks to 40 minutes or less, the 1990s and post-rock, then play the second album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/87a850b7d77b3144b44acb8368c16ea247ae58f2/clips/search-dig.gif)

### F23

**Skip a suggestion for 30 days**

`Command+S on Mac · Ctrl+S elsewhere`

**Start** Local :dig suggestions are open.

**Event** Choose Hide for 30 days on an album.

**Response** The picks fade to their replacements. That album stays out of :dig after a restart. The queue and history stay intact.

**Check** Hide the last match. Undo restores it while :dig stays open. Add Shift to undo by keyboard.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#find-an-album-with-dig) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/palette/dig.rs#L272)

- GIF · [Hide the second album for 30 days, undo and play it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/87a850b7d77b3144b44acb8368c16ea247ae58f2/clips/search-dig-hide.gif)
