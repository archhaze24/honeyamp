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

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L708) · [visual](commands.md#visual) · [Route 05](routes.md#route-05)

- GIF · [Two albums receive numbers in the order marked](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-albums.gif)

### L02

**Mark a group**

`v`

**Start** Library grid.

**Event** The user presses v on a group.

**Response** The group's albums join the selection.

**Check** On a fully marked group, v clears all its marks, including albums shared with other groups.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L678) · [visual](commands.md#visual)

### L03

**Open another album**

`Enter · Click`

**Start** Marked items.

**Event** The user opens another album with marks active.

**Response** The panel opens with marks intact. Enter on a track or Esc closes it and keeps marks. Clicking plays the track and clears marks.

**Check** For the album switch, mark a track in the first album before opening the second. For the two recorded tests, stay in one album with an empty queue, track one marked and the cursor on track two. Enter leaves the queue empty and p plays only track one. A click plays track two and p then plays the whole album.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1192) · [close](commands.md#close) · [open](commands.md#open)

- GIF · [An album responds to Enter and a click with tracks marked](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/marked-album.gif)
- GIF · [The first Esc closes the album with marks intact. A second Esc clears them](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-clear.gif)

### L04

**Mark a track**

`v`

**Start** Open album.

**Event** The user presses v on an album track.

**Response** The row highlight and count change. If the whole album was marked, the track leaves the selection.

**Check** On a partially marked cover, v restores the whole album at its first mark's position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L821) · [visual](commands.md#visual)

- GIF · [Two tracks receive marks in the open album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-single.gif)

### L05

**Mark a range**

`V then ↑ or ↓ · Shift-click`

**Start** Open album.

**Event** Press V and move with the arrows, or Shift-click a row.

**Response** Rows light up in display order. A click hides the keyboard outline and keeps the marks visible.

**Check** Moving backward adds tracks in display order without duplicate marks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L1095) · [move](commands.md#move) · [visual-range](commands.md#visual-range)

- GIF · [The marked range expands before the marks become fixed](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-range.gif)

### L06

**Finish a range**

`V`

**Start** Range selection.

**Event** The user presses V again.

**Response** The range indicator disappears and the highlights remain.

**Check** Moving the cursor leaves the selection unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L587) · [visual-range](commands.md#visual-range)

- GIF · [The marked range expands before the marks become fixed](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-range.gif)

### L07

**Change grids**

**Start** Marked items.

**Event** The user switches tabs, changes the filter or leaves a group.

**Response** The count stays the same. Visible items retain their marks in the new grid.

**Check** Marking a search result requires opening it in the grid first with ⌘+O or Alt+O.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L615) · [filter](commands.md#filter) · [view](commands.md#view) · [visual](commands.md#visual)

### L08

**Open the selection menu**

`Right-click`

**Start** Marked items.

**Event** The user right-clicks a marked item.

**Response** The menu offers actions for the entire selection.

**Check** Right-clicking outside the selection clears marks. Esc closes the menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mouse.rs#L614) · [context-menu](commands.md#context-menu)

### L09

**Clear marks**

`Esc`

**Start** Marked items.

**Event** The user closes the panel and presses Esc in the grid.

**Response** Marks and the bottom bar disappear. The grid expands.

**Check** The queue keeps its contents and order.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/visual.rs#L742) · [close](commands.md#close)

- GIF · [The first Esc closes the album with marks intact. A second Esc clears them](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-mark-clear.gif)

### L10

**Show selection order**

`Shift+Space`

**Start** Marked items.

**Event** The user presses Shift+Space or clicks the thumbnails at the bottom.

**Response** The list expands upward and highlights the first row.

**Check** Repeating the action or pressing Esc collapses the list and keeps the marks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L122) · [close](commands.md#close) · [selection-order](commands.md#selection-order)

- GIF · [The selection order list opens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-open.gif)
- GIF · [The list collapses and keeps the marks](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-close.gif)

### L11

**Navigate the selection**

`j · k · ↑ ↓`

**Start** Selection order list.

**Event** Hold j to move down or k to move up. You can also click a row.

**Response** At the edge, the list scrolls under the highlight. The selected row comes fully into view.

**Check** Release the key. The highlight stays on the row without jumping back. The cursor stops at either end.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L140) · [move](commands.md#move)

- GIF · [The keyboard moves the selection and reorders the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-move.gif)
- GIF · [Use j and k to review the order of the marked tracks](https://raw.githubusercontent.com/archhaze24/honeyamp-media/b1898255d88c1bf10dae1a31c4635a161a260059/clips/focus-order-scroll.gif)

### L12

**Hover over a row**

**Start** Selection order list.

**Event** The user moves the pointer over a neighboring row and away.

**Response** The background gradually brightens and fades again.

**Check** Hovering alone keeps marks in their original order.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L251)

- GIF · [The hover highlight moves between adjacent rows](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-hover.gif)

### L13

**Reorder a mark**

`Shift+↑ · Shift+↓`

**Start** Selection order list.

**Event** The user presses Shift+↑ or Shift+↓.

**Response** The row swaps places with its neighbor. The queue and saved playlist stay intact.

**Check** If you scroll the row out of view, the first press reveals it. Press again to move it. The opposite shortcut restores its position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L156)

- GIF · [The keyboard moves the selection and reorders the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-move.gif)

### L14

**Drag a mark**

`Drag`

**Start** Selection order list.

**Event** The user drags a row and drops it at the insertion line.

**Response** The line follows the pointer. The list scrolls near its edges. Neighboring rows shift on release.

**Check** Esc before release cancels the move.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L54)

- GIF · [Dragging moves the first marked item to third place](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-drag.gif)

### L15

**Remove one mark**

`x`

**Start** Selection order list.

**Event** The user presses x in the list.

**Response** The mark disappears. Removing the last mark closes the list.

**Check** If you scroll the mark out of view, the first x reveals it. Press x again. Only that mark disappears.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views/selection.rs#L179)

- GIF · [Removing one mark shortens the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-order-x.gif)
- GIF · [Use the wheel to scroll past the highlighted track, then press x to reveal it and x again to remove its mark](https://raw.githubusercontent.com/archhaze24/honeyamp-media/b1898255d88c1bf10dae1a31c4635a161a260059/clips/focus-order-reveal.gif)

### L16

**Play marked items**

`p · Shift+Enter`

**Start** Marked items.

**Event** The user presses p with marks active.

**Response** The selection replaces the queue. Playback starts at the first track in selection order.

**Check** Shuffle preserves this starting order.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1854) · [play-album](commands.md#play-album) · [play-selection](commands.md#play-selection) · [Playback and audio](playback.md)

### L17

**Play marked tracks next**

`i`

**Start** Marked items.

**Event** The user chooses Play next.

**Response** Marked tracks follow the current track in selection order. Playback continues.

**Check** When the user marks two tracks in reverse order, the first marked track plays next. Undo restores the queue without restarting the current song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1854) · [play-next](commands.md#play-next) · [Queue](queue.md)

### L18

**Append marked tracks**

`a`

**Start** Marked items.

**Event** The user chooses Add to queue.

**Response** The player appends the selection to the queue.

**Check** Track shuffle shuffles the new tracks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#selecting-several-albums-or-tracks) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1854) · [queue-add](commands.md#queue-add) · [Queue](queue.md)

### L19

**Choose a playlist**

`P`

**Start** Album grid or track list in Local library.

**Event** Select a cover or track, or mark several items with v. Press P.

**Response** The picker counts the tracks in all marks. Without marks it counts the album or one song. P reveals a scrolled-off item first. Press it again to choose a playlist.

**Check** Esc cancels even while loading and keeps marks. Press P as the picker closes to reopen it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L172) · [add-to-playlist](commands.md#add-to-playlist) · [Route 05](routes.md#route-05)

- GIF · [Saving three marked tracks creates Winter with all three in order](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-create.gif)
- GIF · [The playlist picker reopens with New playlist selected](https://raw.githubusercontent.com/archhaze24/honeyamp-media/897e8a9523c4b144f0fdbfd7bc7b80af6d1304eb/clips/playlist-picker-reopen.gif)

### L20

**Add to a playlist**

`↑ ↓ then Enter`

**Start** Playlist picker.

**Event** Use the arrows to choose an existing playlist.

**Response** If you scroll past the selection, an arrow, Tab or Enter reveals it without saving. Press Enter on the selected playlist to add the tracks and close the list.

**Check** A click adds to the clicked playlist. Each copy gets a separate row.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L416)

- GIF · [A second copy of a track joins the open playlist](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-add.gif)

### L21

**Save a new playlist**

**Start** Playlist picker.

**Event** New playlist starts selected. Press Enter, type a name and press Enter again.

**Response** The new playlist contains the marked items or, without marks, the selected album or track.

**Check** An empty name prevents saving. Esc cancels entry.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L226) · [Route 05](routes.md#route-05)

- GIF · [Saving three marked tracks creates Winter with all three in order](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-create.gif)

### L22

**Create an empty playlist**

`, n · n in Playlists`

**Start** Library grid.

**Event** Press `,` then `n`. In Playlists, `n` alone works. Type a name and press Enter.

**Response** A playlist appears. The player clears the filter if it would hide the new tile.

**Check** Hold `n` in Playlists. Only the next `n` types. Run `honeyamp cmd next-view` or try to open a global search result. Close search and keep typing. Press Esc then `ga` to open Albums and keep the queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#local-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L796) · [new-playlist](commands.md#new-playlist)

- GIF · [A new empty playlist appears](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-new.gif)

### L23

**Open the rule editor**

`,n`

**Start** In Local, select a rules plugin under Settings → Plugins → Installed → Smart playlists.

**Event** Press ,n in the grid and choose Smart playlist.

**Response** Enter a name and a condition.

**Check** P adds selected tracks. Use ,n to start with rules.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#smart-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/rules.rs#L224) · [Plugins](plugins.md)

### L24

**Preview rules**

**Start** Rule editor.

**Event** Change the field, comparison or value. Add a group for an alternative.

**Response** The plugin previews the match count automatically. Save waits for the new result.

**Check** Correct an invalid year. Try again repeats a failed preview without losing the conditions.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#smart-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/rules.rs#L370)

### L25

**Save a smart playlist**

**Start** Rule preview.

**Event** Choose Save after the preview.

**Response** The playlist opens. Right-click its cover and choose Smart playlist to edit the rules.

**Check** If rules won't load, check the selected rules plugin. Save stays unavailable and the tracks stay intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/rules.rs#L455)

### L26

**Browse playlists**

`gs · ⌘/Alt+5`

**Start** Library grid.

**Event** The user selects Playlists or presses gs.

**Response** The center pane shows saved playlists and a tile for creating one.

**Check** Disabling playlists hides the tab and keeps saved lists.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/surface.rs#L593) · [view](commands.md#view) · [Route 05](routes.md#route-05)

### L27

**Expand a playlist**

`Enter`

**Start** Playlist grid.

**Event** The user presses Enter on a playlist cover.

**Response** An empty playlist opens in 140 ms. A list of 12 tracks opens in 440 ms. The cursor stays on the cover.

**Check** Esc collapses the panel. The queue stays intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/motion.rs#L114) · [close](commands.md#close) · [open](commands.md#open) · [Route 05](routes.md#route-05)

- GIF · [Enter opens Winter. Pressing j moves the outline to the first track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-open.gif)
- GIF · [The playlist collapses under its cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-close.gif)

### L28

**Select the first track**

`j · ↓`

**Start** Open playlist.

**Event** The user presses j or ↓ on the open playlist's cover.

**Response** The outline moves to the first track. Hold j to scroll down or k to go back up. The header stays above the tracks.

**Check** An empty playlist has no selectable tracks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L205) · [move](commands.md#move)

- GIF · [Enter opens Winter. Pressing j moves the outline to the first track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-open.gif)
- GIF · [Hold j and then k to scroll through a playlist below its pinned header](https://raw.githubusercontent.com/archhaze24/honeyamp-media/38ca783a26c7cdd9dc5181771e4358264ea14903/clips/focus-playlist-repeat.gif)

### L29

**Switch playlist covers**

**Start** Open playlist.

**Event** The user opens another playlist in the same row.

**Response** The panel changes height and its top pointer moves to the new cover.

**Check** Track covers update even if both lists have the same length. Old buttons cannot control the new playlist.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/model.rs#L2874) · [move](commands.md#move) · [open](commands.md#open)

- GIF · [The panel switches quickly between two playlists](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-switch.gif)

### L30

**Filter playlists**

`/ · Shift+Enter`

**Start** Playlists tab, with or without a playlist open.

**Event** The user presses / and types part of a playlist name, track title or artist name.

**Response** Nearby tiles slide together. When tiles share a spot, the old title fades before the new one appears. An open playlist fades out if it no longer matches.

**Check** Shift+Enter in the field plays the highlighted playlist in full. With no matches, only the creation tile remains and Shift+Enter does nothing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L257) · [filter](commands.md#filter) · [play-selection](commands.md#play-selection)

- GIF · [Daylight stays open as you type /day in Playlists](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/focus-playlist-filter.gif)
- GIF · [Clearing a filter with no matches restores the playlist tiles](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/focus-playlist-empty.gif)

### L31

**Clear the playlist filter**

`Esc`

**Start** Filtered playlists.

**Event** The user presses Esc while typing or in the playlist grid.

**Response** Tiles slide or fade back in. Playlists that closed during filtering stay closed.

**Check** Enter keeps the filter and returns to the grid. If a playlist is open there, press Esc to close it and Esc again to clear.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/keymap.rs#L116) · [filter-clear](commands.md#filter-clear) · [focus](commands.md#focus)

- GIF · [Daylight stays open as you type /day in Playlists](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/focus-playlist-filter.gif)
- GIF · [Clearing a filter with no matches restores the playlist tiles](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/focus-playlist-empty.gif)

### L32

**Explore a playlist track**

`gca · gcr · gcy · gcn`

**Start** Playlist tracks.

**Event** The user presses gca, gcr, gcy or gcn on a local track.

**Response** The grid shows the album, artist, year or genre. The gb shortcut returns to the playlist.

**Check** Back restores the row and scroll position. A missing genre leaves no outline on the previous genre.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L63) · [back](commands.md#back) · [goto-cursor](commands.md#goto-cursor) · [Library](library.md)

- GIF · [Opening the second track's album and going back restores the playlist and cursor](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-context.gif)

### L33

**Find the playing copy**

`gp · gP`

**Start** A playlist is playing. A filter hides its cover.

**Event** Press gp or gP.

**Response** Both clear the filter. gp selects the playing cover. gP opens the playlist at the playing copy.

**Check** Try a filter with no matches. After gp, press a and check which playlist joined the queue. Use gq to find the playing copy.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L133) · [goto-playing](commands.md#goto-playing) · [goto-playing-track](commands.md#goto-playing-track) · [goto-queue](commands.md#goto-queue)

### L34

**Play a playlist row**

`Enter · Click`

**Start** Playlist tracks.

**Event** The user selects a playlist row.

**Response** Enter plays the marked tracks. A click plays from the clicked row. Both clear the marks.

**Check** Without marks, Enter jumps to that row in the playing copy and keeps the queue. If you queued the playlist twice, gq shows which copy is playing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L729) · [activate](commands.md#activate) · [Playback and audio](playback.md)

- GIF · [A playlist responds to Enter and a click with tracks marked](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/marked-playlist.gif)
- GIF · [Playback starts at the second copy and queues the remaining tracks](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-play.gif)

### L35

**Play a playlist**

`p · Shift+Enter`

**Start** Open playlist.

**Event** Press p or Shift+Enter in the grid with a playlist open.

**Response** Marked tracks play in selection order. With no marks, the whole playlist plays.

**Check** Play in the header always plays the whole list. A track missing from the preferred album plays from another library folder. Later edits leave the queued copy intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L205) · [play-album](commands.md#play-album) · [play-selection](commands.md#play-selection) · [Playback and audio](playback.md) · [Route 05](routes.md#route-05)

### L36

**Queue a playlist copy**

`i · a`

**Start** Open playlist.

**Event** Press i or a on the cover or a track.

**Response** The playlist or track goes next or last. Marks take priority.

**Check** With no marks, a hidden track comes into view first. Press again to queue it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L729) · [play-next](commands.md#play-next) · [queue-add](commands.md#queue-add) · [Queue](queue.md)

### L37

**Open a track menu**

`M · Right-click`

**Start** Playlist tracks.

**Event** Press M or right-click a track.

**Response** M opens the revealed row. A local file offers Open folder. A service can offer MP3 copy, save and track radio. Esc closes the menu.

**Check** Remove affects the marked group or the clicked row. In a group, Esc clears marks before a single copy. Check `?` for available file actions.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#local-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L575) · [context-menu](commands.md#context-menu) · [Music services](service.md)

- GIF · [M opens the first row's menu. A right-click targets the unmarked third row for removal, then Undo restores it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/2d360822f9c733f314653a0357c5c4f48f483212/clips/focus-playlist-menu.gif)

### L38

**Move a block**

`v or V then Shift+↑ or Shift+↓`

**Start** Playlist tracks.

**Event** Mark adjacent tracks. Press Shift+↑ or Shift+↓.

**Response** The block swaps places with the neighboring row in 235 ms.

**Check** With Selection order open, Shift+↑ and Shift+↓ change how `a` queues the tracks. Only adjacent marks move together in the playlist.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/editor.rs#L107) · [visual](commands.md#visual) · [visual-range](commands.md#visual-range)

- GIF · [Two adjacent tracks move together after selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-range.gif)
- GIF · [A playlist row moves and Undo restores its position](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-reorder.gif)

### L39

**Drag a track**

`Drag`

**Start** Playlist tracks.

**Event** The user drops a row between two tracks.

**Response** Rows shift at the insertion line and the player saves the new order.

**Check** Press Space to pause during a drag. Release at the line to drop the track. Repeat with Esc before release. The order and playback stay unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/editor.rs#L142)

- GIF · [Neighboring rows shift during a drag](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-drag.gif)
- GIF · [A drag cancels before the mouse button is released](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-cancel.gif)

### L40

**Remove playlist tracks**

`x · Delete · Backspace`

**Start** Playlist tracks.

**Event** Press `x`, Delete or Backspace on a track.

**Response** The marked rows disappear. Without marks, only the selected copy disappears. The rows below slide up.

**Check** Scroll past the cursor and press x. The first press shows the outline. Press again to remove the track. In Selection order, x, Delete and Backspace only unmark it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/grid_keys.rs#L69) · [Route 05](routes.md#route-05)

- GIF · [Undo restores the first copy without overlapping the headers](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-undo.gif)
- GIF · [A track slides back into the middle of the playlist after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-middle.gif)
- GIF · [Undo reverses the row shift before it finishes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-reverse.gif)
- GIF · [Undo restores both marked copies after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-block.gif)

### L41

**Undo a playlist edit**

`⌘/Ctrl+Z`

**Start** Playlist tracks.

**Event** After moving or removing a track, press Command+Z on macOS or Ctrl+Z on Windows and Linux.

**Response** Neighbors move apart and the restored row fades into its former position.

**Check** Undo still works with the panel open after removing the last row. In `?`, look up `u` for the queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#local-playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/editor.rs#L176) · [Route 05](routes.md#route-05)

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

**Check** Cancel keeps the current cover. The chosen image survives a restart.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/artwork.rs#L79) · [context-menu](commands.md#context-menu)

- GIF · [Choosing a custom cover for Autumn and removing it restores the original collage](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-cover-menu.gif)

### L43

**Restore the original cover**

**Start** Playlist cover.

**Event** The user chooses Remove custom cover.

**Response** The plugin image or album collage returns. The removal option disappears.

**Check** Only a custom cover offers the removal option.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists.rs#L788) · [context-menu](commands.md#context-menu)

- GIF · [Choosing a custom cover for Autumn and removing it restores the original collage](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-cover-menu.gif)

### L44

**Rename a playlist**

`r or F2 → Enter`

**Start** Playlist cover or track.

**Event** Press `r`, or press `?`, type `r` and press Enter. F2 works unless reassigned.

**Response** The name stays selected. Typing replaces it. Enter saves the name on the cover and in the open playlist.

**Check** Hold `r`. The name stays selected. Tab selects Cancel. Hold `h` to return to the name without replacing it. Esc cancels. Renaming keeps marks and undo history.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L226) · [Search and commands](search.md) · [Route 05](routes.md#route-05)

- GIF · [An empty playlist gets a new name](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-playlist-rename.gif)
- GIF · [On a playlist track, the shortcut guide finds Rename for r. Enter opens the name field, and the new name appears on the cover and the open playlist.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/201a298ae3247a6641b74a0d89f73420c8f827e1/clips/search-playlist-rename.gif)

### L45

**Delete a playlist**

`D · x · Delete · Backspace`

**Start** Playlist grid.

**Event** Press D, or press `x`, Delete or Backspace on a closed cover. Cancel has focus.

**Response** Enter cancels. Selecting Delete and pressing Enter removes the tile. The queue and files remain.

**Check** In `?`, type `D` to find Delete playlist. In the confirmation, Tab or → selects Delete. ← selects Cancel. Esc closes the dialog.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/dialog.rs#L279)

- GIF · [Cancel keeps Autumn. Confirming deletion removes its tile while the queued copy plays on](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f18e37f95c958f445263f429469d39bf191566ed/clips/focus-playlist-delete.gif)

### L46

**Copy a playlist as ZIP**

`⌘/Ctrl+Shift+C, ⌘/Ctrl+Shift+D`

**Start** A nonempty playlist. Service MP3s can mix buffered and byte range downloads from one enabled plugin.

**Event** Press ⌘/Ctrl+Shift+C on a cover for a ZIP or on a track for one file. Use ⌘/Ctrl+Shift+D to save service MP3s.

**Response** Click Copy ZIP if prompted, or repeat the shortcut. Playlist.m3u8 keeps the order and repeats. For downloads, choose a folder if asked.

**Check** Esc cancels. Reconnect a missing drive. If another service is selected, use `:source local`. Saved streams require the original plugin package with the same SHA-256 hash.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/file_share/collection.rs#L97) · [copy-file](commands.md#copy-file) · [download](commands.md#download)

- GIF · [Ctrl+Shift+C on a playlist cover prepares a ZIP. When Copy ZIP appears, the same shortcut copies it.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/0fe20bfffe33efbb8858078744f95becf6f8495d/clips/playlist-copy-zip.gif)
