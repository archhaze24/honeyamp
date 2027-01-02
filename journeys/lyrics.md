# Lyrics and Now Playing

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Lyrics sources, timed words, cover art and full-screen controls.

[Open the map](lyrics.canvas)

### T01

**Open the lyrics pane**

`,h`

**Start** Library grid.

**Event** The user presses comma, then h.

**Response** The pane slides in from the left and the grid narrows. Lyrics fill a narrow window.

**Check** Repeat the shortcut to hide the pane.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1192) · [toggle-panel](commands.md#toggle-panel)

- GIF · [The lyrics panel slides out and back in](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/focus-lyric-panel.gif)

### T02

**Swipe from the edge**

`Edge swipe`

**Start** Library grid.

**Event** The user swipes inward from the left edge with two fingers.

**Response** With panel gestures on, the panel follows the fingers. Swipe back to close it. In a narrow window the playback buttons move between layouts.

**Check** Reverse the swipe before release to keep the panel closed. The playback position stays put while paused.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/swipe.rs#L180)

- GIF · [Reversing the first swipe keeps the grid visible. Two more swipes open and close the lyrics](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/window-swipe.gif)

### T03

**Change tracks**

`] · [`

**Start** Left pane.

**Event** The user presses ] or [ with the pane open.

**Response** The fill freezes midword and the lines fade out. Shared artwork stays visible. A message appears if the next track has no lyrics.

**Check** Switch back while No lyrics or Instrumental is appearing. The message and animation clear before the words return.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1022) · [next](commands.md#next) · [previous](commands.md#previous) · [Route 06](routes.md#route-06)

- GIF · [The track changes during a word, shows No lyrics and returns to the timed text](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/lyricsfile-swap.gif)
- GIF · [A track with lyrics replaces one without lyrics](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-change.gif)
- GIF · [Synced lyrics replace plain text](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-next.gif)

### T04

**Change albums**

`p`

**Start** Left pane.

**Event** The user presses p on another album.

**Response** Colors and labels change. The new cover fades in over the old one.

**Check** Album colors stay visible while the image loads. Switch saved tracks with the same cover, then change albums. Check for a flash or a missing cover icon.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/now_playing.rs#L331) · [play-album](commands.md#play-album)

- GIF · [The cover changes between albums](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-art.gif)

### T05

**Focus the lyrics pane**

`Ctrl+H · Shift+Tab from grid · Tab from queue`

**Start** Wide window with lyrics.

**Event** The user presses Ctrl+H, Shift+Tab from the grid or Tab from the queue.

**Response** The pane gains focus without a cursor. The first arrow key highlights the current line. Esc returns to the grid.

**Check** Tab from the grid goes to the queue first. If only links are available, they receive focus on entry.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L2201) · [focus](commands.md#focus) · [focus-next](commands.md#focus-next) · [Route 06](routes.md#route-06)

### T06

**Show the lyrics cursor**

`gl`

**Start** Left pane.

**Event** The user presses gl.

**Response** The current line gains a highlight. For plain text, the cursor appears at the start or middle of the visible text.

**Check** Click in the player bar and press gl. The cursor returns to the current lyric. Esc hides it and returns focus to the grid.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L729) · [goto-lyrics](commands.md#goto-lyrics) · [Route 06](routes.md#route-06)

- GIF · [The highlight resizes as it moves between lines of different heights](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-wrap.gif)

### T07

**Navigate lines**

`j · k · ↑ ↓`

**Start** Lyrics cursor.

**Event** The user presses j or k with the cursor active.

**Response** The highlight slides with the text and adjusts its height for wrapped lines. Playback continues without seeking.

**Check** On the first line, k focuses the links.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L729) · [move](commands.md#move)

- GIF · [The highlight resizes as it moves between lines of different heights](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-wrap.gif)

### T08

**Follow the next line**

**Start** Left pane.

**Event** Playback reaches the next timestamp.

**Response** Current words grow larger and brighter. Lyrics follow playback unless the user reads with the keyboard.

**Check** Keyboard navigation keeps the reading position at the cursor until the user leaves the pane.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1010)

- GIF · [The next line lights up in time with playback](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-follow.gif)

### T09

**Scroll manually**

**Start** Timed lyrics.

**Event** The user scrolls timed lyrics with the wheel.

**Response** Lyrics scroll without seeking.

**Check** After 2.5 seconds of inactivity, lyrics follow playback again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1022)

- GIF · [Lyrics resume following playback after wheel scrolling](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-wheel.gif)

### T10

**Hover over a line**

**Start** Timed lyrics.

**Event** The user hovers over a line in the pane or full screen.

**Response** The line gradually brightens and dims when the pointer leaves.

**Check** Hovering preserves playback position.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1368)

- GIF · [A line brightens on hover and dims as the pointer leaves](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-hover.gif)
- GIF · [Large lyric lines respond to hover in full screen](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-hover.gif)

### T11

**Click to seek**

**Start** Line under the pointer.

**Event** The user clicks a timestamped line.

**Response** Playback jumps to the line and lyrics resume following the music.

**Check** On pause the selected line grows without filling its words. Clicking an untimed line leaves playback unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L778)

- GIF · [Clicking a line seeks to its timestamp](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-click.gif)

### T12

**Seek with Enter**

`Enter`

**Start** Lyrics cursor.

**Event** The user presses Enter on a timestamped line.

**Response** The position indicator jumps to the line's start. Paused playback stays paused.

**Check** On pause the selected line grows and the previous line fades. The word fill starts empty. Plain text cannot trigger seeking.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L767) · [activate](commands.md#activate) · [Playback and audio](playback.md) · [Route 06](routes.md#route-06)

- GIF · [Enter seeks to the selected line](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-enter.gif)

### T13

**Open a line menu**

`Right-click · M · Shift+F10`

**Start** A line under the pointer or selected in the left panel.

**Event** Right-click a line, or select it in the left panel and press M or Shift+F10.

**Response** The menu heading shows the words. Timed lines offer seeking and timing adjustment. Esc closes the menu.

**Check** The menu closes on a track change. A device track without local lyrics never offers another song's local file.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mouse.rs#L767)

- GIF · [The line menu opens the lyrics timing controls](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-context.gif)
- GIF · [Ctrl+C copies the line at the top of the menu and shows a confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/menu-line-key.gif)

### T14

**Copy with the keyboard**

`⌘/Ctrl+C`

**Start** Lyrics cursor.

**Event** The user presses ⌘+C on Mac or Ctrl+C on Windows or Linux.

**Response** The player confirms that it copied the words without their timestamp.

**Check** An open menu takes precedence over the cursor, even when they point to different lines.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mouse.rs#L279) · [copy-selection](commands.md#copy-selection)

- GIF · [A confirmation appears after copying with the keyboard](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-copy.gif)
- GIF · [Ctrl+C copies the line at the top of the menu and shows a confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/menu-line-key.gif)

### T15

**Copy from the menu**

**Start** Line menu.

**Event** The user clicks the words in the menu heading.

**Response** The menu copies the heading line and closes, even in full screen. Cursor position has no effect.

**Check** The copied line has no timestamp. With no lyrics, the menu shows the track title instead.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mouse.rs#L223)

- GIF · [Clicking the line in the menu heading copies it in full screen](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/menu-line-title.gif)

### T16

**Navigate links above lyrics**

`k → h j k l`

**Start** Lyrics cursor.

**Event** On the first lyric line, press k. Keep pressing k to reach the artist row. Move between names with h and l.

**Response** The highlight follows the selected name. When the next artist is hidden, the row reveals their name.

**Check** Reverse direction mid-transition. The names stay legible. Press j below the last row to return to the lyrics.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/now_playing.rs#L652) · [move](commands.md#move)

- GIF · [The focus outline moves between links and buttons](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-link.gif)
- GIF · [The keyboard highlight reaches the fourth artist and reverses during the transition](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cb131dfefdc707ed549506ca57ea14da876aeab7/clips/artist-focus.gif)

### T17

**Hover over a link**

**Start** Track links.

**Event** The user hovers over a label or button.

**Response** The label color or button background changes gradually.

**Check** Moving away restores the original appearance.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/now_playing.rs#L747)

- GIF · [Labels and external links respond to hover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-link-hover.gif)
- GIF · [Links above the lyrics light up in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-link-hover.gif)

### T18

**Follow a library link**

`Enter · g b`

**Start** Track links.

**Event** Click an artist, album or year, or highlight a link and press Enter. Click a count such as +2 to see all artists.

**Response** The library opens the group or album. An artist without an album of their own opens a filter.

**Check** Esc closes the list of names. After you follow a library link, press g then b to return to the previous grid.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3229) · [activate](commands.md#activate) · [back](commands.md#back) · [Library](library.md)

- GIF · [Enter opens the artist. Pressing g then b returns to the album grid](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/focus-lyric-jump.gif)
- GIF · [Clicking +1 opens all four names. Choosing the orchestra filters the library](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cb131dfefdc707ed549506ca57ea14da876aeab7/clips/artist-list.gif)

### T19

**Follow an external link**

`Ctrl+H · k · j · l · Enter`

**Start** Track links.

**Event** Use Ctrl+H to focus the left panel. Press k until you reach the track details. Press j to reach the buttons, then l to pick one and Enter to open it.

**Response** The browser opens the configured address with song details filled in.

**Check** Service tracks fill in {album_artist} and {genre} when supplied. If a button is missing, check the tags its URL needs in `[[links]]`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views.rs#L1418) · [focus](commands.md#focus) · [move](commands.md#move) · [activate](commands.md#activate)

### T20

**Hover over the thumbnail**

**Start** Bottom bar.

**Event** The user hovers over the cover in the bottom bar.

**Response** The cover darkens. A border and a hint appear. Click to open full-screen lyrics.

**Check** The hint disappears when the pointer leaves.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/player_bar.rs#L636)

- GIF · [A tooltip appears over the thumbnail in the player bar](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-cover.gif)

### T21

**Open full-screen lyrics**

`f`

**Start** A track is loaded.

**Event** Press `f` or click the cover in the player bar. Holding `f` keeps lyrics open.

**Response** Lyrics fill the window. Play/Pause loses its glow in full screen. To return, press f or Esc or click Back. If you pressed K to focus the links, press Esc twice.

**Check** In a narrow window, press f while the queue covers the grid. Close lyrics to return to the queue. Press Enter to play the highlighted track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L2374) · [close](commands.md#close) · [toggle-lyrics-fullscreen](commands.md#toggle-lyrics-fullscreen) · [Queue](queue.md) · [Window and focus](window.md) · [Route 06](routes.md#route-06) · [Route 07](routes.md#route-07)

- GIF · [Clicking the cover moves the playback controls into full-screen lyrics](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/focus-lyric-full.gif)
- GIF · [Esc closes full-screen lyrics in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/focus-full-back.gif)
- GIF · [Esc returns from full-screen lyrics and Up next to the album grid](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/focus-full-wide.gif)
- GIF · [Esc reveals the queue and Enter plays the highlighted track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/focus-full-queue.gif)
- GIF · [Press f during playback and press f again to watch the light move with Pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c735ca828fd27e1de690350b59f57da4a44d9c7f/clips/bar-play-flight.gif)

### T22

**Narrow the window**

**Start** A song has synced lyrics in the left panel.

**Event** Press gl to select the current line, then j for the next one. Narrow the window until the panel no longer fits.

**Response** Lyrics fill the window. Widen it again to return to the same line in the panel.

**Check** Try widening the window mid-transition. Enter still seeks to the selected line. Esc in the narrow window closes lyrics and clears the selection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#moving-between-areas) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L955) · [Window and focus](window.md) · [Route 09](routes.md#route-09)

- GIF · [The lyrics fill the narrow window and return to the left panel as the window widens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f1714ed4485d19f0b858bfbfd860fef1e0e82303/clips/window-expand.gif)

### T23

**Skip a track with Up next visible**

`] · [ · 3] · 3[`

**Start** Full-screen lyrics in a wide window.

**Event** Press ] or 3] to skip one or three tracks. At the start of the next song, 3[ goes back three. After three seconds it goes back two by default.

**Response** Up next shows up to eight tracks in wide windows. Rows slide up as tracks advance and down when you go back.

**Check** Reverse a skip before the slide ends. The list stays readable. With reduced motion the rows change in place. The column hides when no tracks follow.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_screen.rs#L1372) · [next](commands.md#next) · [previous](commands.md#previous) · [Queue](queue.md)

- GIF · [Esc returns from full-screen lyrics and Up next to the album grid](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/focus-full-wide.gif)
- GIF · [Up next follows two skips and a quick change of direction](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/focus-full-upnext.gif)
- GIF · [Up next moves forward three tracks and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/focus-full-skip-many.gif)

### T24

**Show a track without lyrics**

**Start** Full screen lyrics.

**Event** A song without lyrics starts.

**Response** The title, links and lyrics status appear below the cover. In a short window they sit beside it, clear of the playback controls.

**Check** Set `:ui-scale 150` and shorten the window. Click the waveform. The song jumps to that time and the album stays closed. Go back to a track with lyrics. The current line fits above the controls.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_screen.rs#L233) · [next](commands.md#next) · [previous](commands.md#previous)

- GIF · [The cover moves to the center when no lyrics are available](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-none.gif)

### T25

**Focus track links**

`K · ↑ · h · l · j · k · Tab · Enter`

**Start** Full screen lyrics.

**Event** In a narrow window or on a song without lyrics, press K, ↑ or h.

**Response** K or ↑ selects the bottom row. Press h to start at the first link. Tab and l move forward. Use j and k to change rows. The selected button scrolls into view.

**Check** Add several link buttons. Scroll the selected button out of view. Enter reveals it, then Enter opens it. Esc leaves the links. In a wide window with lyrics, press f and use the left panel.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_screen.rs#L1024) · [activate](commands.md#activate) · [focus-next](commands.md#focus-next) · [focus-previous](commands.md#focus-previous) · [move](commands.md#move)

- GIF · [Focus moves between links beneath the large cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-none-link.gif)
- GIF · [Focus moves between rows of links in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-links.gif)
- GIF · [Links above the lyrics light up in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-link-hover.gif)

### T26

**Read plain text**

`j · k`

**Start** Full screen lyrics.

**Event** The user presses j or k in untimed lyrics.

**Response** Words scroll without seeking. Resizing preserves the reading position.

**Check** If timestamps arrive, holding j or k continues scrolling until playback tracking resumes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1202) · [seek-line](commands.md#seek-line)

- GIF · [Plain lyrics scroll without seeking](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-plain.gif)
- GIF · [Synced lyrics replace plain text](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-next.gif)

### T27

**Seek by line**

`j · k · ( · )`

**Start** Timed lyrics in the pane or full screen.

**Event** The user presses ( or ). Full screen also accepts k and j.

**Response** The ) key advances. The ( key restarts the line or goes back within its first 1.5 seconds. The fill fades where it stopped. Skipping a break leaves the dots at their last brightness as they shrink.

**Check** Intros and breaks count as lines. Seek on a device after adjusting timing. The next line starts at the adjusted time. Going back stops at the song's start.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1153) · [seek-line](commands.md#seek-line) · [Route 06](routes.md#route-06) · [Route 09](routes.md#route-09)

- GIF · [Selecting lines seeks forward and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-seek.gif)
- GIF · [The word fill fades when playback jumps between lines](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyrics-word-seek.gif)

### T28

**Page through lyrics**

`PgUp/Dn · Ctrl+D · Ctrl+U`

**Start** Full screen lyrics.

**Event** The user presses Page Down or Page Up or moves by half a page.

**Response** Lyrics shift without seeking. Timed lyrics return to playback after 2.5 seconds.

**Check** After manual scrolling, j and k still seek through timed lyrics.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1229) · [half-page](commands.md#half-page) · [page](commands.md#page)

- GIF · [The lyrics scroll by a page and return to the current words](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-page.gif)

### T29

**Show a musical break**

**Start** Timed lyrics.

**Event** Lyrics contain a blank line, ♪ or a gap of at least five seconds between Lyricsfile parts.

**Response** After the last voice ends, three dots light up in sequence. The next line replaces them.

**Check** If the opening word has no end and the second starts at least ten seconds later, the dots count down to two seconds before the second word. A blank line prevents a second countdown. The next vocal and LRC timestamps stay in place.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L2305)

- GIF · [Three dots track the gap between voices through a seek](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-gap.gif)
- GIF · [Dots fill one by one during a break in the vocals](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-gap.gif)

### T30

**Seek and adjust volume**

`m · + · - · Esc`

**Start** Full screen lyrics.

**Event** Click the waveform to seek. Use the speaker or the side mouse buttons for volume.

**Response** Seeking moves the lyrics. Narrow the window to fade the slider out and extend the waveform. Widen it midway to reverse. The speaker mutes or opens the slider. Esc closes it first. Forward raises volume and Back lowers it.

**Check** With Reduce Motion only the fade remains. Hold the slider at 50%, press m, toggle full screen with F11 or Ctrl+⌘+F on Mac and release. It stays muted at 50%. Repeat with a waveform drag. The song stays put. Click to seek even without lyrics.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_screen.rs#L632) · [volume](commands.md#volume) · [mute](commands.md#mute) · [seek](commands.md#seek) · [Playback and audio](playback.md)

- GIF · [The waveform responds to hover and seeking](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-control.gif)

### T31

**Swipe to change tracks**

`Two-finger swipe`

**Start** Full screen lyrics.

**Event** The user swipes sideways with two fingers over lyrics or artwork.

**Response** A left swipe starts the next song. A right swipe invokes Previous. Opening with f disables pane gestures.

**Check** The user swipes on a physical trackpad. After f, panes stay closed. In a narrow window with an expanded left pane, its edge handles closing first. Center swipes switch tracks with trackpad_track_swipes enabled and an active album. Reversing before the threshold cancels.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/swipe.rs#L180) · [next](commands.md#next) · [previous](commands.md#previous)

Motion without a recording · Track change

### T32

**Return to the grid**

`/ · gp`

**Start** Full screen lyrics.

**Event** The user presses / or gp or switches tabs.

**Response** The player closes full screen lyrics before navigating.

**Check** The Back hint follows the assigned gamepad button. Help and colon commands can open over lyrics.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/dispatch.rs#L388) · [filter](commands.md#filter) · [goto-playing](commands.md#goto-playing) · [view](commands.md#view) · [Library](library.md) · [Route 06](routes.md#route-06) · [Route 07](routes.md#route-07) · [Route 09](routes.md#route-09)

### T33

**Choose a background**

`v`

**Start** Full screen lyrics.

**Event** The user presses v in full screen.

**Response** The next background fades in. Hold `v` to check that it changes once. Press it again during the fade to keep cycling without a flash. The player remembers your choice.

**Check** Type `:lyrics-visual aurora` to select Aurora directly.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [lyrics-visual](commands.md#lyrics-visual)

- GIF · [Glow changes during playback and on pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-glow.gif)
- GIF · [Aurora reverses early and then completes a full transition](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c2c64c77d8db61b0bcdb991e31ce6bc382e712a3/clips/visual-cancel-after.gif)
- GIF · [Halo bands move around the cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-halo.gif)
- GIF · [Bright dots move across the Drift background](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-drift.gif)
- GIF · [The animated background switches off](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-off.gif)

### T34

**Glow background**

**Start** Full screen lyrics.

**Event** The user switches from Off to Glow.

**Response** A soft glow appears in the center and brightens as volume rises.

**Check** The v key switches to Aurora.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_visual.rs#L352) · [lyrics-visual](commands.md#lyrics-visual)

- GIF · [Glow changes during playback and on pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-glow.gif)

### T35

**Aurora background**

**Start** Full screen lyrics.

**Event** The user switches from Glow to Aurora.

**Response** Three clouds drift across the screen. Each swells and brightens smoothly with the bass, mids or treble.

**Check** New profiles start with Aurora. Space pauses the music and stops the clouds. Press v for Halo.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_visual.rs#L385) · [lyrics-visual](commands.md#lyrics-visual)

- GIF · [Aurora starts and stops moving](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c2c64c77d8db61b0bcdb991e31ce6bc382e712a3/clips/focus-full-aurora.gif)
- GIF · [Aurora reverses early and then completes a full transition](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c2c64c77d8db61b0bcdb991e31ce6bc382e712a3/clips/visual-cancel-after.gif)

### T36

**Halo background**

**Start** Full screen lyrics.

**Event** The user switches from Aurora to Halo.

**Response** Bars pulse around the cover. Bass appears above it and high frequencies at the sides.

**Check** The ring shrinks with the cover in a narrow window. The v key switches to Drift.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_visual.rs#L422) · [lyrics-visual](commands.md#lyrics-visual)

- GIF · [Halo bands move around the cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-halo.gif)

### T37

**Drift background**

**Start** Full screen lyrics.

**Event** The user switches from Halo to Drift.

**Response** Bright dots rise. The music controls their speed and brightness.

**Check** The v key turns the background off.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_visual.rs#L511) · [lyrics-visual](commands.md#lyrics-visual)

- GIF · [Bright dots move across the Drift background](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-drift.gif)

### T38

**Turn off the background**

**Start** Full screen lyrics.

**Event** The user switches from Drift to Off.

**Response** The moving background fades out. Lyrics and buttons remain. The spectrum works independently.

**Check** The user toggles the spectrum separately. The v key returns to Glow.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_visual.rs#L69) · [lyrics-visual](commands.md#lyrics-visual)

- GIF · [The animated background switches off](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-off.gif)
- GIF · [Aurora reverses early and then completes a full transition](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c2c64c77d8db61b0bcdb991e31ce6bc382e712a3/clips/visual-cancel-after.gif)

### T39

**Toggle spectrum bars**

`b · :lyrics-bars 32`

**Start** Full screen lyrics.

**Event** The user presses b or enters :lyrics-bars 32.

**Response** In a narrow window, the bars grow as the lyrics shift. If the track details would crowd the lyrics, the bars appear under the cover. Pressing b again reverses the transition.

**Check** Hold `b` to toggle once. Shorten the window at 150% scale. The bars stay clear of the current line, links and waveform. Press b to hide them. The player saves counts between 12 and 48.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_screen.rs#L845) · [lyrics-bars](commands.md#lyrics-bars)

- GIF · [Pressing b shifts the labels and reveals the spectrum in 240 ms](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyrics-bars-toggle.gif)
- GIF · [The spectrum below the cover stops on pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-bars.gif)
- GIF · [The spectrum moves beside the cover in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-narrow.gif)

### T40

**Pause with lyrics open**

`Space`

**Start** Full screen lyrics.

**Event** The user presses Space or clicks Pause.

**Response** The background and spectrum settle to a stop. Press Space again to resume.

**Check** Settings → Appearance → Reduce motion keeps the background still. `:power-mode saver` hides it and the spectrum.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics_visual.rs#L204) · [play-pause](commands.md#play-pause) · [Playback and audio](playback.md)

- GIF · [Aurora starts and stops moving](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c2c64c77d8db61b0bcdb991e31ce6bc382e712a3/clips/focus-full-aurora.gif)
- GIF · [The spectrum below the cover stops on pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-full-bars.gif)

### T41

**Adjust lyrics timing**

`> · <`

**Start** Timed lyrics.

**Event** The user presses > to delay lyrics or < to advance them by 0.1 seconds.

**Response** The offset appears at the bottom. The player remembers it for this song.

**Check** Run :lyrics-offset +0.5. Try > in the grid. Repeat in honeyamp while controlling a device. The paused local song keeps its own timing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3666) · [lyrics-offset](commands.md#lyrics-offset)

- GIF · [The lyrics offset changes and resets to zero](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-offset.gif)

### T42

**Reset a song offset**

`Backspace`

**Start** Song timing adjustment.

**Event** The user presses Backspace in lyrics.

**Response** The song's custom offset resets to zero. A local lyrics file can still specify its own timing with [offset:].

**Check** Reset one song, then reopen it. Its offset stays at zero. The offset of a different track in the paused queue stays unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3666) · [lyrics-offset](commands.md#lyrics-offset)

- GIF · [The lyrics offset changes and resets to zero](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/focus-lyric-offset.gif)

### T43

**Adjust device delay**

`:output-delay +20`

**Start** Timed lyrics.

**Event** The user enters :output-delay +20.

**Response** A hint shows the delay for lyrics and spectrum in milliseconds.

**Check** The :output-delay reset command restores the system value. A fixed output_delay takes priority.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#output-delay) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3510) · [output-delay](commands.md#output-delay) · [Settings](settings.md)

### T44

**Read local lyrics**

**Start** New track.

**Event** The player reads tags and the adjacent .lrc file.

**Response** Timed local lyrics take priority. For equal formats, the player prefers the .lrc file.

**Check** Empty files are skipped. You can scroll untimed text unless Synced lyrics only is on.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-library/src/lyrics.rs#L565) · [Files and history](files.md) · [Route 06](routes.md#route-06) · [Route 07](routes.md#route-07)

### T45

**Look up lyrics in LRCLIB**

**Start** New track.

**Event** Start a song in Auto with network and LRCLIB access. Try Keep offline on an album.

**Response** Playback checks the current and next local tracks or the current stream or device track. Saving music checks missing lyrics. Instrumental marks block requests.

**Check** Wait for the reply before showing a missing lyrics label. Devices must report a track ID. A guest can move between artist and title if the length and artists match.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L1217) · [Settings](settings.md) · [Music services](service.md) · [Route 07](routes.md#route-07)

### T46

**Use local lyrics**

`:lyrics-source local`

**Start** A local file with lyrics, a stream, an Offline copy or a track on another device.

**Event** Choose Use local lyrics in the line menu if available, or run :lyrics-source local.

**Response** The LRCLIB label fades and its gap shrinks. The old text fades out before local lines appear. A stream or device track without local lyrics shows no text.

**Check** A request already sent can finish. Offline skips new lookups. Cached lines disappear from search. If no local text can show, the player explains why.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3625) · [lyrics-source](commands.md#lyrics-source) · [Route 07](routes.md#route-07)

- GIF · [The LRCLIB credit fades and returns before a track change](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyrics-credit-fade.gif)
- GIF · [The line menu switches to local lyrics and back to automatic selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/lyricsfile-choice.gif)

### T47

**Choose lyrics automatically**

`:lyrics-source auto`

**Start** Online lyrics are off for this track.

**Event** The user chooses Use automatic lyrics.

**Response** Words mode prefers timed Lyricsfile, then timed local lyrics, then online LRC. Lines mode prefers synced local lyrics.

**Check** Switch back midfade without a flash. Online lyrics return on the device. Restart without a connection. Local files and saved songs show cached lyrics.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3625) · [lyrics-source](commands.md#lyrics-source) · [Route 06](routes.md#route-06) · [Route 07](routes.md#route-07)

- GIF · [The line menu switches to local lyrics and back to automatic selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/lyricsfile-choice.gif)
- GIF · [The LRCLIB credit fades and returns before a track change](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyrics-credit-fade.gif)
- GIF · [The source credit sits below wrapped lyrics in a short window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-credit.gif)

### T48

**Retry a lyrics request**

`:lyrics-fetch`

**Start** Lyrics lookup.

**Event** After a miss or a change to the artist or title, run `:lyrics-fetch`.

**Response** Auto retries for the playing song, including one on another device. Local mode, instrumental marks and an idle device prevent a request.

**Check** Manual retry skips the wait of 15 minutes after a network error or one week after a miss. The player keeps timed lyrics if the reply has none.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L1328) · [lyrics-fetch](commands.md#lyrics-fetch)

### T49

**Fetch album lyrics**

`:lyrics-fetch album`

**Start** An album or one of its tracks is selected in the library.

**Event** Run :lyrics-fetch album.

**Response** The player skips local synced lyrics. The count covers only the tracks it checks and reports how many have synced lyrics.

**Check** Repeat while busy. Check the original total and one completion message. Search and filter now match the lyrics chosen for playback, even offline.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L1385) · [lyrics-fetch](commands.md#lyrics-fetch)

### T50

**Scroll a long title**

`Hover`

**Start** Left pane.

**Event** The user holds the pointer over a long track title.

**Response** The ellipsis fades. Descenders on g and y remain visible as the title scrolls.

**Check** Moving away returns the title to the start. Saver mode and reduced motion keep the ellipsis.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/now_playing.rs#L1129)

- GIF · [A long title scrolls at 2× scale and returns to an ellipsis](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/title-scroll.gif)

### T51

**Select a lyrics version**

`:lyrics-sync · :lyrics-sync lines · :lyrics-sync words`

**Start** Automatic source selection. Lines mode is the default.

**Event** The user switches sync mode or the player loads lyrics.

**Response** Lines mode first tries synced local text, then a line version, then whole lines from word timings. The source and language fade in over 320 ms.

**Check** Switch while paused in both views. The position and a device track's timing stay put. Restart to check persistence. Local mode keeps online lyrics off.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/lyrics.rs#L183) · [lyrics-sync](commands.md#lyrics-sync) · [Route 06](routes.md#route-06) · [Route 07](routes.md#route-07)

- GIF · [The LRCLIB credit fades and returns before a track change](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyrics-credit-fade.gif)
- GIF · [Words fill in the lyrics panel](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-panel.gif)
- GIF · [Two vocal parts appear together in full screen](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-duet.gif)
- GIF · [The source credit sits below wrapped lyrics in a short window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-credit.gif)

### T52

**Highlight a word or syllable**

**Start** The lyrics include word or syllable times.

**Event** Playback reaches the start of a segment.

**Response** The next word-timed line starts moving into place up to 80 ms early. Color starts to fill each word as it is sung. At 120 Hz and above, scrolling and active fill share every other frame.

**Check** Short syllables have a weaker white gleam. Sung text retains the cover tint until the line changes. Surrounding spaces consume no fill time. Reduced motion changes color immediately without the bright accent. In the foreground the maximum rates are 60, 60 and 90 updates per second at 60, 120 and 180 Hz respectively. Unknown rates cap at 60. In an active window at 180 Hz with steady fill and default rates, the spectrum, glow and playhead update on the same frames as the words. Automatic line changes match the active fill rate. Input, manual scrolling, notifications or transitions without fill may add frames. In the background, a lower limit makes the highlight move in larger steps without losing sync. Seeking still updates the words immediately.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L2858) · [Route 07](routes.md#route-07)

- GIF · [Words fill in the lyrics panel](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-panel.gif)
- GIF · [Lyricsfile highlights one line at a time like LRC](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-lines.gif)
- GIF · [Words fill one at a time, including the shortest ones](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/lyricsfile-short.gif)
- GIF · [Reduced motion changes word color without movement](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-reduce.gif)

### T53

**Highlight two voices**

**Start** Automatic source selection.

**Event** Another voice enters before the main line ends.

**Response** Both parts light up independently. A short echo leaves the main line in place.

**Check** The fill fades at line end even during a long instrumental break.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L538)

- GIF · [Two vocal parts appear together in full screen](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-duet.gif)
- GIF · [Three dots track the gap between voices through a seek](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-gap.gif)

### T54

**Pause and seek**

`Space`

**Start** Automatic source selection.

**Event** The user pauses and selects a new time.

**Response** The fill freezes. Seeking recalculates the fraction of each segment for both voices.

**Check** At a line start the selected line is bold with no word fill. The previous line loses its tint unless it is still being sung. Midword pauses keep the partial fill.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/lyrics.rs#L1368)

- GIF · [Both vocal parts follow pauses and seeking](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-seek.gif)

### T55

**Handle untimed lyrics**

`:instrumental · :instrumental pulse · :instrumental strings · :instrumental none`

**Start** Automatic source selection.

**Event** Lyricsfile contains only plain text or an instrumental flag.

**Response** Timed lyrics take priority. Otherwise the player shows plain text unless Synced lyrics only is on. The Instrumental label still fades in.

**Check** With Synced lyrics only off, cached plain text appears offline without a restart. Neither a cache build nor a manual lookup replaces synced lyrics with plain text.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics-from-lrclib) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/lyrics.rs#L472) · [instrumental](commands.md#instrumental) · [Route 07](routes.md#route-07)

- GIF · [Local LRC lyrics stay visible when the response lacks timestamps](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-fallback.gif)
- GIF · [Instrumental and the source credit switch as tracks change and switch back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-instrumental.gif)

### T56

**Mark a track as instrumental**

`,i · :force-instrumental`

**Start** A song plays locally or on a device that reports its track ID.

**Event** Press ,i or run :force-instrumental.

**Response** Instrumental replaces the lyrics. LRCLIB skips the song in cache builds, album lookups and offline downloads.

**Check** Mark during lookup. A late reply must not restore lyrics in search or playback. Restart and press ,i again. The previous source returns. Files stay unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3599) · [force-instrumental](commands.md#force-instrumental) · [Route 07](routes.md#route-07)

Motion without a recording · The lyrics give way to the selected instrumental animation. Check Strings, Pulse and reduced motion.

### T57

**Hide untimed lyrics**

`Enter`

**Start** A local track, stream or track on another device has lyrics without timestamps.

**Event** Turn on Synced lyrics only in Settings → Playback.

**Response** The panel says No synced lyrics. The player keeps files and cached lyrics. Tracks marked Instrumental keep that label.

**Check** Turn it off. Plain lyrics return in search and playback for local files and during playback in Offline. Turn it back on. A synced line at 00:00 still matches.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L1217) · [Settings](settings.md) · [Search and commands](search.md) · [Route 07](routes.md#route-07)

- GIF · [Hide untimed lyrics from a paused track in Settings → Playback](https://raw.githubusercontent.com/archhaze24/honeyamp-media/d15ecf619632ae886e0f42e81f01d4fad02911e4/clips/synced-lyrics.gif)

### T58

**Like the playing track**

`L`

**Start** Play a track in a service with likes. Press f for full-screen lyrics.

**Event** Press L or click the heart next to Back.

**Response** The heart fills when the service accepts the like. Press L again to remove it. Lyrics stay open.

**Check** Highlight a different track before pressing f. Only the playing track should change. A rejected change leaves the heart alone.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1421) · [like](commands.md#like) · [Music services](service.md)

- Demo · [The heart next to Back fills and empties while full-screen lyrics stay open.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/788ed3bbf1ea6c9479a446d9fc1f0154d2ff3214/clips/lyrics-heart.gif)
