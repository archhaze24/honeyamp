# Using and writing plugins

Plugins require [honeyamp 0.5.0 or later](getting-started.md#install). Version 0.4.0 cannot open `.hamp` files.

[Install a plugin](#connect-a-plugin-catalog) or [open one you have](#open-a-plugin).
To write your own, start with the [Echo example](#build-the-echo-example).

## Check a plugin before installing

Look for the plugin type next to the version. Check the author and the requested permissions.

- **Sandboxed** plugins run inside honeyamp. They can only use the features and data
  the player gives them. You can confirm **Install** or **Update** after five seconds.
- **External** plugins run as separate programs with all your permissions on this computer.
  They can change files and use the network even when network access is off in honeyamp.
  Only run plugins you trust. Check the red warning before you confirm. The wait is ten seconds.

**Background notifications** shows which changes honeyamp sends to the plugin.
For example, renaming a playlist in **Local library** sends the plugin a count of
playlist changes since honeyamp started. The count doesn't identify the playlist.
The permission **Read all local playlists and their tracks** lets the plugin compare
your playlists to find the change. Playlists in music services don't trigger these
notifications, even if you save them offline.

Check **New access** before updating. A catalog update that adds notifications
has no checkbox. **Update** disables the plugin and clears its saved sign-in.
Choose **Enable** on the plugin page to review the permissions, then **Allow and enable** to approve them.
Some [file updates](#updating-a-plugin-with-a-saved-account) offer a checkbox
below the permissions. Check it before **Update** to grant all listed permissions
and keep your sign-in. Press Esc to keep the current version and its permissions.
To stop notifications later, [disable the plugin](#open-a-plugin).

You approve all listed permissions together. Clear **Allow and enable** to install a new plugin
without giving it access, or press Esc to cancel. You can check the type again under
**Permissions and details** on the plugin page.

## Open a plugin

Click **⋯** next to Search and choose **Settings → Plugins**.
With the keyboard, press Command+, on macOS or Ctrl+, on Windows and Linux.
Use Up or Down to select **Plugins**, then Right to move into the list.
Choose **Installed** for a plugin you have or [**Find plugins**](#connect-a-plugin-catalog) for a new one.
To open a local `.hamp` package, choose **Install from file…** on any tab.

Click an installed plugin or select it and press Enter. Its page opens on the right.
After installation, honeyamp opens this page for you.

- If the plugin is disabled, choose **Enable**, check the permissions and confirm **Allow and enable**.
- While **Checking…** appears, look for a system prompt about access to saved sign-in details.
  If there's no prompt, the check can take about two minutes. If access fails,
  [unlock your credential store](#credential-store-errors) and choose **Try again**.
- For a music service, choose **Sign in** if needed. If **Network access** appears instead,
  open it, turn on the switch and press Esc to return to **Sign in**.
- If you already have a saved session, choose **Open service**. After a new sign-in on this page,
  **Open service** takes focus, so you can press Enter. The current track keeps playing.
- Choose [**Sign out**](#trouble-signing-out) on the same page to disconnect your account. Tracks from that service pause.
  After signing in again, press Esc until Settings closes. Press Space to resume the paused queue.

To [find a track](search.md), click the magnifying glass, type a title and press Enter.
Select a track and press Enter to play it. To switch back, type `:source` and choose **Local library**.
The player remembers this choice next time you open it.
To switch queues, run `:resume-library`. It resumes the [saved queue](browsing.md#playlists) of the library or service you're browsing.

Choose **Permissions and details** on the plugin page to see the full list. Press Esc to return to the same row.
To revoke the plugin's access to honeyamp, use Up or Down to select **Disable** and press Enter.
Check which other plugins will stop, then press Right and Enter to confirm. The plugin stays installed.
Honeyamp cancels its background jobs. If an external plugin started other programs, they may keep running.

For the built-in LRCLIB and Artist Pictures plugins, choose **Permissions** to review or change access.

With a row selected on the plugin page, press `p` for the same review.
On a field with a file or folder picker, `p` opens the picker instead.
For built-in plugins, `p` also works in **Installed**.

If honeyamp can't use a plugin for a particular task, the installation review and the plugin page
name the task and explain why. Other compatible functions still work. For lyrics or artist photos,
you can [keep the built-in provider](#build-the-bundled-providers).

### Sign in with a plugin form

Some plugins ask for sign-in details in honeyamp. Check the author and the site shown
next to each field. For instructions, follow the author link on the [plugin page](#open-a-plugin)
or look for the project's address under **Permissions and details**. If neither is listed, ask
the publisher before entering anything. A warning tells you if the plugin can read these values.
Cancel if you don't trust it with your session.
Press Enter to move between fields, then choose **Sign in**. Esc cancels the form.
If the plugin database is unavailable, wait a moment and choose **Sign in** again without retyping.
For a locked credential store, [check your desktop settings](#credential-store-errors).
If a command opened Settings, signing in closes it. Use `:source` to switch to the service.
Choose [**Sign out**](#trouble-signing-out) to remove the session. If you also entered a Client ID
and secret, disable or uninstall the plugin to remove them.

## Build the echo example

For a service that uses cookies, custom headers or POST requests during search, follow the
[Wasm web requests guide](plugin-web-requests.md). It includes a working plugin example.

Echo adds a **Say hello** action and answers an API call. Install Rust with [rustup](https://rustup.rs/).
Run these commands in the honeyamp repository.

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked -p honeyamp-plugin-sdk --example echo --target wasm32-unknown-unknown
cargo run --locked -p honeyamp-plugins --example pack -- crates/honeyamp-plugin-sdk/examples/echo.json target/wasm32-unknown-unknown/debug/examples/echo.wasm echo.hamp
```

The last command packages the Wasm file with its [manifest](../crates/honeyamp-plugin-sdk/examples/echo.json)
into `echo.hamp`. If you set `CARGO_TARGET_DIR`, replace `target/` in the path with that directory.
The packer never overwrites a file. Choose a new output name for each build.

[Install Echo](#install-echo) to try it. Its manifest requests no permissions.

```json
{
  "api": 1,
  "id": "example.echo",
  "name": "Echo",
  "version": "1.2.1",
  "author": "archhaze24",
  "author_link": "https://github.com/archhaze24",
  "runtime": "wasm",
  "license": "GPL-3.0-or-later",
  "repository": "https://github.com/archhaze24/honeyamp",
  "actions": {
    "hello": { "label": "Say hello", "description": "Show a message in the player." }
  },
  "provides": { "honeyamp.transport": "1.0.0" },
  "settings": {
    "case": {
      "label": "Letter case",
      "description": "Choose how the format method displays text.",
      "default": "Original",
      "kind": { "type": "choice", "options": ["Original", "Uppercase", "Lowercase"] }
    }
  }
}
```

Add an optional top-level `description` to tell listeners what the plugin does
in one line (up to 512 characters). Without it, Settings shows the features
listed in `provides` or the plugin's action labels. Omit `description` if you
support older players that reject unknown fields.

Both author fields are optional. Set `author` to a name (up to 128 characters).
Add `author_link` to make the name clickable in Settings and during installation.
In **Installed**, focus the plugin and press `a` to open the profile. This also works on the plugin page.
Use an HTTPS profile URL such as `https://github.com/archhaze24`. A link requires a name.
These fields are supplied by the plugin and do not verify the author's identity.

Echo also offers [album skipping](#change-how-the-player-skips-tracks). Remove the `provides`
field if your plugin won't handle Next and Previous.

### Start your own plugin

Run `cargo new --bin ../demo` in the honeyamp repository. This creates a sibling directory.
In `../demo/Cargo.toml`, add both lines under `[dependencies]`. If your checkout has a different name, adjust the path.

```toml
honeyamp-plugin-sdk = { path = "../honeyamp/crates/honeyamp-plugin-sdk" }
serde_json = "1"
```

Replace `../demo/src/main.rs` with [echo.rs](../crates/honeyamp-plugin-sdk/examples/echo.rs).
Copy [echo.json](../crates/honeyamp-plugin-sdk/examples/echo.json) to `../demo/demo.json`.
Set `id` to `example.demo` and `name` to `Demo`. Set your author and license. Remove `author_link`
and `repository` or replace them with your URLs. Run both commands in the honeyamp repository.

```sh
cargo build --manifest-path ../demo/Cargo.toml --target wasm32-unknown-unknown
cargo run --locked -p honeyamp-plugins --example pack -- ../demo/demo.json ../demo/target/wasm32-unknown-unknown/debug/demo.wasm demo.hamp
```

The [example](../crates/honeyamp-plugin-sdk/examples/echo.rs) uses
`honeyamp_plugin_sdk::export!(handle)` at the crate root. The handler takes a `Request` with
a method name and a JSON object in `params`. It returns `Result<Value, String>`.
The SDK turns `{"api":1,"method":"echo","params":{"id":7}}` into a call to the handler
and encodes its reply as `{"result":{"id":7}}`. An error becomes `{"error":"message"}`.
Each request and reply can be up to 1 MiB, including the envelope.

## Package format and approval

<details>
<summary>Optional test for the bundled Echo example</summary>

After building Echo for Wasm, compare its replies with those of the native executable.

```sh
cargo build --locked -p honeyamp-plugin-sdk --example echo
cargo test --locked -p honeyamp-plugins --test guest -- --ignored rust_guest_has_identical_native_and_wasm_results approved_packages_are_invoked_through_the_broker
```

</details>

Version 1 stores these fields in order.

| Field | Encoding |
| --- | --- |
| Header | ASCII `HAMP` followed by byte `0x01` |
| Manifest length | Unsigned 32-bit big-endian byte count |
| Manifest | UTF-8 JSON, up to 64 KiB |
| Payload | One Wasm module, one native executable or a bundle of native executables, up to 16 MiB total |

### Install Echo

From the repository root, run `cargo run --locked -p honeyamp -- echo.hamp`. Finish or skip
setup if it appears.

If the player is already running, drop `echo.hamp` on its main window. On macOS, you can
also open the file in Finder with honeyamp.app.
To choose the file manually, use Settings → Plugins → **Install from file…**.
Check that Echo says **Sandboxed** and review the permissions. Leave **Allow and enable**
checked and choose **Install** after five seconds.
To install without letting Echo run, clear the checkbox. [Enable Echo](#open-a-plugin) before testing it.
[See the package review and installation](https://archhaze24.github.io/honeyamp/journeys/#plugins/P27/focus).

Close Settings with the × button. Press `:`, type `Say hello` and press Enter.
With the player still running, open a second terminal in the repository and call Echo.

```sh
cargo run --locked -p honeyamp -- api plugins.call '{"id":"example.echo","method":"echo","params":{"id":7}}'
```

Look for `"result":{"id":7}` in the reply. In the rest of this guide, use
`cargo run --locked -p honeyamp -- api` in place of `honeyamp api` for a source build.
For your own crate, use your package filename, plugin ID and declared actions or methods.
For a music source, choose **Open service** on the plugin page and open an album.
For a local update, increase `version` and select the new file from any folder. Keep `id` unchanged.
Disabling a plugin clears approval. For updates, see [how to keep a saved account](#updating-a-plugin-with-a-saved-account).

The player labels `"runtime":"wasm"` as **Sandboxed**. Wasm modules must have no imports.
Each invocation gets a fresh instance with up to 32 MiB of linear memory and a limited execution budget.

The player labels `"runtime":"native"` as **External**. Such plugins must request `"native_code"`.
The executable runs as your user, outside the Wasm sandbox.
The SDK's `run` reads one JSON request from standard input and writes one reply to standard output.
Use [`run_session`](#jobs-and-services) for a task that needs several requests.
The permissions you approve in honeyamp cannot restrict direct file or network access.

To publish one package for several platforms, pass the manifest and the executable bytes
for each target to `honeyamp_plugins::Package::build_native_bundle`. For example,
`Package::build_native_bundle(&manifest, &[&linux, &mac_arm, &mac_intel])?` creates
one package from three builds. Use one Linux ELF, Windows PE or macOS Mach-O executable
per target. Honeyamp reads the CPU from each header and prefers an exact match
(x64, ARM64, x86, ARM or RISC-V 64). Split universal macOS binaries before bundling.
Honeyamp extracts the build for the current system before starting it.

## Plugin settings

Open **Settings → Plugins → Installed → Echo** and set **Letter case** to **Uppercase**.
With Echo enabled, run this command to get `"RAIN"` in the result.

```sh
honeyamp api plugins.call '{"id":"example.echo","method":"format","params":{"text":"Rain"}}'
```

The manifest can define up to 64 settings. Use lowercase keys such as `case` or `max-items`.
Each setting needs a label, a description, a default
and a kind. Use `{"type":"bool"}`, `{"type":"integer","min":1,"max":10}`,
`{"type":"string","max_length":80}` (up to 256 characters) or a choice of 2 to 64 distinct
strings as shown above. Settings are stored in plain text. Keep credentials out of them.

For a path, use `"kind":{"type":"string","max_length":256,"picker":"directory"}`
or set `picker` to `"file"`. Press `p` or click the folder button to choose and save one path.
Enter still edits the text. The picker grants no file access.
Wasm plugins receive the path as text and cannot open the file themselves.

Return `{"$call":{"method":"settings.get","params":{},"state":null}}` to
[read your plugin’s settings](#call-the-host) in `params.result`, including defaults.
Echo saves the input text in `state` and reads `params.result.case` on `resume`.
No permission is needed. Updates and rollbacks discard overrides for removed settings
and values outside the new limits. Uninstalling clears all overrides.

## Call the host

The player checks permissions for calls made by your plugin. It
reserves the top-level `$call` key in a handler's return value. For example, a plugin with
`"permissions":["player_read"]` can return this value inside `Ok`.

```json
{"$call":{"method":"player.state","params":{},"state":{"step":"read-title"}}}
```

On success honeyamp invokes the plugin again with method `resume`. Read the saved
`params.state` and the host reply in `params.result`. For this example, the title is in
`params.result.current.title` when a track is loaded. A failed call ends the invocation by default.
Set `"on_error":true` inside `$call` to receive `params.error` with `code` and `message` for a failed operation.
If the body of a successful `http.get`, `http.request` or `account.request` response exceeds 512 KiB,
the host discards it. On `response_too_large`, request a smaller page if possible. Otherwise return
`Err("Page too large".into())` from your Rust handler. When browsing, honeyamp uses the last failed
request to identify oversized pages, regardless of your error text. It suggests catalog search if
your [source descriptor](#music-sources) sets `"search":true`.
The [1 MiB limit on plugin messages](#build-the-echo-example) is separate.
Other codes include `stale_revision`, `not_found`, `quota_exceeded`, `sign_in_required`, `network_disabled`, `credential_store_unavailable` and `host_error`.
If the credential store is unavailable, suggest unlocking it and retrying. Failed permission checks still stop the call.
Nested calls and resumes normally share 16 plugin invocations. Each [smart playlist](#smart-playlists)
operation gets 256 instead. Both limits allow up to 8 plugins on the call stack.

| Permission | Methods accepted by the broker |
| --- | --- |
| `player_read` | `player.state`, `queue.list`, `events.read` for the `player` topic |
| `library_read` | `library.tracks`, `library.albums`, `events.read` for the `library` topic |
| `playback_control` | `playback.play`, `playback.pause`, `playback.toggle`, `playback.next`, `playback.previous`, `playback.command` |
| `history_read` | `history.read`, `history.counts` |
| `input` | `input.key` and `input.text` from a native job or service |
| `playlist_read` | `playlists.list`, `playlists.get`, `playlists.rule` for [smart playlists](#smart-playlists), `events.read` for the `playlists` topic |
| `playlist_write` | `playlists.create`, `playlists.rename`, `playlists.replace`, `playlists.splice`, `playlists.set_cover`, `playlists.delete`, `playlists.stage` for [smart playlists](#smart-playlists) |
| `{"network":"api.example.org"}` | `http.get` for that exact lowercase host. For the [account's](#account-sign-in) `api_host`, this also allows `account.request`. Music sources with playback can call `http.probe_audio` there. |
| `{"web_request":"api.example.org"}` | [Wasm GET and POST requests](plugin-web-requests.md#declare-access) via `http.request` with `network` for the same host |
| `{"session":[…]}` | [Sign-in fields](plugin-web-requests.md#declare-access) and `secrets.status`, `secrets.set` and `secrets.remove` |
| `read_session` | `secrets.get` for every field and token in this plugin's session |
| `{"audio_redirect":"cdn.example.org"}` | Follow audio redirects to direct subdomains such as `one.cdn.example.org` |

Every plugin in a call chain needs permission for the operation. For `http.get`, pass
`{"host":"api.example.org","path":"/tracks?q=night"}`. Enable network access in Settings.
The reply contains `text`, up to 512 KiB of UTF-8. Set `"include_status":true` to receive
`status` and, on HTTP 429, `retry_after_seconds` when available. Error bodies are withheld.
[Lyrics and artist photo lookups](#build-the-bundled-providers) have different response fields and limits.
By default, requests use public HTTPS addresses on
port 443, with no redirects, custom headers or cookies. A local API call has about six
seconds for host operations, including downloads.
For a home server, [configure one private address](configuration.md#network) for the plugin. This also covers artwork and audio streams.

To fetch a playlist cover in a plugin action, pass `{"host":"api.example.org","path":"/cover.jpg","base64":true}`
to `http.get`. This returns the response bytes (up to 512 KiB) encoded in `base64` instead of `text`.
Pass that string as `image` with the playlist's `id` and `revision` to [`playlists.set_cover`](api.md#playlists).
This requires both network access to the image host and `playlist_write`.
To look up the ID and revision with `playlists.list`, request `playlist_read` too.

Pass a [transport command](commands.md#playback) such as `{"command":"volume 30"}` to `playback.command`.
It accepts play, pause, play-pause, stop, track and album skips, volume, mute, seek, shuffle and repeat.
For counted plays, call `history.read` with `{"limit":100}` and pass the returned `next_cursor` as `cursor`
until it is null. For totals and last play times, call `history.counts` with up to 500 IDs in `track_ids`.
The `counts` array follows request order. Each row has `track_id`, `count` and `last_played_ms`
(Unix milliseconds). Unplayed tracks have count 0 and a null timestamp.

## Plugin data

Use `storage.set` with `{"area":"data","key":"last","value":42}`. Pass the same area and key
to `storage.get` for `value` and `revision`. A missing key returns null and revision 0. Pass
`if_revision` to `storage.set` or `storage.remove` to avoid overwriting a concurrent change.
`storage.list` takes just the area and returns `keys`.

Each plugin has separate `data` and `cache` areas per player profile. Each holds up to 1024 keys and 4 MiB,
with a 512 KiB limit per JSON value. Use `data` for preferences that apply to every account.
Use `cache` for temporary results. Signing in, signing out or losing access clears it.
Saving a new client ID or secret signs you out immediately. Cancelling sign-in without
changing those settings keeps the session and cache. So does a token refresh.
When the session changes, the host stops older jobs that try to access either storage area
with the error `account approval changed`.

To switch accounts, open Settings → Plugins → Installed, select the plugin, choose **Sign out**, then
**Sign in** with the other account. Both accounts share the saved queue and local playlists.
Use stable track IDs across accounts. Signing out pauses the stream, stops pending exports
and discards station cursors, cached likes and artwork. Files already saved stay in the library.
Pressing Play uses the new session. Seekable tracks resume at the saved position.

If your plugin switches accounts privately, honeyamp cannot detect the switch.
Leave `honeyamp.offline` out of `provides` in that case. The player can replay a saved copy
without calling your plugin. To support offline playback across accounts, use
[account sign-in](#account-sign-in) or a [web sign-in form](plugin-web-requests.md).
If you manage sign-in yourself, stop old jobs, clear private entries with `storage.list` and
`storage.remove`, and reject cursors from older sessions. A saved track ID carries no account
information. Check the current listener's access to the track on every `resolve`.

[Updates that keep access](#updating-a-plugin-with-a-saved-account) preserve both areas.
Adding `honeyamp.offline` changes `provides`, so a catalog update requires approval and a new sign-in.
Each plugin disabled by a missing dependency loses its sign-in, client credentials and account cache.
Restoring a version does not restore lost credentials or cache entries. Uninstalling clears both areas.
Keep secrets out of storage, settings and logs.

## Playback notifications

Add `"permissions":["player_events"]` to the manifest. After the user approves the plugin,
honeyamp calls `player.changed` when playback, the current queue entry, volume, mute,
speed, pitch, shuffle, repeat or the queue changes. The value in `request.params` is one event from
[`events.read`](api.md#watch-for-changes). Return `Ok(Value::Null)` when done.

This permission doesn't include track metadata. Add `player_read` to call
`player.state` or read recent events. With permission, a `player.changed` handler can read the queue, library and playlists
and call `http.get`. It cannot control playback, edit playlists, use the account or call
`http.request`, `http.probe_audio` or `secrets.*`.

To receive changes to the local catalog or local playlists, list the topics in the manifest.
Saving a service playlist for offline use does not count as a local playlist edit.

```json
{
  "permissions": ["player_events", "library_read", "playlist_read"],
  "subscriptions": ["library", "playlists"]
}
```

Keep `player_events` and the matching read permission for each topic. The player still calls
`player.changed`. Handle `library.changed` and `playlists.changed` the same way, with the same
restrictions. To poll a topic without subscribing, request only its read permission.

The player sends one call at a time per plugin. Within each topic it preserves the event order and
keeps up to 32 pending events. After an overflow the next event for that topic includes `missed_after`.
Pass that value as `after` and the topic name as `topic` in `events.read`. Process missed events
with a lower `seq` than the current one. Save the [`session` and `cursor`](api.md#watch-for-changes)
from each reply. If `gap` is true or the session differs from the previous reply, fetch the
current data for that topic instead of replaying events.
Delivery starts with the next change. Failed calls are logged to stderr and aren't retried.
Disabling the plugin discards pending events.

The player sends `library.changed` when it loads the scan results. Fetch the full
[`library.tracks`](api.md#playback-and-library) list on the first event and compare later lists
by `id`. A changed ID appears as a removal and an addition.

Other notifications can arrive during a scan. With `playlist_read`, handlers can call
[`playlists.list` and `playlists.get`](api.md#playlists) even if the scan finishes between calls.
Each call reads the current data. Check the playlist revision before combining pages.
If the user switches music sources while the handler runs, its next playlist request fails.

Notification handlers can use their own [plugin storage](#plugin-data) without extra permissions.
To test delivery, use `storage.set` to save the last `seq` for `library.changed` and `playlists.changed`.
Add an [action](#actions-and-shortcuts) named `counts` that reads both keys with `storage.get`
and returns the numbers in `message`, using zero for missing keys. Run `:plugin example.music counts`
with your plugin ID. Add a file to a Local folder, run `:rescan-library` and create a local playlist.
Run the action again. Both numbers should increase.

## Actions and shortcuts

The `actions` map in Echo’s manifest gives each action a key, a label and a description.
After enabling Echo, press `:`, type `Say hello` and press Enter. You can also run
`:plugin example.echo hello` or assign the command a [shortcut](configuration.md#keymap).
In the palette, `:echo hello` also works if `echo` uniquely identifies an enabled plugin and no other command uses the name.

To offer `:say-hello` in the palette, add `"command":"say-hello"` to the action before packing.
Start with a lowercase ASCII letter and use up to 48 lowercase letters, digits or hyphens.
The badge on the right shows the plugin name. If the name matches a built-in command or another enabled
action's short name, use the full command. Always use the full command for key bindings.

Type `:plugin ` with a trailing space to list enabled actions. The selected row shows
the full command. Open `:open-config`, add this binding under `[keymap.grid]` and run
`:reload-config`. Press `,` then `e` with the album grid focused.

```toml
[keymap.grid]
"<leader> e" = "plugin example.echo hello"
```

The player calls `action.run` with `{"action":"hello"}`. Return `{"message":"Hello!"}`
to show a notification in the main window.

## Jobs and services

Build [Counter](../crates/honeyamp-plugin-sdk/examples/counter.rs) from the repository root.
On Windows, append `.exe` to the executable path in the second command.

```sh
cargo build -p honeyamp-plugin-sdk --example counter
cargo run -p honeyamp-plugins --example pack -- crates/honeyamp-plugin-sdk/examples/counter.json target/debug/examples/counter counter.hamp
```

[Install and enable](#install-echo) `counter.hamp`. Run `:plugin example.counter count`.
Click the progress indicator or repeat the command to stop it. Right-click a local album and choose **Count selected files**.
Run `:plugin example.counter type` and focus a text field within two seconds to see the player type "rain".

In the [manifest](../crates/honeyamp-plugin-sdk/examples/counter.json), set an action's `mode` to
`job` for finite work or `service` to keep listening. For optional service startup, set `start_when`
to the name of a boolean setting. A true default starts the service when the user approves
and enables the plugin. Turning the setting off stops the service. Turning it back on starts it.
Repeating a running service's command or shortcut stops it until the next player launch,
unless you start it again or toggle the setting.
Use `honeyamp_plugin_sdk::run_session` to handle one JSON request and reply per line.

- `action.run` includes `params.action` and `params.context` with profile directories `data_dir`
  and `cache_dir`. With `library_read` and `"targets":["album","track"]`, the menu passes
  `context.selection` with `kind` and `tracks`, each with a local `id` and `path`.
- Return `{"progress":{"done":2,"total":8,"message":"Importing"},"next_ms":100}` to request
  `action.tick`. Delays range from 16 to 1000 ms. For a job waiting for input, omit `total`
  and send a short prompt, for example `{"progress":{"message":"Press a control"},"next_ms":50}`.
  Return `{"next_ms":50}` on subsequent ticks to keep waiting. A new prompt appears as a
  notification, even in full screen. Hover over the indicator to read it again before the next
  `progress` update or the end of the job.
  Each turn includes `focused` in the context.
  Check `context.network_allowed` before each network request. Native plugins must respect
  this preference themselves. Treat a missing flag on older players as offline.
  Compare `library_revision`, `playlist_revision` and `player_revision` across turns to detect changes.
  These require `library_read`, `playlist_read` and `player_events`, respectively.
- Native plugins can read controller events with a library such as SDL without the `input` permission.
  Request `input` to send keystrokes to honeyamp. Call
  `input.key` with `{"key":"right","shift":true}` or one character such as
  `{"text":"a"}`. Other modifiers are `control`, `alt` and `platform`. Check `accepted` before sending more.
  With `input`, ignore new presses and discard held keys and pending gestures while
  `context.input_blocked` is true. This includes
  loss of focus, permission and credential dialogs, and text composition. During ordinary
  navigation, both `input_blocked` and `editing` are false. Older players omit `input_blocked`.
  In that case, use `context.focused` and stop on rejection. Wait for a new press before retrying.
- If `context.controller_hints` is true, you can include a `controller` map in the parameters
  of `input.key` or `playback.command`. For example, `{"layout":"ps","enter":"a","escape":"b","g t":"rb"}`
  shows Cross for Enter, Circle for Escape and R1 for the next library tab. Use `xbox` for Xbox labels.
  Omit `controller` if `context.controller_hints` is missing or false.
  Use space-separated key names with modifiers in `cmd+ctrl+alt+shift+` order.
  Match the keys you send. For example, Gamepad's `app` sends `cmd+` on macOS and
  `alt+` elsewhere. Buttons are `a b x y start back lb rb lt rt ls rs` or `up down left right`.
  Use `ls` and `rs` for clicks on the left and right sticks.
  Prefix directions with `l-` or `r-` for sticks. Prefix a control with `with-` for Back or `hold-` for a long press.
  Send the current bindings on each press. The next keyboard press restores keyboard hints.
- Starting with honeyamp 0.6.0, check `context.controller_field_hints`. When true,
  include an `editing` object with every binding available in text fields.
  For example, this [host call](#call-the-host) sends Shift+Enter and shows LB for
  that shortcut in search and Start in the library.

  ```json
  {"$call":{"method":"input.key","params":{
    "key":"enter","shift":true,
    "controller":{"layout":"xbox","enter":"a","shift+enter":"start",
                  "editing":{"enter":"a","shift+enter":"lb"}}
  },"state":"key"}}
  ```

  In `resume`, `params.state` carries your label `"key"` and `params.result.accepted`
  tells you whether the player handled the key. These maps only control hints.
  Your plugin decides which actions to send when `context.editing` is true. For example,
  Gamepad blocks **Play selection** in a field but lets the user assign Shift+Enter
  explicitly. Choose one working button per binding in each map. Both maps use the
  same layout. In a binding, `cmd+` corresponds to
  `"platform":true`. An empty `editing` object hides all field shortcuts. Omit it to use
  the same bindings everywhere. If only `context.controller_hints` is true, send one
  map based on `context.editing`.
- To type into a specific field, wait for `context.editing` and send `input.text` with
  `{"focus_id":42,"text":"a"}`, using the current `context.focus_id`. Send one printable
  character per call. A successful reply includes `accepted:true` and a `replace_id`.
  To cycle through letters on a controller, include that ID in your next call to replace
  just the previous character. Omit it to insert. Stop on `accepted:false` or a change of
  focus. Moving the caret or editing the field invalidates the replacement.
- Omit `next_ms` to finish. Return a final `message` for the listener. A job with `library_read`
  can include `"rescan":true` to rescan configured folders. Each native reply must arrive within five seconds.
  On cancellation an idle process gets `action.cancel` and up to 150 ms to exit. Save checkpoints as you go.
  The player can terminate the plugin immediately during a call. Manage any subprocesses you launch.

### Interactive panels

Try [Stripes](../crates/honeyamp-plugin-sdk/examples/stripes.rs) in a native plugin. On Windows, append `.exe` to
the executable path in the second command.

```sh
cargo build -p honeyamp-plugin-sdk --example stripes
cargo run -p honeyamp-plugins --example pack -- crates/honeyamp-plugin-sdk/examples/stripes.json target/debug/examples/stripes stripes.hamp
```

[Install and enable](#install-echo) `stripes.hamp`. Run `:plugin example.stripes show`.
Each press of Space moves the white stripe one place. Hold Space to check that it moves only once.

For a native job, add `"panel"` alongside `"native_code"` in `permissions`.
Return `{"panel":{"width":320,"height":200},"next_ms":16}` to open a panel.
That reply alone opens an empty panel. To show an image immediately, call
`honeyamp_plugin_sdk::panel_frame(&pixels, &audio)` once just before returning the reply.
Do the same for each new frame and include the same dimensions every time.
Return just `{"next_ms":100}` to keep the last frame during a pause.
Each side can be 1 to 1024 pixels, with at most 524288 pixels in all.
The player scales the whole frame to fit the window and preserves its proportions.
Send RGB565 pixels in row order and up to 4410 interleaved stereo frames of signed 16-bit PCM
at 44100 Hz. Pass both buffers as byte slices (`&[u8]`) in little endian order. Together they must fit in 1 MiB.
Pass an empty audio slice for silence or for a frame that uses all 524288 pixels.

After the panel opens, `context.panel.keys` lists the keys held on each tick, for example
`["left","space"]`. A quick tap of Enter between ticks gives `["enter"]` on one tick and `[]` on the next.
Compare consecutive lists to detect presses and releases. Two taps between ticks give `["enter"]`,
`[]`, `["enter"]`, `[]` over four ticks. The player keeps up to four changes per key, dropping the oldest pair when full.

`context.focused` reports whether the main window is active. `context.panel.focused` also requires the
panel to have keyboard focus. Losing focus clears held keys. Keep requesting ticks but pause the
simulation while the panel lacks focus. Esc and the close button stop the job.

### External playback

To control another player, declare a native `service` with `playback_control` and omit
`start_when`. Start it from a user action. Connect to the device and read its state
before requesting control. Report its state in each reply until you stop, for example
`{"next_ms":100,"external":{"playing":false,"title":"Track","position_ms":0,"duration_ms":123000}}`.
The first `external` report in `action.run` requests control. Include `playing` and a
nonempty `title`. If no track is loaded, use the device name and set `playing` to false.
Honeyamp grants control on a later `action.tick` with
`context.external_control.command` set to `acquired`.
Wait for `play` or `play_item` to start a paused device. Idle ticks omit `external_control`.
Honeyamp pauses the local player and routes playback buttons and media keys to the service.

Include a stable track `id` in each `external` report while a track is loaded. Use the same ID as in
the service catalog. This lets honeyamp remember the lyrics source, timing and instrumental mark
for that track. Include `artist`, `title`, `album` and `duration_ms` for [lyrics lookup](playback.md#lyrics-from-lrclib).
Omit `id` when the device is idle. Without a track ID, honeyamp skips lyrics lookup.

When `context.external_modes` is true, report the controls the device supports in `external`.
Use `shuffle` (boolean), `repeat` (`off`, `all` or `one`) and `volume` (0 to 100).
Each control sends a command with the same name and value field, for example
`{"command":"volume","volume":35}`. Omit unsupported controls.

When `context.external_artwork` is true, the `external` report can include an HTTPS
`artwork_url` from an approved host, source IDs `album_id` and `artist_id` for navigation,
and up to 20 tracks in `upcoming`. Each track needs `id`, `title`, `artist`, `album` and
`duration_ms`. Its `artwork_url` is optional. Send the current track separately in
`external`. The queue panel shows it above the upcoming tracks.

To play selections from a music source, declare `honeyamp.music-source` 1.3 or later.
In `describe`, call `honeyamp_plugin_sdk::source::external_service(params, &mut descriptor, "device")`
with your service action ID. Omit `targets` on that service. Mark playable tracks with `"play":true`
only when the request includes `"external_service":true`.
Set `"open":true` and omit `play` for albums and playlists. Return their playable tracks on the detail page
so the listener can choose Play in the expanded grid. Choosing Play starts the service
if needed. After `acquired`, the next tick can include
`{"external_control":{"command":"play_item","kind":"track","id":"track:42"}}` in `context`.
Playing a closed tile sends its `kind` (`album` or `playlist`) and `id`.
Play in an expanded album sends the first playable track. Each playable row can carry its own
`event_context`, for example `album_42_3` for the fourth track of album 42.
Choose your own format and read it back from `context.external_control.event_context`.
Without a context, `play_item` can include `following`, up to 99 more track IDs
in playback order. After `acquired`, handle `{"command":"queue_item","kind":"track","id":"track:42"}`
to append one track without starting playback. External players cannot queue albums or insert tracks
with Play next. Selecting an artist opens the profile without starting the device.

If one of your service actions already controls playback, honeyamp sends new selections to that
action. It keeps the same device when the listener selects an item in the queue after changing
library tabs. [Service playlist edits](#edit-playlists-in-a-music-service) work independently of device playback.

Handle `play`, `pause`, `next`, `previous` and `seek` through the same field.
For `seek`, read the absolute position from `context.external_control.position_ms`.
Click × on the playback bar to send `stop`. Pause the device and return `{}` even if
`stop` comes right after `acquired`. The device may already be playing when the user connects.
The local queue stays paused.
If honeyamp quits before granting control, leave the device alone. Once it grants control,
honeyamp sends `acquired` before `stop`, even on immediate exit. It waits up to 500 ms on exit.
If the service times out, crashes or loses permission, the device may keep playing.

## Smart playlists

Build [Playlist Rules](../crates/honeyamp-plugin-sdk/examples/rules.rs) with the
[Shelf commands](#build-the-shelf-example), replacing `shelf` with `rules` throughout. Install and enable
`rules.hamp`. Select `example.rules` under Settings → Plugins → Installed → Smart playlists.
In Local, [create a smart playlist](browsing.md#playlists). The example saves up to 5000 matches.
The example refuses to overwrite a manually changed list. If you know the original tracks
and order, restore them and save the rule again. Otherwise, keep the edited list, open its
rule editor to note the conditions, then create a new smart playlist with those conditions.

Provide `honeyamp.playlist-rules` version `1.2.0` with `playlist_read` and `playlist_write`.
Add `library_read` to scan tracks. Handle `interface.call` and read the operation
from `params.method`. For `load`, `preview` and `save`, `params.params` contains the same operation
in `op`, plus `playlist_id` and `revision` (both null for new lists), `name` and `groups`.
Each group is an array of conditions such as `{"field":"artist","operator":"contains","value":"Sky"}`.
All conditions in any one group must match. Values are strings. Text fields (`artist`, `album`,
`title`, `genre`) support `contains`, `=` and `!=`. Numeric fields (`year`, `seconds`) support `=`, `!=`, `<` and `>`.

- `load` returns `groups`. For `preview`, return a `message` with the match count.
- Read your saved rule with `playlists.rule` and `{"id":7}`. The reply contains `value` and the
  playlist `revision` at the last rule save. Without a rule they are `null` and `0`.
- On `save` or `refresh`, send the complete desired list in one or more `playlists.stage`
  calls. Start with `{"offset":0,"items":[{"entry_id":12}]}` to keep entry 12.
  Use the returned `count` as the next offset. Each item uses the
  [playlist replacement format](api.md#playlists). The total limit is 10,000 entries and 4 MiB of batch parameters.
- Finish with a result such as `{"commit":{"count":1,"value":{"groups":[[]]}}}`.
  Use the total staged count and your own JSON rule data. For an empty list skip staging
  and set `count` to zero. The player checks the revision and saves everything in one
  transaction. Errors or cancellation before commit discard all batches.
- After a library change in Local, each managed list gets its own `refresh` with
  `op`, `playlist_id` and the current `revision`. Return `{}` to skip it. Each list has
  30 seconds and 256 calls including resumes. Switching libraries cancels pending work.
  Returning to Local schedules another refresh.

One provider owns each rule. Rules stay with playlists after uninstall and disappear when
you delete the playlist. Each rule can use 512 KiB, up to 4 MiB and 1,024 lists per provider.
Update the example in place without uninstalling it. After enabling Playlist Rules 1.2.0,
edit and save each existing smart playlist once to copy its rule from plugin storage.
To retry a failed refresh, open the named playlist’s rule editor and save again.
Other 1.1 providers keep their own storage, write lists directly and receive one `refresh`
with `{}` for all lists. They must adopt 1.2 to get atomic saves.

## Change how the player skips tracks

[Build](#build-the-echo-example) and [enable](#install-echo) Echo first.
Settings → Plugins shows **Next and previous** when a compatible plugin is enabled.
Select `example.echo`, then use `]` for the next album or `[` for the previous one.
Choose **Built-in** to return to individual tracks.

Echo provides version 1 of `honeyamp.transport`. For a single Next or Previous action
in the player, the selected plugin receives `interface.call` with these parameters.

```json
{"interface":"honeyamp.transport","method":"resolve","params":{"command":"next"}}
```

Return an object such as `{"command":"next-album"}`. The player accepts `next`,
`previous`, `next-album` and `previous-album`. The plugin can read its settings but
cannot call playback methods during this decision. If it fails, takes longer than
350 ms or is disabled, the original command runs. Commands from the terminal and JSON API bypass this choice.

## Call another plugin

A provider advertises an interface with `"provides":{"example.lookup":"1.0.0"}`.
Add these fields to the caller's manifest to request a compatible provider.

```json
{
  "requires": {"example.lookup": {"version": "^1.0", "provider": "example.index"}},
  "permissions": [{"interface": "example.lookup"}]
}
```

Omit `provider` to accept any matching plugin ID. Each required interface must resolve to
one enabled provider without creating a cycle. If more than one matches, choose a provider under Settings → Plugins or specify `provider` in the manifest. Set `"optional":true` alongside `version` to allow activation without a route.

Include `"interface":"example.lookup"` inside `$call` alongside `method` and `params`.
The provider receives method `interface.call` with all three fields in its `params`.
The caller receives the result through `resume`. A provider handling a call from another
plugin cannot use `account.request`, `http.request`, `http.probe_audio` or `secrets.*`.

## Music sources

[Open the plugin](#open-a-plugin), sign in if prompted and choose **Open service**.
To switch sources later, type `:source` or change **Music source** in Settings → Plugins → Installed.
For plugins that require your own Client ID, see [Account sign-in](#account-sign-in).

In `interface.call` examples below, `params` means `request.params["params"]`.

### Build the Shelf example

[Shelf](../crates/honeyamp-plugin-sdk/examples/shelf.rs) shows your local tracks and albums in separate tabs.
Shelf works offline. To run honeyamp from the checkout, follow the [build instructions](getting-started.md#install)
and run `cargo run --locked -p honeyamp` from the repository root. [Add a music folder](library.md#folders).
In another terminal at the same root, build Shelf in release mode so a full page fits within the Wasm instruction limit.

```sh
rustup target add wasm32-unknown-unknown
cargo build --release -p honeyamp-plugin-sdk --example shelf --target wasm32-unknown-unknown
cargo run -p honeyamp-plugins --example pack -- crates/honeyamp-plugin-sdk/examples/shelf.json target/wasm32-unknown-unknown/release/examples/shelf.wasm shelf.hamp
```

1. In **Settings → Plugins → Install from file…**, choose `shelf.hamp`. Check that it asks to read your library.
   Leave **Allow and enable** checked, choose **Install**, then **Open service**.
2. Run `:search`, type part of a track title and press Enter. Use `j` and `k` to select a result.
   Enter replaces the queue with that track. To keep the queue, press `i` to play it next or `a` to append it.
3. Press Esc to leave the search results. Right-click a track and choose **Bookmark in Shelf**.
   Open **Bookmark** to see the track.
   Open **Albums** and bookmark an album. Return to **Bookmark**. The album replaces the track.
4. Type `:source`, choose **Local library** and press Enter. Your music keeps playing.
   The player remembers your choice on the next launch.

### Handle an action on a track or album

In the [manifest](../crates/honeyamp-plugin-sdk/examples/shelf.json), add `"targets":["item"]` to an action and omit `mode`.
In `action.run`, read the action ID from `request.params["action"]`, for example `"bookmark"`.
`request.params["context"]["selection"]` holds the item without the artwork URL,
for example `{"kind":"album","id":"a1","title":"Rain","open":true,"play":false,"subtitle":null,"duration_ms":null}`.
The same action works from the palette, a shortcut or the item's menu.

Shelf saves the item with [`storage.set`](#plugin-data) under `{"area":"data","key":"bookmark"}`.
When the write succeeds, Shelf returns `{"message":"Bookmark saved.","refresh_tabs":["bookmark"]}`.
On `browse` for `tab: "bookmark"`, Shelf calls `storage.get` with the same area and key.
It returns the saved row in `items`, or `{"items":[]}` if there's no bookmark.

Since honeyamp 0.5.0, an item action can return `refresh_tabs` with up to 12 tab IDs from `describe`.
The player refreshes the open list immediately unless the user is searching or filling out a form.
It reloads other affected tabs on the next visit. Older players ignore this field.

With `honeyamp.music-source` 1.2 or later, check for `params.item_actions: true` on `browse`, `search`,
`detail` and `submit` before adding `"actions":["like"]` to an item.
If the flag is absent, omit `actions`, even on cached pages.
Omitting it allows all declared item actions. An empty array allows none. Unknown IDs grant no access.
Always check eligibility in `action.run`, since older players cannot filter actions.
When `context.selection.actions` is present, a successful `action.run` can return
`{"item_state":{"liked":true,"actions":["unlike"]}}` to update that item's menu and heart.
For a heart, include `like` in the item's actions when the status is unknown or false, and `unlike` when `liked` is true.
If a lookup fails, omit `liked`. When the page opens, honeyamp can reuse a known value for a subject and rows with the same kind and ID. An explicit `false` means the item has no like.

### Choose actions in search

Declare `"honeyamp.music-source":"1.3.0"` under `provides` in the manifest.
If the player sends `params.search_actions: true` in `describe`, add these fields to your reply.

```json
{
  "search": true,
  "search_actions": [
    {"kind":"artist","primary":"open","secondary":"play"},
    {"kind":"track","secondary":{"item":"bookmark"}}
  ]
}
```

Return the artist with `"open":true`. Enter opens their profile.
If your plugin provides `honeyamp.playback` and honeyamp handles playback, the alternate
shortcut plays every track with `play: true` on the first `detail` page, in order.
Include those tracks in `items`. An external player cannot play an artist, so only Open appears.
On a track the alternate shortcut runs the [bookmark action](#handle-an-action-on-a-track-or-album).
Both search popups use the listener's [bindings](keyboard.md#the-search-popup).
A click or a numbered shortcut runs the primary action. Hold Option on Mac or Ctrl on Windows and Linux and press a digit.

Use one rule per kind. Set either action or give both distinct values.
Choose `"open"`, `"play"` or an item action declared by this plugin.
An omitted or unavailable action keeps the [default for that result](search.md#music-service-results).
If both shortcuts resolve to Open, both open the page and the footer shows Open once.
A rule never changes the separate queue or open shortcuts.
A [station](#radio-queues) appears in a search popup only if its primary action is an item action
that the plugin declares and the result allows. For example, use `{"kind":"station","primary":{"item":"visit"}}`
and include `"actions":["visit"]` on the station. The popup runs `visit` without starting a radio queue.

For a track with only [a browser link](#open-a-link), add `visit` alongside your other manifest actions.

```json
{
  "actions": {
    "visit": {"label":"Visit","description":"Open the track in your browser.","targets":["item"]}
  }
}
```

Add `{"open_url":"music.example.org"}` to `permissions`. When `action.run` receives `visit`,
read the track ID from `request.params["context"]["selection"]["id"]`. For track `a`,
return `{"open_url":"https://music.example.org/song/a"}`.
Set `{"kind":"track","primary":{"item":"visit"}}` in `search_actions` and omit `open` and `play` on the track.
Both popups show the label for `visit` on Enter. The alternate shortcut has no action.
Players without `search_actions` skip this result. The link still works in a tab's item menu.

If the search request includes `params.item_actions: true`, try this reply.

```json
{"items":[
  {"kind":"track","id":"a","title":"Rain","actions":["visit"]},
  {"kind":"track","id":"b","title":"Rainbow","actions":["visit"]},
  {"kind":"track","id":"c","title":"Rainfall","actions":[]}
]}
```

[Build and install](#build-the-shelf-example) your plugin and open its service.
Run `:search-popup` and type `rain`. Repeat with the [desktop shortcut](search.md#search).
Only Rain and Rainbow appear. A secondary action alone cannot make a track appear.
The service's own `:search` page does not use these rules.
With source 1.3, honeyamp sends `params.item_actions` on search requests. If a player omits
that flag, omit `actions`. This allows all declared item actions. In `action.run`, reject
an ineligible selection with an error such as `Err("No link for this track.".into())`.

The SDK's `search_actions::Overrides::apply` checks `params.search_actions` and adds the rules.
To test the fallback, restore the `bookmark` rule above. When `params.item_actions` is true, return one track with
`"actions":["bookmark"]` and another with `"actions":[]`. Set `open` and `play` to true on both.
[Build and install](#build-the-shelf-example) your updated package. Compare the tracks' [search menus](search.md#music-service-results).
The second offers Open track instead of Bookmark when honeyamp handles playback.

### Edit playlists in a music service

Honeyamp 0.5.0 adds a [playlist picker and removal dialog](browsing.md#edit-a-playlist-in-a-music-service)
for `honeyamp.music-source` 1.3. The plugin reads and edits its own service through its existing network
permissions. When `playlist_edit.add` is true, **Add to playlist…** and `P` open your service's
picker. Otherwise honeyamp hides both on that track. `playlist_write` and `playlists.splice` apply
only to playlists stored on the computer.

On `browse`, `search` and `detail`, check for `params.playlist_edits: true`, including on later pages.
If absent, omit `playlist_edit`. Set `add` on tracks the listener can add. Offer `remove` only inside a
writable playlist's `detail` response. Here the track is the ninth entry at revision 6.

```json
{
  "kind": "track", "id": "t7", "title": "Rain", "play": true,
  "playlist_edit": {
    "add": true,
    "remove": {"playlist": "42:p9", "title": "Morning", "entry": "6:8"}
  }
}
```

`playlist` must match the requested `detail` ID. Use a unique entry ID or a revision and absolute
position for `entry`. Count unavailable rows too. A track ID alone cannot distinguish duplicates.
If IDs are unique only within an account, include a non-secret account ID in every playlist ID.
For example, reject edits to `42:p9` unless the active account is still `42`.
Keep credentials and URLs out of `playlist` and `entry`. Each can hold up to 256 characters.
The player keeps `playlist_edit` on the page and omits it from the queue, local playlists and `action.run`.

The player can fill in the rest of a liked tracks list from cached titles. To offer **Add** on those rows,
check for both `params.playlist_edits` and `params.playlist_add_for_queue_ids` on the first `browse` request.
Return `"playlist_add_for_queue_ids":true` alongside `"liked_collection":true` and the complete `queue_ids`
only if every playable ID can be added. Keep setting `playlist_edit` on the tracks you return.
In Rust, call `source::playlist::offer_add_for_queue_ids(params, &mut page)` after setting `queue_ids`.
The player never saves permission to edit a playlist in the disk cache. Removal always needs a specific entry.

For **Recently played**, the player supplies the rows. If `describe` receives
`params.playlist_add_for_recent: true`, return `"playlist_add_for_recent":true` only if you can add
tracks by ID from this account's listening history. The track may have no album ID.
In Rust, call `source::playlist::offer_add_for_recent(params, &mut descriptor)`.
Check the account and destination on each edit. History never grants removal.

Handle two `interface.call` methods. Both receive the selected track in `params.selection` without
`playlist_edit`. They can also receive `params.locale`.

1. `playlist_choices` reads the current account's writable playlists. Return up to 100 per page.
   For example, return `{"items":[{"id":"42:p9","title":"Morning","subtitle":"12 tracks"}],"next_cursor":"2"}`.
   **Load more playlists** sends the token in `params.cursor`. Omit `next_cursor` on the last page.
   Use distinct IDs across pages. Limits in characters are 256 for IDs, 512 for titles, 128 for optional
   subtitles and 1024 for cursors. Return `{"items":[]}` if there are no choices.
   If a read fails, return a plugin error such as `Err("Cannot load playlists".into())` in Rust.
   The picker shows **Retry** and keeps any choices already loaded.
2. `playlist_edit` runs after the listener picks a destination or confirms removal.
   For `params.op: "add"`, append to `params.playlist`. For `"remove"`, remove only
   `params.entry` from `params.playlist`. Check the account, write access and current entry before writing.
   Return `{"ok":true}` on success or `{"ok":false,"error":"changed"}` if the list changed.
   Other errors are `not_allowed` for denied access, `unavailable` for a failed edit and `uncertain`
   if the service might have accepted it. Never replay a write after losing the reply.

In Rust, use [`source::playlist`](../crates/honeyamp-plugin-sdk/src/source/playlist.rs).
Call `offer_add` and `offer_remove` while building rows. Match `command(&request)` before routing other
source calls. Return `choices` for `Command::Choices` and `edited` for `Command::Add` or `Command::Remove`.

### Describe a source and its pages

Declare one `honeyamp.music-source` version under `provides`. Hosts that support music sources
accept stable 1.x versions of this interface. A single package can declare `1.3.0` and check
the request flags to work on hosts with fewer features.
Ignore unrecognized request flags. If you reuse a `describe` reply, remove fields the current
player did not request. Call `source::track_radio` and `search_actions::Overrides::apply`
on each request if you use those features.
Starting with `1.1.0`, the player supplies the interface language in
`params.locale` (for example, `"ru"`) for `describe`, `browse`, `detail`, `search` and `submit`.
Older players that accept version 1.x omit this field. Use a default language in that case. Version `1.0.0` receives no locale.

Use `honeyamp_plugin_sdk::source::Navigation::apply` with the request parameters and your `describe` reply to add roles, playlist links, the collection query and release separator when supported.
For translated plugin names, actions and settings, add a top-level `translations` object to the manifest.
For example, `"translations":{"fr":{"name":"Orbite","actions":{"login":"Connexion"},"settings":{"start":{"label":"Accueil","options":{"recent":"Récents"}}}}}` uses the existing action ID, setting ID and option value. Missing translations use the original text.

Version `1.3.0` enables navigation and the `collection_query` and `collection_tracks` flags. Check each request flag before returning the corresponding fields, including on cached pages.

- When `describe` receives `params.links: true`, you can move secondary tabs into page links. On `browse` or `detail` with that flag, the page can include up to eight `links` such as `[{"id":"songs:42","title":"All tracks"}]`. Each link on the page needs a distinct ID. Selecting it calls `detail` with that ID. The same flag enables a page `heading` with a required `title` and optional `subtitle` and `artwork`.
- On `search` with `params.links: true`, you can group results into sections. Give each link the title of its section to show **Show All** beside it. Selecting a link calls `detail` with its ID only. Link IDs allow 256 characters. For longer queries (up to 512 characters), use a short ID that lets your plugin recover the query. Omit `categories` when returning links.
- With `params.roles: true`, map navigation roles to your tab IDs in `describe`, for example `"roles":{"home":"start","favorites":"stars","discover":"mixes"}`. These open with `g o`, `g f` and `g u`. The roles `albums`, `artists` and `playlists` connect the corresponding library shortcuts. With links enabled, set `saved_playlists_link` to the detail link ID for saved playlists to append them below your own playlist grid. The grid must contain only playlists and have no sections. Otherwise the link stays separate. The SDK builds this grid with `Page::playlist_grid(items, Some(("saved", "Saved playlists")), None)` when the saved link ID is `saved`. If a detail link also opens that grid, set `playlists_detail` to its ID.
- On `describe` with `params.collection_query: true`, return `"search":true,"collection_query":"saved"` to load saved items in the search popup. Reserve a distinct string for this query. A listener typing the same text also triggers it. On `search`, read `params.query` and return paged items for local filtering. Set `on_error` on the `account.request` call and return an empty page for `params.error.code` of `sign_in_required` on `resume`. Handle the same error when browsing saved tracks.
- If the player also sends `params.collection_tracks: true`, you can add `"collection_tracks":"likes"` to `roles`, where `likes` is the ID of your saved tracks tab. Omit those tracks from `collection_query` results. The popup browses that tab separately and can reuse its index if you supply `queue_ids` and `liked_collection` on the first page. Without IDs or when a new ID is missing from the index, the player loads more pages. The index lasts up to 24 hours. To test it, add a track on another device and reopen search once the service returns fresh IDs. Without the flag, include tracks in the query results. The SDK handles both cases with `nav.apply_with_tracks(params, &mut descriptor, "likes", "other")` when `nav.collection_query` names the full query and `other` selects everything except tracks.
- With `params.release_separator: true`, return `"release_separator":":"` to open an album on its artist's page. Use a single line of up to 16 characters with at least one nonspace character. The player joins the stream's `artist_id` and `album_id` with your separator and calls `detail` with the result. Include the album on the first page so the player can select it.
- On `search` with `params.categories: true`, you can return up to eight categories with distinct prefixes and the selected prefix, even for an empty result. For example, return `{"categories":[{"title":"Tracks","prefix":"track:"},{"title":"Albums","prefix":"album:"}],"selected_category":"track:","items":[]}`. Choosing Albums for `rain` sends `album:rain`. Switching back sends `track:rain`. Both start without a cursor. Keep navigation out of `items`.
- On `detail` with `params.subject: true`, a page with a heading can also include a `subject`. Pass the item you opened, with the same ID as the request. Only tracks can be playable subjects. The first entry in its `actions` appears above the tracks. Right-click the heading to see all its actions.
- With `params.explicit: true`, set `explicit` to true on tracks marked as explicit by the service.
- To load album track lists in advance, set `prefetch_albums: true` on a browse or detail page.
  During prefetch, `account.request` allows GET only. If album details need `http.request`,
  `http.probe_audio` or `secrets.*`, omit this flag and load them when the user opens the album.
- The player handles `gh` (Recently played) for all streaming sources. Playback must start before a track appears. The list keeps up to 100 distinct tracks locally. It survives source switches, restarts and token refreshes. [Signing out or signing in](#plugin-data) through honeyamp starts a new list, even for the same account.
- Only pages that start with a [radio station](#radio-queues) can also show up to five recent tracks under it. Return a translated `recent_title` at the top level of the first `browse` reply. No role or flag is required. Omit `next_cursor`. Put the station alone in the first section at index 0. If there is a second section, start it at index 1.
- With `params.action_labels: true`, supply localized labels for declared item actions in the page, for example `"action_labels":{"like":"Me gusta"}`.
- On `browse`, `detail` or `search` with `params.likes: true`, you can ask the service for the user's favorites to fill in missing `liked` values. The player sends this hint after a successful sign-in or authenticated request. Check account access on every request.
- On `browse` or `detail` with `params.liked_collection: true`, return `"liked_collection":true` for a page of favorites. Its tiles show hearts only on hover or keyboard focus. Keep each item's `liked` and `actions` fields.
- With `params.liked_sections: true`, set `"liked_collection":true` on individual sections of favorites, such as liked albums on a home page. Other sections keep their usual heart indicators.
- When `params.rank` is true, add a positive integer `rank` to each chart item. Keep the chart positions across pages.
- With `params.queue_metadata: true`, a playable track can include `queue_metadata` with the same fields as the `stream` object in a playback metadata reply. This saves a second lookup when queuing a list. Never include a playback URL.
- Only send `queue_ids` if the initial `browse` includes `params.queue_ids: true`. For a list of liked tracks you can return `"liked_collection":true,"queue_ids":["t1","t2","t3"]`. List every track ID in playback order, including repeats, even if only the first page has metadata. Omit the list on later pages, when incomplete or above 10,000 entries. Keep IDs stable across requests and distinct for different editions.
- With `params.release_metadata: true`, you can include positive integers `year`, `disc` and `number` in a track's `queue_metadata` or playback `stream`. Keep the selected edition when resolving its ID.
- When `params.buffered_audio` is true, you can [buffer a finite track](#tracks-without-byte-ranges) that the service delivers in one response.
- With `params.download_metadata: true` (source 1.3 or playback 1.2 and later, including `resolve`), you can add `album_artist` and `genre` to `queue_metadata` or `stream`. Each accepts one line of up to 512 characters. Honeyamp writes these MP3 tags and groups downloads by album artist, falling back to the track artist.

Handle `interface.call` with these methods. You can [try them from the command line](api.md#music-sources).

- `describe` returns a name, one to twelve tabs with unique IDs, and a boolean indicating search support.
  The first tab opens by default. The player remembers the last tab and position. If your plugin offers a start tab
  setting, move the chosen tab to the front. A change to the first tab overrides the remembered tab.
  Shelf returns the following tabs.

  ```json
  {
    "name": "Shelf", "icon": "disc", "search": true,
    "tabs": [
      {"id": "tracks", "title": "Tracks"},
      {"id": "albums", "title": "Albums"},
      {"id": "bookmark", "title": "Bookmark"}
    ]
  }
  ```

- `browse` receives a tab ID in `tab`, `search` receives a `query` and `detail` receives an item ID in `id`.
  Each returns up to 100 items, for example `{"items":[{"kind":"album","id":"a1","title":"Rain","open":true}]}`.
  Set `open` to let the user request details. Include a string `next_cursor` for another page.
  The player requests more items as the listener approaches the end. Each request includes the previous
  `next_cursor` in `cursor`. On the last page, omit `next_cursor` or set it to `null`.
  Use `"layout":"grid"` on the page for cards. Each item can include an HTTPS `artwork` URL
  for a JPEG or PNG up to 2 MiB. Request network permission for the exact image host.
- For a [standalone track list](browsing.md#track-lists-in-music-services), you can suggest compact columns.
  With `honeyamp.music-source` 1.3.0, check `params.track_columns` on `browse`, `detail` and
  `search`. If true, return `"track_columns":true` on the page. Otherwise omit the field.
  Older hosts omit the flag and show one column. The host asks only on the first page and
  keeps that choice when loading more tracks. The listener can override it for this service.

  Put only tracks in `items`, in playback order including repeats. On `browse` and `detail`
  with `params.links: true`, you can include a heading. Omit it on `search`.
  The hint has no effect on grids, pages with sections or album pages. On an album page,
  include an album `subject` or give the tracks an `album_id` that matches the requested ID.

  ```rust
  let params = &request.params["params"];
  let mut page = source::Page::rows(items);
  page.track_columns(params);
  page.finish(next_cursor)
  ```
- For an album or playlist in a grid, return tracks in playing order from `detail`.
  Optional `disc` and `number` start at 1. Use `artist_id` and `album_id` for IDs accepted by
  `detail`. Set `liked` to report the current state. Use an item action to change it.
- To group results, add `sections` to a page. For example, with four albums followed by tracks,
  use `[{"title":"Albums","start":0,"layout":"grid"},{"title":"Tracks","start":4,"layout":"rows"}]`.
  Use up to 12 sections. Start at index 0 and increase the index for each section on the page.
  The Rust SDK provides `source::Page::section` and `source::Page::finish` to build these pages.
- For a form, return `{"items":[],"form":{"id":"find","title":"Find music","fields":[{"id":"artist","label":"Artist"}],"submit":"Find"}}`
  or use the SDK's `source::form`. Use one to six text fields with unique IDs. Enter moves to the next field
  or submits the last one. Tab on the last field and Shift+Tab on the first select the submit button.
  If you scroll the selected button or field out of view, Enter brings it back first.
  Handle `submit` with parameters such as `{"id":"find","fields":{"artist":"Cloud"}}`
  and return a page. Use [account sign-in](#account-sign-in) for credentials.
- To play tracks, also provide `honeyamp.playback` version `1.0.0`, `1.1.0` or `1.2.0` in the same plugin.
  Set `play: true` on a `track` item. When the user selects it, `resolve` receives its `id`.
  For a local file, return `{"track_key":"…"}` with an ID from `library.tracks`. The player checks that the track still exists.

### Lay out a service page

For a tab or an artist profile, build the usual page with `items` and `sections`.
With `honeyamp.music-source` 1.3.0, check `params.components` on the first `browse` or `detail` request.
If true, you can add a `components` array to a tab or an artist profile.
Other detail pages, including albums and playlists, use the ordinary layout even when the flag is true.

```json
{
  "items": [
    {"kind":"album","id":"a1","title":"Rain","open":true},
    {"kind":"album","id":"a2","title":"Mist","open":true},
    {"kind":"album","id":"a3","title":"Sun","open":true},
    {"kind":"artist","id":"sky","title":"Sky","open":true}
  ],
  "sections": [
    {"title":"New releases","start":0,"layout":"grid"},
    {"title":"Artists","start":3,"layout":"rows"}
  ],
  "components": [
    {"type":"grid","id":"releases","columns":3,
     "items":[{"kind":"album","id":"a1"},{"kind":"album","id":"a2"},{"kind":"album","id":"a3"}],
     "style":{"accent":[106,189,240],"size":"compact","motion":"fade"}},
    {"type":"rows","id":"artists","items":[{"kind":"artist","id":"sky"}]}
  ]
}
```

For an artist profile with `params.links`, add `"heading":{"title":"Sky"}`. If `params.subject` is also true,
add `"subject":{"kind":"artist","id":"sky","title":"Sky"}` with the requested artist ID.
Send `components` on that profile only when all three flags are true.

Give each component a stable ID unique on the page. Use 1 to 64 ASCII letters, digits, underscores or hyphens.
Honeyamp uses it to restore selection. List one `grid` or `rows` component per section.
Match its layout and repeat the kind and ID of every item in order, including duplicates.
Keep playback and available actions on the original items.

- If the page has a heading, you can put `{"type":"heading","id":"title"}` first to style it.
- Before the sections, you can show one notice such as `{"type":"notice","id":"sync","state":"partial","text":"Still loading albums"}`. Use a single line of up to 256 characters. For an empty page use `"state":"empty"` with `"items":[]` on the page and omit sections.
- On a grid, request 1 to 12 columns. On grids, rows and headings, `style` accepts an RGB accent, a size of `compact`, `regular` or `large`, and motion of `fade` or `none`. Honeyamp adjusts contrast and column count, handles focus and respects zoom and Reduce Motion.

Omit components on forms, search results and subsequent pages.
In Rust, call `page::Composition::apply` after `source::Page::finish` to check the page and the request flag.

### Open a link

Add `{"open_url":"music.example.org"}` to `permissions`. When the listener chooses
an action on a source item, return `{"open_url":"https://music.example.org/song/42"}`
to open the link in the browser. Use HTTPS and the exact host with no port or credentials. The browser has its own network settings.
This leaves the playback queue unchanged.

### Playlist metadata

With `honeyamp.playback` version `1.1.0` or `1.2.0` in `provides`, implement both `resolve` and `metadata`.
When a listener opens or plays a saved playlist, honeyamp can request missing details for up to
100 distinct IDs at once. To restore artwork in the queue, honeyamp also requests metadata
for visible tracks, even when they don't support seeking. Version `1.0.0` receives individual
`resolve` calls instead. The player skips that lookup for artwork on streams that can't seek.

For `interface.call` with `{"interface":"honeyamp.playback","method":"metadata","params":{"ids":["a","b","c"]}}`,
return an array in the same order. Each item is a local track key, stream details without a URL,
or `null` for an unavailable track.

```json
[
  {"track_key":"h:0123456789abcdef0123456789abcdef"},
  {"stream":{"title":"Rain","artist":"Cloud","album":"Sky","duration_ms":182000,"extension":"flac"}},
  null
]
```

With playback 1.2, `params.known_liked: true` means honeyamp is extending the current
session's favorites queue. Restored tracks and saved playlists do not get this hint.
When `params.stream_details` and `params.item_actions` are also true, you can set `liked` and offer
`unlike` without fetching the list again.

The player restores duplicate rows. It calls `resolve` when it needs a stream URL.
If any requested row is unavailable, playback leaves the current queue intact.

### Stream a track

Turn on network access in Settings → Network and enable the provider in Settings → Plugins.
Request permission for the audio file's exact host in the manifest, for example
`"permissions":[{"network":"audio.example.org"}]`. Return all six fields in `resolve`. Use nonempty names and a positive duration in milliseconds.

```json
{"stream":{"url":"https://audio.example.org/42.flac","title":"Rain","artist":"Cloud","album":"Sky","duration_ms":182000,"extension":"flac"}}
```

When a track has no playable version, return `{"unavailable":true}` from `resolve`. A collection export skips that entry. Report network, sign-in and permission failures as errors so the export stops. For a missing row in `metadata`, use `null` instead.

Playback 1.2 adds `params.stream_details` to `resolve` and `metadata`. Radio 1.1 sends the same flag in `next`.
When true, you can include `artwork`, `artist_id`, `album_id` and a positive `bitrate_kbps` in each `stream`.
Use an HTTPS image URL on an approved host and IDs that your `detail` method accepts.
For an unknown like status, omit `liked` and offer `"actions":["like"]` if allowed.
When `params.item_actions` is also true and the status is known, include `"liked":false,"actions":["like"]` for a track
the listener can like, or `"liked":true,"actions":["unlike"]` for one they already like.
Declare both actions in the manifest and return `item_state` after the service confirms a change.

Use a stable track ID. The player can call `resolve` again when it opens a track, even after the
listener switches sources. If a byte range request returns HTTP 403 or 410, the player asks for a fresh URL
and retries that range once. Keep the same audio file and strong ETag. The resolver can use
`http.get`, read-only `account.request`, `http.probe_audio` and approved [Wasm web requests and session methods](plugin-web-requests.md).
The queue and playlists store the ID and display metadata. The player omits the URL from
saved sessions and `source.resolve` replies. Keep credentials out of IDs and display fields.

Serve the file over HTTPS. Audio requests can follow up to three redirects to absolute
HTTPS URLs. Declare the original host with `network`. For each destination, use an exact
`network` permission or, for rotating servers, `{"audio_redirect":"cdn.example.org"}`.
This allows one label before the domain, such as `one.cdn.example.org`. It grants no
direct requests, artwork downloads or access to private addresses. When following an audio
redirect, honeyamp sends a new request without forwarding cookies or authorization headers.
The player reuses the final URL while the track is open. Each byte range must return HTTP 206 with
`Content-Range` and `Content-Length`. For files larger than 256 KiB, return a strong ETag
(the same quoted identifier for every range of that file) and honor `If-Match`. Supported
extensions are `mp3`, `flac`, `ogg`, `opus`, `wav`, `m4a` and `aac`. Live broadcasts,
encrypted streams and playback through a service’s own SDK are unsupported.

### Tracks without byte ranges

If the server can send the whole track in one HTTP 200 response, choose a mode before adding it
to the queue. The decoder must be able to start playing without reading the end of the file first. The response can omit `Content-Length`.
Use the same mode for `queue_metadata`, [playlist metadata](#playlist-metadata), radio `next` and `resolve`.
When `params.queue_metadata` is true in `browse`, `detail` or `search`, you can attach the track
fields directly to an item as `"queue_metadata":{"title":"Rain",...}`, without a `stream` wrapper or URL.
Otherwise leave out `queue_metadata`. The player requests metadata separately.
A failed range request never switches modes automatically.

* For a server with reliable ranges, omit both flags.
* For a single GET, set `"buffered":true` if `params.buffered_audio` is true.
  Otherwise set `"sequential":true` to play and pause without seeking.
* If the service forbids listener seeks, always use `"sequential":true`.
  This also disables seeking when the listener plays the saved track in **Offline**.

For example, return this from `resolve` on a player that supports buffering.

```json
{"stream":{"url":"https://audio.example.org/42.mp3","title":"Rain","artist":"Cloud","album":"Sky","duration_ms":182000,"extension":"mp3","buffered":true}}
```

In the manifest's `provides`, set
`"honeyamp.playback":"1.2.0"` for `metadata` and `resolve`. Add `"honeyamp.music-source":"1.3.0"`
for inline queue metadata. If you also offer radio, use `"honeyamp.radio":"1.1.0"` for `next`.
The player sends `params.buffered_audio: true` on those calls.
A track queued as sequential stays sequential even if `resolve` now offers buffering.
This also covers queues saved before an upgrade and tracks added by radio 1.0.

In a unit test, call your handler with a `resolve` request that omits `buffered_audio`. Expect
`"sequential":true` without `buffered` for a file that needs a single GET. The
[Web Music tests](plugin-web-requests.md#run-the-web-music-example)
cover both replies. To check a file, serve it as one slow HTTP 200 response and confirm that
playback starts before the transfer ends.
If you need to [probe the URL](plugin-web-requests.md#check-whether-audio-supports-seeking)
to choose a mode, do so before returning the track's metadata. With playback 1.0 you can
omit `queue_metadata` and probe in `resolve` for each track.

With buffering, the listener can [seek in the loaded audio](playback.md#the-seek-bar-and-the-spectrum).
The player keeps up to 64 MiB per track in memory. A larger `Content-Length` disables seeking.
With no length, seeking stops when the response crosses that limit. The track keeps playing.
**Analyse full streamed tracks** in Settings → Network can read ahead on the same connection
to draw the waveform. This requires an enabled audio cache and a response that allows storage.
Test with `Cache-Control: private, max-age=300` for five minutes of reuse or
`Cache-Control: no-store` for playback only. With storage disabled, the listener can still
rewind the current track in memory.

On replay the player first checks for a [valid offline copy](#allow-offline-playback).
If it needs a stream, it calls `resolve` again. It can reuse a complete cached response for the
same plugin build, account session, track, format and URL. A new URL starts a fresh GET.
Only range requests retry HTTP 403 or 410. Without offline access, the HTTP cache respects
the server's restrictions and expires within 24 hours.

### Export MP3 files

To let listeners copy MP3s and save them in their music folder, declare both the music source and
playback interfaces. Add `"mp3_export_folder":"Orbit Music"` at the top level of the manifest,
alongside `provides`. For a music folder named `Music`, this puts downloads under `Music/Orbit Music/Artist/Album/`.

Use one folder name of up to 80 ASCII letters, digits, spaces, underscores or hyphens.
Avoid leading or trailing spaces and reserved names such as `AUX`, `CON`, `NUL`, `PRN`,
`COM1` through `COM9` and `LPT1` through `LPT9`.

The manifest enables export for the whole source. Playback and export use the same `resolve`
request. There is no flag to distinguish an export or restrict it to specific tracks.
Omit `mp3_export_folder` if listeners cannot copy every playable MP3 you offer.

* For [byte ranges](#stream-a-track), return the same stream as for playback.
* Starting with honeyamp 0.6.0, you can also export a track with a [single GET](#tracks-without-byte-ranges).
  Return `"buffered":true`. The server must allow storage and send HTTP 200 with a positive
  `Content-Length` of at most 256 MiB. Neither `ETag` nor `Cache-Control` is required.
  A response with `no-store`, `no-cache`, `must-revalidate` or an expired lifetime allows playback only.
  If the server sends `Vary`, it may list only `Accept-Encoding`.
  The `params.buffered_audio` flag indicates playback support.
  Honeyamp 0.5.0 also sends it but requires byte ranges for export.

A `"sequential":true` stream, a different format or an incomplete download stops the export.
Honeyamp does not transcode. For service albums and playlists, it follows every `detail` page and
resolves playable tracks in order. It skips nonplayable tracks and needs no `queue_ids` list.
For a local playlist it already has the track order, so it calls `resolve` for service tracks
without requesting `detail`. A saved stream identifies the plugin by the SHA-256 hash of the
whole package. Rebuilding with different bytes changes that hash even at the same version.

### Allow offline playback

Plugins that stream on honeyamp 0.5.0 can keep streaming on 0.6.0 without adding offline support.
If your service permits local storage, add these entries to its manifest to enable downloads.

```json
{"provides":{"honeyamp.music-source":"1.3.0","honeyamp.playback":"1.2.0","honeyamp.offline":"1.0.0"}}
```

Honeyamp 0.6.0 adds offline playback. It requires music-source 1.3 or later in the 1.x series.
You can keep playback 1.0 for sequential streams. Use playback 1.2 for buffering.
Version 0.5.0 accepts this manifest and ignores `honeyamp.offline`.
To support 0.5.0 in the same package, omit `subscriptions` from the manifest and
[check the request flags](#describe-a-source-and-its-pages). That player supports
playback 1.2, including `buffered_audio`, but does not request `components`,
`search_actions` or `track_radio`.

When the listener opens the service online, the player checks access after `describe`.
To test renewal or revocation, save a track, change the test account's access on your server
and choose **Update offline music** in **Offline**. Both checks send this request.

```json
{"api":1,"method":"interface.call","params":{"interface":"honeyamp.offline","method":"access","params":{}}}
```

In your `interface.call` handler, match `params.interface` and `params.method`.
Use the current [sign-in](#account-sign-in) to verify the account and its storage rights.
If your service exposes `/me`, return this call as the result of `access`.
Set `on_error` so the plugin can distinguish a signed-out listener from a connection failure.

```json
{"$call":{"method":"account.request","params":{"path":"/me"},"state":"offline","on_error":true}}
```

On `resume` with `params.state` set to `"offline"`, check `params.error` first.
If `params.error.code` is `sign_in_required`, return the denial below. For a connection
failure, return an error. If you got a response, check `params.result.status`.
Return a denial for a confirmed sign-out or loss of rights, such as a 401 or 403 from `/me`.
Return an error for a temporary outage such as a 503.
On success, read `params.result.text` and verify the account's rights.

For example, return this grant with `Ok(...)` in the Rust SDK. On the wire, wrap it in
`{"result":...}`. Access ends at `expires`.

```json
{"account":"listener42","expires":1999999999,"cache":true,"pin":true,"retain_on_logout":true}
```

- `account` is a stable, nonsecret account ID. Never send a token, cookie or URL.
- `expires` is the first Unix second when the listener can no longer play a local copy.
- `cache` permits offline playback of complete tracks in the ordinary music cache.
- `pin` lets the listener [keep tracks, albums and playlists offline](browsing.md#listen-offline)
  outside the cache limit. A playlist refresh replaces the list only after all pages arrive.
- Set `retain_on_logout` to true only with `pin` if the service permits keeping files on disk
  after sign-out. The player blocks playback until the same account receives a fresh grant.
  It does not encrypt these files.

The grant covers the whole account. You cannot revoke a single recording through this API.
To revoke access, send `{"account":"listener42","expires":0,"cache":false,"pin":false}`
with the same account ID. The player blocks saved copies and shows **Unavailable offline**.
If nobody is signed in, return the same denial. Use a reserved ID such as `signed-out` if
the account ID is unknown. A denial blocks playback immediately. Pinned files can remain on disk.
On sign-out the player removes them unless the listener
chooses to keep them under a valid grant with `retain_on_logout`. A new sign-in requires another check.

For a temporary connection failure, return `Err("Connection lost".into())` in the Rust SDK
or `{"error":"Connection lost"}` on the wire. Any call error leaves the previous grant
in effect until it expires for the same installed package and sign-in. Restarting honeyamp,
refreshing a token or reconnecting alone does not end the session. Signing out or disabling
the plugin does. Without `on_error`, a failed `account.request` ends the call before
your plugin can return a denial.

To test cancellation, delay a positive reply to **Update offline music**. Open a saved
item's menu, choose **Stop downloading** and start a new update. Revoke access in the
second reply, then release the first reply.
The tracks must stay unavailable after a restart without a connection. Restore access on the
server and reconnect. If **Unavailable offline** still appears, press F5.

The player identifies a build by its package digest. Changing any package bytes, including
the version, prevents that build from using the old copies.

Downloads use the plugin's normal metadata and stream methods. Each recording must fit in
256 MiB. [Sequential and buffered streams](#tracks-without-byte-ranges) need `Content-Length`.
The 64 MiB limit on seeking in a buffered stream does not apply to a saved copy.
For byte ranges, return
HTTP 206 and a matching `Content-Range` with the total size. The player checks the byte
count and decodes the recording before saving it.
HTTP `Cache-Control: max-age` or `Expires` can make a recording expire before the grant. Renewing a grant never extends a
saved recording's deadline. Choose **Update offline music** for expired downloads. For
cache-only tracks, play them through online again.
The player cannot save responses marked `no-store`, `no-cache` or `must-revalidate`.

To show covers offline, include `artwork` in track metadata or the track row.
For albums, the player can also use the heading image. It saves one copy of each
cacheable image per account. The image expires with the grant or its own cache
deadline, whichever comes first. Missing artwork never blocks audio playback.
The player can request missing covers through `metadata` without resolving audio again.

A short read, decoding error or malformed range response shows **Unavailable offline**.
Examples include HTTP 200 instead of 206, a mismatched range or a missing range total.
The player retries these transfers on reconnect unless **Data Saver** is on.

A missing or invalid `Content-Length` on a whole response counts as a storage restriction.
It shows **No copy available to save**. After a size or storage restriction, the player
does not request another stream for the same saved track in the background. Refreshing a saved playlist can change its stored track
details, such as the title, duration, bitrate or format. A change lets the player try again.
The URL and HTTP file size come later, so changing only those requires **Update offline music**.

To test recovery, save an album with three tracks. Send a file larger than 256 MiB for one
and a response marked `no-store` for another. For the third, send a valid `Content-Length`
and close the connection halfway through the body. Wait for **Some tracks cannot be saved**.
Open the album in **Offline** and check the messages under all three titles.
Turn off **Data Saver** and run `:network off`, then `:network on` in the main window.
Keep the same replies to `metadata`.
The player should call `resolve` for a new stream only for the interrupted track.
Supply a complete recording for it. For the other two, offer cacheable files below the limit
and choose **Update offline music**. Check that the whole album plays with network access off.

Use the same track ID for the same recording across views. When a listener plays it from
your online catalog, honeyamp can reuse a valid local copy and skip `resolve`.
The `extension` and `duration_ms` fields must match exactly. If both entries specify
`album_id` or `bitrate_kbps`, those values must match too.
The source still receives [playback events](#receive-playback-events) if it supports them.

Starting playback in **Offline** skips both `resolve` and the source's `honeyamp.playback-events` calls.
Plugins that [subscribe to `player.changed`](#playback-notifications) still receive playback updates.

### Receive playback events

Add `"honeyamp.playback-events":"1.0.0"` to your music source's `provides` alongside
`honeyamp.playback` and request `player_events`. Handle the `event` method in `interface.call`.
Only the approved package that supplied the track receives these parameters.

```json
{"kind":"skipped","id":"42","entry":8,"play_id":12,"played_ms":5000,"position_ms":25000,"at_ms":1790000000000,"event_context":"batch_2"}
```

`entry` matches `entry_id` in `queue.list`. Each repeat gets a new `play_id` within the player process.
`played_ms` totals time heard for that `play_id`, excluding pauses and seek jumps. `at_ms` is Unix time in milliseconds.
`started` requires playback progress. Handle `paused`, `resumed`, `seeked`, `skipped`,
`stopped`, `failed` and `finished` separately. Next sends `skipped`. Stop sends `stopped`.
After a seek, `position_ms` is the new position. A slow handler can lose events.
Return `Ok(Value::Null)`. The [background handler restrictions](#playback-notifications) apply.

To match a radio session, put `event_context` beside `id` on a playable browse item or
a radio item. Use 1 to 128 ASCII letters, digits, underscores or hyphens. The value is
`null` when absent, after a restart or after switching accounts through honeyamp.
If you manage sign-in privately, queued tracks keep their old `event_context`. Use a fresh
identifier per session and ignore events with an unknown or expired identifier.
Keep secrets out of it.
For a track with a nonempty `event_context`, its provider can send feedback from `event` via
`account.request`. Only POST to a path listed in [`account.radio_post`](#radio-queues) is allowed.
General playback notifications and events for other tracks have no account access.

Use the player's [source methods](api.md#music-sources) for music requests. Generic plugin calls and plugin
dependencies cannot invoke music source, playback, radio or playback event interfaces.

### Radio queues

Provide `honeyamp.radio` version `1.0.0` or `1.1.0` alongside the music source and playback interfaces.
To show a station before choosing its first track, return an item like this in `browse`.

```json
{"kind":"station","id":"mix","title":"My mix","play":true,"radio_cursor":"start:mix"}
```

When the listener chooses Play, the player calls `next` with `{"cursor":"start:mix"}`.
On that initial `next` call return one track in `items`. If there are more tracks,
return a fresh `next_cursor` for this session.
The listener cannot queue or save the station itself.

To start a station every time the listener plays a particular track, put `radio_cursor` beside
`"play":true` on its item. For a separate menu action, use [track radio](#start-a-station-from-a-selected-track).

In both cases, when one or two tracks remain, the player calls `next` with the last track's cursor.
For a station, this is the `next_cursor` you returned. For a known track, the first call uses its `radio_cursor`.
Return up to 20 items with an `id` and [stream metadata](#playlist-metadata), without URLs. For example,

```json
{"items":[{"id":"b","stream":{"title":"Day","artist":"Sky","album":"Blue","duration_ms":90000,"extension":"flac"}}],"next_cursor":"page3"}
```

Omit `next_cursor` to finish. Cursors go into the saved queue. Never put credentials in them.
The player discards a late reply if the listener pauses, stops playback, changes accounts or replaces the end of the queue.

When the listener resumes with the same queue and account, the player can repeat `next` with the same cursor, even before the first call finishes.
Return the same items in order, including each [`event_context`](#receive-playback-events), and the same `next_cursor`.
If the service advances on each request, keep the last batch for that account and station session
until one of its tracks starts or the player requests the next batch.

If the service needs an authenticated POST to start a station or load the next page, set `radio_post` inside
[`account`](#account-sign-in) to a list of up to four paths, for example
`["/stations/new","/stations/{session}/tracks","/stations/{session}/feedback"]`. In `start` and `next`, use `account.request` with
`{"method":"POST","path":"/stations/abc/tracks","body":{}}`.
For feedback, put a nonsecret session ID such as `abc` in each track's `event_context`. In `event`,
use it to POST to `/stations/abc/feedback`.
The optional `{session}` segment accepts up to 256 ASCII letters, digits, underscores or hyphens.
For an ID longer than 128 characters, put a short lookup key in `event_context` and keep
the ID in the plugin cache. Neither a declared path nor a POST path can include a query string.

#### Start a station from a selected track

To offer [Start track radio](browsing.md#track-radio), declare network access and provide
at least the following minor versions within version 1.

```json
{"permissions":[{"network":"music.example.org"}],"provides":{"honeyamp.music-source":"1.3.0","honeyamp.playback":"1.0.0","honeyamp.radio":"1.1.0"}}
```

Replace `music.example.org` with the host your plugin contacts. In `describe`, call
`honeyamp_plugin_sdk::source::track_radio(&params, &mut descriptor)`. This adds
`"track_radio":true` to the descriptor only if `params.track_radio` is true. Return ordinary playable tracks
without `radio_cursor` so Enter keeps its usual action. External playback devices cannot start track radio.

When the listener chooses the action, handle this `interface.call` request.

```json
{"api":1,"method":"interface.call","params":{"interface":"honeyamp.radio","method":"start","params":{"track_id":"a","skip_seed":true,"cache_reads":true,"stream_details":true,"item_actions":true}}}
```

You can ignore `cache_reads`, `stream_details` and `item_actions`. Only when the corresponding
flag is true can you cache metadata reads, include [extra stream fields](#stream-a-track)
or offer like actions. Omit `cache_read` in `account.request` when starting or advancing a station.

Ask the service for recommendations based on the exact `track_id`. With `skip_seed: true`,
the track is already playing or paused. Skip its leading repeats. If necessary, fetch one more
page to find a different track. Otherwise the chosen track can be the first item.
Return one track in the [radio page format](#radio-queues). Store any remaining tracks and
the service cursor under a new station key. Return that key as `next_cursor`, or omit the field
if this track ends the station. Each `next` after `start` can return up to 20 tracks. Serve the
stored tracks first. To resume after a restart, persist the mapping for that account.
If the key has expired, return `{"items":[]}` to end the station.
If the service declines or you find no eligible track, return
`Err("No recommendations".into())` in Rust. This leaves the previous queue intact.

To test, return a distinct song for each pair of `(track_id, skip_seed)`. Play A and pause it.
Press `W` on A. Check that its position stays fixed and the song for `("a", true)` comes
next. In search, select B and press Ctrl+Shift+Enter. You should hear the song for `("b", false)`.
Repeat on A while B's recommendation plays. Expect the song for `("a", false)`.

### Account sign-in

For a form in honeyamp, follow [Sign in with a plugin form](#sign-in-with-a-plugin-form).
Plugin authors can [declare the sign-in fields](plugin-web-requests.md#declare-access) or configure OAuth
for [browser](#configuring-a-plugin-for-browser-sign-in) or [device](#configuring-a-plugin-for-device-sign-in) sign-in.

If the plugin asks for a Client ID, register an app on the music service's developer site.
Check the [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/yandex-music#check-a-yandex-music-account)
or [Spotify](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/spotify#connect-your-account)
guide first. The services restrict which apps can use their music APIs.
Choose **Sign in** on the [plugin page](#open-a-plugin) or press `:` in the player and choose the plugin's sign-in action.
If the OAuth client form opens, compare the address below the secret field with the token URL in the service's developer documentation.
If it matches, enter the Client ID and any required secret and choose **Apply**.
If the plugin database is unavailable, wait a moment and choose **Apply** again. The form keeps what you typed.
For a locked credential store, [unlock it](#credential-store-errors) before retrying.
If saving still fails, [report the error](../CONTRIBUTING.md#start-with-an-issue) without including sign-in details.

If honeyamp shows a code, press Enter to copy it and Enter again to open the browser.
Paste the code there. Press Esc in honeyamp to cancel.

To change the app you registered, choose **Edit** next to **OAuth client** on the plugin page.
Saving here signs you out. Choose **Sign in** to use the new app.

#### Trouble signing out

Wait for **Checking…** or **Working…** to disappear on the [plugin page](#open-a-plugin).

- If you see **Offline access expired**, choose **Close**. You're still signed in.
  [Request access again](browsing.md#listen-offline) before choosing **Sign out** to keep your downloads.
  If permission expires before sign-out finishes, honeyamp cancels **Keep copies** and leaves you signed in.
- If a database error leaves **Sign out** selected, wait a moment and press Enter to retry.
  If you used a logout command outside Settings, repeat the command instead.
- If honeyamp couldn't remove the saved details, [unlock your credential store](#credential-store-errors)
  and choose **Try again**. If you see **Sign out**, choose it. If you see **Sign in**, the plugin
  has already lost access. Restart honeyamp once to retry removal.

To revoke access at the service, remove the app or end the web session in the service's account settings.
If the error returns after restart, [report it](../CONTRIBUTING.md#start-with-an-issue) without sign-in details.

<details>
<summary>Check for pending removals with SQLite</summary>

After restarting, quit honeyamp and open a terminal in your [data folder](getting-started.md#where-honeyamp-keeps-its-files).
If you have the SQLite command line tool, run this read-only check.

```sh
sqlite3 -readonly plugins.sqlite "SELECT count(*) FROM retired_accounts;"
```

Zero means honeyamp has no pending removals. A higher number counts old entries across all plugins.
If any remain, report just the number. Don't send the database or your sign-in details.

</details>

#### Credential store errors

- On Linux, unlock your desktop password manager. On GNOME, open **Passwords and Keys**,
  right-click your [default keyring](https://help.gnome.org/seahorse/keyring-change-default.html) under **Passwords**
  and choose [**Unlock**](https://help.gnome.org/seahorse/keyring-unlock.html). The default is usually **Login**.
- On macOS, unlock the login keychain in Keychain Access.
- On Windows, use the same Windows account as when you signed in to the service. Check that you can
  open **Windows Credentials** in [Credential Manager](https://support.microsoft.com/en-us/windows/security/credential-manager-in-windows).

<details>
<summary>Linux can't find a password manager or a keyring</summary>

honeyamp talks to your password manager through Secret Service. If you have `busctl`, this command identifies the running provider.

```sh
busctl --user --no-pager --acquired list | awk '$1 == "org.freedesktop.secrets" {print $3}'
```

For `gnome-keyring-d`, use **Passwords and Keys**. If the app is missing, install **Seahorse** from
your software manager. If no keyring exists, [create one](https://help.gnome.org/seahorse/keyring-create.html).

For any other name, unlock that password manager. If there's no output or you don't have `busctl`, check your password manager's Secret Service settings.
For [KeePassXC](https://keepassxc.org/docs/KeePassXC_UserGuide), see **Secret Service Integration** in its guide.
If you have no provider, install **GNOME Keyring** and **Seahorse** from your software manager, then log out of your desktop and back in.

</details>

If the form is open, press its **Apply** or **Sign in** button again.
On the plugin page, choose **Try again** to check your sign-in, or follow [Trouble signing out](#trouble-signing-out).
If the check fails again, [report it](../CONTRIBUTING.md#start-with-an-issue) without any sign-in details.

#### Configuring a plugin for browser sign-in

Register a desktop client that supports the OAuth authorization code flow with PKCE. The player uses PKCE to prevent another app from redeeming the code.
For the example below, register exactly `http://127.0.0.1:8391/callback`. Only the port can change.
Use the same port in both places. Substitute your client ID, endpoints and scope in the manifest.
Add a `network` permission for each distinct host in `authorization`, `token_url` and `api_host`.
For listener-supplied browser credentials, omit `client_id`. Browser sign-in needs no device form mappings.

```json
{
  "account":{"client_id":"demo","authorization":"https://auth.example.org/authorize","token_url":"https://auth.example.org/token","api_host":"api.example.org","scope":"music.read","port":8391},
  "permissions":[{"network":"auth.example.org"},{"network":"api.example.org"}],
  "actions":{
    "connect":{"mode":"login","label":"Sign in","description":"Open the browser to sign in."},
    "disconnect":{"mode":"logout","label":"Sign out","description":"Remove this account from the player."}
  }
}
```

#### Configuring a plugin for device sign-in

Set `account.device_code_url` to the HTTPS endpoint that issues codes and `authorization` to the page
where listeners enter the short code. Both URLs must share the token endpoint's host.
Device sign-in needs no callback URL. Omit `port`.
Add the `device_flow` field below to your `account` object. Each form maps a player value on the left to the service's field name on the right.

```json
{
  "device_flow": {
    "request": {"client_id":"client_id","device_id":"device_id","device_name":"device_name"},
    "poll": {"client_id":"client_id","grant_type":"grant_type","device_code":"code","client_secret":"client_secret"},
    "grant": "device_code"
  }
}
```

The example sends the private device code as `code` and uses `device_code` as the grant type.
The first request needs `client_id`. Polling also needs `device_code` and `grant_type`.
Omit unused fields. For a nonempty scope include `"scope":"scope"` in `request`.
The service returns `user_code` for display and `device_code` for polling.
The optional `interval` and `expires_in` default to 5 and 300 seconds.

Use `codes` or `tokens` inside `device_flow` to map response fields, for example
`"codes":{"user_code":"pin"}` or `"tokens":{"access_token":"access"}`. Use `"error":"reason"` in `device_flow`
if errors arrive in `reason`. For a custom refresh form, map `client_id`, `grant_type` and `refresh_token`
in `refresh`. You can include `client_secret` and `scope`.
Use 1 to 64 ASCII letters, digits, dots, underscores or hyphens for each service field name.
Names must be unique within each form or response. In responses, count the error field and
any default names you keep. For example, mapping `user_code` to `device_code` conflicts with
the default `device_code` field.

If the service needs a challenge first, add
`"preflight":{"path":"/challenge","request":{"client_id":"app"},"field":"nonce"}`
to `device_flow` and `"challenge":"nonce"` to its `request` form. The player posts to the same host
and forwards the returned value. The plugin never receives the private code or tokens.

If listeners register their own apps, omit `account.client_id` but keep both form mappings. The player then adds **OAuth client**
to the enabled plugin’s settings. The listener enters their app ID and, if required, its secret.
Use `"scope":""` only if the service uses the permissions selected at registration.
Keep secrets out of the manifest and ordinary text settings.

The player opens the system browser and keeps credentials and tokens in the system credential store.
Only the token endpoint receives the secret, during code exchange and refresh. If the listener leaves it blank, the player omits the field. Saving new credentials
signs the listener out. Signing out removes the account tokens but keeps the app ID and secret for the next sign-in.
Choosing **Disable** or **Uninstall** removes the app credentials saved by honeyamp too.
The token endpoint must return `"token_type":"bearer"` (case insensitive) for PKCE.
Device sign-in also accepts a missing `token_type`. By default the player sends `Authorization: Bearer <token>`
to `api_host`. If the service requires `Authorization: OAuth <token>` instead, add `"api_auth":"oauth"`
inside `account`.

Call `account.request` with a path on `api_host`, for example `{"path":"/me"}` for a GET. Actions can also specify
`method` as `POST` or `PUT` with a JSON `body`. For a POST with form data, replace `body` with a `form` object
whose values are strings, for example `{"method":"POST","path":"/likes","form":{"track-ids":"123"}}`.
The player URL-encodes the fields. Read `status` and, on success, `text` (up to 512 KiB).
When the player sends `params.cache_reads: true`, add `"cache_read":true` to a GET for reusable metadata such as a favorites list. The player can reuse the response in memory for one minute for the same account. Add `"cache_disk":true` alongside `cache_read` only for collection metadata safe to keep on disk for five minutes. Keep account details, searches and audio links off disk. Never cache playback URLs. Successful account POST and PUT requests invalidate cached reads except for declared radio posts.
Sign-out and disabling a plugin revoke local access. To revoke the service's grant, use its account settings.

### Updating a plugin with a saved account

**From a catalog.** Open **Settings → Plugins → Find plugins** and choose **Update** next to the plugin.
If the plugin is enabled, leave **Enable the update with the permissions above and let it use my account if saved**
checked to keep access. Plugins without an account show **Allow and enable** instead.
The same signed catalog must supply the update. It must keep all `account` or `session` fields, the plugin API,
`provides` and `requires` including versions, runtime and MP3 export folder unchanged.
New permissions, event subscriptions or automatic startup triggers remove the checkbox. The only exception
is a WebAssembly plugin with an `account` that adds only
[`audio_redirect` permissions](#stream-a-track). Review the new destinations and check the box yourself.
If the box is missing or you clear it,
the update starts disabled and loses the saved sign-in and app credentials. Enter them again after enabling it.

**From a file.** A file can only update another file installation. Web sign-in forms always require a new sign-in
after an update from a file. For OAuth, the checkbox starts unchecked because the player cannot verify the publisher.
In Settings → Plugins → Installed, choose **Install from file…** and open the newer `.hamp` file.
If the transfer is available, a checkbox appears below the permissions. The player checks that the
installed plugin is enabled, both versions are **Sandboxed** and their `account` fields match
except for `radio_post`. Review the sites the plugin can contact. Radio access
lets it start and resume stations and report plays and skips of its tracks to the service.
If you check the box, choosing **Update** grants all listed permissions, enables the plugin and lets it use your saved account.
Otherwise the update starts disabled and loses the saved sign-in and app credentials.
Enable it in Settings → Plugins → Installed and enter them again.

## Build the bundled providers

[LRCLIB and Artist Pictures](https://github.com/archhaze24/honeyamp-plugins) use the Rust SDK. The player
includes both handlers and checks their network permissions before
each request. Enable network access in Settings → Network. Under Settings → Plugins → Installed,
choose **LRCLIB** or **Artist Pictures** in the **Built in** group and allow access.

To try a local build, [build the modules](https://github.com/archhaze24/honeyamp-plugins#build-and-test)
and [stage the packages](https://github.com/archhaze24/honeyamp-plugins/tree/main/catalog)
in that repository. Install the desired `.hamp` from `target/staging/catalog/packages/`
and enable it. Under **Installed**, keep the corresponding built-in lookup enabled.
In the **Lyrics** or **Artist photos** row above the installed plugins, select the new provider.
If the row is missing, open your plugin and check its status and any warnings.
Choose **Built-in** to switch back. Your provider shares the built-in provider's network permission and cache.
If the selected provider fails before it makes a request, honeyamp tries the built-in provider.
Once a request starts, honeyamp won't repeat it with another provider.
The player doesn't identify which provider answered. To verify a live installation, make a test build
return a distinctive line or photo for one test track or artist.

Play a test song without local lyrics or an instrumental mark. Allow [online lyrics](playback.md#lyrics-from-lrclib)
with `:lyrics-source auto`. After each update, run `:lyrics-fetch` to request lyrics even if a result is cached.
For photos, run `:artist-pictures on` and press `gr` to open Artists.
To repeat a photo lookup, quit honeyamp and move `artist-pictures/` out of the [cache folder](library.md#the-cache).
Reopen Artists with `gr`. This refreshes photos for all visible artists. To restore the saved cache,
quit again and replace the new folder with the one you moved.

In `provides`, declare `honeyamp.lyrics` or `honeyamp.artist-picture` with a stable 1.x version such as `1.0.0`.
A replacement must use Wasm and declare no plugin dependencies in `requires`. Copy the entire `permissions` list from the [LRCLIB](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/lrclib/plugin.json)
or [Artist Pictures](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/artist-pictures/plugin.json)
manifest. Extra permissions of any kind disqualify the provider.
If you reuse the built-in plugin's ID, set the package `version` to at least the bundled version shown in Settings → Plugins.
To update a local installation, increase the package version and choose **Install from file…** again.
The file can be in a different folder. A local file can't update a catalog installation.
Give your build a different ID to test it alongside the catalog package.

### Test a lookup without the built-in fallback

The [lookup test](../crates/honeyamp-plugins/tests/guest.rs) calls each Wasm provider directly with sample responses.
It expects the requests and results of LRCLIB and Artist Pictures. It never contacts those services.
Install the `wasm32-unknown-unknown` target as above and run these commands from the player repository root
to test the versions in [Cargo.toml](../Cargo.toml).

```sh
cargo build -p honeyamp-bundled --examples --target wasm32-unknown-unknown
cargo test -p honeyamp-plugins --test guest portable_metadata_providers -- --ignored
```

To test your own build, set `HONEYAMP_TEST_LYRICS_PACKAGE` or `HONEYAMP_TEST_PHOTO_PACKAGE`
to its `.hamp` path relative to the repository root or use an absolute path. On macOS or Linux you can test `lyrics.hamp` in the current folder with

```sh
HONEYAMP_TEST_LYRICS_PACKAGE=./lyrics.hamp cargo test -p honeyamp-plugins --test guest portable_metadata_providers -- --ignored
```

If your provider works differently, adapt the requests, sample responses and expected results in `portable_metadata_providers_use_the_public_protocol`.

### Lookup requests and results

During a lookup, `http.get` returns `status` and up to 256 KiB of UTF-8 `text`, even for HTTP errors.
It ignores `include_status` and `base64` and omits `retry_after_seconds`.

Both providers implement interface version 1.0.0 and receive `interface.call` with `params.method` set to `lookup` and lookup fields in `params.params`. The lyrics provider
(`honeyamp.lyrics`) takes `artist`, `title`, `album` and `duration_s` (whole seconds or
`null`). It returns LRC timestamps (minutes and seconds) in `{"kind":"synced","text":"[00:01.00]Rain"}`, plain text with
`kind` set to `plain`, or just a `kind` of `instrumental` or `nothing`.

The lyrics response can also include a `lyricsfile` field with a
[Lyricsfile 1.0](https://github.com/tranxuanthang/lyricsfile/blob/main/SPECIFICATION.md) document as a YAML string.
If several records match, put the remaining YAML strings in an `alternatives` array.
Keep the original `kind` and `text` for older players and as a fallback for invalid documents.

The photo provider (`honeyamp.artist-picture`) takes `name` and `mbid` (MusicBrainz
artist ID or `null`). It returns `{"kind":"nothing"}` or a result like this one.

```json
{"kind":"picture","mbid":"0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0","blob":"image-1"}
```

A picture result must include a valid MusicBrainz artist ID even if the request had `"mbid":null`.
During a photo lookup, use `http.blob` to fetch one image up to 8 MiB. This call is unavailable through
`plugins.call`. It takes the same parameters and domain permission as
`http.get`. Both can follow redirects between `commons.wikimedia.org`
and `upload.wikimedia.org`. Pass the string from `{"status":200,"blob":"image-1"}`
back to the player unchanged. Ignore the handle on other HTTP statuses. A transport
error ends the lookup. Only the player holds the image bytes, and the handle expires
when the lookup ends.

## Connect a plugin catalog

Open Settings with Command+, on macOS or Ctrl+, on Windows and Linux. Turn on **Network access** in **Network**.
In **Plugins**, click a tab or press `[` and `]` to switch tabs.
Choose **Find plugins → Connect official catalog** to browse
[the honeyamp catalog](https://github.com/archhaze24/honeyamp-plugins/tree/main/catalog).
The player checks the signature with a built-in key. It confirms who published the catalog.
Review each plugin's access before you install it. An account permission can list service-specific
names called scopes. Check these against the service's permission guide. If the list is unclear, cancel.

For another catalog, ask its publisher for the public HTTPS address ending in `.json` and the Ed25519 public key (64 hex digits).
Compare the key with a copy from a separate channel you trust. If they match, enter both values
under **Plugins → Catalogs → Add catalog…** and choose **Trust and connect**.

Refreshing a catalog immediately disables revoked versions and the plugins that depend on them,
even if you close Settings. To refresh, open **Catalogs** and choose **Check for updates**.
**Find plugins** lists new plugins and updates. Press `l` to enter the list, move with `j` and `k`,
then press Enter to download the package and see its permissions.
Use **Install from file…** for a local `.hamp` file. This works offline.

- Press Esc on the review screen to cancel. Reopening it resets the countdown and your choices.
  For a new plugin, **Allow and enable** is checked again.
- After canceling a catalog review, keep Settings open and choose **Review package** or **Update** on the same entry.
  The player verifies the package against the saved catalog without another download. Closing Settings, refreshing the catalog,
  turning off network access or downloading another plugin clears the saved package.
- To install a new plugin without enabling it, press Shift+Tab from **Cancel**, then Space to clear
  **Allow and enable**. Press Tab to return to **Cancel**.
- [Check the plugin type](#check-a-plugin-before-installing) next to the new version.
  Wait five seconds for **Sandboxed** or ten for **External**. Press Tab from **Cancel**,
  then Enter to **Install** or **Update**.

Compatible [catalog updates](#updating-a-plugin-with-a-saved-account) keep enabled plugins active by default.
To roll back, [open the plugin](#open-a-plugin) and choose **Restore previous version**. Review the version before confirming.
The restored version starts disabled. Enable it and sign in again if required.
A revoked version cannot run. Open the plugin to find an update or check its catalog.

If you disable the selected music service, honeyamp shows **Local library** until you enable the service again,
reset the selection or choose another source. **Disconnect catalog** disables that catalog's plugins and
any plugins that require them. To reconnect a custom catalog, use the same URL and key.
Before uninstalling an **External** plugin, sign out. The plugin can store its own files and credentials on this device.

## Publish a catalog

Serve a JSON file such as `https://example.org/plugins.json` and an Ed25519 signature
over its exact bytes at `https://example.org/plugins.json.sig` (64 raw bytes).
Use direct HTTPS links without redirects. Catalog URLs must end in `.json` without a query string.
A raw file URL from a public GitHub repository works.

To show names before download, serve an optional `plugins.json.names` alongside the index.
The [official catalog tool](https://github.com/archhaze24/honeyamp-plugins/blob/main/catalog/README.md)
reads the names from the packages. Sign the file with the same key and serve the 64-byte signature
at `plugins.json.names.sig`. The player checks the signature, source ID, plugin ID and package digest.
Catalogs without this file still work.
For your own catalog, copy `schema` and `source` from the index into a new JSON object.
Add a `names` array with one object per release. Copy its `id` and `sha256` array exactly
and add the package manifest's `name`. Omit all other fields.

From the repository root, generate a one-package catalog valid for 30 days.
Replace `example.music` with a lowercase ID unique among the listener’s sources,
and use your package’s actual download URL. The example reads the package ID,
version, byte count and SHA-256 digest directly from the file.

```sh
cargo run -p honeyamp-plugins --example catalog -- example.music 1 demo.hamp https://example.org/demo.hamp plugins.json
```

With [OpenSSL 3](https://docs.openssl.org/3.5/man1/openssl-genpkey/) on macOS or Linux,
create an encrypted key **once**, outside the repository. Use a new filename.
Keep the key and passphrase private. The second command prints the public key for listeners.

```sh
openssl genpkey -algorithm ED25519 -aes-256-cbc -out "$HOME/catalog-private.pem"
openssl pkey -in "$HOME/catalog-private.pem" -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n'
```

[Sign](https://docs.openssl.org/3.5/man1/openssl-pkeyutl/) each new catalog with the same key.
Publish the index, its signature and the packages. If you include display names,
repeat the signing command with `-in plugins.json.names -out plugins.json.names.sig`
and publish both files too.

```sh
openssl pkeyutl -sign -rawin -inkey "$HOME/catalog-private.pem" -in plugins.json -out plugins.json.sig
```

For updates, keep the same source ID and increase `revision` (the `1` in the example).
From the repository root, use `plugins-2.json` as the last argument to the generator.
Sign with `-in plugins-2.json -out plugins-2.json.sig` and publish both files at the original URLs. If package hashes change, regenerate and sign the display names too. Refresh the catalog before expiry even if no packages
changed. Expiry blocks installation and updates. Installed plugins keep running.

To revoke a build, remove its release and append its entire `sha256` array as one
element of `revoked`. An empty `releases` list is valid. Keep earlier revocations for new users. Refreshing disables
revoked builds and any plugins that require them.
