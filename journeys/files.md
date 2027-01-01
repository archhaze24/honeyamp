# Files and history

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Library scans, tags, archives, caches and listening history.

[Open the map](files.canvas)

### D01

**Add a library folder**

`:library-add`

**Start** Main window.

**Event** The user adds a folder from the window menu or runs `:library-add`.

**Response** An indicator appears at the bottom during long scans. The grid shows new albums after the scan.

**Check** For missing albums, does the player support the file formats and have access to the drive?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#scanning) · [library-add](commands.md#library-add) · [Library](library.md) · [Route 01](routes.md#route-01) · [Route 16](routes.md#route-16)

### D02

**Exclude a folder**

`:library-remove`

**Start** Queue a track in the folder you plan to remove.

**Event** The user removes a folder in settings or supplies a path to `:library-remove`.

**Response** The files stay on disk. A copy of the same file in another folder can take over. With no matching copy, the row disappears.

**Check** Try two different songs encoded as FLAC. Use identical tags for title, artist, album and track number only. One song must not replace the other. Remove the last folder and restart. The library stays empty until you add a folder again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#scanning) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/library.rs#L432) · [library-remove](commands.md#library-remove)

### D03

**Rescan the library**

`,R`

**Start** The grid already shows the new album without a cover.

**Event** The user waits for an automatic scan or presses `,R` to scan now.

**Response** The grid updates. Unreachable folders keep their data. With automatic builds on, the player checks changed albums for missing items.

**Check** Add `cover.jpg` to an album. The next scan reports one changed album. A manual rescan also picks up changes to cached lyrics in search.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#scanning) · [rescan-library](commands.md#rescan-library) · [Route 01](routes.md#route-01) · [Route 16](routes.md#route-16)

### D04

**Duplicate releases**

`P · :reload-config · I`

**Start** A FLAC drive and an Opus drive share one album tile. The Opus copy is visible.

**Event** Add the Opus bonus track to a playlist with P. Put the FLAC folder first in `roots`, save and run `:reload-config`.

**Response** The tile shows FLAC. Rename the Opus bonus file without changing its tags and rescan. The saved playlist still plays it, even after you clear the queue.

**Check** Start a song from the tile. Check for FLAC with I. Unplug that drive. Does Opus continue from the same position? Does renaming the bonus file during playback keep it in the queue?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#the-same-album-in-two-library-folders) · [add-to-playlist](commands.md#add-to-playlist) · [reload-config](commands.md#reload-config) · [toggle-format-info](commands.md#toggle-format-info) · [Settings](settings.md)

### D05

**Album art**

**Start** Album with embedded artwork.

**Event** The user adds or replaces `cover.jpg` in the album folder.

**Response** After a scan the tile and the open album show the new cover.

**Check** The previous cover stays visible until the new one loads. Move all cover files out of the folder and rescan to see the embedded image.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#files) · [rescan-library](commands.md#rescan-library)

- GIF · [Rescanning updates the cover in the grid and album panel](https://raw.githubusercontent.com/archhaze24/honeyamp-media/e5f09ed0268e577fde7bb4fe955ba1286dd99f15/clips/grid-art.gif)

### D06

**Tag warnings**

`! · ,R`

**Start** Tag warning present.

**Event** The user presses `!`, fixes tags in an external editor and types `,R`.

**Response** The card fades out when the last warning clears. A track still on the album stays selected.

**Check** Missing MusicBrainz IDs stay hidden by default. Turn their warnings on and off. Other warnings stay visible and the warning card stays closed.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#tag-warnings) · [musicbrainz-warnings](commands.md#musicbrainz-warnings) · [tag-warnings](commands.md#tag-warnings)

- GIF · [A rescan clears the warning after the tags are fixed](https://raw.githubusercontent.com/archhaze24/honeyamp-media/e5f09ed0268e577fde7bb4fe955ba1286dd99f15/clips/grid-warning.gif)

### D07

**Show the containing folder**

`o`

**Start** Local album or track, including a playlist or queue row.

**Event** Clear marks with Esc. Press o or choose Open folder on the track.

**Response** The file manager opens the folder containing the selected file.

**Check** For an incomplete album, a playlist track can be in a different folder from the one shown in the grid.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-grid) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L169) · [open-folder](commands.md#open-folder)

### D08

**Copy text**

`⌘/Ctrl+C`

**Start** Album, track, playlist, lyric line or search result.

**Event** Press ⌘/Ctrl+C or click the title in the menu.

**Response** Copy the playlist name on a cover, Title - Artist on a track or a lyric line without its timestamp.

**Check** A menu targets the clicked item without moving the cursor. In search, selected query text takes priority outside the menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-titles-and-lyrics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/playlists/navigation.rs#L123) · [copy-selection](commands.md#copy-selection) · [Lyrics and Now Playing](lyrics.md)

### D09

**Copy an audio file**

`⌘/Ctrl+Shift+C`

**Start** A local track or an exportable MP3 from a service, including buffered tracks in Local library → Playlists.

**Event** Copy a single track from a playlist, library, catalog, search or queue.

**Response** Local copies include missing artwork and lyrics when possible. Choose Copy file if it appears, then paste. Longer jobs show a Cancel button.

**Check** Esc cancels preparation. If the local copy fails, look for a warning that honeyamp used the original. A failed download leaves no partial file on the clipboard.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-music-files) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/file_share.rs#L460) · [copy-file](commands.md#copy-file)

- GIF · [The pasted FLAC copy includes the missing cover and lyrics](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/files-track.gif)

### D10

**Copy the original file**

`⌘+Shift+Ctrl+C / Ctrl+Shift+Alt+C`

**Start** A local track, including one in a playlist.

**Event** Use the original file shortcut. The menu also offers Copy original audio file when artwork or lyrics can be added.

**Response** Paste the original right away, including on Linux. No second press is needed.

**Check** Compare the pasted file with the source. Missing artwork or lyrics stay absent. Copying an occurrence leaves repeats and marks intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-music-files) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/file_share.rs#L353) · [copy-original](commands.md#copy-original)

- GIF · [The original FLAC keeps its tags when pasted](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/files-original.gif)

### D11

**Create a ZIP archive**

`⌘/Ctrl+Shift+C, Esc to cancel`

**Start** Local album, artist or playlist, or a service album or playlist with MP3 export. Tracks may use byte ranges or one buffered download.

**Event** Press ⌘/Ctrl+Shift+C on an album, artist or playlist cover.

**Response** The ZIP contains originals or service MP3s. Choose Copy ZIP if it appears, then paste the archive.

**Check** Repeat the shortcut if Copy ZIP appears. For links, put the original folder first in `library.roots` and run `:reload-config`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-music-files) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/file_share.rs#L460) · [copy-file](commands.md#copy-file)

- GIF · [The pasted ZIP contains two songs, a lyrics file and an album cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/files-copy.gif)

### D12

**Copy an attachment**

**Start** A prepared copy on Linux, or the clipboard changed during preparation.

**Event** If you see Copy file or Copy ZIP, click it or repeat the shortcut on the same selection.

**Response** The buttons close. Paste the file or archive into an app that accepts attachments.

**Check** Repeat on the same item to copy without a second download. Selecting another track prepares that track. If the clipboard fails, click Show file or Show ZIP to open its folder.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-music-files) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/file_share.rs#L612) · [copy-file](commands.md#copy-file)

- GIF · [The pasted ZIP contains two songs, a lyrics file and an album cover](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/files-copy.gif)
- GIF · [Once Copy file appears, repeating the shortcut copies the prepared MP3.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/0fe20bfffe33efbb8858078744f95becf6f8495d/clips/svc-copy-track.gif)

### D13

**Estimate cache size**

`:build-caches`

**Start** Local library selected.

**Event** The user runs `:build-caches`.

**Response** The player counts missing waveforms, covers, photos and Lyricsfile requests. A local `.lrc` file does not exclude a track.

**Check** Esc cancels and keeps the sample results. In a service, a new estimate requires switching to Local library.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#building-the-caches) · [build-caches](commands.md#build-caches)

- GIF · [A cache size estimate appears before cancellation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/files-cache.gif)

### D14

**Build caches in the background**

`Enter`

**Start** Estimate ready.

**Event** The user confirms the estimate with Enter.

**Response** A percentage and bar appear to the right of the time. Wide windows also show the task name. The indicator brightens on hover. Clicking stops the build.

**Check** At 740 px the waveform keeps its height. At 1120 px two lines appear. At 680 px in compact mode the palette remains.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#building-the-caches) · [build-caches](commands.md#build-caches)

- GIF · [A click cancels the cache build and the waveform expands into the space](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/files-progress.gif)
- GIF · [A cache build starts and stops in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/compact-cache.gif)

### D15

**Stop a cache build**

`:build-caches stop`

**Start** A local build is running, even if a service is now selected.

**Event** The user clicks the indicator or runs `:build-caches stop`.

**Response** The build stops and the indicator disappears.

**Check** Switch sources mid-build. Stop it in the window or terminal. Automatic work waits until the next library change or restart and skips finished items.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#building-the-caches) · [build-caches](commands.md#build-caches)

- GIF · [A cache build starts and stops in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/compact-cache.gif)

### D16

**Cache photos or lyrics**

`:build-caches lyrics · :build-caches pictures`

**Start** In Settings → Network, turn on Network access. For photos, also enable Artist photos. In Plugins → Installed, grant network access to LRCLIB for lyrics and to Artist Pictures for photos.

**Event** Type either command in the main window and press Enter. Both check the whole local library. To run both together, type `:build-caches` and confirm.

**Response** The summary counts failures. Repeat the command to retry them now, including failed automatic lookups. A reply with no photo starts a 30-day wait.

**Check** Run `:network off`. Open Artists to check photos. Play a track and press `gl` for lyrics. For plain text, disable "Synced lyrics only" in Settings → Playback. Run `:search-popup` and type a line. Run `:network on`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#building-the-caches) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/cache_build/network.rs#L170) · [build-caches](commands.md#build-caches)

### D17

**Shared history folder**

`:history-sync`

**Start** Local library with a shared folder.

**Event** The user runs `:history-sync` and chooses a path with the arrow keys.

**Response** The card shows the `.honeyamp/history` path and warns about access to listening history.

**Check** Esc closes the card. People with access to the folder can see listens and add entries.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#sync-listening-history) · [history-sync](commands.md#history-sync)

- GIF · [The shared folder prompt closes with history sharing still off](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/files-history.gif)

### D18

**Sync listening history**

**Start** Verified path.

**Event** The user confirms the same shared folder on each computer.

**Response** The player sends new entries and reads shared ones. The status changes and the player checks once a minute.

**Check** The user merges older local entries separately. The running player's database stays outside the shared history folder.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#sync-listening-history) · [history-sync](commands.md#history-sync)

### D19

**Check sync status**

`:history-sync`

**Start** History sync configured.

**Event** The user opens `:history-sync` again.

**Response** The card shows the latest error. If the shared folder goes offline, new plays stay local until it returns.

**Check** Reconnect the drive. The pending plays sync automatically. Press Esc. The status message should appear after the buttons disappear.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#sync-listening-history) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/history_sync.rs#L137) · [history-sync](commands.md#history-sync)

- GIF · [The history folder comes back online. Sync resumes and the status card closes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/replay-files-history.gif)

### D20

**Pause history sync**

`:history-sync off`

**Start** History sync active.

**Event** Choose Pause sync, run `:history-sync off` or remove the shared folder from the library.

**Response** Sync stops on this computer. Plays during the pause stay local.

**Check** Adding the folder back leaves sync off. Enable sync on the same path to send pending plays.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#sync-listening-history) · [history-sync](commands.md#history-sync)

### D21

**Merge history**

`:merge-data`

**Start** Local library selected. Data from another computer.

**Event** The user passes the path to a database copy to `:merge-data`.

**Response** The player reports the history merge and updates to lyrics settings.

**Check** In a service, even `cmd -w` must reject the merge before opening the file. Reject newer schemas. Import an older copy twice after retagging. Each play counts once.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#where-honeyamp-keeps-its-files) · [merge-data](commands.md#merge-data)

### D22

**Download to the library**

`⌘/Ctrl+Shift+D`

**Start** Online with MP3 export and a music folder. Buffered MP3s need a known size of at most 256 MiB.

**Event** Press ⌘/Ctrl+Shift+D on a song, album or playlist. In a local playlist, use the cover for the list or a row for one track.

**Response** With several folders, the shortcut selects the first. Check the path, then use ↑ or ↓ and Enter. Esc cancels. Honeyamp saves by release and rescans.

**Check** Esc or a broken download keeps only finished files. Enable Settings → Queue → Playlists to save lists. Save twice. Local library → Playlists keeps one list with repeats in order.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-music-files) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/file_share/remote.rs#L47) · [download](commands.md#download) · [Music services](service.md)

- Demo · [In search, the folder list opens on music. The selection moves to Studio. A message confirms the save.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5570015fea51a3a8f0a042caa00a05b3a8a501de/clips/files-choose-folder.gif)

### D23

**Correct a FLAC title**

`,R`

**Start** Use one FLAC, no copies, with a track number tag, checksum and no MusicBrainz ID. Add it twice to a playlist and queue. Press Play.

**Event** Check the timing with :lyrics-offset. Edit the title, rename the FLAC and any .lrc, then press `,R`.

**Response** Playback continues. Both lists show the new title twice. Check :lyrics-offset again.

**Check** Quit, clear the cache and edit the title again. Press Space after restarting. The same song resumes. Remove it, quit and add a different recording with the original tags. It must not inherit the timing correction.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#correct-a-title-or-move-a-track) · [rescan-library](commands.md#rescan-library)

### D24

**Build caches automatically**

`Enter`

**Start** The local scan finishes.

**Event** Turn on Build caches automatically in Settings → Library or during setup.

**Response** The player fills gaps in waveforms and covers. Data Saver defers online work. After a lookup fails, automatic builds skip it for 24 hours.

**Check** Add an album. Only changed albums get a new pass. Restart after 24 hours to retry failures across the library. A manual retry works immediately.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#building-the-caches) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/cache_build/automatic.rs#L133) · [First launch](start.md) · [Settings](settings.md)

### D25

**Pause large builds on battery**

**Start** At least 100 items were missing.

**Event** Unplug during a large automatic build.

**Response** The build waits for power. The playing track can still get a waveform and lyrics.

**Check** Reconnect to power and verify that the build resumes. A manual build can run on battery.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#building-the-caches) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/cache_build/automatic.rs#L231)
