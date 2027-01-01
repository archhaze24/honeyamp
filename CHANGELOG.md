# Changelog

All notable changes to honeyamp are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Use the [side buttons on your mouse](docs/playback.md#playing-and-the-queue) to adjust the volume anywhere in honeyamp. Forward raises it by five points and Back lowers it by five. Keep holding for one-point steps.
- [Check for updates](docs/getting-started.md#check-for-updates) daily or run `:check-updates`. Click `update` in the title bar to open the release in your browser.
- [Start a radio station from a track](docs/browsing.md#track-radio) with `W` in a track list or Ctrl+Shift+Enter in search when the service supports it.
- [Keep music offline](docs/browsing.md#listen-offline) in services that allow it. Press `d` for the selection or Shift+D for the open album or playlist. Follow progress in the playback bar. Saved covers work offline. Use **Available offline** in search. Both the results and the track count update as copies expire. The track list flags files that exceed 256 MiB or cannot be saved. If the service denies access, press F5 in **Offline** to try again.
- Plugins can subscribe to library and playlist changes and read playlists during a rescan. When you update a plugin, [check **New access**](docs/plugins.md#check-a-plugin-before-installing) to see which notifications it wants to add. The [local API](docs/api.md#watch-for-changes) keeps a separate event history for each topic.
- Music services can customize their [home and artist pages](docs/plugins.md#lay-out-a-service-page) and choose [actions in search](docs/search.md#music-service-results). Check the shortcuts below the selected result. Stations with a [plugin action](docs/plugins.md#choose-actions-in-search) now appear under **Radio** in both search popups.
- Press `g` then `e` or choose **⋯ → Sound** to open the [equalizer](docs/playback.md#sound). It starts in Parametric mode with a band selected. Use `h` or `l` to choose another or `a` to add one in the widest gap. Press Enter. Use `h` or `l` to lower or raise the frequency and `j` or `k` to lower or raise gain. You can switch to the mouse mid-edit. Press Enter to apply the change or Esc to cancel. Press `s` to save a preset or `p` to choose one.
- Type `:eq` and press Enter to open Sound. For [equalizer commands](docs/commands.md#sound) and current values, type a space after `:eq` instead. Type `:eq preset` and a space to choose a preset by name. If Enter reports a value outside the allowed range, edit it and press Enter again.
- The [preamp](docs/playback.md#equalizer) starts at 0 dB. On the Equalizer tab, click **Auto** or press `A` to lower the input level automatically as you boost frequencies. Press `B` to hear the song without EQ or compression and `B` again to switch back.
- Press `g` then capital `E` to preview a headphone profile. On the Equalizer tab, press `p` to [share presets](docs/playback.md#presets-and-headphones) or select a saved preset and press `Ctrl+d` to delete it.
- Run `:mono` to hear both channels through one earbud. Run it again to return to stereo.
- Adjust speed with `:tempo 1.2` or pitch with `:pitch +3`. Use `:speed nightcore` to raise both or `:speed daycore` to lower both. Repeat the same `:speed` command to restore your previous settings.
- [Build caches automatically](docs/commands.md#building-the-caches) to prepare waveforms and covers and save lyrics and artist photos for offline use. Enable it during setup or in **Settings → Library**. Large builds pause on battery. Automatic builds wait 24 hours before retrying a failed lookup, even across restarts. You can retry it manually.
- Search the lyrics honeyamp saved from [LRCLIB](docs/playback.md#lyrics-from-lrclib) for your local tracks. The search popup and [tab filter](docs/browsing.md#the-live-filter) use the same lyrics as playback, even offline. Press `/` to filter the current tab.
- Press `f` for full-screen lyrics and adjust volume beside the waveform. In a narrow window, click the speaker to open the slider.
- Choose an installation folder and an optional desktop shortcut on [Windows](docs/windows.md#installation). Updates keep your folder and shortcut settings.
- Turn on **Settings → General → Quit when closing the main window** to stop playback and exit when you close the window. Command+W on macOS always keeps the player running.

### Changed

- In `:about`, the outline follows your selection between buttons. In **Thanks**, press `k` on the first link to reach the back arrow. Click the arrow, press Enter on it or press Esc to return to **About**.
- The latest [development build](docs/getting-started.md#development-builds) uses less CPU during playback than the 0.5.0 release. When the spectrum or a long title moves, honeyamp can redraw just that part of the window. [Record a trace](docs/commands.md#report-a-stutter) with `:debug trace 10` to check which frames needed a full redraw.
- Scrolling back through albums uses less CPU. The grid keeps more recent covers in memory so it can show them again without reloading them.
- With the Gamepad plugin enabled, honeyamp spends less CPU time checking for input.
- If a song plays but you saw "Could not prepare the MP3", right-click the track or its playlist in the music service and try [**Save to local library**](docs/library.md#yandex-music) again. The player can now save MP3s without requesting them in parts.
- [Warnings about missing MusicBrainz IDs](docs/library.md#tag-warnings) are off by default. If your config already has `musicbrainz_warnings = true`, they stay on. Change this in **Settings → Library → Tag warnings**.
- Clicking hides the keyboard focus outline. The open album keeps a dimmer outline and the selected settings section stays highlighted. After clicking a setting name in [Settings](docs/configuration.md#configuration), press Tab to show the outline on that setting. If you scroll past the selected item in Settings or the [playlist picker](docs/browsing.md#playlists), the first arrow key brings it back into view.

### Fixed

- After a click, keyboard shortcuts such as `ga` and `gq` show the cursor again. In short windows, plugin forms and permission dialogs scroll to the selected control. If you scroll it out of view, Enter brings it back before it can submit a form or open a link.
- You can pause with Space while dragging a playlist track and still drop it where you release the mouse.
- Fixed stray lines along the edges of radio station cards such as **My Wave** in Yandex Music.
- On Wayland, pressing a key during startup no longer crashes honeyamp while it waits for the keyboard layout. You can keep Shift held down.
- With shuffle off, playback follows the [track list](docs/browsing.md#track-lists-in-music-services) on an artist's page. In a music service, open [search](docs/search.md#music-service-results) with Option+Space on macOS or Ctrl+Alt+Space elsewhere. Find the artist and use the shortcut shown to open their page. Select a song with the arrow keys and press Enter. A triangle marks the playing song. The outline stays on your selection.
- The [search popup](docs/search.md#the-popup) keeps its shortcuts visible when you keep typing with no matches.
- A controller shortcut interrupted by a disconnect no longer changes what the [next key](docs/keyboard.md#counts-and-sequences) on your keyboard does.
- With the Gamepad plugin 0.5.3, the default Start action stays inactive in search and its hint disappears. [Assign Shift+Enter](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/gamepad#type-with-the-controller) to Start or another button to use it for **Add to queue**.
- When you switch audio outputs, honeyamp keeps your place in a [buffered song](docs/playback.md#the-seek-bar-and-the-spectrum) that still supports seeking. Seeking and switching outputs keep the next song's buffered audio too.
- Switching outputs during a song no longer causes a sudden volume jump as the compressor starts up.
- If the output changes as playback starts, honeyamp checks the [assigned EQ](docs/playback.md#presets-and-headphones) again before playing.
- Fixed distortion on loud peaks at 24-bit output and on bass notes that trigger the limiter.
- Small EQ adjustments no longer cause sudden jumps in bass volume.
- [Gapless playback](docs/playback.md#gapless-playback) avoids a click when a continuous recording spans tracks with different sample rates.
- Seeking or replacing the queue just before a song ends no longer plays a fragment of the next song.
- Repeating a song with [output delay](docs/playback.md#output-delay) no longer adds an extra play to your history as the song starts over.
- Seeking several times while paused or during startup no longer counts skipped time toward a [play](docs/playback.md#play-counts), even if you change speed or pitch.
- If you change speed or pitch several times while paused, the position stays put and your [listening time](docs/playback.md#play-counts) stays the same.
- With the [compressor](docs/playback.md#sound) on, the volume no longer jumps when you edit the EQ while paused or change speed during playback.
- A hum removed with an [EQ notch filter](docs/playback.md#equalizer) no longer returns briefly when you change tempo twice or switch outputs at a different tempo.
- The Windows installer now asks you to close files in use before updating or removing honeyamp. You can cancel and keep using the installed copy.
- On Windows, [Alt+F4](docs/windows.md#the-tray-icon) closes the main window even with Settings or a menu open. Music keeps playing unless you turned on **Quit when closing the main window**. Holding Alt+F4 in the separate Sound or search window closes only that window.
- Playing a song or browsing artists during a [cache build](docs/commands.md#building-the-caches) no longer sends duplicate requests for the same lyrics or artist photo.
- Playback buttons respond while the command palette fades out.
- Resizing the window while dragging the volume slider or seek bar no longer changes the volume or position on release.
- In [full-screen lyrics](docs/playback.md#lyrics), the album and links no longer cover the playback controls in short windows.
- The [command palette in search](docs/search.md#commands-in-the-popup) honors custom shortcuts for closing a window and quitting honeyamp.
- Shift-clicking a [queue entry](docs/browsing.md#the-queue) selects the same range even if the keyboard outline fades before you release the mouse button.

## [0.5.0] - 2026-12-29

### Highlights

- **Plugins.** Install [Yandex Music](docs/getting-started.md#connect-a-music-service) or [Gamepad](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/gamepad) under **Settings → Plugins → Find plugins**. Type `:source` to switch between a music service and your library without interrupting playback. Each keeps its own queue and position.
- **Playlists.** In your library, press `Shift+P` to add tracks or albums to a [local playlist](docs/browsing.md#playlists). Drag tracks to reorder them or export the playlist as a ZIP. In a service that supports editing, `Shift+P` adds a track to [a playlist in your account](docs/browsing.md#edit-a-playlist-in-a-music-service).
- **What fits in 40 minutes?** Type `:dig` for up to three albums from your library. Try [`:dig 40 90s post-rock`](docs/commands.md#find-an-album-with-dig) for post-rock from the 1990s, up to 40 minutes per album. Hide a pick for 30 days without changing your play history. [Watch the demo](https://raw.githubusercontent.com/archhaze24/honeyamp-media/87a850b7d77b3144b44acb8368c16ea247ae58f2/clips/search-dig.gif).
- **Searchable settings.** Type `:settings` to find an option, see what you changed or reset a single preference. Under **Playback**, turn on **Synced lyrics only** to hide untimed lyrics.

### Upgrading from 0.4.0

> **Before you open 0.5.0**, quit honeyamp and [back up your data folder](docs/getting-started.md#where-honeyamp-keeps-its-files). Include `config.toml` if you have one. The first launch updates the database. Your music folders and play history stay in place. The queue opens paused. To go back to 0.4.0, [restore your original backup](docs/configuration.md#upgrading-honeyamp) first.

The upgrade copies [settings saved in the player](docs/configuration.md#upgrading-honeyamp) into `config.toml`, replacing matching values. After setup, copy any values you prefer from your backup into the file and run `:reload-config`.

Setup asks what can go online. If you enable [LRCLIB lyrics lookup](docs/playback.md#lyrics-from-lrclib), honeyamp sends the artist, title, album and duration of the current and next local tracks even if you have synced lyrics.

**Skip setup** keeps honeyamp and sandboxed plugins like Yandex Music offline until you enable access in **Settings → Network**. [External plugins](docs/plugins.md#check-a-plugin-before-installing) like Gamepad run with your permissions and can still access files and the network.

### Also in 0.5.0

- Press `gv` to pick a tab. While filtering with `/`, press `Shift+Enter` to play the highlighted result.
- Windows now has an [installer](docs/getting-started.md#windows). On Arch Linux x86_64, [install the prebuilt package](docs/getting-started.md#linux) with `pacman -U`.
- We fixed a crash when swiping on Windows touchpads and many bugs in queue recovery, library scans, seeking and keyboard navigation.

[Installation](docs/getting-started.md#install) · [Keyboard shortcuts](docs/keyboard.md) · [Build a plugin](docs/plugins.md#build-the-echo-example) · [Known issues](docs/known-issues.md)

## [0.4.0] - 2026-12-12

**13 languages, UI scaling, full-screen spectrum bars, selection across library views, and new Flatpak and DMG installers**

### Added

- honeyamp follows your system language. In the player, type `:language` followed by a space to choose from 13 languages.
  Try `:language pirate` to bring the queue on deck 🏴‍☠️. Switch back with `:language system`. Commands and shortcuts stay the same.
- Resize the entire interface with `:ui-scale 125`. Choose 75–150% or use `:ui-scale 100` to reset. Grid zoom still changes cover size separately.
- Press `b` in full-screen lyrics to show the spectrum alongside any background. Set the number of bars with `:lyrics-bars 24` (12–48, default 36).
- Type `?mute` in the search window to find the mute shortcut. Use `?` followed by any key or action to look up other shortcuts.
- Install honeyamp on Linux from a [Flatpak bundle](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#linux). Choose your music folder in the app.

### Changed

- Keep your selection as you switch library views, filter albums or search. Press `v` on an artist, genre or year to add its albums without duplicates.
  Press `v` on a track from a selected album to leave it out. Press Shift+Space to review the list.
- On macOS, open the downloaded `.dmg` and drag honeyamp to Applications. The disk image replaces the ZIP archive.
- Press Ctrl+H to focus the left sidebar. The arrow keys now reach the track title and album as well as the artist.
- Play, pause and mute icons now animate when you switch between them.

### Fixed

- Esc closes a nested album first, then takes you back from the artist, genre or year to the original album.
- Pressing `gp` inside the playing album moves the cursor to its cover and leaves the track list open.
- Switching tracks within the same queued album from the grid keeps the queue open. The highlight follows the title during rapid track changes.
- Cover art stays visible when you scroll through albums selected from a group.
- Covers and the alphabet index follow your fingers as you swipe either sidebar open or closed. Cover shadows stay visible as the grid rearranges.
- The search window title updates when you change languages. Undo, lyrics and cache notifications now use the selected language.
- After a scan, honeyamp looks for the playing track’s lyrics and builds its waveform while the rest of the library loads.

## [0.3.0] - 2026-12-12

**Visual selection, queue editing, undo, listening history sync, and a ton of UI and UX polish**

### ⚠️ BREAKING ⚠️

**Before updating**, quit honeyamp and back up [`user-data.sqlite`](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#where-honeyamp-keeps-its-files)
if you might go back to 0.2.0. The first launch upgrades the database even with listening history sync off. Version 0.2.0
cannot open the upgraded file.

### Added

- Press `u` to restore the previous queue and playback position after an accidental song choice.
- Search from the title bar opens inside the player. The global shortcut still opens a separate window.
- Mark albums or tracks with `v` and add ranges with `V`. Numbers on covers show your order. Play and Play next keep it, even with shuffle on.
  In the queue, remove any selection or move a continuous block of tracks.
- Open the list of marked albums and tracks with Shift+Space. Drag to reorder, use Shift+↑ and Shift+↓, or remove an item with `x`.
- Get [command suggestions in Lig](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#lig) with `honeyamp completions fig`.
- Run `honeyamp completions bash`, `zsh` or `fish` to generate [shell completions](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#tab-completion).
- Fold the playing album with ← and click its track title to find the song in the library.
- [Copy a track](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-music-files) with missing cover art and local lyrics added to a temporary copy. The original stays untouched.
- Play Musepack files (`.mpc`). The first scan after updating automatically rereads tags across the library once and corrects channel counts for multichannel WavPack.
- Read and search [lyrics](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#lyrics) in audio tags and plain-text `.lrc` files. By default,
  honeyamp asks LRCLIB for synced lyrics even if you have local words without timestamps.
  Run [`:network off`](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) before playback to stay offline.
- [Two-finger swipes](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) for side panels, library views and tracks on Windows precision touchpads and, when enabled, Wayland.
- Click the speaker to mute or unmute. Hover over the waveform to see how far you’d skip forward or back.
- Press `o` in the library or queue to open an album or track’s folder. In search, use ⌘⇧O on macOS or Ctrl+Shift+O on Windows and Linux.
- With shuffle off, drag tracks and albums to rearrange the queue, use Shift+↑ and Shift+↓, or choose
  **Move up** or **Move down** from the right-click menu.
- In an empty library, press Enter to **Add music folder…** or **Rescan**. If a filter has no matches, Enter activates **Clear filter**.
- Use `:history-sync` to [share new plays](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#sync-listening-history) through a music folder
  you already sync between computers.

### Changed

- Tabs, search, menus and panels now open and close more smoothly. Click the cover in the player bar to expand it into full-screen lyrics.
- Press `M` or Shift+F10 to open a context menu from the keyboard. In search, use Shift+F10.
- In an empty queue, Enter takes you back to the library.
- In narrow windows, the queue slides over the grid and the speaker button stays beside the waveform.
- Queue entries slide into place when you move or remove music, expand an album or fold it away.
- Use ↑ and ↓ or `k` and `j` in right-click menus and **More**, then Enter to choose or Esc to close.
- If you scroll the selection out of sight in search or the command palette, Enter brings it back
  before a second press runs the action.

### Fixed

- If another program locks the settings database at startup, honeyamp keeps the network off and sound muted
  until it can read your preferences. If playback has already started in silence, unmute it yourself with `m`.
- After a seek while paused, reopening honeyamp restores the new position. On a Bluetooth track change,
  the saved position belongs to the track you were hearing.
- Opening a menu or switching apps cancels an unfinished shortcut such as the first `d` of `dd`.
- Long album titles in Now Playing leave room for the year. Hover over the title to read the rest.
- Enter now runs suggested commands with optional arguments, including `history-sync` and `shuffle`.
- Tabs stay in place when you open a side panel. In borderless full screen on a Mac with a notch,
  tabs use the space below the camera. Only tabs that don’t fit move into the **More** menu.
- When the next album starts, the queue keeps the track under the keyboard cursor visible.
- With shuffle on, **Up next**, the time left and dimmed tracks follow playback order.
- About, history sync and cache confirmations keep clicks and keyboard shortcuts out of the library and queue.
  Playback shortcuts still work. Press Esc or click outside to dismiss the card.
- Search keeps your scroll position when covers load. [Play and queue shortcuts](https://github.com/archhaze24/honeyamp/blob/main/docs/search.md) count from the first fully visible result.
- Returning from an expanded album or clearing a filter with no matches restores your place in the library.
- Scroll through commands with the mouse wheel. The input stays in place as you type in a short window.
- In short windows, the lyrics screen leaves room for the cover, track details and playback controls.
- Switching screens during a drag no longer lets a later click seek or change the volume unexpectedly.
- The filter stays visible while you type in a narrow window.
- Search finds more tracks on compilations and handles overlapping word prefixes, partial year ranges, and
  more spellings in Greek, Japanese, Russian and Latin scripts.
- Playback continues after a failed seek near the end of a track. Seek and Next work while the player waits
  for an audio device. A last-second queue edit no longer makes the next track play twice.
- Idle windows no longer keep newly loaded covers in memory.

## [0.2.0] - 2026-12-11

**Better mouse controls, music sharing, and more audio formats**

Browse and play your library, manage the queue, and seek in lyrics with the mouse. Right-click for actions in the library, queue, lyrics, and search.

### Added

- When reporting a stutter, record a trace with `debug trace`. It shows the work between frames and reports power
  consumption on supported systems, for honeyamp on macOS and the whole CPU on Linux.
  [Reading a trace](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#the-debug-overlay)
- Opus files named `.ogg` or `.oga` play. After the update, honeyamp rescans your library to find newly
  supported files. Tracks on disconnected drives stay in the library and are scanned when the drive returns.
- WavPack (`.wv`) and Monkey's Audio (`.ape`, up to 24 bits) play, gapless like the others, with their tags,
  loudness tags and embedded covers; a hybrid WavPack file plays its lossy part, without the `.wvc` correction
  file. [Supported files](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#files)
- Core Audio Format (`.caf`) files with mono or stereo PCM, AAC-LC or Apple Lossless play with seeking and
  gapless transitions. The library reads their text tags.
- Artist results in the search popup show the artist's picture, as the Artists view does.
- `:build-caches` also fetches missing artist pictures and synced lyrics when online lookups are enabled;
  `:build-caches pictures` and `:build-caches lyrics` fetch only those
  ([details](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#building-the-caches)).
- `:artist-pictures off` turns artist pictures off: the Artists view and the search popup show album covers
  instead, and no picture is looked up. honeyamp remembers the choice; `appearance.artist_pictures = false` in the
  config sets it before you first switch.
- macOS, Windows and Linux packages include `THIRD-PARTY.txt` with the licenses of the libraries, fonts and icons
  built into honeyamp.
- Copy music details or a line of lyrics with Command+C on macOS and Ctrl+C on Windows or Linux. Add Shift
  to copy the original track file or prepare a ZIP of the selected album or artist. Album and artist ZIPs include
  music, local covers and local lyrics. If **Copy ZIP** appears at the bottom of the window, click it before
  pasting. If copying is unavailable on your Linux desktop, **Show file** and **Show ZIP** open the containing
  folder. The same file actions are available from context menus.
  [Copying music files](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#copying-music-files)
- On Mac, swipe with two fingers at the sides of the library to open or close panels, over the grid to switch
  views, and over the playing track's cover and title or full-screen lyrics to switch tracks. Pinch to zoom.
  [Trackpad settings](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance)
- On a Mac display with a notch, full screen keeps the player on the same desktop by default, with the title
  controls arranged around the notch when they fit.
  [Fullscreen settings](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance)

### Changed

- Long titles scroll when you hover over them or keep their album or queue entry highlighted with the keyboard. They
  glide back when you move away. Press `,m` to read the full playing track title, artist and album in one place.
- The search popup uses Ctrl+Alt+Space by default on Windows and Linux and Option+Space on macOS. On Linux, remove
  an old `"<A-Space>"` entry under `[hotkeys]` in the config (open it with `:open-config`) to use the new default.
  `honeyamp search-popup` toggles the popup from a terminal. `honeyamp toggle-search-popup` and
  `honeyamp toggle-popup` still work.
- Alt+1 through Alt+6 switch views on Windows and Linux by default. Press `3`, `g`, `t` in sequence to select
  the third view. `p` plays the selected album. `gc` followed by `a`, `r`, `y` or `n` goes to the selection's
  album, artist, year or genre. [Keyboard reference](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md)
- `search` opens library search from anywhere and `filter` filters the current view. If you have a custom
  `search` shortcut for filtering, use `:open-config` and change its command to `filter` in `[keymap]`.
  `command-line` remains an alias for `command-palette`.
- The title bar has buttons for library search and the application menu. Right-click menus show the current
  keyboard shortcuts for their actions.
- Official releases before 1.0 display an `early` badge in the title bar. Builds from source show `dev`.

### Fixed

- When another album starts, its title and the queue's playing marker no longer flash the previous album's colour
  first. The title takes the new album's colour within a moment, and the marker shows that colour from the start.
- In the Artists view, artist pictures already downloaded show at once, without the album covers flashing first.
- Each view (Albums, Artists, and the others) keeps its own selection and scroll position: moving around in one no
  longer moves you in another. A view you open for the first time starts at the top.
- Going back to a view shows its covers and artist pictures at once, instead of fading some of them in again, and
  switching to the Artists view no longer stutters.
- In the search popup, covers no longer blink when you type the first letter or delete back to an earlier search.
- Opening an album, artist, year or genre from search with the main window closed now reveals the destination.
- The cursor glides between artist or year tiles, the albums inside them and individual tracks. Clicking a track
  in the library moves the cursor to that track. Clicking a queue track leaves keyboard focus where it was.
- After scrolling through lyrics manually, clicking a synced line seeks to it and brings it to the centre.
- Windows notices removable drives arriving or being unplugged and updates the library.
- A performance trace recorded with `debug trace` (to report a stutter) opens in the Perfetto trace viewer without
  errors.
- Linux: on GNOME and other desktops that leave the window frame to the application, the window has minimise,
  maximise and close buttons and can be moved and resized.
- Linux on Wayland: the search popup and tray panel request keyboard focus when opened through a shortcut portal
  or tray host that supports passing focus to the app.
- Linux: the tray icon is no longer a white square in some tray bars (such as sway's).
- Linux: when the desktop's shortcut service does not answer, honeyamp stops waiting for it after 10 seconds.
- Linux: seeking while paused shows the new position in media controls even for a short jump.

## [0.1.3] - 2026-12-09

More audio formats, plays merged from another computer, Windows media controls, a smoother and
lighter window, and many fixes on Windows.

### Added

- The `merge-data <PATH>` command (`:merge-data` in the window, or `honeyamp cmd merge-data` in a terminal) adds
  the plays of another computer's copy of your data to this one, each play counted once
  ([how](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#where-honeyamp-keeps-its-files)).
- More audio formats: AAC and Apple Lossless (`.m4a`), WAV, AIFF and Ogg Vorbis, gapless like the others. Such
  files in your library folders appear after the next scan
  ([supported files](https://github.com/archhaze24/honeyamp/blob/main/docs/library.md#files)).
- Windows: the media controls of Windows (the flyout with the volume) show the playing track with its cover and
  control honeyamp.

### Changed

- Lyrics lines that only mark the music, such as `♪` or `(instrumental)`, show as an instrumental gap (the lyrics
  files stay as they are).
- The spectrum keeps up with the beat, and the glow of the About card swells with it.
- On Linux honeyamp puts itself into its own systemd app scope, so desktop portals that identify apps that way
  (Hyprland) recognise its global shortcuts without a wrapper script. Nothing to set up.
- Loudness: a track's peak, measured when its waveform is drawn, limits how much a quiet track is raised from the
  track's next start, not only the next time it is queued.
- The tray icon on Linux and Windows is the one-colour bee-note instead of the colour app icon, which was hard to see
  on a dark panel: white, or black on a light Windows taskbar and on KDE Plasma with a light colour scheme.
- Windows: the tray panel opens just above the tray icon.
- Text on Windows and Linux is smoothed in shades of grey, as on macOS, without coloured fringes.
- The window does less work per frame: the album grid scrolls more evenly, titles in the grid scroll only under
  the cursor, and the debug overlay no longer slows the window down.
- Search answers faster on large libraries.
- `:debug trace` records the steps of each frame.

### Fixed

- In the saver mode the spectrum in the player bar and in the menu bar (or tray) panel goes
  away at once instead of in a jerky fade.
- After `library-remove` took the last folder away, the empty window still said the library was being read.
- The hint of an empty library wraps into centred lines in a narrow window.
- Windows: no rectangle around the search popup and the tray panel; the minimise, maximise and close buttons are
  level with the title bar and light up under the pointer at once.
- Windows: the search popup and the tray panel open without a flash of their frame; the window buttons stay
  usable over the full-screen lyrics; the seek bar reacts to the pointer.
- `gp` goes to the playing album also after a change of view.
- The search popup no longer flashes the hints of the modifier keys of the shortcut that opened it.

## [0.1.2] - 2026-12-08

The window draws with a third of the power on fast displays, the saver mode hides the spectra,
and on Hyprland the global hotkeys can be bound by name.

### Added

- `:fps` sets how many frames a second each animation draws: `spectrum`, `visual` (behind the
  full-screen lyrics), `marquee` (scrolling titles), `markers` (the playing track's bars) and
  `gap` (the dots of an instrumental gap). Each takes `default`, `vsync` (every refresh of the
  display) or a number: `:fps spectrum vsync` brings back drawing on every refresh. The choice
  is kept; the defaults are in
  [Frame rates and battery](docs/playback.md#frame-rates-and-battery).

### Changed

- On Wayland, the global shortcuts portal now knows each hotkey by its command, such as
  `toggle-search-popup`, instead of its place in the `[hotkeys]` list, so it can be bound by
  name in a compositor config, and does not change when the list is reordered. A Hyprland
  `global` bind that used `:0` must name the command instead:
  `io.github.archhaze24.honeyamp:toggle-search-popup`.
- In the saver mode (`:power saver`, or Low Power Mode with `power = "auto"`) the spectrum in the
  player bar and in the menu bar (or tray) panel fades out instead of standing as a row of still
  dots. The player bar closes the room it took, so the waveform widens smoothly; both fade back in
  when the saver mode ends.
- The window draws with about a third of the power while music plays on a display faster than
  60 Hz: the spectrum, the visual and scrolling titles draw 60 frames a second instead of on
  every refresh. On a Mac the % CPU in Activity Monitor stays about the same; the energy drops.

### Fixed

- The dots of an instrumental gap in the lyrics no longer keep the window drawing at the
  display's full rate: by default they draw 15 frames a second, and stand still in the saver mode.
- The playing track's bars, the search popup's equalizer and the menu bar (or tray) panel's
  spectrum (`markers` for `:fps`) draw 30 frames a second by default, on mains power too.
- Lyrics from LRCLIB match more tracks: titles and artists compare without punctuation or
  Unicode variants, "A feat. B" is also searched for as "A", and the closest track length wins
  over the same album.
- `:musicbrainz-warnings off` also hides the notes about artists matched (or not matched) by
  name, and an open notes card with nothing left in it closes.

## [0.1.1] - 2026-12-07

Lyrics from the internet for tracks without `.lrc` files, artist pictures, and a first build for
Windows.

Windows builds are new: they compile, but almost nothing has been tried on Windows yet, so
expect anything. Linux is experimental too: it builds and installs, but has not been tried in
depth. Please [open an issue](https://github.com/archhaze24/honeyamp/issues) for what you find. To install it: `scoop bucket add archhaze24
https://github.com/archhaze24/scoop-bucket`, then `scoop install honeyamp`; or unpack the zip
and run `honeyamp.exe`. The exe is not signed, so SmartScreen may warn the first time: More
info, then Run anyway.

Known issues on Windows, to be fixed next: the search popup and the tray panel have an extra
frame around them, the tray panel does not open next to the tray icon, the window buttons are
not level with the rest of the title bar, centred text that wraps can shift, and the first scan
of a large library is slow.

### Added

- Synced lyrics from [LRCLIB](https://lrclib.net) for tracks without a `.lrc` file, fetched in
  the background and kept in the cache; a `.lrc` file always wins. `:lyrics-fetch` asks again
  for the playing track, `:lyrics-fetch album` for the selected album.
- Artist pictures on the tiles of the Artists view, from Wikidata and Wikimedia Commons, found
  by MusicBrainz ID or, for untagged libraries, by an unambiguous name on MusicBrainz.
- One switch for everything that uses the network, on by default: `:network off` in the
  command palette (`:`), or `[network] enabled = false` in the config. Off, honeyamp makes no
  network request at all. The configuration page says what is sent where.
- `:musicbrainz-warnings off` and `library.musicbrainz_warnings = false` hide the tag notes
  about missing MusicBrainz IDs, for libraries never tagged with them.
- Windows 10 and 11 (x86_64), experimental and barely tested: a zip on the release page and a
  Scoop manifest, with the tray icon, launch at login, `honeyamp cmd`, the media keys and the
  window buttons of Windows; the search popup opens with Ctrl+Alt+Space there. See
  [Windows](docs/windows.md).

### Changed

- Play counts, lyric offsets and search history follow albums and tracks tagged with
  MusicBrainz later: the next scan moves them from the names to the IDs.
- The saver mode (`:power saver`, or Low Power Mode with `power = "auto"`) now really saves:
  the spectrum, the playing markers and the About card stand still, the visual behind the
  full-screen lyrics fades out (and comes back after), and long titles no longer scroll.
- `:cache-build` is faster on mains power: it uses half of the cores at a priority just below
  the window, and slows down to the old gentle pace on battery.

### Fixed

- Removing a track or an album from the queue leaves the cursor on the one that took its
  place, or on the one before at the end, instead of losing it.
- With nothing typed, the keys mode (`?`) lists every key, place by place after the most used
  ones and those of the place you are in, instead of only a few.
- The search popup's footer says that Control+J and Control+K select too, while there is
  room; short of room, "Close" now gives way first, in the palette too.

## [0.1.0] - 2026-12-07

The first release: a music player for people who listen to albums, for macOS and Linux. It
is a work in progress, so expect rough edges and changes.

So far it has been tested mostly on macOS. The Linux builds start and the packages install, but
how well it works on a Linux desktop is still largely unknown: please
[open an issue](https://github.com/archhaze24/honeyamp/issues) for what you find.

To install it:

- macOS: `brew install --cask archhaze24/tap/honeyamp`. The app is not notarized by Apple, so
  macOS would refuse to open a downloaded copy; the cask clears that flag. With the zip
  instead, move the app to Applications and run
  `xattr -dr com.apple.quarantine /Applications/honeyamp.app` once.
- Linux: the `.deb` for Debian and Ubuntu, the `.rpm` for Fedora, the `.tar.gz`
  for anything else; on NixOS, `nix-build` in a clone of the repository.

[Getting started](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md)
has the details.

### Added

- Your music folders as a library of albums: FLAC, Opus and MP3, read and never written. The
  library opens from its cache at once and follows changes to the files.
- A dense grid of covers where albums open in place, views by artist, year and genre, and the
  recently added and recently played albums. The views and their order can be configured.
- Vim-style keys everywhere, with counts and a `:` command palette; `?` lists every key.
- Instant search over albums, artists, tracks and lyrics that forgives typos, diacritics, the
  wrong keyboard layout and Latin letters for Cyrillic names, with `year:` and `genre:`
  filters. A search popup opens from any application with Option+Space (Alt+Space on Linux).
- Gapless playback with album or track gain from ReplayGain and Opus R128 tags, and a queue of
  albums.
- Synced lyrics from `.lrc` files, in a side panel or over the whole window, with visuals in
  the cover's colours behind them; `)` and `(` jump to the next or previous line.
- A window tinted by the cover of the playing album, a waveform seek bar and a spectrum.
- On macOS: a menu bar panel, media keys, Now Playing and launch at login. On Linux: a tray
  icon, MPRIS media controls, Wayland and X11, and launch at login.
- The `honeyamp` command, which controls the running player from a terminal or a key binding.
- Packages: a Homebrew cask for Apple silicon and Intel Macs; `.deb`, `.rpm` and `.tar.gz`
  for Linux on x86_64 and arm64; and a Nix package.
- A `dev` badge in the title bar: until 1.0, honeyamp is in early development and things will
  still change. Builds from source also show it, with the commit they were built from.
