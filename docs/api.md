# Local JSON API

Start honeyamp first. Run `honeyamp api METHOD` to call the player on this computer under your account.
Pass parameters as a single JSON object. These examples use shell quoting.

```sh
honeyamp api api.info
honeyamp api player.state
honeyamp api library.tracks '{"query":"night","limit":5}'
```

`api.info` lists the available methods, API and player versions, and maximum page size. The CLI uses API
version 1 and request ID `1`. To supply your own ID, pipe one request to `honeyamp api -`.

```sh
printf '%s\n' '{"api":1,"id":"now","method":"player.state"}' | honeyamp api -
```

`api` and `method` are required. `params` defaults to `{}`. The optional request `id` can be a string
of up to 128 UTF-8 bytes, an unsigned 64-bit integer or `null` (the default).
The CLI prints one JSON object to standard output with `api`, `id` and either `result` or `error`.

## Playback and library

- `player.state` returns `playback` (`playing`, `paused` or `stopped`), `current` (track details or
  `null`), `position_ms`, `volume`, `muted`, `shuffle`, `repeat` and `queue_size`. For a now-playing display,
  read `current.title`, `artist`, `album`, `album_id` and `duration_ms` from `current`.
  `tempo` is the playback speed multiplier. `pitch_semitones` is the pitch shift in semitones.
  At twice the speed, `position_ms` advances by 2,000 for each 1,000 added to `played_ms`.
  At the top level, `play_id` identifies a listen within the running player. Playing the same queue
  entry again starts a new `play_id`. Seeking preserves it. `played_ms` counts playback time and excludes skipped time
  and pauses. Both fields are `null` when the player has no listening data for the current entry.
  Hide seek controls when `current.seekable` is false. For streams, `current.format` starts as `""`.
  Once the decoder identifies the audio it shows a string such as `"FLAC · 16 bit · 44.1 kHz"`.
  `playing_library` is the queue's plugin ID or `null` for Local, even when browsing another source.
  While a plugin controls an external player, `player.state.external` reports its
  `playing`, `title`, `artist`, `album`, `position_ms`, `duration_ms` and `id`.
  Duration and track ID may be null. Without a session, `external` is absent. Top-level playback fields still describe the local queue.
- `queue.list` returns tracks in queue order. If you add the same track twice, each copy has its own
  `entry_id`. Match it to `current.entry_id` in `player.state` to find the playing copy. Repeating that
  entry keeps its `entry_id`.
  In both `player.state` and `queue.list`, a streamed track has `"source":"provider"`, the plugin ID in `provider` and the provider’s track ID in `id`.
- `library.albums` and `library.tracks` return local albums and tracks. Use the track's string `id`
  when adding it to a playlist. Pass an album's `id` as `album_id` to `library.tracks` to read only that album.
  After [editing tags](library.md#correct-a-title-or-move-a-track), read the IDs again. A track's `id` can
  change while both occurrences in the live queue keep their own `entry_id`.
- `command.run` runs a [command](commands.md) with the same authority as `honeyamp cmd`. Only pass
  trusted commands. For example, `honeyamp api command.run '{"command":"volume 30"}'` sets the
  volume to 30%. Use `honeyamp cmd` directly for `merge-data` and `build-caches` estimates.
  An `accepted` reply can arrive while a background task is still running.

The queue and library methods return `items`, `total`, `offset` and `limit`. The optional `query`
matches part of the artist, title or album name, ignoring case. Filtering happens before paging.
For methods that accept `offset` and `limit`, `offset` starts at 0 and `limit` defaults to 100 (1–500).

## Plugins

`plugins.list` returns `items` and `total`. Optionally pass `offset`, `limit` or a `query` matching the plugin ID or name.
Each entry in `items` includes the manifest, source, approval status
(`enabled`) and rollback availability. Pass `manifest.id` as `id` to `plugins.call`.
See the plugin's documentation for its methods and parameters.
For the [SDK example](plugins.md), run `honeyamp api plugins.call '{"id":"example.echo","method":"echo","params":{"id":7}}'`.
`plugins.review` takes an absolute `path` to a `.hamp` plugin package and opens Settings for review.
A script cannot grant permissions through this API.

## Music sources

Select a [music source](plugins.md#music-sources) in Settings → Plugins first.
In the response to `source.describe`, `result.plugin` identifies the provider,
`result.source` identifies the installed plugin and current sign-in session, and
`result.result.tabs` lists the tabs. Pass `result.source` back unchanged.
To fetch the first page in a shell with jq, run

```sh
page=$(honeyamp api source.describe | jq -ec '.result | {source,params:{tab:.result.tabs[0].id}}')
honeyamp api source.browse "$page"
```

All calls below take the same `source` value and a `params` object.

- `source.browse` takes a `tab` ID.
- `source.search` takes a `query` if `result.result.search` is true.
- `source.detail` takes the `id` of an item with `open: true`.
- `source.resolve` takes the `id` of a track with `play: true` and returns a local `track_key` or [stream metadata](plugins.md#stream-a-track) without the URL. It doesn't start playback.

Sources use cursors instead of `offset` and `limit`. For another page, repeat the same request with `result.result.next_cursor` as `params.cursor`.
Stop when there's no next cursor. If you get `source_unavailable`, the user may have changed
providers, updated a plugin, signed in or signed out. Discard the IDs and cursors from the previous response.
Call `source.describe` again and start on the first page. If no source is selected, wait
for the user to select one.
Saved playlist entries still refer to their original provider. The local library methods keep working independently.

## Watch for changes

Run `honeyamp api events.read` for playback changes. To watch the local music library or saved playlists,
set `topic` to `library` or `playlists`. Each topic has its own cursor. Start with `after` set to 0 or omit it.
On the next call for that topic, pass the previous `result.cursor` as `after`.

```sh
honeyamp api events.read '{"topic":"library","after":42}'
```

The reply includes all retained events with a `seq` greater than `after`. The player keeps the latest
256 events for each topic. If the cursor is too old or ahead of the current sequence, `gap` is true
and the player returns the entire retained history for that topic. All topics share `result.session`.
After a gap or a change of session, reload the data for that topic.

| Topic | Event | What to reload |
| --- | --- | --- |
| `player` (default) | `player.changed` | `player.state` and `queue.list` |
| `library` | `library.changed` | `library.albums` or `library.tracks` after the catalog loads or changes |
| `playlists` | `playlists.changed` | `playlists.list` and `playlists.get` after an edit or a switch to another library |

Library and playlist events contain only the event name and sequence number, such as
`{"event":"library.changed","seq":43}`. The `playlists` topic returns a `disabled` error when playlists are off.

For the `player` topic, each `result.events` item contains `event: "player.changed"`, `seq` and the new values of `playback`,
`entry_id`, `volume` (percent), `muted`, `tempo`, `pitch_semitones`, `shuffle`, `repeat`, `queue_size` and `queue_changed`.
The `repeat` values are `off`, `all` (queue), `block` (current album or playlist) and `one` (current track).
Read `queue.list` when `queue_changed` is true and `player.state` for elapsed time.

## Playlists

The `playlists.*` methods manage lists on this computer. They use the library you are browsing.
List playlists again after switching libraries. On upgrade, earlier lists, including those with
provider tracks, appear under **Local library**. To [edit a playlist in a service account](browsing.md#edit-a-playlist-in-a-music-service),
use the track menu in the player.

Playlists stay on this computer. Turning off [library.playlists](configuration.md#library) blocks
access and keeps saved playlists. A playlist summary contains `id`, `name`, `revision` and `entry_count`.

Plugins need [host permissions](plugins.md#call-the-host) to list or read playlists (`playlist_read`)
or edit them and their covers (`playlist_write`). Plugins cannot call `playlists.play`.

| Method | Required parameters | Result |
|---|---|---|
| `playlists.list` | None | A page of summaries in `playlists` and the `total` count |
| `playlists.get` | `id` | A `playlist` summary and a page of `entries` |
| `playlists.create` | `name` | An empty playlist's summary |
| `playlists.rename` | `id`, `revision`, `name` | Updated summary |
| `playlists.set_cover` | `id`, `revision`, `image` | Updated summary |
| `playlists.replace` | `id`, `revision`, `items` | Updated summary |
| `playlists.splice` | `id`, `revision`, `offset`, `remove`, `items` | Updated summary |
| `playlists.delete` | `id`, `revision` | The playlist ID and `deleted: true` |
| `playlists.play` | `id` | `accepted` and `track_count` |

This example uses `jq` and a nonempty library. It creates a playlist and adds the first track using
the revision returned by `playlists.create`.

```sh
(
  set -e
  track=$(honeyamp api library.tracks '{"limit":1}' | jq -er '.result.items[0].id')
  playlist=$(honeyamp api playlists.create '{"name":"Listen later"}')
  params=$(printf '%s\n' "$playlist" | jq -c --arg track "$track" '
    .result | {id, revision, items: [{track: {source: "local", id: $track}}]}')
  honeyamp api playlists.replace "$params"
)
```

**Replace writes the entire playlist.** Include each entry you want to keep once, in the desired
order, as `{"entry_id":7}` using its ID from `playlists.get`. Omitted entries disappear. Read all
pages at the same revision before editing. For `playlists.get`, start at `offset: 0` and advance
by the number of entries returned until you reach `playlist.entry_count` (`limit` defaults to 100).
On `stale_revision`, fetch the playlist again and
reapply your edits to the new contents.

For a small edit or a playlist too large for one request, use `playlists.splice`. Starting at
zero-based `offset`, it replaces `remove` entries with `items` and keeps everything else.
For example, `{"id":1,"revision":3,"offset":1,"remove":1,"items":[]}` deletes only the second entry.
To append, set `offset` to `entry_count` and `remove` to 0. Only `entry_id` values in the removed range can be
reused. Use the returned revision for the next edit.

Use `playlists.set_cover` to save a provider's cover. Pass a JPEG or PNG as a standard padded
Base64 string in `image`, without a data URL prefix. Each side can be up to 4096 pixels.
The entire request must fit the message limit (64 KiB for the CLI, 1 MiB for plugins).
Pass `"image":null` to remove the provider's image. A cover chosen in the player takes
priority and stays in place. All providers share one image slot per playlist.

`playlists.play` replaces the queue and starts playback. The playlist must contain at least one
track. You can mix local tracks and provider references such as
`{"track":{"source":"provider","provider":"example","id":"abc"}}`. Enable each provider in Settings → Plugins
and allow network access in Settings → Network for streams. If a reference cannot be resolved, the existing queue stays in place.

Opening a playlist looks up missing track details through the original provider, even if another
source is selected. `playlists.get` keeps the original provider and ID. For large imports, a provider
can [look up a batch of tracks](plugins.md#playlist-metadata) in one call.

## Errors and limits

Exit status 0 means success, 1 means a player or connection error, and 2 means the CLI rejected the
request locally. Check `error.code` in scripts.

```json
{"api":1,"id":1,"error":{"code":"method_not_found","message":"Unknown API method."}}
```

- Check the request for `invalid_request`, `invalid_params`, `unsupported_version` or `method_not_found`.
- For `not_running`, start the player. After `transport_error` or `invalid_reply`, check whether a
  change took effect before repeating it.
- A request must fit in 64 KiB including the `api ` prefix and final newline added by the CLI.
  For `request_too_large`, split playlist edits into smaller `playlists.splice` calls.
  Replies must fit in 1 MiB. For `response_too_large`, lower `limit` where supported.
