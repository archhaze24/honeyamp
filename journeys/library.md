# Library

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Grid navigation, albums, groups, filters and links between views.

[Open the map](library.canvas)

### B01

**Switch tabs**

`gv · gt · gT · ⌘/Alt + 1 to 7`

**Start** Library grid.

**Event** Click a tab or press gv to choose one. For tabs 1 to 7, hold Command on macOS or Alt on Windows and Linux and press the number.

**Response** The marker moves and the grid appears. Wide headers show the gamepad buttons for previous and next tab, LB and RB by default.

**Check** Settings control tab order. 3gt selects the third tab. 3gT counts back three tabs, including the tab that returns to a service.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/views.rs#L201) · [next-view](commands.md#next-view) · [previous-view](commands.md#previous-view) · [view](commands.md#view) · [tab-list](commands.md#tab-list) · [Route 09](routes.md#route-09) · [Route 14](routes.md#route-14)

- GIF · [The grid switches between albums, artists and years](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-tabs.gif)
- GIF · [Press gv in Years and choose Albums with the keyboard](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a0fbaa5d838e3626a57393f5ed9b8b7dd74a08b5/clips/window-tab-list.gif)

### B02

**Jump to a view**

`ga · gr · gy · gn · gs · gd · gh`

**Start** Any pane.

**Event** The user presses g and a view letter.

**Response** The player opens albums, artists, years, genres, playlists, new releases or history.

**Check** Click Artists, then press ga. Albums opens with the keyboard outline on the selected cover. The g key lists destinations, which differ by service.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/views.rs#L201) · [view](commands.md#view)

- GIF · [The grid switches between albums, artists and years](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-tabs.gif)

### B03

**Move the grid cursor**

`← ↓ ↑ → · h j k l`

**Start** Library grid.

**Event** Use the arrow keys or h, j, k and l to move. Type 3j to move down three rows.

**Response** The outline moves to the next cover. The grid scrolls with it, leaving half a row ahead when space allows. Mouse input leaves only the open cover outlined.

**Check** Hold j to scroll down two pages, then hold k to go back up. The outline can dip under the header. Release k. The full outline returns.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L2239) · [move](commands.md#move) · [Route 04](routes.md#route-04) · [Route 05](routes.md#route-05)

- GIF · [The cursor moves between album covers](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-move.gif)
- GIF · [Hovering over a tile highlights its title](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-hover.gif)
- GIF · [Hold j to scroll through albums, then hold k to go back.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f9f72dae59581337ae56872646150941f53cbc7b/clips/grid-repeat.gif)

### B04

**Scroll the grid**

`gg / Home · G / End · PgUp/Dn · Ctrl+U/D · zz`

**Start** Library grid.

**Event** The user jumps to either end or moves by a page or half a page.

**Response** The cursor and grid move together.

**Check** After manual scrolling, zz brings the cursor back into view.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1192) · [bottom](commands.md#bottom) · [half-page](commands.md#half-page) · [page](commands.md#page) · [scroll-to-cursor](commands.md#scroll-to-cursor) · [top](commands.md#top)

- GIF · [End scrolls to the last album and Home returns to the first](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/grid-jump.gif)

### B05

**Jump by letter**

`Click a letter`

**Start** Items sorted by name.

**Event** The user clicks a letter in the index.

**Response** The first tile for that letter takes focus. Enter opens it with a dim outline. Press a movement key to bring back the bright keyboard outline. The index follows scrolling.

**Check** From a track in another album, click a letter and press Enter. The selected tile opens. Filtering hides the index until the filter clears.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/model.rs#L1733)

- GIF · [Letters in the index light up under the pointer](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-index.gif)
- GIF · [Backspace restores the covers and alphabet index](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-clear.gif)
- GIF · [Clicking O selects Orange and Enter opens the album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cabcbd28e2e860d5f35be32d0a2e6730bdbdbd74/clips/grid-letter.gif)

### B06

**Reveal the cursor**

`Enter · p · a · i · v`

**Start** No marked tiles.

**Event** The user invokes a shortcut with the cursor off screen or a warning over the track.

**Response** The first press reveals the outline. Release the key and press again to act. After scrolling past the selection, the first arrow key or Tab brings it back.

**Check** The user releases the key between presses. Both v and V reveal the cursor even with marks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid.rs#L1801) · [scroll-to-cursor](commands.md#scroll-to-cursor)

- GIF · [After scrolling past the selection, zz or the first press of p reveals the cover without starting playback](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/interrupt-cursor.gif)

### B07

**Resize covers**

`⌘/Ctrl+= · ⌘/Ctrl+- · ⌘/Ctrl+0`

**Start** Cover grid.

**Event** Hold Command on macOS or Ctrl on Windows and Linux. Press = to enlarge covers, - to shrink or 0 to reset to 100%.

**Response** Covers may cross as they change rows. The selected album keeps its outline.

**Check** Reverse the zoom mid-movement. Covers turn back in place and stay clear of the open track list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#grid-zoom) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/model.rs#L3336) · [zoom](commands.md#zoom) · [Window and focus](window.md)

- GIF · [The grid adjusts its columns as covers resize](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-zoom.gif)
- GIF · [The zoom reverses as the grid reaches two columns](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/zoom-reversal.gif)

### B08

**Open an album**

`Enter · j · Esc`

**Start** Collapsed album.

**Event** Move to a cover with h or l and press Enter, or click a closed cover.

**Response** A panel opens below the row. Its cover, heading and tracks fade in. A keyboard selection keeps its bright outline. A click leaves a dim outline. Press j to reach the first track.

**Check** Esc closes the album. Mark a cover with v and press Enter. It still opens.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3200) · [open](commands.md#open) · [Route 01](routes.md#route-01) · [Route 02](routes.md#route-02) · [Route 09](routes.md#route-09)

- GIF · [The album panel expands and collapses](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-open.gif)
- GIF · [A click switches albums and another switches back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-albums.gif)
- GIF · [The album changes with reduced motion enabled](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-albums-reduced.gif)
- GIF · [The open album disappears when the filter excludes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-exclude.gif)

### B09

**Switch albums**

`Click a cover or press k to reach the cover, then h or l and Enter`

**Start** Open album.

**Event** With the keyboard cursor on a track, press and hold a neighboring cover in the same row.

**Response** The outline stays on the track until release. It then fades in on the new cover. The old cover never flashes. The panel changes to the new album's color.

**Check** Click the original cover during the fade. Its outline returns. Click it again to close, then once more to reopen. Press j to reach a track, then k until the outline reaches the cover, then h or l and Enter.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/model.rs#L4206) · [close](commands.md#close) · [open](commands.md#open)

- GIF · [The album panel switches covers in the same row](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-other.gif)
- GIF · [A click switches albums and another switches back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-albums.gif)
- GIF · [The album changes with reduced motion enabled](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-albums-reduced.gif)

### B10

**Start at a track**

`← ↓ ↑ → · Enter`

**Start** Press Esc until the selection marks disappear. Select a cover and press Enter.

**Event** Press Down to reach the tracks. Use the arrows to select a track in either column. Press Enter or click the track.

**Response** The album replaces the queue and starts at that track. A filled background shows which song is playing.

**Check** Try FLAC and Opus copies with identical tags. Press o on the cover to check the folder. I shows the playing format. Press u to restore the queue. With tracks marked using v, Enter closes the album. A click clears the marks and starts at that track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3150) · [activate](commands.md#activate) · [move](commands.md#move) · [undo](commands.md#undo) · [Playback and audio](playback.md) · [Route 02](routes.md#route-02) · [Route 09](routes.md#route-09)

- GIF · [Clicking Song 06 moves the outline and fades the highlight from Song 01 to Song 06](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6dfd10506c1049611f9b341d5d5d29d563e5ffb2/clips/grid-playing-click.gif)
- GIF · [The highlight crosses between Song 06 and Song 07 while the cursor stays on Song 06](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6dfd10506c1049611f9b341d5d5d29d563e5ffb2/clips/grid-playing-columns.gif)
- GIF · [The cursor moves from the cover through the track rows](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-tracks.gif)
- GIF · [Hold j to move past disc headings in the first column](https://raw.githubusercontent.com/archhaze24/honeyamp-media/38ca783a26c7cdd9dc5181771e4358264ea14903/clips/grid-track-repeat.gif)
- GIF · [With the album open, press j twice on its cover to reach the second track. Press k three times to return via the first track and the album links.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/4d8ea70edd250f8c675dc1ec48e49e635cf69259/clips/grid-double-step.gif)

### B11

**Play an album**

`p · Shift+Enter`

**Start** To play the whole album, press Esc until the numbered marks disappear.

**Event** Double-click an album cover or select it with the arrow keys and press `p` or Shift+Enter.

**Response** Playback starts as the old queue fades out and the new list fades in. Track shuffle starts with a random song. To start at track one, press s until shuffle is off before choosing the album.

**Check** Switch twice quickly near the end of a song. The last album should keep playing. With Reduce Motion the queue changes instantly. With marks, p and Shift+Enter play only marked items. Press u to restore the previous queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3150) · [play-album](commands.md#play-album) · [play-selection](commands.md#play-selection) · [Playback and audio](playback.md) · [Route 01](routes.md#route-01) · [Route 14](routes.md#route-14)

- GIF · [Press Shift+Enter on one album, then on another to replace the queue.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ae4cc9800723944032dd9091bd4f53338be37464/clips/interrupt-replace.gif)
- GIF · [Start two albums in quick succession. Only the last one stays in the queue.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ae4cc9800723944032dd9091bd4f53338be37464/clips/queue-replace-fast.gif)

### B12

**Expand a group**

`Enter · ↓ · j`

**Start** Group tile.

**Event** Press Enter on an artist, year or genre.

**Response** Press Down to reach the covers. Enter or a click opens one album. A click fades in a dim outline on its cover. Press j to move it to the tracks.

**Check** Hold j to scroll through albums. Press k to reverse direction. From a track, click a new cover. Only the new cover lights up. Esc closes one level at a time.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3200) · [close](commands.md#close) · [move](commands.md#move) · [open](commands.md#open)

- GIF · [A group expands into a row of covers](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-group.gif)
- GIF · [An album opens inside a group and each level closes in turn](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-nested.gif)
- GIF · [Hold j to move down the rows of albums by one artist](https://raw.githubusercontent.com/archhaze24/honeyamp-media/38ca783a26c7cdd9dc5181771e4358264ea14903/clips/grid-group-repeat.gif)

### B13

**Play a group**

`Shift+Enter`

**Start** Press Esc until the numbered marks disappear.

**Event** In the local library, open Artists. Select an artist with the arrow keys and press Shift+Enter.

**Response** Playback starts. The old queue fades out and the group's albums fade in.

**Check** Press `u` to restore the previous queue and playback.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-grid-and-open-albums) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1192) · [play-selection](commands.md#play-selection) · [Queue](queue.md)

### B14

**Show artist photos**

**Start** Turn on Network access in Settings → Network. In Plugins → Installed, allow network access for the Artist Pictures plugin.

**Event** Turn on Artist photos in Settings → Network and press `gr` in the main window to open Artists.

**Response** The view and the cache build share photo requests. Each photo fades in over the covers. Saved photos work offline.

**Check** Open Artists during a build. A failed download keeps the old photo. If no photo matches, even a manual build skips that artist for 30 days.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#artist-pictures) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/backend/mod.rs#L2510) · [artist-pictures](commands.md#artist-pictures) · [Settings](settings.md)

### B15

**Inspect tag issues**

`!`

**Start** Cover with a warning.

**Event** The user presses `!` or clicks the warning icon.

**Response** A card lists tag issues. Page Up and Page Down scroll long lists.

**Check** Esc or `!` closes the card. The cursor stays on the selected track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#tag-warnings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid.rs#L1687) · [tag-warnings](commands.md#tag-warnings) · [Files and history](files.md)

- GIF · [A rescan clears the warning after the tags are fixed](https://raw.githubusercontent.com/archhaze24/honeyamp-media/e5f09ed0268e577fde7bb4fe955ba1286dd99f15/clips/grid-warning.gif)

### B16

**Open the context menu**

`Shift+F10 · M · Right-click`

**Start** Tile or track.

**Event** Press Shift+F10 or M on a cover or track. You can also right-click it.

**Response** On a marked item, actions apply to the selection. On an unmarked item, opening the menu clears the marks.

**Check** Esc closes the menu. Reopen it with Shift+F10 during the fade. Its lower rows stay visible. Navigation skips unavailable actions.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#context-menus) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mouse.rs#L614) · [context-menu](commands.md#context-menu) · [Queue](queue.md)

- GIF · [The album menu opens for action selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-menu.gif)
- GIF · [The album menu keeps its height when reopened during the fade](https://raw.githubusercontent.com/archhaze24/honeyamp-media/0820a0a99cf275b8fe096b8b7048b121a10b3768/clips/grid-menu-resume.gif)
- GIF · [Use the wheel to scroll past the highlighted action and press Enter to reveal it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/b1898255d88c1bf10dae1a31c4635a161a260059/clips/grid-menu-scroll.gif)

### B17

**Follow a label**

`Enter`

**Start** Open album or left pane.

**Event** The user selects an artist, year or genre in the panel.

**Response** The player opens the artist, year or genre. If the artist has no albums of their own, the player filters by their full name.

**Check** Use `gb` to return to the original album and cursor position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/backend/convert.rs#L317) · [activate](commands.md#activate) · [back](commands.md#back)

- GIF · [The artist link opens the artist view and Back restores the album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-link.gif)
- GIF · [The collapsed genre list responds to hover and click](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-meta.gif)

### B18

**Explore a selected track**

`gca · gcr · gcy · gcn`

**Start** Selected row.

**Event** The user enters a jump command on a track row.

**Response** The player finds that recording's album, artist, year or genre.

**Check** Press `gcr` on a guest credited only on tracks. Open the match, then press `gb` to return to the original track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/backend/mod.rs#L2041) · [goto-cursor](commands.md#goto-cursor)

- GIF · [The gcr shortcut filters by a guest artist, Enter shows the match and gb restores the original selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cabcbd28e2e860d5f35be32d0a2e6730bdbdbd74/clips/grid-guest.gif)

### B19

**Find the playing source**

`gp · gP · gA · gR · gY · gN`

**Start** Music playing.

**Event** The user presses gp or gP during playback.

**Response** The player locates the source or track. Near the header, the outline glows inward.

**Check** For playlists, gp finds the playlist cover. Esc returns after a source change.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1192) · [goto-playing](commands.md#goto-playing) · [goto-playing-track](commands.md#goto-playing-track) · [Route 06](routes.md#route-06)

- GIF · [The grid locates the playing album and selects the current track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-playing.gif)

### B20

**Open an external link**

**Start** Left pane.

**Event** The user clicks the link button on the left.

**Response** The system browser opens the address.

**Check** Missing required tags hide the button. The user switches back to the player afterward.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views.rs#L1467) · [activate](commands.md#activate)

### B21

**Filter a tab**

`/ · ⌘/Ctrl+F`

**Start** Library tab.

**Event** Press `/`. Holding it leaves the field empty. Type a title, artist, year, genre or lyric. Press Enter to browse the matches.

**Response** The alphabet index hides. Nearby covers slide together. Other covers fade. The old title fades before its replacement appears. An album closes if it no longer matches.

**Check** A rescan or a change of view keeps the query. If the filter hides the magnifying glass, click × to clear the filter. The glass opens a separate search. Close any dialog before running `honeyamp cmd filter sky` in a terminal.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#local-library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/search.rs#L707) · [filter](commands.md#filter) · [Route 02](routes.md#route-02) · [Route 19](routes.md#route-19)

- GIF · [The cover outline pulses when Enter confirms the filter](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-filter.gif)
- GIF · [The open album disappears when the filter excludes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-exclude.gif)
- GIF · [Press Esc after a filter finds no matches to restore the full collection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-nohit.gif)
- GIF · [Enter opens the track list for a filtered album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-result.gif)

### B22

**Select a match**

`↑ ↓ · Ctrl+N · Ctrl+P`

**Start** Filter field.

**Event** The user moves the selection while editing the filter.

**Response** The outline returns and moves between matches. The field keeps keyboard focus. Moving the text caret alone does not bring back the outline.

**Check** Press Enter to browse the results or Shift+Enter to play the highlighted match. Outside the field, :filter-next and :filter-previous move between matches.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#local-library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1955) · [filter-next](commands.md#filter-next) · [filter-previous](commands.md#filter-previous) · [Route 02](routes.md#route-02) · [Route 19](routes.md#route-19)

- GIF · [Use the arrow keys to select a match and press Esc to clear the filter](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-match.gif)

### B23

**Apply the filter**

`Enter`

**Start** Filter with matches.

**Event** The user presses Enter in the filter field.

**Response** Focus returns to the grid. The query stays active and the matching cover has a visible outline.

**Check** Another Enter opens the album. Esc in the grid clears the query.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#local-library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3544) · [focus](commands.md#focus) · [Route 02](routes.md#route-02)

- GIF · [Enter opens the track list for a filtered album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-result.gif)
- GIF · [The cover outline pulses when Enter confirms the filter](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-filter.gif)

### B24

**Order matches**

`:filter-order view`

**Start** Filtered grid.

**Event** The user chooses the view order.

**Response** Matches follow the tab's sort order instead of relevance.

**Check** Run :filter-order to return to relevance. The player remembers the choice.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#local-library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/filter.rs#L332) · [filter-order](commands.md#filter-order)

### B25

**Inspect a match**

`Enter · ⌘/Alt+Enter`

**Start** Tag or lyrics match.

**Event** The user expands a matching album.

**Response** Quotes mark lyric hits, including cached LRCLIB lines. A dot marks only a title or artist match. Synced lyrics only hides untimed hits.

**Check** Press j to select a track. Cmd+Enter on Mac or Alt+Enter on PC plays it at its first matching line. With no timed match, even for a tag alone, it plays from the start.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#local-library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/backend/convert.rs#L478) · [play-from-line](commands.md#play-from-line)

- GIF · [Enter opens the track list for a filtered album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-result.gif)
- GIF · [The gcr shortcut filters by a guest artist, Enter shows the match and gb restores the original selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cabcbd28e2e860d5f35be32d0a2e6730bdbdbd74/clips/grid-guest.gif)
- GIF · [Type /amber, open Amber and press Alt+Enter on the track with a quotation mark](https://raw.githubusercontent.com/archhaze24/honeyamp-media/1dca3935bcab994e76710b599427498d78a72208/clips/grid-track-line.gif)

### B26

**Clear the filter**

`Esc · × · :filter-clear`

**Start** Filter field or results.

**Event** The user erases the query, clicks × or presses Esc.

**Response** Backspace reverses an unfinished fade. `No matches` appears only if results stay empty. The alphabet index returns without flashing `#`.

**Check** Esc clears the filter while typing, even with no matches. In the grid, Esc closes an open album first. Press Esc again to clear.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#local-library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3561) · [close](commands.md#close) · [filter-clear](commands.md#filter-clear) · [Route 02](routes.md#route-02)

- GIF · [Backspace restores the covers and alphabet index](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-clear.gif)
- GIF · [The open album disappears when the filter excludes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-exclude.gif)
- GIF · [Press Esc after a filter finds no matches to restore the full collection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-nohit.gif)

### B27

**Play while filtering**

`Shift+Enter · ⌘/Alt+Enter`

**Start** A result is highlighted in the / filter.

**Event** While typing, press Shift+Enter to play the whole album, group or playlist.

**Response** For a lyric match, press Cmd+Enter on Mac or Alt+Enter on PC. The first matching song in the album or group plays from the line if timed, otherwise from the start.

**Check** The grid keeps the filter. If only a title or artist matches, the lyric shortcut in the field leaves the queue alone.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#local-library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3503) · [play-selection](commands.md#play-selection) · [play-from-line](commands.md#play-from-line) · [Queue](queue.md) · [Selections and playlists](playlists.md) · [Route 19](routes.md#route-19)

- GIF · [In Albums, type /amber and press Shift+Enter to play the whole album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a15096b29d8c86b0a11866d856e9db8f92ae612d/clips/grid-filter-play.gif)
- GIF · [In Albums, type /midnight and press Alt+Enter to play Amber song 2 from 0:06](https://raw.githubusercontent.com/archhaze24/honeyamp-media/873fb741447008934f6cc18e4e2e8389ba2ae40d/clips/grid-filter-line.gif)
