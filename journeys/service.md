# Music services

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Source switching, browsing, searching, streaming and recovering from failures.

[Open the map](service.canvas)

### U01

**Choose a source**

**Start** A music service plugin is enabled.

**Event** Type `:source`, select a service and press Enter. In Settings → Plugins → Installed, choose Open service on its page or change Music source.

**Response** Service tabs open without interrupting playback. A progress ring appears only if loading takes more than 150 ms.

**Check** Open service has focus after sign-in. A paused track stays paused. Dialogs block `:source local` in global search. Shelf lists tracks without artists.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins.rs#L832) · [Plugins](plugins.md) · [Route 10](routes.md#route-10) · [Route 11](routes.md#route-11) · [Route 12](routes.md#route-12) · [Route 18](routes.md#route-18)

- Demo · [Choosing Orbit as the music source keeps the local track playing](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-source-select.gif)
- Demo · [Open service switches to Orbit while the local track keeps playing](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-open-service.gif)

### U02

**Switch tabs**

`gv · gt · gT`

**Start** Service home.

**Event** Click a tab, use gt or gT to switch, or press gv to list all tabs.

**Response** The highlight wraps at either end. Sections can fade in unless Reduce Motion is on. Return within 90 seconds to resume the filter and selection unless an action requested a refresh.

**Check** 3gt opens the third tab. 3gT goes back three tabs, even while the service starts. Wide headers show the gamepad controls.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L1829) · [next-view](commands.md#next-view) · [previous-view](commands.md#previous-view) · [view](commands.md#view) · [tab-list](commands.md#tab-list) · [Route 12](routes.md#route-12)

- Demo · [The highlight follows the selected service tab](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-tabs.gif)

### U03

**Jump to a tab**

`g → letter · App modifier + 1 to 7`

**Start** Service page.

**Event** Press `g` and a suggested letter. For tabs 1 to 7, hold Command on macOS or Alt on Windows and Linux and press the number.

**Response** The letter opens the tab immediately. If the service has three tabs, 4gt shows a hint and keeps the current tab.

**Check** If the service has Home, compare `go` with pressing `?`, typing `go` and pressing Enter. Both open Home even if another tab has the same title or a number.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/shortcuts.rs#L125) · [view](commands.md#view)

- Demo · [Pressing g shows shortcut hints and pressing a opens Albums](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-shortcut.gif)

### U04

**Swipe between tabs**

`Two-finger swipe`

**Start** Service page.

**Event** Turn on Swipe between views. Move the page left for the next tab or right for the previous tab.

**Response** When scrolling stops, the tab changes once. A short or reversed swipe brings the page back.

**Check** On Mac, follow your fingers. On Windows precision touchpads and Wayland, follow the page.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/swipe.rs#L180)

Motion without a recording · Tab moves

### U05

**Find the playing album**

`gp`

**Start** Another library.

**Event** The user presses gp while a service track plays in another library view.

**Response** The album opens, or the track itself if it has no album. A ring shows progress on slower requests.

**Check** For a track without an album, gp opens the track itself. Esc restores the previous source.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L183) · [goto-playing](commands.md#goto-playing) · [Route 14](routes.md#route-14)

### U06

**Find the playing track**

`gP`

**Start** Another library.

**Event** The user presses gP while browsing another library during service playback.

**Response** The previous page disappears and the track fades in.

**Check** Esc cancels the transition or returns to the previous library.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1371) · [goto-playing-track](commands.md#goto-playing-track) · [Route 14](routes.md#route-14)

### U07

**Resume a library queue**

`:resume-library`

**Start** Browsing a service. Each library saves its queue automatically.

**Event** Run `:source local`. If your local music is not playing, run `:resume-library`, even after a service refused a stream.

**Response** Playback resumes at the saved position. If the saved track is missing or fewer than half the tracks remain, the active queue stays intact.

**Check** If a drive was disconnected, reconnect it and run `:rescan-library` before resuming. Missing files drop out of a restored queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [resume-library](commands.md#resume-library) · [Queue](queue.md) · [Route 14](routes.md#route-14)

- Demo · [The :resume-library command resumes the selected source's queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-resume.gif)
- Demo · [After Replay refuses the stream, :source local and :resume-library bring back the local track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/relay-resume.gif)

### U08

**Move between sections**

`↑ ↓ ← →`

**Start** Service home.

**Event** Use ↑ and ↓ between sections and ← and → between covers in the same row.

**Response** The outline follows the item through grids and rows of different sizes. A notice never takes focus.

**Check** Resize a three-column grid. Move into the next section and back. The previous column stays selected if it still fits.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/native.rs#L1345) · [move](commands.md#move)

- Demo · [The outline moves from the artist portrait to the list and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-sections.gif)

### U09

**Show the full list**

`A`

**Start** Service page.

**Event** The user presses A in a section or clicks Show All.

**Response** The list opens. Back returns to the section.

**Check** Try Recent from the service and Recent from your listening history. Each opens its own list. Unlinked sections omit Show All. Gamepad input hides A.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L174)

- Demo · [A opens all the top tracks and Esc returns to the section](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/svc-show-all.gif)

### U10

**Expand an album**

`Enter · Esc`

**Start** Service page.

**Event** The user presses Enter on an album or playlist cover.

**Response** A panel opens with the tracks. Play appears only when the source can play at least one of them.

**Check** Switch covers in one row. The new tracks load their own artwork. Loading more items keeps the same panel open.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/native.rs#L977) · [open](commands.md#open)

- Demo · [An album opens for track navigation and closes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-album.gif)

### U11

**Play from a track**

`Enter`

**Start** Open a service album or track list. Include a saved song and one whose copy has expired.

**Event** Press Enter on a track.

**Response** A matching saved copy plays locally. An expired copy needs a stream. An unavailable row never starts another song.

**Check** On an artist page with shuffle off, choose the second popular track. The third plays next. Check Show All too. While tracks load, switch sources, press Stop or play another queue entry. A late reply cannot change the active source, restart playback or interrupt the new song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/native.rs#L1128) · [activate](commands.md#activate) · [open](commands.md#open) · [Playback and audio](playback.md) · [Route 18](routes.md#route-18)

- Demo · [Enter starts Dawn Flight, the third track in the open album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-album-play.gif)

### U12

**Play the whole album**

`p · Shift+Enter`

**Start** Service page.

**Event** The user presses p on an album.

**Response** A closed tile plays the release. In an open panel, Play starts at the first playable track.

**Check** For an external player, check the selected device. If two albums load out of order, only your latest choice may start.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api.rs#L390) · [play-album](commands.md#play-album) · [play-selection](commands.md#play-selection) · [Queue](queue.md)

- Demo · [Pressing p starts an album in the grid](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-play-album.gif)
- Demo · [The queue stays unchanged when the sample album lacks a track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-missing.gif)

### U13

**Select a track**

`h j k l · ← ↑ ↓ → · PgUp/Dn · Home · End`

**Start** Track list.

**Event** Hold j to move down, then k to go back up. Use h and l to move across columns.

**Response** The selection outline follows the cursor even when the next track starts. Hold a key to scroll. Columns fill from left to right.

**Check** At either edge, h or l stops. Page Down moves up to ten rows. Resize and check your selection. Start a track and advance playback. The triangle and shading move to the next song. Durations stay aligned. Shift+L still likes the selected song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-lists-in-music-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L2525) · [bottom](commands.md#bottom) · [half-page](commands.md#half-page) · [move](commands.md#move) · [page](commands.md#page) · [top](commands.md#top)

- Demo · [The outline crosses the covers moving down the list and back up](https://raw.githubusercontent.com/archhaze24/honeyamp-media/7e6636a240244a4cdfb8112d64e4e20d70eac479/clips/svc-rows.gif)
- Demo · [The outline stays in place as tracks scroll past it, then moves up when the direction changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/7e6636a240244a4cdfb8112d64e4e20d70eac479/clips/svc-track-scroll.gif)
- Demo · [Page Down and Page Up scroll the track list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/7e6636a240244a4cdfb8112d64e4e20d70eac479/clips/svc-page.gif)
- Demo · [The selection moves between tracks in two columns](https://raw.githubusercontent.com/archhaze24/honeyamp-media/7e6636a240244a4cdfb8112d64e4e20d70eac479/clips/svc-columns.gif)

### U14

**Scroll a list**

**Start** Full list.

**Event** The user scrolls with a wheel or trackpad.

**Response** The list scrolls smoothly. Trackpad scrolling retains momentum. A long swipe stops at the first or last row with the labels and covers still visible.

**Check** Resize after scrolling the selection out of view. Does the first visible track stay in view? The first Enter reveals the selection without playing it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-lists-in-music-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L947) · [scroll-to-cursor](commands.md#scroll-to-cursor)

- Demo · [Enter brings the selected track back into view after scrolling](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/svc-wheel.gif)

### U15

**Load more rows**

**Start** Unfiltered list.

**Event** The user opens a playlist or Liked tracks, or scrolls near the end of another list.

**Response** Scroll near the end to see more with Data Saver on in Settings → Network. New rows fade in. Playback loads tracks on its own.

**Check** Play a long list of liked tracks with shuffle off. Switch tabs. Does playback follow the order of your likes without scrolling? No new rows should appear in the other tab.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-lists-in-music-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/native.rs#L609)

- Demo · [End loads the next page at the bottom of the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-pagination.gif)

### U16

**Open an item menu**

`M · Shift+F10 · Right click · Esc`

**Start** A list or grid in a music service.

**Event** Select a track. Press M or Shift+F10, then Esc. Right-click another track.

**Response** The menu offers actions such as Add to playlist…, Start track radio and Keep offline when available. Esc closes it. On playable tiles, `p` plays and `i` or `a` queues the track.

**Check** Use the wheel to scroll the selection out of view. M reveals it. Press again to open its menu. Services that only offer browsing omit playback actions.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-lists-in-music-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L2268) · [context-menu](commands.md#context-menu)

- Demo · [M and Shift+F10 open the menu next to two different tracks in Recently played](https://raw.githubusercontent.com/archhaze24/honeyamp-media/7e6636a240244a4cdfb8112d64e4e20d70eac479/clips/svc-key-menu.gif)
- Demo · [The track menu opens and the highlight moves before Esc closes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/77dbf65fa18179b34344332fcc64a33d8e6153ab/clips/svc-menu.gif)

### U17

**Open a track page**

`o · Esc · gb`

**Start** Full list.

**Event** Find a track with Open in its Shift+F10 menu. Close the menu and press o. Try a list, an album panel and search results in the main window.

**Response** The track opens with focus on its row. The heading uses a larger cover even if the list already shows its thumbnail. An error or Esc before the response keeps the list open.

**Check** After Esc and k, a late response must leave the list open. The user presses a to queue the adjacent track. After a failure, the user tries another row.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-lists-in-music-services) · [open](commands.md#open)

- Demo · [The list returns and the third track reopens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-track.gif)
- Demo · [A track opens from the right column and Esc returns to the same entry](https://raw.githubusercontent.com/archhaze24/honeyamp-media/77dbf65fa18179b34344332fcc64a33d8e6153ab/clips/svc-track-page.gif)

### U18

**Focus track controls**

`↑ then ← or →`

**Start** Track page.

**Event** On the first row, the user presses ↑, then ← or →.

**Response** Focus moves to the available controls. An external device can append a track but cannot play it next.

**Check** ↓ or Esc returns focus to the list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L362) · [close](commands.md#close) · [move](commands.md#move)

- Demo · [Focus moves from the first row to the buttons, the artist and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-track-focus.gif)

### U19

**Highlight an artist**

**Start** Track controls.

**Event** The user presses ↑ from the buttons or hovers over the artist name.

**Response** The outline surrounds the link. The name brightens on hover.

**Check** ↓ returns focus to the buttons. Without an unambiguous link, the name stays plain text.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L472) · [move](commands.md#move)

- Demo · [Focus moves from the first row to the buttons, the artist and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-track-focus.gif)
- Demo · [The artist name and adjacent button respond to hover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-artist-hover.gif)

### U20

**Open an artist profile**

`Enter · Esc`

**Start** Artist link.

**Event** The user clicks the name or presses Enter on the link.

**Response** Artists can have a custom header, rows and grids. Albums keep the ordinary layout. Esc cancels loading or returns to the track.

**Check** Open the profile after a thumbnail loads. Check the full cover and controls. Cancel a delayed request. A late reply keeps focus on the track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L284) · [activate](commands.md#activate) · [open](commands.md#open)

- Demo · [The artist link opens the artist page and Back restores the track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-artist.gif)

### U21

**Play next**

`i`

**Start** Track controls.

**Event** From the first row of a track page, press ↑ to focus a button above the list. Press `i`.

**Response** The song named at the top goes next in the active queue, even if a local track is playing.

**Check** Press ↓ or Esc to return to the list. On a row or track tile, `i` queues only that track. An external player offers no Play next action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L262) · [play-next](commands.md#play-next) · [Queue](queue.md)

- Demo · [With a button above the list selected, i puts Dawn Flight next and a adds it again at the end](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-title-queue.gif)

### U22

**Append to the queue**

`a`

**Start** Track controls.

**Event** Press ↑ from the first row to focus a button above the list, then press `a`.

**Response** The song named at the top joins the end of the active queue, even if a local track is playing.

**Check** Press ↓ or Esc to return to the list. On a row or a track tile, `a` appends only that track. With external playback, check the device queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L262) · [queue-add](commands.md#queue-add) · [Queue](queue.md)

- Demo · [With a button above the list selected, i puts Dawn Flight next and a adds it again at the end](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-title-queue.gif)

### U23

**Choose a service playlist**

`P · Esc`

**Start** The service lets you add this track.

**Event** Select a track and press P. Try a row, a tile and the heading on a track page.

**Response** Only editable playlists in this account appear. Esc cancels without changing the queue.

**Check** Recently played keeps this action after a restart if the plugin supports it. If the menu has no Add to playlist… item, P does nothing. Local playlists stay in Local library.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#edit-a-playlist-in-a-music-service) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/shortcuts.rs#L80) · [add-to-playlist](commands.md#add-to-playlist) · [Selections and playlists](playlists.md)

- Demo · [P opens the service playlist picker and Esc cancels](https://raw.githubusercontent.com/archhaze24/honeyamp-media/06b42074d18a7f76357eb1886c0ead96e806be87/clips/svc-playlist-picker.gif)

### U24

**Open a related page**

`gca · gcr`

**Start** Full list.

**Event** The user presses gca or gcr on a linked item.

**Response** The selected item's album or artist opens. Without a matching link, the page stays open.

**Check** Back returns to the selected row.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L2525) · [goto-cursor](commands.md#goto-cursor)

- Demo · [The gcr shortcut opens the selected track's artist and Esc returns to the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/svc-related.gif)

### U25

**Return to an item**

`Esc · gb`

**Start** Related page.

**Event** The user presses Esc or gb or clicks Back.

**Response** Back closes an active filter first, then restores the previous page, query and source.

**Check** Open the second copy of a repeated track and go back. Is the same copy selected? When navigation crosses sources, Back restores the original source.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#views) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L1971) · [back](commands.md#back) · [close](commands.md#close)

- Demo · [The list returns and the third track reopens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-track.gif)
- Demo · [The artist link opens the artist page and Back restores the track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-artist.gif)
- Demo · [A track opens from the right column and Esc returns to the same entry](https://raw.githubusercontent.com/archhaze24/honeyamp-media/77dbf65fa18179b34344332fcc64a33d8e6153ab/clips/svc-track-page.gif)

### U26

**Filter a list**

`/ · ⌘/Ctrl+F`

**Start** Service list.

**Event** Press `/`.

**Response** The field gains focus. The bar above the results expands to show where to search. In a very narrow window the field can replace the search and refresh buttons.

**Check** Press Enter to keep list matches and restore the buttons. Close any dialog. In a terminal, `honeyamp cmd filter sky` switches to List. On Home it fills the field and waits for Enter.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L585) · [filter](commands.md#filter) · [Route 12](routes.md#route-12) · [Route 19](routes.md#route-19)

- Demo · [Tab switches between the list and the catalog.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-scope.gif)

### U27

**Find initial matches**

**Start** Filter field.

**Event** The user types part of a title or subtitle.

**Response** Loaded matches appear first. Missing pages load in sequence. After a restart, the filter checks saved track details against the current list of likes.

**Check** Queries of two or more letters also check the other keyboard layout. Watch the covers below row three while typing. Do any turn into a music note?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L344) · [Route 12](routes.md#route-12) · [Route 19](routes.md#route-19)

- Demo · [Matches fade in as the list loads. Down selects a track and Esc clears the filter.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-filter.gif)

### U28

**Show more matches**

**Start** List matches.

**Event** The service returns another page while a filter is active.

**Response** New matches fade in while existing matches stay visible.

**Check** A page without matches must leave the animation idle.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L344) · [Route 12](routes.md#route-12)

- Demo · [Matches fade in as the list loads. Down selects a track and Esc clears the filter.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-filter.gif)

### U29

**Move focus to results**

`↑ ↓ · Enter`

**Start** List matches.

**Event** The user selects a match with the arrows and presses Enter to browse.

**Response** The selected track regains its outline. Use the arrows to move between columns. Press / to return to the field with the same words.

**Check** In A B A C, filter for A and select the second match. Enter leaves the queue alone. Press Enter again. With shuffle off and a new queue, C follows.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L225) · [filter-next](commands.md#filter-next) · [filter-previous](commands.md#filter-previous) · [focus](commands.md#focus) · [Route 12](routes.md#route-12)

- Demo · [Matches fade in as the list loads. Down selects a track and Esc clears the filter.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-filter.gif)
- Demo · [The listener filters a track list, moves across the results and clears the filter](https://raw.githubusercontent.com/archhaze24/honeyamp-media/77dbf65fa18179b34344332fcc64a33d8e6153ab/clips/svc-filter-columns.gif)

### U30

**Play a filtered track**

`Shift+Enter · Enter`

**Start** Filtered list.

**Event** Press Shift+Enter in the field or Enter on a track in the filtered list.

**Response** If the same copy of a stream from the original list is still queued, playback follows the edited queue. Otherwise the list replaces the queue.

**Check** With shuffle off, use Ctrl+J in the queue to move the second A in A B A C down. Play that copy from the service. Check the last row with gq. Remove the first A in the service. Playing the remaining A must start it in B A C.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L486) · [activate](commands.md#activate) · [open](commands.md#open) · [play-selection](commands.md#play-selection) · [Queue](queue.md) · [Route 12](routes.md#route-12) · [Route 19](routes.md#route-19)

- Demo · [Select the second match for dawn and press Shift+Enter to play it in the original list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a15096b29d8c86b0a11866d856e9db8f92ae612d/clips/svc-filter-play.gif)
- Demo · [Click Try again or press Enter in the field to retry. Enter in the results plays the selected track.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-partial-retry.gif)

### U31

**Clear the filter**

`Esc`

**Start** List matches.

**Event** The user presses Esc or clears the text.

**Response** The list returns to its position before filtering. The search options collapse when focus leaves the field.

**Check** Does the list return to its original scroll position?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L237) · [filter-clear](commands.md#filter-clear)

- Demo · [Matches fade in as the list loads. Down selects a track and Esc clears the filter.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-filter.gif)

### U32

**Preview a search option**

**Start** Filter field.

**Event** The user moves the pointer over the other search option and away.

**Response** The label dims slightly, then brightens again.

**Check** Does the selected option stay put? Hover over List to see its full name.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L585)

- Demo · [Tab switches between the list and the catalog.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-scope.gif)

### U33

**Switch between list and catalog**

`Tab`

**Start** Filter field.

**Event** The user presses Tab in the field or clicks Entire catalog.

**Response** The highlight slides to the other option. Press Enter to search the catalog.

**Check** Tab again returns to the list with the same text. In a narrow window, the buttons read List and Catalog.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L585)

- Demo · [Tab switches between the list and the catalog.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-scope.gif)

### U34

**Open catalog search**

`⌘/Alt+Shift+F`

**Start** Type `:source` in the player. Enter selects the highlighted service.

**Event** Click the search icon or run `honeyamp cmd search QUERY`.

**Response** Clicking focuses the field. The command opens the window and submits when the catalog is ready. If a dialog is open, such as a playlist picker, it keeps focus and the command sends nothing.

**Check** Esc or a source switch cancels an unsent query. The terminal can print `popup shown` before submission. Check the service for results.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#running-commands) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L1928) · [search](commands.md#search)

- Demo · [The search icon opens catalog results grouped by section](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-catalog.gif)

### U35

**Submit a catalog query**

`Enter`

**Start** Catalog search.

**Event** The user enters a query and presses Enter or clicks Search.

**Response** Results or a hint appear. Slow requests show a progress ring. Esc before the response cancels the request and restores the previous text.

**Check** Cancel a search for old before the reply. A search for new must exclude old. If no page was open when you searched, Esc returns to the service tab.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L1971) · [focus](commands.md#focus)

- Demo · [The search icon opens catalog results grouped by section](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-catalog.gif)

### U36

**Switch result categories**

**Start** Catalog results.

**Event** From the first result press Up. Choose a category with Left or Right and press Enter.

**Response** The player shows the first page for the same query in the new category.

**Check** If the category would make the query too long, the search and results stay in place. Shorten the query and retry.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L284)

- Demo · [The same query switches between track and album results](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-categories.gif)

### U37

**Search in the player**

`,f`

**Start** Service page.

**Event** The user presses comma followed by f.

**Response** The overlay opens for the selected source. In supported services, Available offline limits the search to tracks on this computer.

**Check** With focus in the field, typing `,f` enters text. Esc or a click outside closes the overlay.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [search-popup](commands.md#search-popup) · [Search and commands](search.md)

- Demo · [The selection moves through search results inside the player](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup.gif)

### U38

**Open a search window**

`search-popup · ⌥+Space / Ctrl+Alt+Space`

**Start** Honeyamp is running. The selected service supports catalog search. Another app has focus.

**Event** Run `honeyamp search-popup`.

**Response** Search fades in above the other app. Search the service or choose Available offline if offered. Press Esc to return.

**Check** The recording uses a sample plugin in the regular player. If focus stays in the other app, switch to honeyamp and press comma then f.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [search-popup](commands.md#search-popup) · [Window and focus](window.md)

- Demo · [Search a sample service for Three and press Esc to return to the previous app](https://raw.githubusercontent.com/archhaze24/honeyamp-media/065d9866f9abacb6db0f82708c966b6c4f796f8d/clips/svc-external-popup.gif)

### U39

**Group search results**

**Start** In-player search.

**Event** The user types a query with a service selected.

**Response** Collection matches appear first. The catalog query starts after 180 ms, or 550 ms with data saver on.

**Check** Try bjork for Björk and tkrf for Ёлка. Restart. Saved tracks use the index after ID checks. An exact album match moves its group up. Stations appear under Radio.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service.rs#L611)

- Demo · [The selection moves through search results inside the player](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup.gif)

### U40

**Page through results**

`Page Down · Page Up`

**Start** Grouped results.

**Event** The user presses Page Down or Page Up in grouped results.

**Response** Selection and scrolling move together and stop at either end.

**Check** Does paging wrap at either end? On Mac the keys are Fn+Down and Fn+Up.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/search_popup.rs#L1137) · [page](commands.md#page)

- Demo · [Paging through results updates the number key hints](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup-page.gif)
- Demo · [The selection moves between groups and Ctrl+1 picks a result](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup-groups.gif)

### U41

**Select by number**

`⌥/Ctrl + number`

**Start** Grouped results.

**Event** The user holds Option on Mac or Ctrl on Windows and Linux and presses a digit.

**Response** The number runs the primary action on that result. Count from the first fully visible row and skip headings.

**Check** Click and use the number on the same row. Both follow that service's Enter action. Hold Shift to append it if supported.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#music-service-results) · [pick-result](commands.md#pick-result)

- Demo · [The selection moves between groups and Ctrl+1 picks a result](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup-groups.gif)

### U42

**Use the primary action**

`Enter · Esc`

**Start** Music service selected.

**Event** Select a service result and press Enter or click it.

**Response** Enter plays or opens a playlist by default. A station appears only with a primary action the service allows for that result.

**Check** Open a song link. The queue stays intact. Disable its only action and search again. The song disappears. Changing accounts invalidates old results.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#music-service-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service.rs#L1008) · [activate](commands.md#activate) · [Playback and audio](playback.md)

- Demo · [Enter starts Dawn Glow in the search popup and replaces the queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-popup-play.gif)
- Demo · [Enter plays Morning Set in playlist order and replaces the queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/fdc40c308aad9856682205bde5bd11aa26fdb53f/clips/svc-popup-playlist.gif)

### U43

**Use the alternate shortcut**

`⌘/Alt+Enter`

**Start** Grouped results.

**Event** Press Command+Enter on Mac or Alt+Enter on Windows and Linux. If you chose Super, use Super+Enter.

**Response** By default a track opens its page or album. The service can offer a different action on that shortcut.

**Check** Try a track with a custom action, then one without permission. The second gets its default. Check the footer and right-click menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#music-service-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service/actions.rs#L98) · [play-from-line](commands.md#play-from-line)

- Demo · [Alt+Enter opens the third search result and Esc returns to the track list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/16bb8aa4d4b86fb873b270e3c60287f7f65d977e/clips/svc-popup-alt.gif)

### U44

**Follow a result link**

`⌘/Alt+O · ⌘/Alt+1 · ⌘/Alt+2`

**Start** Grouped results.

**Event** Use Command on Mac or Alt on Windows and Linux with O, 1 or 2.

**Response** O opens the result in the main window without starting playback. If linked, 1 opens its album and 2 opens its artist.

**Check** Try a playlist. With Super selected, use Super for all three. With Ctrl selected, use Ctrl+O and Alt+1 or Alt+2. Ctrl+1 in search uses the first result.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service.rs#L904) · [open-in-window](commands.md#open-in-window)

- Demo · [Alt+2 opens the artist page for a search result](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup-link.gif)

### U45

**Queue a search result**

`Shift+Enter · Ctrl+Enter`

**Start** Grouped results.

**Event** The user presses Shift+Enter or Ctrl+Enter on a result.

**Response** Shift appends the item. Ctrl plays it next. A custom Enter action changes neither shortcut.

**Check** With Shift+Enter bound to LB, queue the highlighted result in both windows. A playlist adds playable tracks in order. External players only append individual tracks. Neither action appears on a source without playback.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#music-service-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service/actions.rs#L103) · [play-next](commands.md#play-next) · [queue-add](commands.md#queue-add) · [Queue](queue.md)

- Demo · [Shift+Enter appends the track to the queue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup-queue.gif)
- Demo · [Ctrl+Enter queues the selected track next](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-popup-next.gif)

### U46

**Save data**

`:data-saver on`

**Start** Music service selected.

**Event** Run `:data-saver on` or turn on Data Saver in Settings → Network.

**Response** The search popup waits 550 ms after you type. It stops loading your collection after the first page with results.

**Check** Upcoming songs do not preload. A paused track can still download in full. Offline playlists wait for a manual update. Run `:data-saver off` to restore automatic loading.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#the-popup) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service.rs#L611) · [data-saver](commands.md#data-saver) · [Settings](settings.md) · [Route 20](routes.md#route-20)

- Demo · [The command palette turns on data saver](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-data-saver.gif)

### U47

**Focus a form field**

**Start** Service form.

**Event** The user clicks inside a field, including its padding.

**Response** The keyboard outline disappears. Clicking the text places the caret at the click.

**Check** Click in the padding, then type. Only that field changes. The submit button has no outline.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/form.rs#L158)

Motion without a recording · Click the padding while the button has focus. The outline disappears and a caret appears in the field.

### U48

**Edit a field**

`← →`

**Start** Field editor.

**Event** The user types and moves the caret with the arrow keys.

**Response** Text and caret position update immediately. If you scroll the field out of view, typing brings it back.

**Check** Esc ends editing and leaves the form cursor on that field.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/form.rs#L50)

Motion without a recording · Scroll past the field and type a letter. The field returns with the caret after the new letter.

### U49

**Move between fields**

`Enter · Tab · Shift+Tab`

**Start** Field editor.

**Event** The user presses Tab or Shift+Tab in a field.

**Response** One outline moves with the caret. The form scrolls to the new field.

**Check** Tab from the last field and Shift+Tab from the first both select the button.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/form.rs#L50)

Motion without a recording · Press Tab twice and reverse with Shift+Tab. The same outline changes direction without fading out. Reduce Motion skips the glide.

### U50

**Focus the submit button**

`Arrow keys`

**Start** Service form.

**Event** The user moves to the submit button with the arrow keys.

**Response** The outline moves to the button. In a short window the form scrolls until the button is visible.

**Check** ↑ returns focus to the field and Enter starts editing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/form.rs#L118) · [move](commands.md#move) · [open](commands.md#open)

Motion without a recording · Press Shift+Tab in the first of six fields. The button scrolls into view. Reduce Motion shows it immediately.

### U51

**Submit a form**

`Enter`

**Start** Form submission.

**Event** The user presses Enter on the button or in the last field.

**Response** The player blocks repeat submissions until the response. Esc keeps the form open while loading or restores it afterward. Values persist.

**Check** Scroll the button or last field out of view. Hold Enter to reveal it. A new press submits once. Cancel with Esc and retry after a late response. Check that the values stay intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [activate](commands.md#activate) · [open](commands.md#open)

- Demo · [Esc restores the completed form after submission](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-submit.gif)

### U52

**Handle a page failure**

**Start** Service page.

**Event** Loading fails before any items appear, even if the first group of playlists was empty.

**Response** A failed request shows an error or a sign-in prompt. If the page is too large, press / to search the catalog where supported.

**Check** Click Try again or press Enter. Sign in starts the plugin's login flow. Enabling network access retries a failed first page, except after a size limit or a sign-in prompt. Playback commands never repeat.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L2744) · [activate](commands.md#activate) · [open](commands.md#open) · [Plugins](plugins.md) · [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md)

- Demo · [A failed page load prompts a retry before another tab opens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-page-error.gif)

### U53

**Retry opening an item**

`F5`

**Start** Full list.

**Event** After an item fails to open, the user presses F5 or clicks Try again.

**Response** The list stays visible during the retry. Another failure shows another notification. If the page is too large, the notification says so.

**Check** Navigating away removes the old retry action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L74)

- Demo · [The list stays in place after a row fails to open and F5 retries](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-row-error.gif)

### U54

**Retry the next page**

**Start** List matches.

**Event** The user clicks Try again after the next page fails to load.

**Response** The player retries the failed page and focuses the selected result. Enter in the field does the same.

**Check** Hold the mouse button down. Try again should stay under the pointer until release. Editing the query alone never retries the request.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L585) · [Route 12](routes.md#route-12)

- Demo · [Click Try again or press Enter in the field to retry. Enter in the results plays the selected track.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-partial-retry.gif)

### U55

**Retry an empty result**

`Enter`

**Start** Filtered list.

**Event** After a page fails, the user presses Enter in the empty results.

**Response** The player retries the failed page.

**Check** In the field, Enter retries and moves to the results. In the results, Enter plays the selected track if there is one.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#the-live-filter) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/filter.rs#L72) · [activate](commands.md#activate) · [open](commands.md#open)

- Demo · [Enter retries a failed page when there are no matches yet.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-empty-retry.gif)
- Demo · [Click Try again or press Enter in the field to retry. Enter in the results plays the selected track.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/830f3640c50bc27f74a40e4fe25ea1903d3ffde1/clips/svc-partial-retry.gif)

### U56

**Choose a service tab**

`gv · ↑ ↓ · Enter`

**Start** Service page.

**Event** Press gv for all tabs. More lists hidden tabs. In a narrow window click the tab with the arrow. Use ↑ or ↓ and Enter.

**Response** The list highlights the current tab when opened with gv. Enter opens the chosen page.

**Check** Home and End select the first and last items. Esc closes the menu without selecting a tab.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#choosing-a-tab) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views.rs#L165) · [view](commands.md#view) · [tab-list](commands.md#tab-list)

- Demo · [Home and End jump to opposite ends of More in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-more.gif)
- Demo · [Use gv to open Liked tracks in a service](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a0fbaa5d838e3626a57393f5ed9b8b7dd74a08b5/clips/svc-tab-list.gif)

### U57

**Like a list item**

`L`

**Start** A list in a music service.

**Event** Click a row's heart or highlight the row and press L.

**Response** The heart changes color and fill. Repeating the action removes the like. Unsupported actions have no button.

**Check** Open the liked track. Its heart should match the list. In full-screen lyrics, L acts on the playing track instead. A failed request leaves the heart alone.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/likes.rs#L96) · [like](commands.md#like) · [Lyrics and Now Playing](lyrics.md)

- Demo · [A click removes a like and L restores it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-like.gif)
- Demo · [L likes a track in a window 650 pixels wide](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-narrow-like.gif)

### U58

**Like an album**

`L`

**Start** Service page.

**Event** The user selects a cover and presses L.

**Response** After confirmation, the heart stays on the liked tile. Pressing L again removes the like.

**Check** In favorites, heart visibility depends on focus.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/likes.rs#L83) · [like](commands.md#like)

- Demo · [The liked album keeps its heart as focus moves to another cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-grid-focus.gif)

### U59

**Like the header track**

`L`

**Start** First row on a track page.

**Event** Press Up from the first row to focus a header button. Press L.

**Response** The header track's heart changes fill after the service responds.

**Check** The header and matching row should show the same heart. Press L on the row to undo a like in the header.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L516) · [like](commands.md#like)

- Demo · [The header heart responds to the mouse and keyboard](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-title-like.gif)

### U60

**Play the header track**

`Enter`

**Start** Track controls.

**Event** The user presses Enter on Play in the header.

**Response** The queue highlights the header track. Focus returns to the list.

**Check** Space pauses. With an external player connected, opening this page or saving a track must leave playback unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L262) · [activate](commands.md#activate) · [open](commands.md#open) · [Playback and audio](playback.md)

- Demo · [Play in the header starts the third track while the first row is selected](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-title-play.gif)

### U61

**Pause after starting**

`Enter → Space`

**Start** Full list.

**Event** The user presses Enter on a track, then Space.

**Response** The triangle beside the duration changes to a pause icon. The spectrum in the player bar settles into dots. Press Space to resume. The triangle returns. Stop clears the icon and shading.

**Check** In Recently played and Liked tracks, only the current song has an icon beside its duration. A rate limit at startup schedules one retry. Pause holds it. A second refusal pauses on the same track.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L2031) · [activate](commands.md#activate) · [play-pause](commands.md#play-pause) · [Playback and audio](playback.md)

- Demo · [Enter starts Dawn Flight. Space pauses it, then resumes it.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-playback.gif)

### U62

**Find a local album**

`gp`

**Start** Service page.

**Event** The user presses gp in a service view while a local track plays.

**Response** Library tabs appear with the album outlined. Pressing gb restores the previous service view.

**Check** After gb, do the source, tab and scroll position match the previous view? The local track must keep playing through both transitions without restarting.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L1387) · [back](commands.md#back) · [goto-playing](commands.md#goto-playing) · [Library](library.md)

- Demo · [The gp shortcut opens a local album and gb returns to the service](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-switch.gif)

### U63

**Focus a station**

`↓ then ↑`

**Start** Install Yandex Music in Settings → Plugins and sign in. In the main window, type `:source`, choose Yandex Music and press Enter. Press `g` then `o` for Home. Press the Home key to select My Wave.

**Event** To check the outline, move down to a cover and back up.

**Response** The selection outline fits the cover, then the station. Playback stays unchanged.

**Check** Enter starts radio. Space pauses it. The card edges stay clear. After a temporary connection failure, press `,` then `x` within two seconds to cancel the retry.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/station.rs#L352) · [move](commands.md#move) · [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md)

- Demo · [Focus moves from the station card to the playlist and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-station-home.gif)

### U64

**Play an artist's songs**

**Start** Artist profile.

**Event** The user chooses Play or Shuffle above the list.

**Response** The player prepares tracks in order or shuffles them.

**Check** Both buttons disappear when no songs are playable.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L284) · [activate](commands.md#activate) · [open](commands.md#open) · [Queue](queue.md)

- Demo · [Shuffle on the artist page changes the queue order](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-shuffle.gif)

### U65

**Open the artist menu**

`M · Shift+F10 · Right click · Esc`

**Start** Artist profile.

**Event** Press Up on the first track, then M or Shift+F10 on any header button. You can also right-click the profile header.

**Response** The artist menu opens beside the button or at the pointer if the service offers artist actions.

**Check** Esc closes the menu. No menu appears when no actions are available.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#moving) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/navigation.rs#L128) · [context-menu](commands.md#context-menu)

- Demo · [A right click opens the artist menu in the header and Esc closes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-artist-menu.gif)
- Demo · [M opens the artist menu while the heart has focus](https://raw.githubusercontent.com/archhaze24/honeyamp-media/7e6636a240244a4cdfb8112d64e4e20d70eac479/clips/svc-artist-key-menu.gif)

### U66

**Refresh the collection**

`:sync`

**Start** Service page.

**Event** The user types `:sync` and presses Enter.

**Response** The player updates the collection. New rows at the end fade in. Existing rows stay visible.

**Check** After a refresh, a repeated song stays selected in its original section. Switching services discards stale replies. In Local, `honeyamp cmd sync` suggests `:source`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#commands) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L1079) · [sync](commands.md#sync)

- Demo · [The :sync command refreshes the current service's collection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/svc-sync.gif)

### U67

**Choose a track view**

`M · Shift+F10 · Esc`

**Start** A service shows a list of tracks without sections.

**Event** Click … in the top bar, right-click a track or press M or Shift+F10. Choose Track view, then Columns, List or Follow plugin.

**Response** The player remembers this choice for the service. In Columns view, each row fits between one and three tracks depending on window width.

**Check** Select the second copy of a repeated track and switch views. Restart. Is that copy still selected? Play it and check the queue. Other services keep their own view.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-lists-in-music-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/columns.rs#L82) · [context-menu](commands.md#context-menu)

- Demo · [The listener switches a service list to columns without losing the selected track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/77dbf65fa18179b34344332fcc64a33d8e6153ab/clips/svc-track-view.gif)

### U68

**Play an artist from a list**

`Shift+Enter · p`

**Start** Service grid, list or catalog search results with playback in honeyamp.

**Event** Use the arrow keys to select an artist. Press Shift+Enter or p, or right-click and choose Play artist.

**Response** Only playable songs shown before Show All replace the queue, in the order on the profile. The artist stays selected.

**Check** An empty profile leaves playback alone. Pick a different song before a slow reply arrives. Only the new choice should play.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#going-places-g) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source.rs#L2569) · [play-selection](commands.md#play-selection) · [play-album](commands.md#play-album) · [context-menu](commands.md#context-menu) · [Queue](queue.md)

- Demo · [Play artist starts Sky song 03 and queues Sky song 01 without leaving Artists](https://raw.githubusercontent.com/archhaze24/honeyamp-media/332953c89ae96d3819fae1a6ff7c450cf4906dd7/clips/svc-artist-quick.gif)

### U69

**Add to a service playlist**

`M · Enter · Esc`

**Start** A service with editing and more than one page of playlists.

**Event** Press M on a track and choose Add to playlist…. Select Load more playlists, then a playlist and press Enter.

**Response** The service adds one copy. Playback and the queue stay as they were.

**Check** Esc in global search returns to the picker. Esc closes the picker even while it loads. Retry reloads playlists without adding a track. If the service limits requests, wait. If a change is unconfirmed, check the playlist first.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#edit-a-playlist-in-a-music-service) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/service.rs#L160) · [context-menu](commands.md#context-menu)

- Demo · [Choose a service playlist on the next page](https://raw.githubusercontent.com/archhaze24/honeyamp-media/06b42074d18a7f76357eb1886c0ead96e806be87/clips/svc-playlist-add.gif)

### U70

**Remove from a service playlist**

`M · → · Enter · Esc`

**Start** A playlist you can edit.

**Event** Select a track in the playlist, press M and choose Remove from this playlist…. Press → then Enter.

**Response** Cancel has focus first. After confirmation the open list refreshes. Removing the last track in a panel returns focus to its cover.

**Check** Esc cancels. Closing search keeps Cancel selected. Check the remaining copy and queue. Removing the last track clears its filter. If the reply is lost, run `:sync` and reopen before retrying.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#edit-a-playlist-in-a-music-service) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/service.rs#L214) · [context-menu](commands.md#context-menu)

- Demo · [Remove the second copy of a track from a service playlist](https://raw.githubusercontent.com/archhaze24/honeyamp-media/06b42074d18a7f76357eb1886c0ead96e806be87/clips/svc-playlist-remove.gif)

### U71

**Run an action on a result**

`Shift+F10 · Enter · Esc`

**Start** Search popup or separate window.

**Event** Right-click a result or press Shift+F10. Choose the service action.

**Response** The action receives the chosen result. The service can limit actions on each row.

**Check** In each popup, select the second of two links. Press Command+Shift+P on Mac or Alt+Shift+P elsewhere. Run its action. It receives the second item. Check the same with a station.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-search-popup) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service.rs#L857) · [plugin](commands.md#plugin) · [command-palette](commands.md#command-palette) · [Plugins](plugins.md)

Motion without a recording · Open the menu on a different result, close it and switch to commands.

### U72

**Keep music offline**

`d · Shift+D · Shift+F10 · Enter`

**Start** Start with a service that allows downloads. Check that Keep offline appears even if the local library is still loading.

**Event** Press d on a track, album or playlist. Or press gca on a song, then Shift+D or Keep offline to save the open album.

**Response** The player saves waveforms with the audio. The bar counts tracks, then covers and permitted lyrics. Shift+D skips a completed list. Playback and the queue stay put.

**Check** Click progress to stop. Choose Resume download or Shift+D. If no item appeared, use Keep offline. Save a second album while lyrics load. Audio goes first.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/offline.rs#L509) · [keep-offline](commands.md#keep-offline) · [keep-list-offline](commands.md#keep-list-offline) · [context-menu](commands.md#context-menu) · [Settings](settings.md) · [Lyrics and Now Playing](lyrics.md) · [Route 20](routes.md#route-20)

Motion without a recording · Save an open album with Shift+D. Return to the song list. Watch progress restart for covers and lyrics. Click to stop, then resume.

### U73

**Open Offline**

`gt · End · Enter · Esc`

**Start** Start on a signed-in service with cached or saved music. Let a local scan finish as the tabs load.

**Event** Choose the Offline tab. Open a saved album or playlist.

**Response** Look for Album and the artist, or Playlist. The count falls as copies expire. Missing songs stay dimmed in place. Unknown durations stay blank.

**Check** Reconnect with over 24 old songs missing covers. Restart offline. Press End and check the last cover in the list and queue. Filtering should find only music.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/offline.rs#L294) · [network](commands.md#network) · [Settings](settings.md) · [Lyrics and Now Playing](lyrics.md) · [Route 20](routes.md#route-20)

Motion without a recording · Open the album offline. Press Esc to return to its row. In a long list, End lands on the last song.

### U74

**Play available tracks**

`Enter · Esc`

**Start** Some tracks in an offline list are missing or expired.

**Event** Press Enter on a song. Try `/`, a title and Shift+Enter. Click another track in the same list.

**Response** Esc cancels. Enter plays available tracks, including repeats and filtered rows. Choosing another song in that list keeps edits and shuffle order.

**Check** Append a song, then change tracks. Check the queue and the full waveform. Play and Shuffle start fresh. If a copy expires, press `]` to skip it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/offline.rs#L815) · [Queue](queue.md) · [Playback and audio](playback.md) · [Lyrics and Now Playing](lyrics.md) · [Route 20](routes.md#route-20)

Motion without a recording · Click or press Enter. Only the playing marker moves in the queue. Same artwork stays still. A new cover fades in without a placeholder. Check the count after expiry.

### U75

**Search offline**

`, f · Tab · Enter`

**Start** In a track menu choose Keep offline. When the service's Offline tab shows the song is ready, turn off network access in Settings → Network.

**Event** Press `,` then `f` or open desktop search. Check that Available offline is on before you type a title or artist.

**Response** Results show playable copies and their saved covers. Start track radio is absent. Ctrl+Shift+Enter leaves the queue alone.

**Check** Enter plays a copy. Turn network access back on and try the same offline search. Press Tab to switch modes or click the switch if you reassigned Tab.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md#music-service-results) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/popup/service/offline.rs#L26) · [Search and commands](search.md) · [Route 20](routes.md#route-20)

Motion without a recording · Switch between offline and online results. Check that the query stays and that only online results can offer track radio.

### U76

**Update a saved playlist**

`F5`

**Start** A saved playlist has changed on another device.

**Event** Reconnect. Choose your service with `:source` and open Offline. If typing a list filter, press Enter. Then press F5 or click the circular arrow to update all saved music for that service.

**Response** Playlists also update automatically unless Settings → Network → Data Saver is on. Missing covers and lyrics can load. The queue stays the same.

**Check** If a song appears twice, both copies stay. Stopping an update leaves the old list available. Retry with F5. Only songs you chose to keep trigger lyric lookups.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/offline.rs#L440) · [data-saver](commands.md#data-saver) · [network](commands.md#network) · [Settings](settings.md) · [Lyrics and Now Playing](lyrics.md) · [Route 20](routes.md#route-20)

Motion without a recording · The playback bar counts downloaded tracks. Click the count or the square in the title bar to stop. The arrow returns when the update stops or finishes. Holding F5 must not stop the download.

### U77

**Remove an offline copy**

`Shift+F10 · Enter`

**Start** An album and a saved playlist share a song.

**Event** Open the album menu in Offline. Choose Remove from offline.

**Response** The album disappears. The shared song still plays from the playlist.

**Check** Remove a playlist during an update. It disappears when the update finishes. Clear cached music. Other saved copies still play and count toward downloads.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/net/offline.rs#L544) · [context-menu](commands.md#context-menu) · [Settings](settings.md) · [Route 20](routes.md#route-20)

Motion without a recording · Watch the row selection after removing the album.

### U78

**Choose what to keep**

`Tab · Enter · Esc`

**Start** The service allows keeping copies after sign-out.

**Event** Choose Sign out in Settings. Press Esc. Try again and choose Keep copies.

**Response** Esc cancels sign-out. The same account must sign in online with the same plugin package to use kept copies.

**Check** Try another account. Copies stay hidden. Without permission to keep them, only Cancel and Remove copies appear. Cancel keeps the files. Removal leaves Local intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/session.rs#L211) · [plugin](commands.md#plugin) · [Settings](settings.md) · [Plugins](plugins.md) · [Route 20](routes.md#route-20)

Motion without a recording · Let access expire with Keep copies selected. The warning replaces the choices. Close it and reopen the service online.

### U79

**Retry an edit after connecting**

`L · P`

**Start** A track is selected in a saved playlist without a connection.

**Event** Press L to like the song or P to add it to another playlist.

**Response** A notice asks you to connect. Nothing waits to be sent.

**Check** Reconnect and open the song outside Offline. Only a new edit changes the account.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/offline.rs#L741) · [like](commands.md#like) · [add-to-playlist](commands.md#add-to-playlist) · [network](commands.md#network) · [Selections and playlists](playlists.md)

Motion without a recording · Try an edit while a song is playing and check that playback continues.

### U80

**Start track radio**

`W · Ctrl+Shift+Enter`

**Start** Play an album in an online service that offers Start track radio. Clear queue marks with Esc.

**Event** Press W on a track in the list or Entire catalog. In the search popup, press Ctrl+Shift+Enter.

**Response** The queue title names the track you chose. The first recommendation replaces the queue. Download rights do not matter.

**Check** In the track list, select a different row, type :track-wave and press Enter. The queue title follows the selection. Right-click another song and choose Start track radio to use that song instead.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-radio) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/radio/track.rs#L121) · [track-wave](commands.md#track-wave) · [Queue](queue.md) · [Search and commands](search.md) · [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md) · [Route 13](routes.md#route-13)

Motion without a recording · Turn off network access in Settings → Network. Press W again. The queue stays intact.

### U81

**Keep the current track**

`Right click · W`

**Start** A service track is playing or paused.

**Event** Right-click the playing title and choose Start track radio. In lyrics press W.

**Response** The song keeps its position. The recommendations follow it in the queue.

**Check** Try on pause. Resume and skip to the first recommendation. Start a second station while the first is loading. Only the second may take over.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#track-radio) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/queue.rs#L703) · [track-wave](commands.md#track-wave) · [Playback and audio](playback.md) · [Lyrics and Now Playing](lyrics.md)

Motion without a recording · Watch the queue change while the seek bar stays in place.

### U82

**Retry offline access**

`F5 · Enter`

**Start** Offline shows Unavailable offline in place of the entire list.

**Event** While connected, press F5 or Enter, or click Try again.

**Response** Temporary errors preserve unexpired access. An explicit denial hides saved tracks in both searches. The lists return when access resumes.

**Check** If access ends during playback, press Space. The song stays paused at the same position. Retry access. When the song is available offline again, press Space to resume.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/offline.rs#L487) · [network](commands.md#network) · [Settings](settings.md) · [Search and commands](search.md) · [Route 20](routes.md#route-20)

Motion without a recording · The old rows disappear. The retry button fades in. After approval, the list fades back in.

### U83

**Check a missing download**

`Enter · Esc`

**Start** A file exceeds 256 MiB or the service has no copy the player can save.

**Event** Turn off Data Saver. Open Offline, then the album or playlist. Read the message under the missing track.

**Response** A reconnect retries interrupted downloads and skips files with either restriction.

**Check** Restart offline. The reasons remain. Reconnect, supply files the player can save and choose Update offline music.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#listen-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/source/offline.rs#L226) · [activate](commands.md#activate) · [close](commands.md#close) · [Settings](settings.md) · [Search and commands](search.md) · [Route 20](routes.md#route-20)

Motion without a recording · The download notice fades out. The messages under the track titles stay visible.
