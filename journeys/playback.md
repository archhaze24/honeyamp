# Playback and audio

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Transport controls, output devices, frame rates and session recovery.

[Open the map](playback.canvas)

### R01

**Play or pause**

`Space · :play · :pause`

**Start** A local or streamed track is playing.

**Event** Press Space or click Pause. Holding Space pauses once.

**Response** The icon changes shape over 190 ms. Its glow fades on pause. The timer stops when the audio fades out.

**Check** Press Space again to resume at the same spot. Muting with `m` while paused leaves the timer unchanged. Reopening honeyamp restores the queue and position on pause.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2974) · [pause](commands.md#pause) · [play](commands.md#play) · [play-pause](commands.md#play-pause) · [Route 01](routes.md#route-01) · [Route 03](routes.md#route-03) · [Route 04](routes.md#route-04) · [Route 13](routes.md#route-13) · [Route 15](routes.md#route-15) · [Route 16](routes.md#route-16) · [Route 18](routes.md#route-18)

- GIF · [The Play button glows with the bass and fades on pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-bass.gif)
- GIF · [Player buttons light up under the pointer](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-hover.gif)

### R02

**Follow the music**

**Start** Track playing.

**Event** The bass or overall loudness changes.

**Response** The light around Play/Pause expands as the music gets louder. It updates at most 30 times per second.

**Check** Resume during a loud note lasting over two seconds. The glow builds without flashing, stays wide and fades as the note quiets. Reduced motion and saver mode keep it steady.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#frame-rates-and-battery) · [play-pause](commands.md#play-pause) · [toggle-lyrics-fullscreen](commands.md#toggle-lyrics-fullscreen)

- GIF · [The Play button glows with the bass and fades on pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-bass.gif)
- GIF · [Press f during playback and press f again to watch the light move with Pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c735ca828fd27e1de690350b59f57da4a44d9c7f/clips/bar-play-flight.gif)
- GIF · [Press f again as the button moves to reverse the transition](https://raw.githubusercontent.com/archhaze24/honeyamp-media/c735ca828fd27e1de690350b59f57da4a44d9c7f/clips/bar-play-turn.gif)

### R03

**Change tracks**

`] · [`

**Start** A track is playing. The library or queue has focus.

**Event** Press ] for Next or [ for Previous, or click the corresponding button.

**Response** In the queue, the highlight slides across disc headings. Near the edge, rows scroll under it. In an open album, it slides between tracks or fades across columns.

**Check** By default, [ goes back within three seconds and restarts later, even after a stream exceeds its buffer limit. Press [ again right away to go back. Rapid skips play the last choice. Reduce motion skips the animation.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3270) · [next](commands.md#next) · [previous](commands.md#previous) · [Route 02](routes.md#route-02) · [Route 08](routes.md#route-08)

- GIF · [Playback advances to the next track and then another album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-change.gif)
- GIF · [Three quick skips move the highlight from Song 02 to Song 05](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6dfd10506c1049611f9b341d5d5d29d563e5ffb2/clips/grid-playing-skip.gif)
- GIF · [Previous reverses a skip before the highlight reaches Song 03](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6dfd10506c1049611f9b341d5d5d29d563e5ffb2/clips/grid-playing-back.gif)
- GIF · [The highlight crosses between Song 06 and Song 07 while the cursor stays on Song 06](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6dfd10506c1049611f9b341d5d5d29d563e5ffb2/clips/grid-playing-columns.gif)
- GIF · [The waveform stays in place as the track changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-time-stable.gif)
- GIF · [The playback indicator moves to the next playing row](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/queue-playing.gif)
- GIF · [Next crosses from Song 9 on Disc 1 to Song 10 on Disc 2. Previous takes the highlight back across the heading.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/19af4d7b01e51ee8a5605b58a79b4dfdf0538f31/clips/queue-disc-skip.gif)
- GIF · [As playback reaches Disc 3, the queue scrolls under the highlight near the bottom of the window.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/19af4d7b01e51ee8a5605b58a79b4dfdf0538f31/clips/queue-disc-follow.gif)
- GIF · [The mini player pauses playback and changes tracks](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/window-tray.gif)

### R04

**Change albums**

`} · {`

**Start** Queued album.

**Event** The user selects the previous or next album.

**Response** The player jumps to a queue block boundary based on the current song position.

**Check** At the start of an album, Previous reaches the preceding album. On a device, disconnect with `:stop` before switching albums.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3297) · [next-album](commands.md#next-album) · [previous-album](commands.md#previous-album) · [Queue](queue.md)

- GIF · [Playback advances to the next track and then another album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-change.gif)

### R05

**Stop playback**

`,x · :stop`

**Start** A track is playing through honeyamp.

**Event** The user invokes Stop.

**Response** Playback stops and the position resets to zero. The queue stays intact.

**Check** Pause for 30 seconds to test a periodic save. Stop, quit and reopen honeyamp. Space starts the same track from the beginning.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L1894) · [stop](commands.md#stop)

### R06

**Resume a library queue**

`:resume-library`

**Start** Another source selected.

**Event** The user invokes :resume-library after switching sources.

**Response** The active queue resumes immediately. To test a saved queue after P38, play a song from another source, switch back and run :resume-library. The original track resumes at its saved position.

**Check** Play a service while the local queue waits for files. Reconnect and rescan, then resume Local. R23 covers missing queues, R24 and R25 partial queues, and R26 revoked access.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L4316) · [resume-library](commands.md#resume-library) · [Music services](service.md)

### R07

**Seek with the pointer**

`Click or drag`

**Start** A seekable track is playing or paused.

**Event** The user hovers over the seek bar, clicks or drags.

**Response** The left time previews the target. Esc, a track change or a resize that moves or stretches the bar cancels the drag.

**Check** Queue a track twice. Start dragging on the first copy. Press ] or Next Track and release. The second copy starts at zero. Drag again, switch to full screen and release. A new click or drag seeks. Check time labels at 10:00 and 1:00:00.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#the-seek-bar-and-the-spectrum) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/waveform.rs#L424) · [seek](commands.md#seek) · [Route 18](routes.md#route-18)

- GIF · [Dragging the waveform seeks forward. Pressing w goes back ten seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-seek.gif)
- GIF · [Esc cancels a drag and restores the position at 0:24](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-cancel.gif)
- GIF · [The waveform stays in place as the track changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-time-stable.gif)
- GIF · [Open the mini player from the tray, click the waveform to seek and press Esc](https://raw.githubusercontent.com/archhaze24/honeyamp-media/065d9866f9abacb6db0f82708c966b6c4f796f8d/clips/window-tray-seek.gif)

### R08

**Seek by steps**

`w · e · Shift+← · Shift+→`

**Start** A track is playing or paused in the main window.

**Event** Press w to go back or e to go forward. Shift+Left and Shift+Right do the same.

**Response** Each step moves ten seconds on the song's timeline. For a local file, e past the end plays the next song from zero. If a device shows `--:--` for the length, w explains why seeking is unavailable.

**Check** Pause with a minute left. Press 3 then e to skip 30 seconds. Press 3 then w to return. Resume. Press w near the end. The next song should start only after the current one finishes. In text fields, Shift+Left and Shift+Right select text.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#the-seek-bar-and-the-spectrum) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3408) · [seek](commands.md#seek) · [Route 03](routes.md#route-03) · [Route 16](routes.md#route-16) · [Route 18](routes.md#route-18)

- GIF · [Dragging the waveform seeks forward. Pressing w goes back ten seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-seek.gif)

### R09

**Show or hide the waveform**

`,w`

**Start** Enable Waveform in Settings → Appearance. Try a file, then the same saved song from its online album and Offline.

**Event** Press `,` then `w`.

**Response** Dots replace the bars. Press `,w` again to restore them. Hover to preview a time or drag to seek.

**Check** Hold `w` after the comma. It switches once without seeking. Skip while loading. The new song's waveform should reach the end of the bar. Restart on pause. In Offline, try this without a connection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#the-seek-bar-and-the-spectrum) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/player_bar.rs#L496) · [toggle-waveform](commands.md#toggle-waveform)

- GIF · [The waveform switches to dots and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-wave.gif)

### R10

**Toggle the spectrum**

`,v`

**Start** Wide window.

**Event** The user presses ,v in a wide window.

**Response** Frequency bars appear or disappear on the right. Narrow windows may lack room.

**Check** Widen the window if necessary. Hold `v` after the comma. Only the spectrum changes. Press `,v` again to restore it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#the-seek-bar-and-the-spectrum) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/player_bar.rs#L501) · [toggle-spectrum](commands.md#toggle-spectrum)

- GIF · [The spectrum hides, returns and stops on pause](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-spectrum.gif)

### R11

**Show track details**

`I · ,m`

**Start** A playing or paused track.

**Event** Press I for the format or comma then m for the full title.

**Response** A wide player bar shows the codec, bit depth and rates when available. The card above it shows the title, artist and album.

**Check** I hides the format. Esc closes the card, as does opening full-screen lyrics. Press comma then m during the fade to reopen it. Status messages leave the names readable.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#track-details-in-the-player-bar) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/details.rs#L32) · [show-playing-details](commands.md#show-playing-details) · [toggle-format-info](commands.md#toggle-format-info)

- GIF · [The format appears in the player bar. A separate card shows the title, artist and album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-info.gif)
- GIF · [The track details fade and return above the player bar](https://raw.githubusercontent.com/archhaze24/honeyamp-media/897e8a9523c4b144f0fdbfd7bc7b80af6d1304eb/clips/bar-details-reopen.gif)

### R12

**Open lyrics from the cover**

`f`

**Start** Cover in the bottom bar.

**Event** The user hovers over the cover and clicks it.

**Response** The pointer reveals a border and a hint. Clicking the cover opens full-screen lyrics.

**Check** Esc returns. Track details appear if lyrics are missing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#track-details-in-the-player-bar) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/player_bar.rs#L636) · [toggle-lyrics-fullscreen](commands.md#toggle-lyrics-fullscreen) · [Lyrics and Now Playing](lyrics.md)

- GIF · [The cover shows a hint. A click opens full-screen lyrics and Esc closes them](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-cover.gif)

### R13

**Follow the playing title**

`Click the title · gA · gP`

**Start** Title in the bottom bar.

**Event** Click the current song title.

**Response** The album opens with the song selected, even during playlist playback. If a music service has no album link, the player opens its track page.

**Check** Use g then b to return, or g then P for the playlist row. Right-click a supported title to start track radio. Click the artist count to see all names.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#track-details-in-the-player-bar) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/player_bar.rs#L552) · [goto-playing](commands.md#goto-playing) · [goto-playing-track](commands.md#goto-playing-track) · [Library](library.md) · [Lyrics and Now Playing](lyrics.md) · [Music services](service.md)

- GIF · [Clicking the playing title opens the album with the song selected](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-title.gif)

### R14

**Adjust volume**

`+ · = · −`

**Start** Player bar.

**Event** The user drags the slider or presses a volume key.

**Response** The slider follows the pointer. Each keypress changes volume by five points. If an external player doesn't report volume, `:volume` tells you to use that device.

**Check** Hold the slider at 50%. Press F11 or Ctrl+⌘+F on Mac to switch to full screen. Release. The level stays at 50%. With `pause_at_zero_volume` on, turn down to zero, raise the volume and press Space.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/player_bar/volume.rs#L74) · [volume](commands.md#volume)

- GIF · [The slider sets the volume. Unmuting restores that level](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-slider.gif)
- GIF · [The volume notification fades after an adjustment](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-toast.gif)
- GIF · [The volume level changes and the speaker switches off and back on](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-volume.gif)

### R15

**Mute playback**

`m`

**Start** Sound on.

**Event** The user presses m or clicks the speaker.

**Response** The speaker shows mute and the slider dims. Hold the slider still, press m to mute and release. Sound stays off until you unmute or press the slider again.

**Check** Hold m. It toggles once. Unmute restores the saved level or 25% if an external player first reported zero. If it stops reporting volume, m tells you where to change it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2974) · [mute](commands.md#mute)

- GIF · [The volume level changes and the speaker switches off and back on](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-volume.gif)
- GIF · [The slider sets the volume. Unmuting restores that level](https://raw.githubusercontent.com/archhaze24/honeyamp-media/045ca20059b9fa5d07713730c3b44e433bbeea00/clips/bar-slider.gif)

### R16

**Change shuffle mode**

`s`

**Start** Queue with tracks.

**Event** The user presses s or clicks Shuffle.

**Response** Shuffle cycles through tracks, albums and original order. Holding `s` changes the mode once. When you control another device, only track shuffle is available.

**Check** Only upcoming tracks shuffle. `:shuffle off` restores list order and keeps the song. A previous song may play again. On a device the palette omits albums.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/queue.rs#L1206) · [shuffle](commands.md#shuffle) · [Queue](queue.md)

- GIF · [The shuffle and repeat buttons cycle through modes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-modes.gif)

### R17

**Change repeat mode**

`R`

**Start** Queue.

**Event** The user presses R or clicks Repeat.

**Response** Cycle through queue, group, one track and off. A device skips groups. With `:repeat ` open, a device that drops this control replaces the choices with an explanation.

**Check** Hold R. Release Shift first. Repeat changes once and no random album appears. Next still advances in Repeat one. Check Recently played after a repeat in R21.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2974) · [repeat](commands.md#repeat)

- GIF · [The shuffle and repeat buttons cycle through modes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-modes.gif)

### R18

**Reach the queue end**

**Start** Final song without repeat.

**Event** The last track finishes with repeat off.

**Response** The player stops or chooses more music according to queue_end.

**Check** An early disconnect on a short response reports a playback error. Unusable files are skipped. Press ,x to stop manually.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2370) · [stop](commands.md#stop) · [Settings](settings.md)

### R19

**Normalize volume**

**Start** Playback with gain tags.

**Event** The user plays an album or individual tracks with gain tags.

**Response** Automatic mode selects album or track gain.

**Check** Changing gain in settings leaves files unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#loudness) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L1760) · [Settings](settings.md)

### R20

**Adjust output delay**

`:output-delay +20`

**Start** Output device change.

**Event** The user switches system outputs and sets a delay correction.

**Response** Playback position, lyrics and spectrum shift together. Outputs with the same ALSA name share a correction.

**Check** Three +20 commands total 60 ms across outputs with the same name. The :output-delay reset command clears the correction. A fixed delay takes priority.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#output-delay) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3510) · [output-delay](commands.md#output-delay) · [Settings](settings.md)

### R21

**Record a listen**

**Start** Use at least two local albums, a positive output delay (R20) and default play count settings. Press g then h for Recently played. Choose any album except the first.

**Event** Press : in the player, type repeat one and press Enter. Start a minute-long song on that album. Immediately click near the end of the seek bar.

**Response** The album stays in place as the song repeats. It moves to first place after 30 seconds of the new play, even if muted.

**Check** Use :repeat off to stop looping. Pauses and seeks add no time. A broken stream counts only the audio played. If history sync is on, check the shared .honeyamp/history folder for one new file per counted play.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#play-counts) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/listen.rs#L137) · [Files and history](files.md)

### R22

**Set animation frequency**

`:fps · :fps markers 15 · :fps marquee 30`

**Start** Command palette.

**Event** The user sets the animation rate in the palette.

**Response** The Play glow and playing track bars cap at 30 fps even with vsync. Lower rates slow both effects. Pulse and Strings follow the visual rate, 60 fps by default.

**Check** Over three seconds with lyric fill, each marker should request about 90 updates, or about 36 at 12 fps. On an instrumental track, :fps visual 15 should give either animation about 45 updates even while the player bar redraws faster. Requests should stop after the pause fade.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#frame-rates-and-battery) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L2974) · [fps](commands.md#fps) · [Settings](settings.md)

### R23

**Handle a missing queue**

`:resume-library`

**Start** A service is playing. Local has no saved queue.

**Event** Select Local with :source, then run :resume-library.

**Response** A notification appears and existing playback continues. Playing a track from the new library creates a queue.

**Check** The same track keeps playing. Start a local album, select the service with :source and run :resume-library. The earlier song resumes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L4316) · [resume-library](commands.md#resume-library)

### R24

**Restore a partial queue**

`:resume-library`

**Start** Two is playing in a local queue of One, Two and Three.

**Event** Start a service track. Move Three out of the library, select Local and run :resume-library.

**Response** Two resumes. The saved queue now contains One and Two. Restoring Three to disk does not add it back.

**Check** Resume the service. Move One out too. Resume Local. Two plays because exactly half is enough. Put the files back.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L4316) · [resume-library](commands.md#resume-library)

### R25

**Retry a failed restore**

`:resume-library`

**Start** A service is playing. Two was playing in the local queue of One, Two and Three.

**Event** Switch to Local and run :resume-library just after disconnecting the drive.

**Response** The service keeps playing. Reconnect the drive, rescan and retry to resume Two at the saved position.

**Check** While the service plays, try moving Two out of the library. Put Two back, then move One and Three out instead. Resume Local before each scan. Neither attempt stops the service. Put the files back.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#playlists) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L4316) · [resume-library](commands.md#resume-library)

### R26

**Handle revoked access**

`:network off · :resume-library · :network on`

**Start** A service track started online is playing. A second track is queued.

**Event** While browsing the service that's playing, run `:network off`, then `:resume-library`.

**Response** Playback pauses and both tracks stay in order. Access to the stream stops, including any buffered audio.

**Check** Run `:network on`. Playback stays paused until you press Play. Repeat after disabling and enabling the plugin. Sign out during playback and sign in again. Starting the track from its page plays it from the beginning.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L4316) · [network](commands.md#network) · [resume-library](commands.md#resume-library) · [Route 18](routes.md#route-18)

### R27

**Stop playback on another device**

`,x · :stop · ×`

**Start** Pause locally at 0:30. With the Spotify plugin signed in, play a song in Spotify on your phone. Enter `:plugin honeyamp.spotify connect-session`. Look for the song and × on the bar.

**Event** Press `,` then `x`, run `:stop` or click × in the playback bar.

**Response** Spotify pauses. The local queue returns paused at 0:30, with the same lyrics and timing.

**Check** Restart Spotify playback. Run `:plugin honeyamp.spotify connect-session` again and double click × during the fade. Both players stay paused. Space resumes locally. Reconnect and quit to pause the phone.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playback-on-another-device) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/external.rs#L376) · [plugin](commands.md#plugin) · [stop](commands.md#stop) · [quit](commands.md#quit) · [Plugins](plugins.md) · [CLI and API](automation.md) · [Search and commands](search.md)

- GIF · [The device omits track length. Press w, disconnect with ,x and resume the paused queue with Space.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/2aeae15a6a6224da1fecbbff41291e863240925c/clips/bar-device-stop.gif)

### R28

**Seek while a song loads**

`e · w · Click or drag`

**Start** In Settings → Network, turn on Analyse full streamed tracks. Start a new service song. Pause near the start.

**Event** Press e while the song loads. If the time jumps ahead, try a longer song on a slower connection.

**Response** A hint explains the limit. The position and queue stay put.

**Check** When the hint appears, drag near the end. The time returns to the current position. Wait and press e again. Once the next ten seconds load, the time moves ahead. Press w to return.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#the-seek-bar-and-the-spectrum) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/net/stream/buffered.rs#L282) · [seek](commands.md#seek) · [Settings](settings.md) · [Music services](service.md) · [Route 18](routes.md#route-18)

- GIF · [A simulated service track stays paused after an early seek. Once it loads, jump ten seconds ahead and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/d2710691594821ff2abf78f1a59016f211aea463/clips/bar-buffered-seek.gif)

### R29

**Open Sound**

`ge · :eq · [ ] · h j k l · p · Esc · ⌘/Ctrl+W`

**Start** Main window.

**Event** Press ge, choose ⋯ → Sound or run :eq.

**Response** Sound opens separately. Parametric is on the left. On first use, Parametric is selected and Auto is off. The brackets beside the tabs switch pages. Move with h, j, k and l. Esc closes Sound without stopping playback.

**Check** Resize Sound, reopen with ge and check the size. Check p and s appear only by their buttons. Start an edit, close Sound and check that it was discarded. Press p. Connect Spotify as in R27. Presets closes. Disconnect and check that the preset returns. In the main window, try `:dsp equalizer`, `:dsp dynamics` and `:dsp speed`. Each opens the matching page.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#sound) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/view.rs#L109) · [eq](commands.md#eq) · [dsp](commands.md#dsp) · [close-window](commands.md#close-window) · [quit](commands.md#quit) · [Window and focus](window.md) · [Settings](settings.md) · [Search and commands](search.md)

Motion without a recording · Reverse a tab change and a cursor move. The panel slides without clipping. One outline moves and resizes. Esc stays steady between Gain and Reset. Reduce Motion keeps the fade and skips travel.

### R30

**Set graphic bands**

`m · h l · Enter · j k · Esc · A · b · R`

**Start** Sound, Equalizer.

**Event** On Equalizer, press m for Graphic. Select Bands to set the count. Drag a slider or select it with h or l. Press Enter, change gain with j or k, then press Enter again.

**Response** The preamp stays put until you click Auto or press A. The switch moves right. Auto follows the combined curve down to −18 dB.

**Check** Try 3 and 32 bands. Narrow the window until the preamp slider moves below Auto. Move between the two rows with j and k. Type 15 for Gain. Check the limits before and after Enter. Correct it to 12 with Backspace. Press R. Sliders and preamp read zero, Auto is off and the count stays put. Undo. At 150% UI scale, scroll sideways with Shift and the wheel. Return with h or l. Drag Preamp, press Enter and adjust with k. Only Preamp changes. Press Esc to undo the keyboard change. In the palette, try `eq graphic 3`. Select `band` in the action list. Check the range ends at 3. `eq freq 1200` should ask you to switch to Parametric.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#equalizer) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/pages/equalizer.rs#L27) · [eq](commands.md#eq)

Motion without a recording · Move a slider in both directions. The curve follows it. Switch Auto on and off again during the slide. With Reduce Motion both the curve and switch jump to their new positions.

### R31

**Edit a filter**

`m · a · Enter · h j k l · J K · f · t · Del · Esc · A · R`

**Start** Sound, Equalizer.

**Event** In Parametric, press a to add a band. Press Enter on its point.

**Response** A new point goes in the widest gap on the graph. Use h and l for frequency, j and k for gain and J and K for Q. Continue by dragging or scrolling on the same point. Press Esc to restore the starting values or Enter to save one undo step.

**Check** Compare a tap and a hold near 80 Hz and 8 kHz. Click Auto beside Preamp. The switch moves right. Press A and check that the switch moves left and the preamp keeps its value. Try a filter without gain. Press t to disable just that filter. Press R to restore five filters. Undo once. At 150%, drag a point and undo. Switch presets during a drag and check that the new curve stays intact. Try :eq add 300 in the main window. The new band stays at 300 Hz. Cancel a mixed edit before releasing the mouse. Run `:eq filter bell`, then `:eq filter peak`. Both select Bell. Switch to Notch and check that `:eq gain 4` reports the missing control.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#equalizer) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/adjust.rs#L72) · [eq](commands.md#eq)

Motion without a recording · Hold l past a nearby peak and reverse with h. The label and handle follow the curve together. Drag with the pointer. Press f. Tap j, hold it past Notch and reverse with k. The outline, fill and Enter key move together and wrap at the ends. Enter picks the last row you reached. Esc keeps the previous filter. With Reduce Motion the graph and highlight update immediately.

### R32

**Adjust compression and Mono**

`] · h j k l · Enter · Esc · c · B · o · R`

**Start** For the compression test, play a song with steady bass. Press ge. On Equalizer, press b if the EQ is off. Start with the compressor off.

**Event** Press ] for Dynamics, then c. Move from Threshold to Ratio with l. Press Enter to edit.

**Response** Moving between fields keeps the sound unchanged. Use j or k to adjust or type a value. Press Enter to keep it. Press o for Mono or run `:mono` in the player. Press B to compare without EQ and compression.

**Check** On Dynamics, b leaves EQ alone. Enter 4 for Ratio. Threshold stays put. Edit Threshold, click Compare twice and check the draft. Cancel it. Press B and check the status on each tab. Press B again. Mono and speed stay the same. Press R to reset only the compressor. Undo. Scroll an edit out of view. The first arrow reveals the field without changing it. Run `:compressor threshold -18` and `:dsp mono on`. Run `:mono` twice. Check the switch and both channels after each change. Try `:mono off` and `:mono on`. Reject a ratio above 20.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#dynamics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/pages.rs#L498) · [compressor](commands.md#compressor) · [mono](commands.md#mono) · [eq](commands.md#eq) · [dsp](commands.md#dsp)

Motion without a recording · Press c twice. The chart fades between Preview and Output without showing both labels at once. Toggle Compare twice in quick succession. The switch and status follow the change without moving the tabs. Reduce Motion shows each state immediately.

### R33

**Change speed and pitch**

`[ · n · D · R · x · M`

**Start** Play a track with timed lyrics. Press ge and select Speed & pitch with [.

**Event** Press n for Nightcore, then D for Daycore. Press D again.

**Response** The effects link speed and pitch at 1.25× and 0.8×. Toggling the active effect restores the speed, pitch and link setting from before the first effect.

**Check** Press c and b. Neither changes the sound. Try :tempo 0.5 and :pitch +5 before toggling. Check timing after seeking, pausing and skipping. Try Nightcore as a song ends. Toggle Remember with M. Restart with it off, then on. Press r. Nothing changes. Press R for normal speed and pitch. Drag Pitch and type a value. Toggle the waveform in the player and check the preview updates without a keypress in Sound. Run `:rate 1.25`, then `:speed nightcore`. Speed returns to normal. Try `:speed remember on`, then restart.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#speed-and-pitch) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/pages/speed.rs#L8) · [speed](commands.md#speed) · [rate](commands.md#rate) · [tempo](commands.md#tempo) · [pitch](commands.md#pitch) · [Lyrics and Now Playing](lyrics.md) · [CLI and API](automation.md)

Motion without a recording · Change speed and watch the duration preview. Reverse the adjustment, then try it with Reduce Motion.

### R34

**Load and save presets**

`p · Ctrl+j · Ctrl+k · Enter · s · Ctrl+d · k · Delete · Esc`

**Start** Sound, Equalizer.

**Event** Press p. Type warm. Use Ctrl+j or Ctrl+k to select Warm bass and press Enter. Press s.

**Response** Use j or k to choose EQ only or all effects. Press Enter, name the preset and press Enter again. All effects also saves the compressor, Mono, speed and pitch.

**Check** Turn on Mono in Dynamics. Return to Equalizer and save all effects. Turn Mono off. Apply an EQ preset, then the saved preset. Only the latter should restore Mono. While naming a copy, change the curve in the player. The copy stays unsaved. Scroll the keyboard selection off screen. The first Enter reveals it, the second applies it. Save `:eq save Warm bass`. Check that the message names a new copy. Type `:eq preset` followed by a space. Select the copy by name and check the curve. Press p and search for the copy. Backspace edits the query. If the selection is out of view, press Ctrl+d to reveal it and again to open the confirmation. Delete also works when the row has focus. Built-in presets have no delete action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#presets-and-headphones) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/presets.rs#L236) · [eq](commands.md#eq) · [dsp](commands.md#dsp) · [Settings](settings.md)

Motion without a recording · Hold Ctrl+j and reverse with Ctrl+k. One highlight follows the selected preset. The Ctrl+d hint fades with the highlight. The checkmark stays beside the active preset. Both sides of the outline stay visible at the ends. Press Ctrl+d from search or click the bin. The background stays dim. Esc keeps the query and row. Press Ctrl+d again, then k and Enter. The search stays open with the next match selected, or the previous one at the end. Reduce Motion skips travel.

### R35

**Preview a headphone profile**

`gE · Esc · p · Ctrl+j · Ctrl+k · Enter`

**Start** An unassigned output or the preset list.

**Event** Connect recognized headphones. Click Preview or press gE.

**Response** The suggestion stays for 30 seconds. After it disappears, gE still previews the match for the current output. With no match, it opens AutoEq search. Only Apply changes playback.

**Check** Dismiss with Esc and check that a dialog gets Esc first. Try gE after timeout and after switching outputs. Switch to Dynamics before a preview loads. A late reply must leave Enter with the current field. Try denied access, Data Saver and a cached profile offline.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#presets-and-headphones) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/catalogue.rs#L257) · [eq](commands.md#eq) · [Settings](settings.md)

Motion without a recording · The suggestion rises above the player bar and fades. With Reduce Motion it only fades. In AutoEq search, press Ctrl+j and Ctrl+k. Each row keeps its arrow as the highlight moves. Enter opens the preview. Esc leaves the sound unchanged.

### R36

**Remember an output**

`d`

**Start** In system sound settings, select your headphones. Open Sound with :eq.

**Event** If you see Use for this output, press d to assign the EQ. Press p, select Afterglow and press Enter.

**Response** The assigned EQ applies from the first sound after reconnecting. Speakers on a different output keep their own curve.

**Check** Set Gain on band 1 to 2 dB and turn on Auto. Type 3 and switch outputs before Enter. The field closes. Reconnect and check for 2 dB and Auto. Resume with Sound closed. Each output gets its own EQ. Use d to unassign. Assign again and make an edit. Type `:eq assign` and a space. Enter alone must keep the assignment. Select `off` explicitly to remove it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#presets-and-headphones) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/session.rs#L181) · [eq](commands.md#eq)

Motion without a recording · Switch outputs as the number field opens. It fades away. With Reduce Motion it closes immediately.

### R37

**Check the signal path**

`i · j k · Home · End · Esc`

**Start** Play a local file at low volume. For the hum check, use a 50 Hz tone. Open a terminal in a folder listed in Settings → Library → Music folders. With FFmpeg installed, run `ffmpeg -f lavfi -i sine=frequency=50:duration=120 -n hum.wav`. Run `:rescan` in honeyamp and play hum.wav.

**Event** Press ge in the player. Press i or click the output name in Sound.

**Response** Check the format, effects, automatic limiter, output rate, channel count and delay. With no track loaded, Track reads Nothing playing. Press Esc to return to the same control and scroll position.

**Check** Use j and k to scroll. At 150% interface scale, End shows delay and Home the format. Change the default output in your system sound settings while paused and while playing. Listen for skips or volume jumps. If playback pauses, resume it. For the tone, press Esc once in Sound to show the equalizer. Check that you can hear the tone on both outputs. If the top of Sound shows Remove assignment, that output has its own EQ. On that output, repeat the filter setup below. Turn on the EQ, click Parametric and press a. Choose Notch under Filter. Click Frequency, type 50 and press Enter. Set Q to 12 the same way for a narrow cut. The tone should disappear. Click the main window, type `:tempo 1.5` and press Enter. Run `:tempo 1` to return to normal speed. Repeat the two commands, this time switching outputs between them. The tone should stay silent in both tests. Open Sound with `:eq` and remove the test filter on each output.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#sound) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/view.rs#L720) · [dsp](commands.md#dsp) · [eq](commands.md#eq) · [tempo](commands.md#tempo) · [rescan-library](commands.md#rescan-library)

Motion without a recording · Check the dim corner gradients with grey and coloured accents at 100% and 150%. They should stay smooth and still. Press b or c. Neither should change the signal path. Return with i to the same control and scroll position. While comparing, check that Preamp shows Bypassed.

### R38

**Exchange a preset**

`p · j k · Enter · Esc`

**Start** In the main window run `:eq preset Afterglow`, then `:eq`. In Sound, press `s`, choose Equalizer only and save as Amber.

**Event** Press `p` and click Export. Use j or k to select Equalizer only and press Enter. Export twice to a new folder, first as Test.txt and then as Test.json.

**Response** Use `p` → Import to preview each file. Test.txt shows Test and Test.json shows Amber. Check the band count and preamp. Apply saves a preset and changes the sound. Esc cancels.

**Check** Copy both files elsewhere. Change Gain on the first band and replace only Test.json. Compare with the copies in a text editor. Only Test.json should differ. Update its copy. Preview Test.json and press Esc. Import Test.txt and choose Apply. Both files should now match their copies. Press `p` and select Amber to restore its saved gain. If another output has its own EQ, switch to it in system settings during preview. Cancel and check that its assigned EQ stays active. Export must never replace sound.json, the file that stores all presets.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#presets-and-headphones) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/files.rs#L83) · [eq](commands.md#eq) · [dsp](commands.md#dsp)

Motion without a recording · Move between Apply and Cancel in the preview. The outline and Enter move together. Press Esc during the transition. Nothing is imported. With Reduce Motion the outline moves instantly.

### R39

**Limit peaks on both channels**

**Start** Play music through honeyamp, with or without compression.

**Event** A peak would exceed the digital maximum.

**Response** The limiter turns both channels down together. It holds the lower level for 25 ms before releasing it.

**Check** Listen for steady bass at a comfortable volume. To verify limiting without speakers, run cargo test -p honeyamp-audio --lib output::device from the source folder.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#dynamics) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-audio/src/output/device.rs#L84)

### R40

**Change sample rates between tracks**

**Start** Use two tracks that run together. Check their rates in Sound first. If they match, use the test below.

**Event** Open Sound and press i. Check each track's rate in Signal path as it starts.

**Response** The track rate changes in Sound. The output rate stays the same.

**Check** Listen for a click or pause. To generate and check both joins from source, run cargo test -p honeyamp-audio a_continuous_tone_survives_source_rate_changes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#gapless-playback) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-audio/src/engine/core.rs#L293)

### R41

**Dismiss an import error**

`p · Esc · Tab`

**Start** Play a song. In Settings → Appearance, note Reduce Motion and interface size. Set the size to 150%. In the main window, run `:eq preset Afterglow`, then `:eq`. Shrink Sound to its smallest size. Press Enter, k and Enter to raise gain. Note the outlined band's number, frequency and gain. Count the bands and scroll down to read Preamp. Scroll back to the graph.

**Event** Press `p` and choose Import. Open a .txt file with two blank lines followed by `Filter 1: ON UNKNOWN`.

**Response** The message says line 3. Music continues with the same EQ. Click the middle of the message. Check the band number and values you noted.

**Check** Click Dismiss. Retry and press Esc. Both restore the bottom key hints without changing the selected band or its values. Retry and press Tab. The message clears and the + button gets the outline. Check both Reduce Motion settings. Restore your original settings.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#presets-and-headphones) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/sound/view.rs#L796) · [eq](commands.md#eq) · [ui-scale](commands.md#ui-scale) · [Settings](settings.md)

Motion without a recording · The message fades in with either motion setting.

### R42

**Use the side mouse buttons**

**Start** Any player window, including Sound, search and full-screen lyrics.

**Event** Press Forward or Back on the mouse.

**Response** Forward raises volume by five points. Back lowers it by five. Neither button selects the item under the pointer.

**Check** Hold over Sound's preset list. Volume stops at 0 or 100, on pointer exit or when switching windows. Swipes on macOS and remote players without volume control leave local volume unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#playing-and-the-queue) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/volume_buttons.rs#L86) · [volume](commands.md#volume)

Motion without a recording · Hold either button. The slider moves in smaller steps until you release it.
