# Configuration

Open **⋯ → Settings** or run `:settings`. Press Command+, on macOS or Ctrl+, on Windows and Linux.

- Press `/`, type a search term and press Enter to select the first match.
  Use `j` and `k` to move through results and Enter to edit. Press `h` to return to the query.
  Press Tab to save typed text or Enter to confirm a menu choice. Esc cancels an edit.
  In the search field or results, Esc restores
  your selection before the search. If that row disappeared, focus returns to the section list.
- Use `j` and `k` to move down and up. Press `l` to enter the settings list and `h` to return to the sections.
  Press Enter to flip a switch, edit a field or open a menu.
- Clicking a setting name hides the keyboard outline. The current section stays highlighted.
  Press Tab to return to the setting you clicked or ↓ to select the next section.
  If you scrolled the current section out of view, the first Tab reveals the section. Press Tab again for the setting.
- If you scroll past the selected setting while navigating the settings list,
  an arrow key, `j`, `k`, Tab or Enter reveals it. Release the key and press again to move or edit.
- Under **Plugins**, use `[` and `]` to switch between **Installed**, **Find plugins** and **Catalogs**.
  Open an [installed plugin](plugins.md#open-a-plugin) to sign in, change settings or review permissions.
  Press Esc on the page to return to the same plugin in the list or search results.
- **Modified** lists values that differ from their defaults.
  Press `r` when the footer shows **Reset row**. Change network access directly in **Network**.
  **Reset preferences** restores player defaults, including the music cache limit.
  It keeps network access, folders, launch at login, shortcuts, links, plugin settings, permissions and accounts.
- **General → Launch at login** starts honeyamp in the background when you sign in.
  In [Flatpak](linux.md#launch-at-login), wait for your desktop to confirm the change.
- In **General**, choose **Reopen setup…** to repeat [the first two steps](getting-started.md#first-start).
  Choosing **Close** here keeps your previous language and permissions. Folder changes take effect immediately.

## Editing the file

honeyamp reads `~/.config/honeyamp/config.toml` on macOS and Linux, and
`%USERPROFILE%\.config\honeyamp\config.toml` on Windows. Set `XDG_CONFIG_HOME` to an absolute path to use
`honeyamp/config.toml` under that directory. The file uses [TOML](https://toml.io). Omitted settings keep their defaults.

In Settings, press `c` or choose **Open config.toml**. In a narrow window the button says **TOML**.
In the main window, press `,o`, choose **⋯ → Open config** or run `:open-config` in the [command palette](commands.md).

If the file is missing, honeyamp creates it with the default values. Lines starting with `#`
are comments. An existing file opens as it is, even if it contains errors.
To read the defaults without changing your file, run `honeyamp default-config` in a terminal.

## Upgrading honeyamp

**From 0.5.0**, quit honeyamp and get the [latest release](https://github.com/archhaze24/honeyamp/releases/latest).
Choose the download for [macOS](getting-started.md#macos), [Windows](getting-started.md#windows) or
[Linux](getting-started.md#linux). If you used a package manager, update through it.
The player keeps the MusicBrainz warning setting in `config.toml`. If the setting is missing, warnings
are off. You can change this in **Settings → Library → Tag warnings**.

On first launch, **Background tasks** asks about settings you haven't chosen yet.
Press `a` to toggle [automatic cache builds](library.md#the-cache), initially off.
With network access on, [daily update checks](getting-started.md#check-for-updates) start checked.
Press `u` to toggle them. If you upgrade offline, turn checks on later in **Settings → Network**.
Enter saves your choices. Esc turns off the tasks in this prompt.
Other settings stay as they were.

**From 0.4.0**, quit honeyamp. [Back up your data folder](getting-started.md#where-honeyamp-keeps-its-files)
and, if it exists, your config file. [Install the new version](getting-started.md#install). The first launch
outside [demo mode](cli.md) updates the database.
On the permissions screen, leave **Allow network access** off to stay offline.

The first upgrade from 0.4.0 copies saved settings over matching values in `config.toml`.

| Section | Settings copied |
|---|---|
| `[appearance]` | `language`, `ui_scale`, `waveform`, `spectrum`, `filter_order`, `power`, `artist_pictures` |
| `[library]` | `musicbrainz_warnings`, `build_caches_automatically` |
| `[network]` | If you turned network access off in the player or in `config.toml`, `enabled` stays `false`. |

**If the file is broken**, honeyamp waits to copy your settings. Choose **Skip setup** if the permissions
screen can't save your choice. Fix the file, set `enabled = false` under `[network]` to stay offline and restart.
The first successful restart or `:reload-config` after the repair copies the settings above.
If you used `:reload-config`, restart to finish setup. Streaming and online lookups stay off until then.

**To restore a manual edit**, wait until honeyamp has opened the file without errors and you've finished setup.
Copy just that value from your backup into `config.toml`. Type `:reload-config` in the main window and press Enter.
Later edits take precedence.

**To go back to 0.4.0**, quit honeyamp and restore the data folder and config file together.
If you had no config file before upgrading, move the new one out of the config folder before starting 0.4.0.

## Applying changes

If honeyamp couldn't save `:network off`, [check the file before reloading](#go-offline).
To apply your edits, save the file, type `:reload-config` in the main window and press Enter. You can also press `,r`
or choose **Reload Config** from the macOS app menu. Network settings, playback, appearance, views and
key bindings take effect on reload. Changing the folder list also starts a scan.
Restart the player to apply changes to `[hotkeys]`.

A file honeyamp cannot use (a TOML syntax error, a value of the wrong type or out of range, an unknown command in a
binding) is reported with its line and column, for example `config.toml:2:8: …`. On `reload-config` the message
appears in the window. A failed reload leaves all settings unchanged, including network access and history sync.
Run `:history-sync` to check the status and folder after a failed reload.

If the file is broken at startup, honeyamp shows the error and keeps the folders from your last scan.
It disables network access and pauses [history sync](playback.md#sync-listening-history).
Plays during the pause stay local. Fix the file and run `:reload-config` to resume sync if the library
still includes the shared folder.
Run `:history-sync off` before reloading to keep sharing off.

A missing or empty file is valid. Once setup and the upgrade are complete, starting or reloading
with either one clears your folder list and turns network access **on**. Plugins you approved can reconnect.
To stay offline, keep `enabled = false` under `[network]`.

Removing the shared folder from your library turns off history sync. If you add the folder back,
run `:history-sync` to share new plays again.

A key honeyamp does not know (`gian` for `gain`, say) is not an error: it is ignored, and standard error says
where it is:

```text
honeyamp: warning: /home/you/.config/honeyamp/config.toml:2:1: unknown key `playback.gian` ignored
```

The window names the ignored keys too, when it opens and after `reload-config`.

Commands such as `:network off` update the same file and keep your other settings and comments.

## `[library]`

Edit `roots` under `[library]` to list your [music folders](library.md#scanning). Add the section if it's missing.

```toml
[library]
roots = ['~/Music', '~/Archive']
```

On Windows, single quotes keep backslashes literal, as in `'D:\Music'`.
To remove the second folder, use `roots = ['~/Music']`. Save and run `:reload-config`.

| Key | Type | Default | Effect |
|---|---|---|---|
| `roots` | list of paths | `[]` | The music folders. A leading `~` is the home folder. When the same album is in two folders, the copy in the folder listed first plays, unless that folder cannot be reached (a drive not connected). See [The library](library.md#the-same-album-in-two-library-folders). |
| `playlists` | boolean | `true` | Allow access to playlists on this computer. Turning this off keeps your lists and leaves service playlists available. |
| `playlist_position` | positive integer | `5` | Position of Playlists among the tabs. Use `1` for the first tab. A number beyond the last tab puts Playlists at the end. |
| `build_caches_automatically` | boolean | Off until setup | [Prepare caches](commands.md#building-the-caches) on startup and after library changes. The first setup screen checks this option for new users. |
| `musicbrainz_warnings` | boolean | `false` | Show [tag warnings](library.md#tag-warnings) for missing MusicBrainz IDs and artists matched by name. Other warnings stay visible. |

## `[network]`

| Key | Type | Default | Effect |
|---|---|---|---|
| `enabled` | boolean | `true` if omitted | Allow streaming, [synced lyrics from LRCLIB](playback.md#lyrics-from-lrclib) and [artist pictures](browsing.md#artist-pictures) when the corresponding plugins have permission. |
| `check_for_updates` | boolean | Off until you confirm | [Check GitHub for a newer stable version](getting-started.md#check-for-updates) once a day when network access is on and Data Saver is off. |
| `audio_cache_gib` | integer, 0 to 65535 | `5` | Maximum GiB for the ordinary music cache. Set it to `0` to clear and disable that cache. [Offline copies](browsing.md#listen-offline) have a separate size. |
| `stream_analysis` | boolean | `true` | Load the current track in full to draw the waveform and scale the spectrum if the track fits in the audio cache. This can happen even on pause. |
| `data_saver` | boolean | `false` | Pause daily update checks and online lookups for automatic cache builds. Wait for a manual update of offline playlists. Skip preloading album track lists and upcoming music. Wait longer before searching a service as you type. Analysis can still download a paused track. |

### Reduce data use

To avoid downloading music in advance, turn on **Data Saver** and turn off **Analyse full streamed tracks**
in **Settings → Network**.
Turning off analysis alone still allows preloading paused and upcoming tracks.
Pausing playback can leave a request in progress. Data Saver does not turn off automatic lyrics or artist pictures.

### Clear streamed music and covers

If a stream supports seeking, honeyamp can reuse audio when you replay the track or jump to another point.
Normal playback checks access and the track version online. If a service allows offline playback, open its
[Offline tab](browsing.md#listen-offline) to play complete cached tracks without a connection.
Lowering the limit frees space in the background.
Music plugins share a separate 512 MiB cache (0.5 GiB) for covers and page previews, including search results.
honeyamp shows a preview while it refreshes the page. Both caches discard the least recently used data first.
In **Settings → Network**, choose **Clear cached music** to free space once.
To clear and disable the ordinary cache, select **Music cache limit (GiB)**, press Enter, type `0`
and press Tab. Both options keep the current track playing. You can still seek within the part held in memory.
The size of copies saved with **Keep offline** appears separately.
Clearing or disabling the cache leaves those copies in place. If you have an album or playlist
open in **Offline**, its count updates when the player removes cached tracks.
**Clear cached covers and metadata** removes cached service covers, page previews and waveforms
for tracks in **Offline**. Cached lyrics and artist photos stay on disk. The service cache fills again as you browse.

### Go offline

Turn off **Network access** in **Settings → Network** or type `:network off` in the main window and press Enter.
This pauses online streams. Local files and tracks started in **Offline** keep playing.
Cached lyrics and artist pictures still appear.
Honeyamp and its sandboxed plugins stop sending new requests. Requests already sent may finish.
Both the switch and the command save the change in `config.toml`.

If the warning says **off for this session**, reloading or restarting can turn access back on.

1. Press `,` then `o` to [open the file](#editing-the-file). To see the warning again, run `:network off`.
2. Fix the line shown or undo your unfinished edit and save. For example, change `[network` to `[network]`.
   If you can't save, check your account's write access in the file and folder properties.
   On macOS, use [Get Info → Sharing & Permissions](https://support.apple.com/guide/mac-help/change-permissions-for-files-folders-or-disks-mchlp1203/mac).
3. Run `:network off` again. It adds any missing section or setting.
   Reopen the file and check for `enabled = false` under `[network]` before you reload or quit.
   Lines starting with `#` don't count.

If you share a [listening history folder](playback.md#sync-listening-history), honeyamp still writes plays to it.
Run `:history-sync off` to stop sharing new plays on this computer.

External plugins can still go online. Open a plugin under **Settings → Plugins → Installed**.
**Permissions and details** shows **External** or **Sandboxed** next to the version.
To stop an external plugin, [choose Disable](plugins.md#open-a-plugin) on its page.
Honeyamp can't track or stop other programs that plugin started.
To take every program offline, disconnect the computer from the network.

Run `:network on` to allow requests again. Plugins with existing permissions can reconnect without asking.
Playback stays paused. If you only lost your internet connection, leave network access on and wait for the connection to return.

If the same song is still paused, press Play to resume at the saved position.
Streams that don't let you jump to another point in the song start over.
Playing the track again from its service page also starts it over.

### Allow lyrics and artist photos

On first launch, network access starts off. Leaving the switch off or choosing **Skip setup**
saves `enabled = false` if honeyamp can write the file. [Removing the setting](#applying-changes) turns access back on after setup.

Turn on **Network access** in **Settings → Network**. LRCLIB and Artist Pictures each need your permission.
Under **Settings → Plugins → Installed**, open either built-in plugin and choose **Permissions**.
You can also press `p` on its name in the list. Review what the sites receive.
Cancel has focus. Press Right, then Enter to allow or revoke access. Esc keeps your current choice.
For artist photos, also turn on **Artist photos** in **Settings → Network**.
This sets `artist_pictures = true` under `[appearance]`.

### Connect to a private server

To let one plugin reach a home server, add this table to `config.toml`.
Use the `id` from the plugin's `plugin.json`, its approved hostname and your server's private address.
Enter only the DNS name in `host`. Leave out the scheme, port and path. IP addresses and names
ending in `.local`, `.localhost`, `.internal` or `.home.arpa` do not work as hostnames.

```toml
[network.private_server]
plugin = "honeyamp.navidrome"
host = "music.example.org"
address = "192.168.10.2"
```

The plugin must already declare the hostname. If its package uses a placeholder,
edit the hostname in `plugin.json`, [rebuild Navidrome](https://github.com/archhaze24/honeyamp-plugins/tree/feat/navidrome/plugins/navidrome)
and approve the new package. Every DNS answer must match
the address you chose (private IPv4 or IPv6 in `fc00::/7`). The server needs a publicly trusted
HTTPS certificate for that name on port 443. Redirects and loopback addresses are blocked.

### What the services receive

Music plugins need separate permission to send search terms, page requests and track IDs to their approved hosts.
For an installed package, check the domains under **Permissions and details** on its [page](plugins.md#open-a-plugin).
The built-in services send the following data.

- **GitHub** (`github.com`) gets the player's base version when you
  [check for updates](getting-started.md#check-for-updates). Honeyamp saves the release tag and check times in
  `release-check.json` in [the cache](library.md#the-cache).
- **LRCLIB** (`lrclib.net`) gets the artist, title, album and duration of the playing track,
  even if you have synced lyrics. It also gets these details for the next track in the queue
  if that track is a local file. Honeyamp can use the file and folder names for missing title and album tags.
  [Keep offline](browsing.md#listen-offline) can send the same details for every song you save,
  including when you reconnect. Honeyamp skips songs that are only in the music cache during this check.
  [Choosing `:lyrics-source local`](playback.md#lyrics-from-lrclib) for a track stops automatic lookups
  and `:lyrics-fetch` for that track. For local files, `:lyrics-fetch album` and
  [manual and automatic cache builds](commands.md#building-the-caches) can still send those details.
- **MusicBrainz** (`musicbrainz.org`) gets the name of an artist without a MusicBrainz ID when their tile or search
  result needs a picture, or when a cache build looks for missing pictures.
- **Wikidata** (`www.wikidata.org`) gets the artist's MusicBrainz ID, whether it came from a tag or a name lookup.
- **Wikimedia Commons** (`commons.wikimedia.org`, `upload.wikimedia.org`) gets the image filename from Wikidata.

These built-in requests identify honeyamp, its version and its GitHub page.
They omit local paths, account details and play history. Lyrics and artist photos go into
[the cache](library.md#the-cache) under `lyrics-lrclib/` and `artist-pictures/`.
See [when honeyamp checks for lyrics again](playback.md#lyrics-from-lrclib).

## `[playback]`

| Key | Type | Default | Effect |
|---|---|---|---|
| `gain` | `"auto"`, `"album"`, `"track"` or `"off"` | `"auto"` | Loudness normalisation from ReplayGain and R128 tags. `"auto"` uses the album gain while whole albums play in order and the track gain otherwise. See [Loudness](playback.md#loudness). |
| `preamp_db` | number, -30 to 30 | `0.0` | Added to the gain of every tagged track, in dB. |
| `r128_offset_db` | number, -30 to 30 | `5.0` | Added to Opus R128 gain tags, in dB. `5.0` for tags that follow RFC 7845 (-23 LUFS), bringing them to the ReplayGain level (-18 LUFS); `0.0` for tags written relative to -18 LUFS. |
| `prevent_clipping` | boolean | `true` | Lower the gain where the track's peak says it would clip. The peak comes from the tags or, for files whose tags state none (Opus R128 tags never do), from the waveform computed the first time the track plays. Tracks whose peak is not known yet are capped at `max_gain_without_peak_db`. See [Loudness](playback.md#loudness). |
| `max_gain_without_peak_db` | number, 0 to 30 | `6.0` | Only with `prevent_clipping`: the largest positive gain, in dB, for a track whose peak is not known yet. A limiter turns down what goes past the device's limit meanwhile. `0.0` never raises such a track. |
| `output_delay` | `"auto"` or a number, 0 to 2000 | `"auto"` | How many milliseconds later lyrics, the waveform's playhead, the playing track and the spectrum are shown, to match what is heard. `"auto"` uses the delay the system reports for the output device; a number is used as it is, for Bluetooth headphones that report too little. See [Output delay](playback.md#output-delay). |
| `pause_at_zero_volume` | boolean | `false` | Pause when the volume is turned down to 0 while a track plays. Turning it up again does not resume; muting never pauses. See [Playing and the queue](playback.md#playing-and-the-queue). |
| `synced_lyrics_only` | boolean | `false` | Hide [lyrics without timestamps](playback.md#lyrics) during playback and in search results. Keep instrumental labels. |
| `queue_end` | `"stop"`, `"next-album"` or `"random-album"` | `"stop"` | What happens when the queue ends: stop, go on with the next album of the current view, or with a random album. |
| `previous_restarts_after_seconds` | number, 0 to 86400 | `3.0` | "Previous" restarts the track once more than this many seconds were played, and goes to the previous track before that. |
| `play_count_fraction` | number, above 0 up to 1 | `0.5` | A play counts once this share of the track was heard... |
| `play_count_after_seconds` | number, above 0 up to 86400 | `240.0` | ...or this many seconds, whichever comes first. |

## `[appearance]`

| Key | Type | Default | Effect |
|---|---|---|---|
| `font_family` | text, not empty | `"Inter"` | The font of the interface. |
| `cover_tint` | boolean | `true` | Tint the window with the colours of the playing album's cover. |
| `quit_on_close` | boolean | `false` | Quit when you close the main window. On macOS this applies to the red close button. Command+W always leaves honeyamp running. |
| `reduce_motion` | boolean | `false` | Skip movement between positions. Short fades remain. Long text stops scrolling and is clipped to fit. |
| `fullscreen` | `"auto"`, `"borderless"` or `"native"` | `"auto"` | On macOS, `"auto"` uses borderless full screen on a display with a notch and native full screen elsewhere. `"borderless"` fills the display without switching desktops. `"native"` opens the player on its own full-screen desktop. |
| `trackpad_sidebar_swipes` | boolean | `true` on macOS and Windows, `false` elsewhere | Open and close the side panels with two fingers on the trackpad. |
| `trackpad_view_swipes` | boolean | `true` on macOS and Windows, `false` elsewhere | Swipe with two fingers over the library grid to switch views. |
| `trackpad_track_swipes` | boolean | `true` on macOS and Windows, `false` elsewhere | Swipe with two fingers over the playing cover and title, or over full-screen lyrics, to switch tracks. |
| `waveform` | boolean | `true` | Show the waveform in the seek bar. |
| `language` | string | `"system"` | Follow the system language, or set a code such as `"en"` or `"ru"`. Type `:language ` in the player to list the available languages. |
| `ui_scale` | integer, 75 to 150 | `100` | Interface size in percent. Use `:ui-scale 125` to try 125%. Grid zoom stays separate. |
| `spectrum` | boolean | `true` | Show the spectrum in the player bar. |
| `filter_order` | `"relevance"` or `"view"` | `"relevance"` | What the [live filter](browsing.md#the-live-filter) keeps comes best match first, or in the order of the view. |
| `power` | `"auto"`, `"full"` or `"saver"` | `"auto"` | How often what moves with the music draws: by the power source, always at the full rate, or never (the saver mode: it stands still). See [Frame rates and battery](playback.md#frame-rates-and-battery). |
| `artist_pictures` | boolean | `true` | Show [artist pictures](browsing.md#artist-pictures) on the artists' tiles and in the search popup. With `false` they show covers, and honeyamp skips picture lookups, including during `build-caches`. Pictures already cached stay on disk. |
| `inactive_fps` | `"auto"` or a number, 1 to 240 | `"auto"` | The most frames a second a window draws while it is in the background: `"auto"` is the full rate on mains power and 30 on battery, in Low Power Mode and with `power = "saver"`. |

On macOS, click the green window button, choose **Enter full screen** from the player's ⋯ menu, or use `⌃⌘F`
or `:fullscreen`. Use the same controls to return to the window. After reloading the config, exit and re-enter
full screen to use the new setting. The macOS View menu uses native full screen.

In borderless mode, the window controls sit below the area where macOS reveals its menu bar. On a display
with a notch, the toolbar sits below it so the tabs can use the full space up to the filter.

Two-finger swipes are on by default on macOS and Windows with a precision touchpad.
On Linux with Wayland, enable each gesture you want under `[appearance]`. For example,
set `trackpad_view_swipes = true` to switch views. X11 does not support these swipes.
On Windows and Wayland, left and right refer to the direction the content moves. On macOS they refer to your fingers.
For `trackpad_sidebar_swipes`, start near the left edge of the window for Now Playing or the right edge for
Queue. Swipe toward the middle to open the panel. To close it, start inside the panel and swipe toward
the same edge. If the panel fills the window, start near the left window edge for Now Playing or the right window edge
for Queue. The panel follows the gesture unless Reduce Motion is on.

With `trackpad_view_swipes = true`, swipe left over the grid or a service page for the next tab, or right for the previous one.
This follows the configured order, including views under **More**, and restores each view’s cursor and scroll position. Switching views keeps your marks.
With `trackpad_track_swipes = true`, the same directions run **Next** and **Previous** over the playing cover and title
in the player bar, or across the cover and lyrics in full-screen lyrics. The waveform and transport buttons stay
available for seeking and playback. Where a side panel swipe is enabled, it takes priority at the edges.
Swipe far enough and the action runs once when scrolling ends. Reverse the motion before releasing to cancel.
On Wayland, a pause of 140 ms ends a gesture. Windows may keep scrolling briefly after you lift your fingers.

A changed `inactive_fps` applies at once to the animations; the rest of the window's drawing in the background
follows it when the window next opens (the search popup and the menu bar panel each time they open, the main window
after it is closed and opened again).

## `[[links]]`

Links for the playing track, built from its tags: a search on a music database or a lyrics site. Each has a
`label` and a `url`. None by default.

```toml
[[links]]
label = "Lyrics on Genius"
url = "https://genius.com/search?q={artist}%20{title}"
```

| Key | Type | Effect |
|---|---|---|
| `label` | text | The name of the link. |
| `url` | text | The URL. `{artist}`, `{album_artist}`, `{album}`, `{title}`, `{year}` and `{genre}` are replaced by the tag, URL-encoded; `{genre}` is the first genre. A link whose tags are missing does not apply. Write `{{` and `}}` for literal braces. |

An unknown placeholder or an unclosed brace is an error. The links show as buttons under the playing track in the
left panel (see [Browsing](browsing.md#links)).

## `[[views]]`

Defining a view replaces the default album views. Copy the ones you want to keep from `honeyamp default-config`.
Playlists has its own [library settings](#library).

```toml
[[views]]
name = "By decade"
group = "decade"
sort = "year"
order = "descending"
```

| Key | Type | Default | Effect |
|---|---|---|---|
| `name` | text, not empty | (required) | The name on the tab and for `:view`. Names must be unique. honeyamp ignores case and spaces at either end. |
| `group` | `"none"`, `"artist"`, `"year"`, `"decade"` or `"genre"` | `"none"` | What albums are grouped by. A view that groups shows one tile per group, which opens to its albums; `"none"` shows the albums. |
| `sort` | `"title"`, `"artist"`, `"year"`, `"date-added"` or `"last-played"` | `"title"` | How albums are sorted within a group. `"artist"` sorts by the album artist's sort name, then the year; `"year"` by year, then title; `"date-added"` by the newest file of the album; `"last-played"` puts albums never played last. |
| `order` | `"ascending"` or `"descending"` | `"ascending"` | The direction of `sort`. |
| `group_order` | `"ascending"` or `"descending"` | `"ascending"` | The order of the groups by their names or numbers. |

`views = []` is an error: at least one view is needed. The defaults are in [Browsing](browsing.md#views).

## `[keymap]`

[Keyboard](keyboard.md) lists the default shortcuts. Run `honeyamp default-config` to see them as commented TOML.

| Key | Type | Default | Effect |
|---|---|---|---|
| `leader` | one key | `","` | The first key of shortcuts such as `,f`. |
| `command-modifier` | `"alt"`, `"ctrl"` or `"super"` | `"alt"` | The app modifier (`<D-…>`) on Windows and Linux. macOS uses Command. |

For example, set `command-modifier = "ctrl"` under `[keymap]` to switch the app shortcuts to Ctrl on Windows or
Linux. Super is usually the Windows-logo key. The desktop may intercept its shortcuts.

Use a separate table for each part of the player. The tables are `[keymap.global]`, `[keymap.grid]`, `[keymap.album]`,
`[keymap.queue]`, `[keymap.lyrics]`, `[keymap.search]`, `[keymap.command-line]`, `[keymap.filter]` and `[keymap.lyrics-fullscreen]`.
Each entry assigns a [command](commands.md) to a shortcut in that table. Use `""` to remove a binding.

To use Space as the leader, move play and pause to `t`. Otherwise, a single press of Space waits one second
for the next key before it toggles playback. Merge these entries into the existing tables if present.

```toml
[keymap]
leader = "<Space>"

[keymap.global]
"<Space>" = ""
"t" = "play-pause"
"<leader> j" = "seek +30"
"<leader> k" = "seek -30"
```

Save the file and run `:reload-config`. Press Space, then `j` to jump forward 30 seconds or Space, then `k` to go back.
To check the binding, open `?` and type `Space j`.

If you used `search` in a shortcut to narrow the current tab, replace it with `filter`. For example,
change `search ambient` to `filter ambient`. Keep `search` if you want to open the search window.

- A printable character is written as itself: `j`, `G`, `?`, `]`. Write `<lt>` for `<`, `<Bar>` for `|`
  and `<Bslash>` for `\`.
- Other keys go in angle brackets: `<Space>`, `<Enter>` (`<CR>`, `<Return>`), `<Esc>`, `<Tab>`, `<BS>` (Backspace), `<Del>`,
  `<Insert>`, `<Up>`, `<Down>`, `<Left>`, `<Right>`, `<Home>`, `<End>`, `<PageUp>`, `<PageDown>`, `<F1>` to `<F24>`.
- Modifiers go in front, in the brackets: `<C-…>` Control, `<S-…>` Shift, `<A-…>` or `<M-…>` Alt (Option),
  `<D-…>` the app modifier. They combine: `<C-S-f>`. With a modifier, letter case does not matter
  (`<C-F>` is `<C-f>`).
- A sequence is keys one after another; spaces between them are ignored: `gg` and `g g` are the same.

See [Keyboard](keyboard.md) for the extra Ctrl bindings on Windows and Linux
and for bindings that take a different key when the app modifier is Ctrl.

Outside text fields, honeyamp uses `[keymap.global]` unless the focused area has its own binding for the same keys.
The filter, command line and search field each have their own shortcuts for opening library search and the command palette.

### Close and quit shortcuts

Press `,o` in the main window to [open your config](#editing-the-file).
To add F9 for closing a window and F10 for quitting, merge the entries below into your tables.
Sound uses the main window's global shortcuts for closing and quitting. When typing text, use a function key or a shortcut with Ctrl, Alt or Command.
Music search uses only `[keymap.search]`. In the player and search, the command palette (`:`)
and shortcut lookup (`?`) use only `[keymap.command-line]`.
Repeat the entries in each table where you want them.

```toml
[keymap.global]
"<F9>" = "close-window"
"<F10>" = "quit"

[keymap.search]
"<F9>" = "close-window"
"<F10>" = "quit"

[keymap.command-line]
"<F9>" = "close-window"
"<F10>" = "quit"
```

To replace the defaults, also add `"<D-w>" = ""` and `"<D-q>" = ""` under `[keymap.global]`.
On Windows and Linux this also disables the default Ctrl+W and Ctrl+Q shortcuts.
An explicit `"<C-w>"` or `"<C-q>"` entry still takes precedence.
Save the file and run `:reload-config`.

On macOS, any `close-window` shortcut keeps honeyamp running even with **Quit when closing
the main window** on. Use `quit` to exit.

## `[hotkeys]`

Hotkeys work in every application, also while honeyamp is in the background. Each is a single key with modifiers
bound to a command. Use physical modifiers such as `<C-…>` and `<A-…>`, without sequences or `<leader>`.

| Platform | Default key | Command |
|---|---|---|
| macOS | `"<A-Space>"` | `"search-popup"` |
| Windows and Linux | `"<C-A-Space>"` | `"search-popup"` |

Bind `"search-popup"` to another key to replace the default, or set the default key to `""` to remove it.
On Linux, any explicit `"<A-Space>"` entry, including `"<A-Space>" = ""`, overrides the implicit
Ctrl+Alt+Space default. To adopt Ctrl+Alt+Space, remove the old entry or add
`"<C-A-Space>" = "search-popup"` explicitly.
Playback has no hotkeys by default. This example moves library search to Ctrl+Alt+S and adds playback hotkeys:

```toml
[hotkeys]
"<C-A-s>" = "search-popup"
"<C-A-p>" = "play-pause"
"<C-A-Right>" = "next"
"<C-A-Left>" = "previous"
"<C-A-Up>" = "volume +5"
"<C-A-Down>" = "volume -5"
```

A hotkey that cannot be registered (another application holds it) is skipped with a message on standard error.
Changes take effect at the next start. On Wayland desktops without the global shortcuts portal this table has no
effect: see [Linux](linux.md#global-hotkeys).
