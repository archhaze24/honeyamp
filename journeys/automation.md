# CLI and API

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Starting the app, sending commands and editing playlists from another program.

[Open the map](automation.canvas)

### X01

**Show the window**

**Start** Terminal.

**Event** Run `honeyamp` or `honeyamp show`. Use `--background` for no window.

**Response** A second launch shows the running player unless you use `--background`. Quit first to switch to `--null-audio` or back.

**Check** Overlapping `show` calls open one window. On Linux, `env -u XDG_RUNTIME_DIR honeyamp show` restores the same window.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#command-line) · [show-window](commands.md#show-window) · [Window and focus](window.md) · [Route 15](routes.md#route-15) · [Route 16](routes.md#route-16)

### X02

**Playback controls**

**Start** Player running.

**Event** The user sends `play-pause`, `next`, `previous` or a volume command.

**Response** The running player changes playback or volume.

**Check** If the player is closed, run `honeyamp show` first. With the player running, `honeyamp cmd open-in-window album` needs a search result. It exits with code 1 and leaves playback alone.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#running-commands) · [next](commands.md#next) · [play-pause](commands.md#play-pause) · [previous](commands.md#previous) · [volume](commands.md#volume) · [Playback and audio](playback.md)

### X03

**Navigate on open**

**Start** Main window closed.

**Event** Run `honeyamp cmd -w goto-playing`.

**Response** `-w` opens the window first and `goto-playing` finds the playing album. `search QUERY` can open its own window.

**Check** Use `honeyamp show` and type `:source` to check the destination. A source change cancels an unsent query with or without `-w`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#running-commands) · [goto-playing](commands.md#goto-playing) · [Library](library.md)

### X04

**CLI help**

**Start** Terminal.

**Event** Run `honeyamp` followed by `commands`, `help`, `default-config`, `--version` or `completions bash`.

**Response** The terminal shows the command list, help, default settings, version or shell completions.

**Check** `honeyamp default-config` shows `audio_cache_gib` and `data_saver`. An extra argument points to `--help` and returns exit code 2.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#tab-completion)

### X05

**System shortcut**

**Start** System shortcut settings.

**Event** The user binds `honeyamp search-popup` or a player command in the operating system.

**Response** The shortcut opens search or runs the action without switching windows manually.

**Check** The user changes conflicting shortcuts. On Wayland, the user makes the change in desktop settings.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#binding-keys-in-the-desktop) · [search-popup](commands.md#search-popup) · [Search and commands](search.md)

### X06

**Quit from the terminal**

**Start** Terminal.

**Event** The user runs `honeyamp quit`.

**Response** The player stops local playback, asks any connected music service to pause its device and exits.

**Check** Running the command again succeeds even if the player is already closed.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#running-commands) · [quit](commands.md#quit) · [Playback and audio](playback.md) · [Route 16](routes.md#route-16)

### X07

**Check the API and listening time**

**Start** Start honeyamp at normal speed and pitch. Choose a local song longer than 30 seconds. Pause near the start and wait for the sound to fade.

**Event** In a terminal run `honeyamp api api.info` and `honeyamp api player.state`.

**Response** The first command lists the API version and methods. In the second result, `play_id` identifies this listen. `position_ms` measures time in the song and `played_ms` counts time spent playing, both in milliseconds. In the local queue, `tempo` starts at 1 and `pitch_semitones` at 0.

**Check** In honeyamp, press : to type a command and Enter to run it. Jump to 6 and 14 seconds with `:seek 6` and `:seek 14`. Run `honeyamp api player.state` again in the terminal. Expect `position_ms` of 14000 and no change to `played_ms` or `play_id`. Run `:tempo 0.5`, then `:pitch +3`. Check again. Both times and `play_id` should stay the same. Resume. At half speed, ten seconds add 10000 to `played_ms` and 5000 to `position_ms`. Use `:speed reset` to restore speed and pitch. For a service track, check `current.album_artist` if supplied. On `not_running`, start honeyamp and retry.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#local-json-api) · [Route 15](routes.md#route-15)

### X08

**Read library entries**

**Start** The queue contains two copies of the playing track.

**Event** The client calls `library.albums`, `library.tracks` or `queue.list`.

**Response** The player returns a page of entries. The next request specifies an offset.

**Check** Match current.entry_id in player.state to one queue.list row. A FLAC title edit can change the track ID. Both rows keep their entry IDs. Check the page limit in api.info.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#playback-and-library) · [Library](library.md) · [Route 15](routes.md#route-15)

### X09

**Run a command**

**Start** Control client.

**Event** The client passes an action to `command.run`.

**Response** The player runs the command according to the current window state.

**Check** Stop a running cache build after switching sources. Check state before repeating a write if the response goes missing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#playback-and-library)

### X10

**Read events**

**Start** Watch player, library and playlists.

**Event** Call `events.read` with the last `cursor` for that topic in `after`.

**Response** Each topic keeps a separate cursor. Player events include tempo and pitch. Library and playlist changes include only the event name and sequence number.

**Check** Playlist edits leave the player cursor alone. Rescan while a plugin reads playlists. The read should succeed. After a gap or restart, reload that topic.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#watch-for-changes) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/queries.rs#L251) · [Queue](queue.md) · [Library](library.md) · [Selections and playlists](playlists.md) · [Plugins](plugins.md) · [Route 15](routes.md#route-15) · [Route 16](routes.md#route-16)

### X11

**Playlist snapshot**

**Start** Playlist client.

**Event** The client requests `playlists.get` pages for the selected library.

**Response** One revision covers the entire playlist. The client reads it again if the revision changes.

**Check** The client starts over if the library or revision changes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#playlists) · [Selections and playlists](playlists.md) · [Route 15](routes.md#route-15)

### X12

**Write a playlist**

**Start** Playlist editor client.

**Event** The client creates a playlist or sends `replace` or `splice`.

**Response** The player applies the change to the specified revision or returns a conflict.

**Check** Retained rows keep their `entry_id`. The client sends large changes in batches.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#playlists) · [Selections and playlists](playlists.md) · [Route 15](routes.md#route-15)

### X13

**Play a playlist**

**Start** Playback client.

**Event** The client calls `playlists.play` for a nonempty playlist.

**Response** The playlist replaces the queue.

**Check** If playback fails after an account switch, check that the new account can play all tracks. Plugins cannot call this method.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#playlists) · [Queue](queue.md) · [Route 15](routes.md#route-15)

### X14

**Plugin actions**

**Start** Plugin management.

**Event** The client calls `plugins.list`, then `plugins.call` or `plugins.review`.

**Response** The player returns the action result or opens the package review in settings.

**Check** The user grants permissions in the interface.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#plugins) · [plugin](commands.md#plugin) · [Plugins](plugins.md)

### X15

**Source catalog**

**Start** Source selected.

**Event** After `source.describe`, the client passes `result.source` to `source.browse`, `source.search`, `source.detail` or `source.resolve`.

**Response** The response contains a page, search results, item details or playback data.

**Check** After sign-in or sign-out, the old value returns `source_unavailable`. Call `source.describe` again and restart on page one.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#music-sources) · [Music services](service.md)

### X16

**API errors**

**Start** API failure.

**Event** The client receives a method error.

**Response** The client uses `error.code` and the exit code to decide whether to retry.

**Check** Exit 1 indicates a connection or player failure. Exit 2 means invalid arguments. Check the player state before retrying.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/api.md#errors-and-limits) · [Route 15](routes.md#route-15)
