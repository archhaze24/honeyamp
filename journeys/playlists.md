# Selections and playlists

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Marking tracks, moving a selection, saving a list and undoing edits.

[Open the map](playlists.canvas)

### L01

**Mark an album**

`v · ⌘/Ctrl + click`

**Start** Library grid.

**Event** The user presses v on a cover.

**Response** A number appears on the tile. The bottom bar shows a count and thumbnails. The queue stays intact.

**Check** A second v removes the number. The API reports an unchanged queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L675) · [visual](commands.md#visual) · [Route 05](routes.md#route-05)

- GIF · [Two albums receive numbers in the order marked](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-albums.gif)

### L02

**Mark a group**

`v`

**Start** Library grid.

**Event** The user presses v on a group.

**Response** The group's albums join the selection.

**Check** On a fully marked group, v clears all its marks, including albums shared with other groups.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L645) · [visual](commands.md#visual)

### L03

**Open another album**

`Enter · Click`

**Start** Marked items.

**Event** The user opens another album with marks active.

**Response** The panel opens with marks intact. Enter on a track or Esc closes it and keeps marks. Clicking plays the track and clears marks.

**Check** For the album switch, mark a track in the first album before opening the second. For the two recorded tests, stay in one album with an empty queue, track one marked and the cursor on track two. Enter leaves the queue empty and p plays only track one. A click plays track two and p then plays the whole album.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1078) · [close](commands.md#close) · [open](commands.md#open)

- GIF · [An album responds to Enter and a click with tracks marked](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/marked-album.gif)
- GIF · [The first Esc closes the album with marks intact. A second Esc clears them](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-clear.gif)

### L04

**Mark a track**

`v`

**Start** Open album.

**Event** The user presses v on an album track.

**Response** The row highlight and count change. If the whole album was marked, the track leaves the selection.

**Check** On a partially marked cover, v restores the whole album at its first mark's position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L788) · [visual](commands.md#visual)

- GIF · [Two tracks receive marks in the open album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-single.gif)

### L05

**Mark a range**

`V → ↑ ↓ · Shift + click`

**Start** Open album.

**Event** The user presses V and moves the cursor or clicks a row with Shift held.

**Response** The outline moves and rows light up in display order, even when moving backward.

**Check** Moving backward adds tracks in display order without duplicate marks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L1038) · [move](commands.md#move) · [visual-range](commands.md#visual-range)

- GIF · [The marked range expands before the marks become fixed](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-range.gif)

### L06

**Finish a range**

`V`

**Start** Range selection.

**Event** The user presses V again.

**Response** The range indicator disappears and the highlights remain.

**Check** Moving the cursor leaves the selection unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L554) · [visual-range](commands.md#visual-range)

- GIF · [The marked range expands before the marks become fixed](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-range.gif)

### L07

**Change grids**

**Start** Marked items.

**Event** The user switches tabs, changes the filter or leaves a group.

**Response** The count stays the same. Visible items retain their marks in the new grid.

**Check** Marking a search result requires opening it in the grid first with ⌘+O or Alt+O.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L582) · [filter](commands.md#filter) · [view](commands.md#view) · [visual](commands.md#visual)

### L08

**Open the selection menu**

`Right-click`

**Start** Marked items.

**Event** The user right-clicks a marked item.

**Response** The menu offers actions for the entire selection.

**Check** Right-clicking outside the selection clears marks. Esc closes the menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mouse.rs#L544) · [context-menu](commands.md#context-menu)

### L09

**Clear marks**

`Esc`

**Start** Marked items.

**Event** The user closes the panel and presses Esc in the grid.

**Response** Marks and the bottom bar disappear. The grid expands.

**Check** The queue keeps its contents and order.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L709) · [close](commands.md#close)

- GIF · [The first Esc closes the album with marks intact. A second Esc clears them](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-clear.gif)

### L10

**Show selection order**

`Shift+Space`

**Start** Marked items.

**Event** The user presses Shift+Space or clicks the thumbnails at the bottom.

**Response** The list expands upward and highlights the first row.

**Check** Repeating the action or pressing Esc collapses the list and keeps the marks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L123) · [close](commands.md#close) · [selection-order](commands.md#selection-order)

- GIF · [The selection order list opens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-open.gif)
- GIF · [The list collapses and keeps the marks](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-close.gif)

### L11

**Navigate the selection**

`j · k · ↑ ↓`

**Start** Selection order list.

**Event** The user presses j or k or clicks a row.

**Response** The highlight slides with the cursor. The list scrolls until the whole row is visible.

**Check** The cursor stops at either end.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L141) · [move](commands.md#move)

- GIF · [The keyboard moves the selection and reorders the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-move.gif)

### L12

**Hover over a row**

**Start** Selection order list.

**Event** The user moves the pointer over a neighboring row and away.

**Response** The background gradually brightens and fades again.

**Check** Hovering alone keeps marks in their original order.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L245)

- GIF · [The hover highlight moves between adjacent rows](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-hover.gif)

### L13

**Reorder a mark**

`Shift+↑ · Shift+↓`

**Start** Selection order list.

**Event** The user presses Shift+↑ or Shift+↓.

**Response** The row swaps places with its neighbor. The queue and saved playlist stay intact.

**Check** The opposite shortcut restores the original position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L150)

- GIF · [The keyboard moves the selection and reorders the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-move.gif)

### L14

**Drag a mark**

`Drag`

**Start** Selection order list.

**Event** The user drags a row and drops it at the insertion line.

**Response** The line follows the pointer. The list scrolls near its edges. Neighboring rows shift on release.

**Check** Esc before release cancels the move.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L53)

- GIF · [Dragging moves the first marked item to third place](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-drag.gif)

### L15

**Remove one mark**

`x`

**Start** Selection order list.

**Event** The user presses x in the list.

**Response** The row disappears. The list shrinks and the count drops. Removing the last mark closes the list.

**Check** Only the mark disappears.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L173)

- GIF · [Removing one mark shortens the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-x.gif)

### L16

**Play marked items**

`p · Shift+Enter`

**Start** Marked items.

**Event** The user presses p with marks active.

**Response** The selection replaces the queue. Playback starts at the first track in selection order.

**Check** Shuffle preserves this starting order.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1712) · [play-album](commands.md#play-album) · [play-selection](commands.md#play-selection) · [Playback and audio](playback.md)

### L17

**Play marked tracks next**

`i`

**Start** Marked items.

**Event** The user chooses Play next.

**Response** Marked tracks follow the current track in selection order. Playback continues.

**Check** When the user marks two tracks in reverse order, the first marked track plays next. Undo restores the queue without restarting the current song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1712) · [play-next](commands.md#play-next) · [Queue](queue.md)

### L18

**Append marked tracks**

`a`

**Start** Marked items.

**Event** The user chooses Add to queue.

**Response** The player appends the selection to the queue.

**Check** Track shuffle shuffles the new tracks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1712) · [queue-add](commands.md#queue-add) · [Queue](queue.md)

### L19

**Choose a playlist**

`P`

**Start** Marked items.

**Event** The user presses P on a selection, album or track.

**Response** A playlist picker and track count appear above the grid. Esc closes the picker without saving.

**Check** After Esc, marks remain and no new playlist appears.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L140) · [add-to-playlist](commands.md#add-to-playlist) · [Route 05](routes.md#route-05)

- GIF · [The marked tracks become a new named playlist](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-create.gif)

### L20

**Add to a playlist**

`↑ ↓ → Enter`

**Start** Playlist picker.

**Event** The user selects an existing playlist and presses Enter.

**Response** The picker fades out and a confirmation appears.

**Check** Each copy of a track occupies a separate playlist row.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L413)

- GIF · [A second copy of a track joins the open playlist](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-add.gif)

### L21

**Create a playlist from marks**

**Start** Playlist picker.

**Event** The user chooses New playlist and confirms a name.

**Response** The dialog closes. A playlist with the marked tracks appears in the grid.

**Check** An empty name prevents saving. Esc cancels entry.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L189) · [Route 05](routes.md#route-05)

- GIF · [The marked tracks become a new named playlist](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-create.gif)

### L22

**Create an empty playlist**

`,n · n`

**Start** Library grid.

**Event** The user presses ,n in the grid and enters a name.

**Response** A playlist appears. The player clears the filter if it would hide the new tile.

**Check** After Esc, typing ga quickly opens Albums and keeps the queue intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/editor.rs#L242) · [new-playlist](commands.md#new-playlist)

- GIF · [A new empty playlist appears](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-new.gif)

### L23

**Open the rule editor**

**Start** Playlist picker.

**Event** The user chooses Smart playlist in Local.

**Response** Fields appear for the condition, comparison and value.

**Check** The button is unavailable without a rules provider.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#smart-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/rules.rs#L224) · [Plugins](plugins.md)

### L24

**Preview rules**

**Start** Rule editor.

**Event** The user adds a condition or group and requests a preview.

**Response** The track list updates when the plugin replies. Editing a condition requires another preview.

**Check** After one condition changes, the old list must stay distinct from the pending result. How does the preview recover after a plugin error?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#smart-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/rules.rs#L370)

### L25

**Save a smart playlist**

**Start** Rule preview.

**Event** The user saves the previewed selection.

**Response** The playlist appears in the grid. Its cover menu reopens the rule editor.

**Check** When the user reopens the rules, unsupported rules must never disappear silently.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#smart-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/rules.rs#L455)

### L26

**Browse playlists**

`gs · ⌘/Alt+5`

**Start** Library grid.

**Event** The user selects Playlists or presses gs.

**Response** The center pane shows saved playlists and a tile for creating one.

**Check** Disabling playlists hides the tab and keeps saved lists.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/surface.rs#L575) · [view](commands.md#view) · [Route 05](routes.md#route-05)

### L27

**Expand a playlist**

`Enter`

**Start** Playlist grid.

**Event** The user presses Enter on a playlist cover.

**Response** An empty playlist opens in 140 ms. A list of 12 tracks opens in 440 ms. The cursor stays on the cover.

**Check** Esc collapses the panel. The queue stays intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/motion.rs#L101) · [close](commands.md#close) · [open](commands.md#open) · [Route 05](routes.md#route-05)

- GIF · [The playlist expands and focus moves from the cover to the first row](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-open.gif)
- GIF · [The playlist collapses under its cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-close.gif)

### L28

**Select the first track**

`j · ↓`

**Start** Open playlist.

**Event** The user presses j or ↓ on the open playlist's cover.

**Response** The outline moves to the first track. The header sticks to the top during scrolling.

**Check** An empty playlist has no selectable tracks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L106) · [move](commands.md#move)

- GIF · [The playlist expands and focus moves from the cover to the first row](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-open.gif)

### L29

**Switch playlist covers**

**Start** Open playlist.

**Event** The user opens another playlist in the same row.

**Response** The panel changes height and its top pointer moves to the new cover.

**Check** Buttons in the closing panel cannot control the new playlist.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/model.rs#L2529) · [move](commands.md#move) · [open](commands.md#open)

- GIF · [The panel switches quickly between two playlists](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-switch.gif)

### L30

**Filter playlists**

`/`

**Start** Open playlist.

**Event** The user types / and part of a name or track detail.

**Response** Nearby tiles shift in 145 ms. With no matches, the panel closes.

**Check** The creation tile remains available even with no matches.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L245) · [filter](commands.md#filter)

- GIF · [The open playlist stays visible as the filter changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-filter.gif)
- GIF · [Clearing a filter with no matches restores the playlist tiles](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-empty.gif)

### L31

**Clear the playlist filter**

`Esc`

**Start** Filtered playlists.

**Event** The user presses Esc in the filter field.

**Response** Tiles return. A panel closed by an empty result stays closed.

**Check** Enter keeps the filter and moves focus to the grid.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/keymap.rs#L116) · [filter-clear](commands.md#filter-clear) · [focus](commands.md#focus)

- GIF · [The open playlist stays visible as the filter changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-filter.gif)
- GIF · [Clearing a filter with no matches restores the playlist tiles](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-empty.gif)

### L32

**Explore a playlist track**

`gca · gcr · gcy · gcn`

**Start** Playlist tracks.

**Event** The user presses gca, gcr, gcy or gcn on a local track.

**Response** The grid shows the album, artist, year or genre. The gb shortcut returns to the playlist.

**Check** Does gb restore the playlist, cursor and scroll position? A track without a genre must leave no outline on the previous genre.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L13) · [back](commands.md#back) · [goto-cursor](commands.md#goto-cursor) · [Library](library.md)

- GIF · [An album opens from a playlist and Back restores the playlist](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-context.gif)

### L33

**Find the playing copy**

`gp · gP`

**Start** Playlist playing.

**Event** The user presses gp or gP during playlist playback.

**Response** gp selects the cover. gP expands the playlist and selects the playing copy.

**Check** The player clears a filter that hides the track. The gq shortcut shows the copy in the queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L128) · [goto-playing](commands.md#goto-playing) · [goto-playing-track](commands.md#goto-playing-track) · [goto-queue](commands.md#goto-queue)

### L34

**Play a playlist row**

`Enter · Click`

**Start** Playlist tracks.

**Event** The user selects a playlist row.

**Response** With marks, Enter plays the selection and a click plays the clicked track. Both clear marks.

**Check** Without marks, Enter jumps to the exact row in the playing copy and keeps the queue. Duplicate songs have distinct row positions. If the playlist appears twice, gq shows which copy is playing. With track one marked and track two selected, Enter plays only track one. Clicking track two queues it through the end. In either case p then plays the entire playlist.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L584) · [activate](commands.md#activate) · [Playback and audio](playback.md)

- GIF · [A playlist responds to Enter and a click with tracks marked](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/marked-playlist.gif)
- GIF · [Playback starts at the second copy and queues the remaining tracks](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-play.gif)

### L35

**Play a playlist**

`p · Shift+Enter`

**Start** Open playlist.

**Event** The user presses p in an open playlist.

**Response** The player plays the entire list or just the marked tracks.

**Check** Later edits to the saved playlist leave the playing copy intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L106) · [play-album](commands.md#play-album) · [play-selection](commands.md#play-selection) · [Playback and audio](playback.md) · [Route 05](routes.md#route-05)

### L36

**Queue a playlist copy**

`i · a`

**Start** Open playlist.

**Event** The user presses i or a on the playlist cover.

**Response** The player inserts the playlist as a block after the current track or at the end of the queue.

**Check** Repeating the action adds another copy.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L584) · [play-next](commands.md#play-next) · [queue-add](commands.md#queue-add) · [Queue](queue.md)

### L37

**Open a track menu**

`M · Right-click`

**Start** Playlist tracks.

**Event** The user presses M on a playlist row.

**Response** A menu opens beside the row. Its actions apply to this copy or the marked group.

**Check** Which copy changes? Esc closes the menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L525) · [context-menu](commands.md#context-menu)

- GIF · [A playlist row opens its actions menu](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-menu.gif)

### L38

**Move a block**

`v / V → Shift+↑ ↓`

**Start** Playlist tracks.

**Event** The user marks adjacent tracks and presses Shift+↑ or Shift+↓.

**Response** The block swaps places with the neighboring row in 235 ms.

**Check** Separate marks cannot move as a block. Shift+Space affects selection order only.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/editor.rs#L83) · [visual](commands.md#visual) · [visual-range](commands.md#visual-range)

- GIF · [Two adjacent tracks move together after selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-range.gif)
- GIF · [A playlist row moves and Undo restores its position](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-reorder.gif)

### L39

**Drag a track**

`Drag`

**Start** Playlist tracks.

**Event** The user drops a row between two tracks.

**Response** Rows shift at the insertion line and the player saves the new order.

**Check** Esc before release cancels the move. Releasing afterward must leave playback unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/editor.rs#L105)

- GIF · [Neighboring rows shift during a drag](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-drag.gif)
- GIF · [A drag cancels before the mouse button is released](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-cancel.gif)

### L40

**Remove playlist tracks**

`x · Delete · Backspace`

**Start** Playlist tracks.

**Event** The user presses x in the track list.

**Response** The marked rows or current copy disappear. Neighbors and the panel edge move together.

**Check** Without marks, the first press reveals a hidden row. A second press removes it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L46) · [Route 05](routes.md#route-05)

- GIF · [Undo restores the first copy without overlapping the headers](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-undo.gif)
- GIF · [A track slides back into the middle of the playlist after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-middle.gif)
- GIF · [Undo reverses the row shift before it finishes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-reverse.gif)
- GIF · [Undo restores both marked copies after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-block.gif)

### L41

**Undo a playlist edit**

`⌘/Ctrl+Z`

**Start** Playlist tracks.

**Event** The user undoes a move or removal with Cmd+Z or Ctrl+Z.

**Response** Neighbors move apart and the restored row fades into its former position.

**Check** A quick follow-up action continues motion from the current position. Other copies of the track stay put.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/model.rs#L205) · [Route 05](routes.md#route-05)

- GIF · [Undo restores a playlist entry 60 ms after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-queue-playlist.gif)
- GIF · [A playlist row moves and Undo restores its position](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-reorder.gif)
- GIF · [Undo restores the first copy without overlapping the headers](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-undo.gif)
- GIF · [A track slides back into the middle of the playlist after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-middle.gif)
- GIF · [Undo reverses the row shift before it finishes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-reverse.gif)
- GIF · [Undo restores both marked copies after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-block.gif)

### L42

**Choose a custom cover**

`M`

**Start** Playlist grid.

**Event** The user chooses Choose cover and selects a JPEG or PNG.

**Response** The player saves a copy up to 8 MiB and 4096 pixels per side.

**Check** Does the player enforce both limits? Canceling keeps the old cover.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/artwork.rs#L79) · [context-menu](commands.md#context-menu)

- GIF · [The playlist cover menu closes without a selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-cover-menu.gif)

### L43

**Restore the original cover**

**Start** Playlist cover.

**Event** The user chooses Remove custom cover.

**Response** The plugin image or album collage returns. The removal option disappears.

**Check** Only a custom cover offers the removal option.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L643) · [context-menu](commands.md#context-menu)

### L44

**Rename a playlist**

`r → Enter`

**Start** Playlist grid.

**Event** The user presses r, types a name and confirms.

**Response** The existing name starts selected. Typing replaces it. Enter updates the label below the cover.

**Check** Esc cancels the edit.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L189) · [Route 05](routes.md#route-05)

- GIF · [An empty playlist gets a new name](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-rename.gif)

### L45

**Delete a playlist**

`Shift+D · Tab or → · Enter`

**Start** Playlist grid.

**Event** The user presses Shift+D. Cancel has focus.

**Response** Enter cancels. Selecting Delete and pressing Enter removes the tile. The queue and files remain.

**Check** Tab or → selects Delete. The left arrow selects Cancel. Esc closes the dialog from either button. After deletion and restart, the previous queue is paused.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L239)

- GIF · [Focus moves from Cancel to the delete confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-delete.gif)

### L46

**Copy a playlist as ZIP**

**Start** A nonempty playlist. Remote tracks require one selected source that allows export.

**Event** Open the cover menu with M or right-click and choose Copy playlist as ZIP.

**Response** The ZIP contains numbered audio files and Playlist.m3u8 in playlist order.

**Check** Repeats keep their order. Esc cancels. A saved stream from another package blocks export.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/file_share/collection.rs#L57)
