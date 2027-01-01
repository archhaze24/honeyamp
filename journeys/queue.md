# Queue

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Playing next, reordering, removing tracks and undoing changes.

[Open the map](queue.canvas)

### Q01

**Append to the queue**

`a`

**Start** Turn shuffle off with :shuffle off. Select a cover, track or several items.

**Event** The user presses a on the selected item.

**Response** A new block appears at the end of the queue. The current song keeps playing.

**Check** Try copies in different folders. Press gq, select the appended track and press o to check its folder. Press u to undo.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3885) · [queue-add](commands.md#queue-add)

- GIF · [Tracks join the queue at the end and after the current song](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-append.gif)

### Q02

**Insert after the current track**

`i`

**Start** A song is playing. Select a cover or track, or mark several with v.

**Event** Press i.

**Response** The selection follows the current song.

**Check** Press gq and check that the selection comes next. Select the inserted track and press o to check its folder. Press u to undo.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1186) · [play-next](commands.md#play-next)

- GIF · [Tracks join the queue at the end and after the current song](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-append.gif)

### Q03

**Add a random album**

`r`

**Start** Browsing local albums or the queue.

**Event** Press `r` with any track or album highlighted, or right-click empty space and choose the random album action.

**Response** One random local album joins the end of the queue, even if you hold `r`.

**Check** On the Playlists tab, r renames a playlist. The u key undoes the addition.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2447) · [queue-random-album](commands.md#queue-random-album)

- GIF · [Undo removes a randomly added album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-random.gif)

### Q04

**Focus the queue**

`gq · Ctrl+L · j k · ↑ ↓`

**Start** Main window.

**Event** The user presses gq or Ctrl+L.

**Response** Press g then q to jump to the current track. Ctrl+L focuses the queue. When a plugin controls another player, that player sets the order of the albums and songs.

**Check** When the device adds songs after an album, earlier tracks keep their numbers. Esc clears marks first, then returns to the grid.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue.rs#L1074) · [focus](commands.md#focus) · [goto-queue](commands.md#goto-queue) · [move](commands.md#move) · [Route 02](routes.md#route-02) · [Route 03](routes.md#route-03) · [Route 04](routes.md#route-04) · [Route 05](routes.md#route-05) · [Route 19](routes.md#route-19)

- GIF · [The cursor moves to a song and its queue block folds and unfolds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-fold.gif)
- GIF · [Move one track at a time with j and k. The cursor skips the disc heading.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cef2ffe190fde5a31135926726dd882cf8fbb9fc/clips/queue-disc-step.gif)
- GIF · [Hold j. Once the queue starts scrolling, the outline stays near the bottom.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cef2ffe190fde5a31135926726dd882cf8fbb9fc/clips/queue-disc-scroll.gif)

### Q05

**Leave an empty queue**

`Enter`

**Start** Empty queue.

**Event** The user presses Enter or the gamepad button shown for Browse.

**Response** Focus returns to the library grid.

**Check** With an album selected, p creates a queue and starts playback.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue.rs#L1249) · [activate](commands.md#activate) · [Library](library.md) · [Route 04](routes.md#route-04)

### Q06

**Resize a block**

`Enter · h · ←`

**Start** Press gq to focus the queue. Start with no tracks selected.

**Event** The user presses Enter on a header, clicks the arrow or presses h on a track.

**Response** With no marks, Enter toggles the block height and surrounding rows shift.

**Check** Both h and ← collapse a group without marks. A service album shows the album artist or, if missing, the first track's artist. Expand it to see each performer.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue.rs#L1268) · [activate](commands.md#activate) · [move](commands.md#move)

- GIF · [The cursor moves to a song and its queue block folds and unfolds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-fold.gif)

### Q07

**Jump to a track**

`Enter · Click`

**Start** An album or playlist is open in the queue.

**Event** Click a track. Or press g then q, clear any marks with Esc, move with j or k and press Enter.

**Response** The highlight slides between adjacent tracks, even across a disc heading. Longer jumps fade. Moving bars mark the playing track.

**Check** In the local queue, a click clears marks. Press u to undo a click or Enter. On a connected device, both request playback there. Automatic changes leave the outline in place.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue.rs#L1249) · [activate](commands.md#activate) · [Playback and audio](playback.md) · [Route 02](routes.md#route-02) · [Route 06](routes.md#route-06)

- GIF · [The playback indicator moves to the next playing row](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-playing.gif)
- GIF · [Next crosses from Song 9 on Disc 1 to Song 10 on Disc 2. Previous takes the highlight back across the heading.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/19af4d7b01e51ee8a5605b58a79b4dfdf0538f31/clips/queue-disc-skip.gif)

### Q08

**Follow a queue link**

`Click a label`

**Start** Queue header.

**Event** The user clicks a cover or header label.

**Response** The library opens the linked album, artist, year or current track.

**Check** The gb shortcut returns to the previous position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue.rs#L1608) · [back](commands.md#back) · [goto-playing-track](commands.md#goto-playing-track) · [Library](library.md)

### Q09

**Mark a queue item**

`v · ⌘/Ctrl + click`

**Start** Row or header.

**Event** The user marks a song or header.

**Response** The highlight covers one entry or an entire queue block.

**Check** The v key clears one mark. Esc clears all marks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue/visual.rs#L483) · [visual](commands.md#visual) · [Route 04](routes.md#route-04) · [Route 09](routes.md#route-09)

### Q10

**Mark a queue range**

`V · ↑ ↓ · Shift + click`

**Start** Focus a queue track or an album header.

**Event** Use V and the arrows, or mark the first row and Shift-click the last while both are visible.

**Response** Shift-click also works from the outlined row. The range stays selected as the outline fades.

**Check** A quick click and a long press select the same rows. Esc clears the marks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue/visual.rs#L494) · [visual-range](commands.md#visual-range) · [Route 04](routes.md#route-04)

- GIF · [Undo restores a range of tracks after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-marks.gif)
- GIF · [Press V and hold j to mark tracks across discs. Press Esc to clear the marks.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cef2ffe190fde5a31135926726dd882cf8fbb9fc/clips/queue-range-scroll.gif)

### Q11

**Play the first marked track**

`Enter`

**Start** Marked items.

**Event** The user presses Enter with marks active.

**Response** The topmost marked song starts playing and the marks clear.

**Check** The rest of the queue stays intact, including unmarked tracks. The u key restores the previously playing track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1814) · [activate](commands.md#activate) · [Playback and audio](playback.md)

### Q12

**Move with the keyboard**

`Shift+↑ · Shift+↓`

**Start** Shuffle off.

**Event** The user moves a row or block.

**Response** Neighboring rows shift. The current song keeps its playback position.

**Check** Multiple marks must form a contiguous block. The u key undoes the move.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue/reorder.rs#L218) · [queue-move-down](commands.md#queue-move-down) · [queue-move-up](commands.md#queue-move-up)

- GIF · [Shift+Down moves Song 02 below Song 03. Remove it with x and restore it with u](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f507b322c22b46098dc6ddcbd75a706c42f40b50/clips/queue-move.gif)

### Q13

**Drag a queue item**

`Drag`

**Start** Shuffle is off. No items are marked.

**Event** The user presses g then q and drags a track or album header.

**Response** A line marks where the item will land. Hold near an edge to scroll. Press Esc or release outside the queue to cancel.

**Check** Drop a song at the end. Delete removes the outlined song you just moved. Press u to restore it there.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue/reorder.rs#L298)

- GIF · [Drag Song 02 below Song 06, then press u to put it back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f507b322c22b46098dc6ddcbd75a706c42f40b50/clips/queue-drag.gif)
- GIF · [Drag the Blue album below Copper and undo the move](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f507b322c22b46098dc6ddcbd75a706c42f40b50/clips/queue-blocks.gif)
- GIF · [Press Esc during a drag, then cancel a second drag by releasing outside the queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f507b322c22b46098dc6ddcbd75a706c42f40b50/clips/queue-cancel.gif)
- GIF · [Cancel a drag while Song 01 keeps playing](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-queue-cancel.gif)

### Q14

**Open a selection menu**

`Right-click`

**Start** Multiple marks.

**Event** The user right-clicks with several marks active.

**Response** On a mark, the menu controls the selection. Elsewhere it controls one row.

**Check** Esc closes the menu. Clearing marks enables dragging. Right-click a single service track to check for Start track radio.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mouse.rs#L359) · [context-menu](commands.md#context-menu) · [Music services](service.md)

### Q15

**Remove queue items**

`x · dd · Delete`

**Start** Press `v` on each track or header to mark it. The Queue heading shows the count. Esc clears marks. After one `d`, Esc cancels that key first. Press Esc again to clear marks.

**Event** Press `x` or Delete once, or tap `d` twice. Holding a key never repeats removal.

**Response** This removes all marked entries. If nothing is marked, it removes the outlined track or the group under the outlined header. The outline moves to the next item or back one at the end.

**Check** Removing the current song selects the next one or stops at the end. Paused playback stays paused. Press `u` to restore the song at its previous time, playing or paused as before.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3921) · [queue-remove](commands.md#queue-remove) · [Route 03](routes.md#route-03) · [Route 04](routes.md#route-04)

- GIF · [Undo restores a single song to the queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-single.gif)
- GIF · [Undo restores a range of tracks after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-marks.gif)
- GIF · [Shift+Down moves Song 02 below Song 03. Remove it with x and restore it with u](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f507b322c22b46098dc6ddcbd75a706c42f40b50/clips/queue-move.gif)
- GIF · [Drag Song 02 to the end of the queue, press Delete and restore it with u](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f507b322c22b46098dc6ddcbd75a706c42f40b50/clips/queue-reach.gif)

### Q16

**Reveal a hidden row**

`Enter · x · dd · v · V · Shift+F10`

**Start** Without marks, this covers play, remove, move, copy, like and open folder. Actions on a marked set run immediately.

**Event** The user acts on a row outside the visible queue.

**Response** The first press reveals the cursor. Another x removes the row and another Enter plays it. Even with marks, v and the menu require a second press.

**Check** Scroll past the cursor. Hold Delete to bring it back without removing the row. Release and press again to remove it. After scrolling away again, Tab reveals the row before leaving the queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/queue.rs#L1234) · [scroll-to-cursor](commands.md#scroll-to-cursor)

- GIF · [The first x reveals the row, the second removes it and u restores it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/interrupt-reveal.gif)

### Q17

**Clear the queue**

`,c`

**Start** Queue with tracks.

**Event** Press comma then `c`, or right-click empty space in the queue and choose Clear.

**Response** Playback stops. The list fades out and the empty message fades in. When another device is active, disconnect with `:stop` first.

**Check** In a music service, press `a` on a track. Clear the queue before it loads. The queue stays empty. Press `u` before the next edit or exit to restore it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2953) · [queue-clear](commands.md#queue-clear) · [Route 04](routes.md#route-04)

- GIF · [With playback paused, press comma then c to clear the queue. Press u to restore it.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ae4cc9800723944032dd9091bd4f53338be37464/clips/queue-clear.gif)

### Q18

**Undo a queue change**

`u · ⌘/Ctrl+Z`

**Start** Queue edit or track selection.

**Event** Outside text fields, press `u` to undo a queue change. On a local playlist cover or track, Command+Z or Ctrl+Z only undoes playlist edits.

**Response** Undoing a clear restores the queue, position and play state. Undoing removal leaves marks cleared. While controlling a device, `u` leaves both queues intact.

**Check** Add a song while a restored stream is paused. Drag the song onto itself. Seek and press `u`. The song disappears and the new position stays.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2819) · [undo](commands.md#undo) · [Route 03](routes.md#route-03) · [Route 04](routes.md#route-04)

- GIF · [Undo restores two tracks without overlapping rows](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-queue-range-after.gif)
- GIF · [With playback paused, press comma then c to clear the queue. Press u to restore it.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ae4cc9800723944032dd9091bd4f53338be37464/clips/queue-clear.gif)
- GIF · [Undo restores a range of tracks after removal](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-marks.gif)
- GIF · [Undo restores a single song to the queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-single.gif)

### Q19

**Restore the queue**

**Start** Queue two tracks. For a local test, use two different songs on one album, 1.flac and 2.flac. Set identical title, artist, album and track number tags and no others. Pause the second at 0:12.

**Event** Quit and reopen honeyamp. For a second local test, pause at 0:12 again and quit. Move the paused file into a new folder within the library and reopen honeyamp.

**Response** Playback returns paused on the same row and at the same time unless you pressed Stop or the stream cannot seek. Past queue edits can no longer be undone.

**Check** After scanning, check the row and time. Space resumes the same song. Press gq to select the playing row and o to open its folder. Play the first row too. You should hear the other song. If a drive is missing, reconnect it and run :rescan-library. For a service queue, enable its plugin and run :source then :resume-library.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#resume-after-quitting) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core/restore.rs#L135) · [First launch](start.md) · [Route 04](routes.md#route-04) · [Route 14](routes.md#route-14) · [Route 16](routes.md#route-16)
