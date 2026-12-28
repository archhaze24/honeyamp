# Changelog

All notable changes to honeyamp are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

Before upgrading, quit honeyamp and [back up your config file and data folder](docs/getting-started.md#where-honeyamp-keeps-its-files).
On first launch outside demo mode, preferences saved in the player overwrite [these settings](docs/configuration.md#editing-the-file) in `config.toml`.
To keep a manual edit, copy that value back from your backup after the upgrade and type `:reload-config` in the player.
Older builds cannot open the upgraded database. To go back, quit honeyamp and restore both the config file and the data folder together.

On Arch Linux, [use `makepkg`](packaging/README.md#arch-linux) to install a published release on x86_64 or ARM64.
To try changes before release, [build from source](docs/getting-started.md#building-on-linux).

### Added

- Turn on [Synced lyrics only](docs/playback.md#lyrics) in Settings → Playback to hide untimed lyrics during playback and in search results.
- Press `/` to [filter a library tab or service list](docs/browsing.md#the-live-filter), then Shift+Enter to play the highlighted match without leaving the field first.
- Run [`:crash-logs`](docs/commands.md#crash-reports) to find local crash reports. Honeyamp keeps up to ten and sends none automatically.
- Music plugins can [check whether a track supports seeking](docs/plugin-web-requests.md#check-whether-audio-supports-seeking) before playback. The check distinguishes HTTP errors from servers that ignore byte ranges.
- [Sandboxed plugins](docs/plugin-web-requests.md) can send POST requests and use a sign-in form for services without OAuth. Review the sites a plugin can contact and check whether it can read your sign-in details before enabling it.
- Press `w` to go back 10 seconds or `e` to go forward 10 seconds. Type `3w` or `3e` for 30 seconds. Shift+Left and Shift+Right still work.
- Press `,i` or run `:force-instrumental` to hide lyrics and skip LRCLIB for the playing track. Press it again to restore the previous lyrics source.
- [Save Yandex Music tracks, albums and playlists](docs/library.md#yandex-music) as tagged MP3s in your local library. Copy a track as an MP3 or an album or playlist as a ZIP.
- [Copy a local playlist](docs/browsing.md#playlists) as a ZIP with its audio files and an M3U8 playlist.

- In the search popup, Page Up and Page Down scroll smoothly and stop at either end. Number shortcuts follow the results visible on screen.
- Type `:source` to switch between your local library and music plugins. You can shorten the command and filter by name, for example `:sou ya` for Yandex Music. Each source has its own playlists, saved queue and playback position. Adding a track to the queue affects the current playback session. Service queues keep each track's album artist and genre when available. Browse another library without interrupting playback. Run `:resume-library` to start playing the saved queue of the library you are browsing.
- In a music service, Command+number on macOS or Alt+number on Windows and Linux selects a service tab. Press `g` to see [available shortcuts](docs/keyboard.md#going-places-g). Use `gp` to find the playing release even while browsing another source. Esc takes you back.
- [Plugin reviews](docs/plugins.md#check-a-plugin-before-installing) show **Sandboxed** or **External** next to the version. External plugins run with all your permissions on this computer. A red warning and a ten-second countdown appear before you install or update one. Sandboxed plugins keep the five-second countdown.
- Plugins you install start enabled unless you clear **Allow and enable** during installation. Sign-in asks for missing [OAuth app details](docs/plugins.md#account-sign-in). For device codes, press Enter to copy the code and Enter again to open the browser. Use Tab or Shift+Tab to move between actions.
- Press `/` to [filter a service list](docs/browsing.md#the-live-filter). The filter ignores accents and checks both Russian and US keyboard layouts. Press Tab to switch to the entire catalog, or open [catalog search](docs/search.md) directly with Command+Shift+F on macOS or Alt+Shift+F on Windows and Linux.
- On supported services, press Shift+A in a section marked **Show All** to see the full list. Press lowercase `l` on a track to see its artist, album and similar tracks.
- In the search popup, Enter plays an album or an artist's popular tracks when the service supports playback in honeyamp. For an external player, Enter on an artist opens their profile and leaves playback alone. Hold Command on macOS or Alt on Windows and Linux to see [alternate actions](docs/search.md#music-service-results).
- Use `:sync` to refresh a service collection. If you filtered the current list with `/`, honeyamp reapplies that filter to the refreshed list. Use `:data-saver on` to skip preloading upcoming tracks.
- Signing out keeps your OAuth client ID and secret for the next sign-in. To remove them, choose **Disable** or **Uninstall** on the [plugin page](docs/plugins.md#open-a-plugin).
- Selecting a track already queued from the same service list jumps to it and keeps your queue edits.
- In the queue, the **Liked tracks** list has a heart on its cover and **Recently played** has a clock. The active list's cover follows the player's accent color.
- With the music cache on, honeyamp prepares the selected track even on pause and loads up to three more ahead. Turn on **Data Saver** in Settings → Network to reduce background downloads.
- Select a radio station in a music source and press Enter to start a queue of recommended tracks. Its card shows the current track. Press Enter again to pause or resume.
- Lyrics follow whole lines by default. Type [`:lyrics-sync words`](docs/playback.md#lyrics) for word highlighting or `:lyrics-sync lines` to switch back. Honeyamp remembers your choice.
- In word mode, when [LRCLIB](docs/playback.md#lyrics-from-lrclib) supplies word timings, both lyrics views highlight individual words and overlapping voices. Each timed word rises slightly as it fills. If the last word falls far into the outro, honeyamp estimates its timing or highlights the final line as a whole. The next line begins to scroll into place just before you hear it. If you select a line while paused, it appears in bold and starts filling when you resume playback. Three dots count down long intros, instrumental breaks and outros. With Lyricsfile, the completed line stays lit for a second before the countdown.
- With automatic selection, word mode prefers a timed Lyricsfile from LRCLIB. Line mode prefers synced local files and tags. Untimed lyrics no longer replace synced lyrics. If a word appears many seconds late, honeyamp can estimate its timing from two or more matching repeats of the line in the same song.
- Both lyrics views show three flowing strings by default with **No lyrics** or **Instrumental**. Type [`:instrumental`](docs/playback.md#lyrics) to switch between strings and spectrum bars. Use `:instrumental none` for the label alone. Honeyamp remembers your choice. Both animations stop on pause and stay still with reduced motion. Use [`:fps visual 30`](docs/playback.md#frame-rates-and-battery) to limit them to 30 fps.
- Each radio session or playlist you start from a music source stays together in the queue. The player shows cover art, artist and album links, and bitrate when the source supplies them.
- In Settings → Network, check how much music, cover art and metadata honeyamp has cached. The music limit defaults to 5 GiB. Set it to 0 to clear and disable the music cache. Streaming still requires an internet connection.
- Type [`:dig`](docs/commands.md#find-an-album-with-dig) for up to three local album suggestions. Add a time limit, release year, decade or search terms. For example, `:dig 40 90s post-rock` finds matches from the 1990s that last at most 40 minutes. You can hide an album for 30 days without adding it to your play history.
- With the music cache on, honeyamp can load a whole streamed track in the background to draw its waveform and scale the spectrum. To save data, turn off **Analyse full streamed tracks** in Settings → Network.
- Library search puts matches in the current tab's names first. In Artists, `radio` finds Radiohead before artists with a track called "Radio".
- The spectrum uses a single scale when a full track waveform is available. Replaying a chorus gives the same peaks.
- Type `:debug` to see CPU use by thread group, including a separate total for plugins.
- On music services that support likes, click the heart or press Shift+L to like or unlike the selection. For the playing track, press Command+Shift+L on macOS or Alt+Shift+L on Windows and Linux.
- The queue labels each disc of a multi-disc album. The arrow keys skip the labels.

- On services without byte ranges, plugins can [enable seeking in the loaded part of a track](docs/plugins.md#tracks-without-byte-ranges). Honeyamp can replay the full track from the audio cache when the service allows it.
- Music plugins can [receive playback events](docs/plugins.md#receive-playback-events) for their own tracks.

- Plugin settings can open a file or folder chooser. Press `p` on a path setting or click its folder button.
- Plugins using the `honeyamp.playlist-rules` 1.2 interface save the name, tracks and rules together. Cancelling an update leaves the previous list intact.
- If a music source fails to load its first page, press Enter to retry without leaving the source. If the page is too large to load, try [catalog search](docs/search.md) if available.
- Plugins can add smart playlist rules and [account sign-in](docs/plugins.md#account-sign-in) through your browser. External plugins can run background tasks. On Windows, they start without a console window. Install [Gamepad](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/gamepad) to browse albums and play music with a controller. Music services can add actions to their own items.
- Choose a playlist cover from a JPEG or PNG file. Plugins can supply covers too. Your choice takes priority.
- Click Shuffle or Repeat beside the volume control, or press `s` or `R`. Repeat loops the queue, the current album or playlist, or one track. Next still skips a track on single-track repeat.
- Press `gs` to open Playlists, drag tracks to reorder them and find playlists by name in global search.
- By default, open Playlists with Command+5 on macOS or Alt+5 on Windows and Linux. Change its position with [playlist_position](docs/configuration.md#library).
- Save albums and tracks to [playlists](docs/browsing.md#playlists) with `P`. Move tracks together or change the play order of a selection.
- Press `r` or F2 to rename a playlist while its cover or a track has focus.
- New playlists open with the keyboard cursor on their cover. Each queued copy keeps its own track order. In playlists and their queue blocks, each track shows album art and the artist below the title.
- Open Settings with Command+, on macOS, Ctrl+, on Windows and Linux, or `:settings`. Search settings, review modified values and reset individual preferences. `:open-config` still opens the file in your editor.
- [First launch](docs/getting-started.md#first-start) takes two steps. Add music folders or choose **Music services**, then decide what can go online. You can connect the official plugin catalog on GitHub or use your own. Skipping setup keeps your language and folders and leaves network access off. Upgrades keep your library and ask only about permissions.
- Use [the JSON API](docs/api.md) to search your library, control playback, read player events and manage playlists from scripts.
- Plugins can post form data and send playback feedback to approved paths for their own radio tracks.
- When you skip quickly, honeyamp avoids opening intermediate streams. If a service asks you to wait before starting a track, honeyamp [retries once](docs/playback.md#playing-and-the-queue) and keeps your place in the queue.
- The [filter](docs/browsing.md#the-live-filter) can reuse saved track details after a restart. The search popup in a music service now finds saved names even if you omit accents or type in the wrong keyboard layout (Russian or US English).
- If a byte range request returns HTTP 403 or 410 during playback, the player can request a fresh link and retry the failed part once.
- [Build plugins in Rust](docs/plugins.md) as sandboxed WebAssembly modules or external programs. The SDK includes an echo example.
- Run [plugin actions](docs/plugins.md#actions-and-shortcuts) from the command palette or a keyboard shortcut. Choose a plugin to [handle Next and Previous](docs/plugins.md#change-how-the-player-skips-tracks) in Settings → Plugins.
- External plugins can open [interactive panels](docs/plugins.md#interactive-panels) with sound and keyboard controls. Press Esc to close the panel and stop the task.
- Plugins can [receive playback and queue changes](docs/plugins.md#playback-notifications) in the background with your permission.
- When a [music source](docs/plugins.md#stream-a-track) offers local and streamed tracks, use `a` to queue either kind or `P` to add it to that source's playlists.
- Choose a [music source](docs/plugins.md#music-sources) in Settings → Plugins to change the library tabs and search. Source albums and playlists open in the library grid. More results load as you scroll.
- See a plugin’s author in Settings and during installation. Select the name to open the author’s profile when a link is available.
- Open **Settings → Plugins → Find plugins** to connect the [official plugin catalog](https://github.com/archhaze24/honeyamp-plugins/tree/main/catalog). Under **Catalogs**, add your own or check for updates.
- Install plugins from local files or [signed catalogs](docs/plugins.md#connect-a-plugin-catalog). After canceling, choose **Review package** to reopen a download that Settings still has in memory.
- If a plugin targets a different system or processor, honeyamp shows the build you need. Look for that label in the plugin author's downloads, for example `Windows x64`.
- If honeyamp can't use a plugin for a task such as finding lyrics, you can see why before installing it and on its page afterward.
- Each [plugin page](docs/plugins.md#open-a-plugin) brings together its settings, permissions and account. If the plugin database is busy, you can retry without retyping your details. After sign-in, press Enter on **Open service** to switch without interrupting playback. Press Esc to return to the plugin in the list or search results. You can also disable, uninstall or restore the previous version from this page.

### Changed

- With network access and LRCLIB enabled, honeyamp looks up the current track and the next local track even if you have synced lyrics. For streams it checks only the current track. Use `:lyrics-source local` to stop automatic lookups for the current track and keep its own lyrics or hide online lyrics for a stream. Honeyamp remembers this choice after restart.
- Tab and Shift+Tab move keyboard focus between the grid, queue and lyrics. The active sidebar has a brighter border.
- In full-screen lyrics, pressing `b` fades the spectrum in or out. In a narrow window the track details slide to make room.
- The cover in the player bar highlights on hover. Click it to open or close full-screen lyrics. The playback buttons move with the cover, and **Up next** keeps the next tracks in view as you skip.
- The glow around Play/Pause and the About logo builds gradually when playback starts or the card opens. It brightens and expands when the music gets louder, then fades slowly. The time labels on either side of the waveform have translucent backgrounds tinted by the cover.
- Editing or closing a `:dig` query stops the previous album search and skips any remaining cover loads.
- Context menus use your chosen font. When you save a download, the menu makes room for long folder names and shortens the part they share.
- In context menus and the **More** tab list, the highlight slides between nearby items. Home and End select the first and last available items. Reopening a context menu in the same place during its fade keeps the lower rows in view.
- When you filter local albums or playlists, covers slide into place without covering other titles or side panels. Press Enter and the full outline of the selected cover stays visible. Clearing the filter immediately highlights the right letter in the alphabet strip.
- In a music service's list, new matches fade in as more results arrive.
- When you open another album in the same row, its cover and title fade in together.
- In an open album, the highlight follows playback without moving your keyboard selection. It slides between neighboring tracks and fades between columns or on longer jumps.
- Plugin catalog buttons keep their width while the catalog updates.
- In open playlists, tracks slide into place when you add or remove a song.
- The keyboard highlight moves between lyric lines, track links and rows in the list of marked tracks and albums. In music services, artist links and search tabs change color gradually on hover.
- On a music service's track page, the keyboard highlight moves between the track list, artist name and playback buttons. With a button selected, `i` plays the track named at the top of the page next and `a` adds it to the end of the queue.
- When you sign in with a code, the waveform stays in place. The Enter hint moves to **Open in browser** as soon as you copy the code, and the button fades to yellow.
- Aurora, the default background for full-screen lyrics in new profiles, pulses more gently on fast beats. Existing profiles keep their background. On battery, Auto power mode runs Aurora at 30 fps unless you [set a frame rate](docs/playback.md#frame-rates-and-battery).
- Settings → Plugins now has three tabs called Installed, Find plugins and Catalogs. Click a tab or press `[` for the previous tab or `]` for the next.
- Short playlists open faster in the grid and queue.
- Searching lyrics is faster in large libraries. The lyrics index uses more memory, while the index for track, album and artist names uses less.
- The player spends less time extracting colours from large covers and calculating waveforms.
- Global search shows the same cover collage as the grid. If your collection loads after you select a catalog result, the selected result stays in the catalog section.
- In Settings, scroll with the keyboard or mouse wheel. If you scroll the selected row out of view, Enter brings it back first. Press Esc after a search to return to the same setting. If it disappeared, focus returns to the sections.
- When you update a plugin, honeyamp highlights new permissions. [Compatible catalog updates](docs/plugins.md#updating-a-plugin-with-a-saved-account) keep the plugin enabled and preserve your sign-in by default. For compatible updates from a local file, check the box below the permissions yourself. If you clear the box or it is missing, enable the plugin again in Settings → Plugins → Installed and sign in if needed. Updating honeyamp alone does not replace these packages.
- When you switch accounts or sign out through honeyamp, saved playlists and queued tracks stay in your profile. The player clears the plugin's cached results and stops pending exports. The previous account's station stops adding tracks. Start the station again to hear recommendations for your new account.
- Album and playlist backgrounds use softer gradients based on the cover colours.
- The [built-in providers for lyrics (LRCLIB) and artist photos](docs/plugins.md#build-the-bundled-providers) update with honeyamp. They need no separate package or sign-in. Your cached lyrics and photos stay in place.
- In Settings and first-run setup, the keyboard cursor moves smoothly between controls. Switches, menus and permission changes animate too.
- Commands such as `:network off` now update `config.toml`. Other settings and comments stay in place. Apply later edits with `:reload-config`.

### Fixed

- [Word highlighting](docs/playback.md#background-windows) now follows **Settings → Advanced → Inactive frame rate** as soon as you switch to another app.
- A [Linux terminal](docs/linux.md#controlling-the-desktop-player) can now control the desktop player even when the sessions use different runtime folders. Starting honeyamp again brings back the same window.
- [LRCLIB](docs/playback.md#lyrics-from-lrclib) can now recognise the same guest in the title or the artist credit. A reply without timed lyrics no longer displaces a synced copy. To retry in Auto mode, type `:lyrics-fetch` in the main window and press Enter.
- On [Linux](docs/getting-started.md#linux), choose **Open with** to review `.hamp` plugins, including on NixOS. For Flatpak, use **Settings → Plugins → Install from file…** so the file picker can grant access.
- The player bar keeps the bit depth with the codec and leaves room for high sample rates. Press Shift+I to show the format, including in demo mode.
- Quick file copies no longer flash a progress message. The library scan result waits until it can appear above the **Copy ZIP** button without covering an error.
- The Linux Flatpak build can show its tray icon on supported desktops and ask the desktop to start honeyamp at login. The tray and Settings show the last confirmed choice.
- Releasing a two-finger swipe on a Windows precision touchpad no longer crashes the player. You can also swipe between views in an empty library and on the Playlists tab.
- Long artist lists keep names and "feat." together. Click the count beside the names to [choose any artist](docs/browsing.md#links).
- When the queue has keyboard focus, the cursor follows the song you drag. Delete removes that song.
- Clicking outside the command palette or keyboard help closes it without activating the button underneath.
- Pressing Backspace to leave commands or help in local search keeps recent tracks visible. Running `:search-popup` there closes the popup without opening a second window.
- Playing a search result no longer makes the current album briefly collapse when you choose another song on it.
- [Rescanning](docs/library.md#scanning) right after an import no longer reports changes to albums you haven't edited.
- Opening a side panel no longer makes a row of covers blink or slide behind an open album.
- When you replace cover art and rescan, the old image stays visible until the new one loads.
- If a [tag warning](docs/library.md#tag-warnings) covers the selected track, Enter reveals it and keeps your place in the album.
- When the lyrics panel fills a narrow window and moves back to the side, Enter still plays the line you selected.
- In a narrow window, closing full-screen lyrics over the queue lets you play the highlighted track with Enter right away.
- An artist filter now finds guest appearances and keeps names with spaces and quotes intact. A library rescan keeps the latest filter.
- After you click a letter in the album index, Enter opens the selected album even if you were browsing tracks in another one.
- Trying [`honeyamp --demo`](docs/cli.md) no longer upgrades your library database or changes your saved settings.
- Switching between About and Thanks no longer flashes the library behind the card. Links stay visible in short windows.
- A seek at the end of one track no longer skips the start of the next, even with two copies of the same song in the queue.
- Stop resets the current track in honeyamp's own queue to the beginning even if you quit and reopen honeyamp.
- Undo keeps your new position if you seek after editing the queue while a restored track is paused.
- The focus ring stays inside the settings list as you scroll. When you close a plugin page, focus follows the plugin even if enabling it added a provider choice above it.
- Reopening the window restores the music service tab you were browsing. If a song is playing, its title and the Pause button appear without a flash of "Nothing playing".
- The left panel shows the bottoms of letters such as g and y in long track titles, even while the title scrolls.
- Album titles fade out of the way when covers cross rows as you resize the grid.
- Undoing a playlist removal no longer draws two songs on top of each other or cuts off the last cover.
- Click anywhere inside a music service form field to focus it. Only the selected field or button is highlighted.
- Play and the seek bar no longer jump when the skip buttons disappear in a narrow window.
- Clearing a filter with no matches restores your place even in tabs named in other alphabets, such as "Альбомы".
- Installing or removing a plugin earlier in the list keeps the keyboard cursor on the same plugin or setting.
- If a music service stops loading before your filter finds a match, press Enter in the empty results to retry. If there are matches, Enter still acts on the selected result.
- If you start searching Settings or move to another row while a plugin update finishes, the keyboard cursor stays where you moved it.
- When you clear the media cache in Settings, honeyamp waits up to five seconds for other changes to the cache to finish. If the cache stays busy, try again.
- Closing an album or playlist disables its buttons immediately. When you switch playlists, the new tracks accept clicks only once they start to appear.
- The heart beside the current track stays aligned when you narrow the window until the title disappears.
- When a plugin controls playback on another device, two quick presses of Play/Pause toggle playback twice. Repeated skips forward or back by a few seconds add up. Stop requests a pause even if you just connected. [Lyrics commands](docs/playback.md#lyrics) follow the device's track and leave the paused local song alone.
- Returning to a music service's listening history shows recent plays and keeps the selected track in view. Reopening history with `gh` no longer adds an extra Back step. Likes changed in history survive a restart.
- On macOS, the File menu lists your saved music folders after you add or remove a folder with a command.

- Holding the second `d` in the queue's `dd` shortcut no longer starts another removal. Typing a number before `r` in Playlists still opens Rename.
- Releasing the volume slider without moving it keeps changes you made with the keyboard, including mute.
- You can copy a track title from its menu while the filter has focus. The Quit shortcut works in About and in the dialogs for clearing the cache or history.
- In a playlist, right-clicking an unmarked track and choosing **Remove** removes only that track. If deleting the last match would hide the playlist, honeyamp clears the filter so you can still undo with Command+Z on macOS or Ctrl+Z elsewhere. New playlists also stay visible.
- In the local library, `gb` returns the cursor to the cover, album link or track you left. If you mark an artist's albums out of order, the artist tile shows the first number you picked.
- The filter no longer flashes when you resize the window and the tabs disappear. In narrow windows, the spectrum stops updating when hidden.
- Undoing a queue reorder after playback ends leaves the player stopped. If the queue collapses an album's track list automatically, adding more music keeps the same track selected.
- End and `G` reach the bottom of the queue or lyrics even before you select a row. Lyrics keep your place when you resize the window or synced lines arrive.
- Clearing a catalog search keeps late replies from replacing your list. A click on a row that disappeared while filtering no longer plays or likes its replacement.
- In the search popup, press `?` again to close empty keyboard help. Help respects custom shortcut sequences in the popup and the main window.
- On Linux, hold Ctrl and press keypad plus or minus to resize album covers. Number shortcuts in search recognize Shift on Russian and German PC layouts.
- In Settings, a language search with no matches keeps the search field active. In a narrow window, Enter opens the focused section menu.
- The spectrum requests a fresh reading when playback resumes and when you switch back to the player.
- If a music service limits playback requests, honeyamp tells you how long to wait before trying again.
- On macOS, the small app icon now stores color and transparency separately for compatibility with Force Quit.
- The glow around selected covers stays closer to the frame.
- On short screens, the queue keeps the selected track in view even when the album heading no longer fits.
- After you scroll through synced lyrics, seeking near the start or end of the track keeps the current line in view.
- Switching tracks or lyrics sources quickly no longer flashes the previous words over the new ones.
- Playing a track from the current playlist keeps the queue even when Play Next split the playlist. Adding several playlists in quick succession keeps each request.
- Opening a playlist loads missing track details from its music source. Full-screen lyrics show the artist for each upcoming track.
- Opening a local search result switches to your local library. Shortcuts in the music service tab no longer edit a hidden selection.
- With no tracks marked, pressing `x` on an off-screen playlist track shows it before a second press removes it.
- Settings show the target version before you restore a plugin.
- Updating honeyamp does not refresh plugin catalogs. When you choose **Check for updates** for a catalog, you cannot preview which plugins will stop working. The check disables revoked versions and plugins that depend on them, even if you close Settings. If this disables your music service, honeyamp switches to **Local library** until you [install a supported version and enable the affected plugins](docs/plugins.md#connect-a-plugin-catalog) or select another service.
- The outline around the selected control follows settings dialogs, menus and setup pages as they slide into view.
- On tracks without lyrics, press `b` in the full-screen lyrics view to toggle spectrum bars without moving the cover.
- The catalog no longer offers the bundled versions of LRCLIB and Artist Pictures for download.
- Rectangular playlist covers are cropped to a centred square so they no longer overlap the playlist name.
- Click a playlist track once to play it, or drag it to change its position. Esc cancels the drag. Switching windows or editing the list during a drag no longer moves a different track.
- Press `gp` to select the playing playlist's cover. If the playlist is open, it stays open. Holding `j` or `k` scrolls its tracks smoothly. Album tiles stay steadier during slow window resizing.
- Resizing the window keeps the selected track in place inside an open album or playlist.
- Previous works when the queue repeats, including from the first track back to the last.
- Holding `k` in a playlist keeps the selected track below the pinned header.
- Playlist artwork stays visible when you reorder tracks or reopen a queue section.
- Playlist rows, the New playlist tile and albums inside artist pages move smoothly as the layout changes.
- From a local track in a playlist, `gca`, `gcr`, `gcy` and `gcn` now open its album, artist, year and genre.
- The library loading message no longer flashes on a quick start.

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
