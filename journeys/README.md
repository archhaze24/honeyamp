# honeyamp user journeys

Each numbered card describes the starting state, what a user or the player does, what changes on screen and what to check.
For example, Enter with tracks marked [closes an album](playlists.md#l03) but
[plays a selection in a playlist](playlists.md#l34). Follow the links on each card to compare shortcuts,
inspect the code or watch a recording.

- [Routes](routes.md) follow a task across screens, including cancellation, failure and recovery.
- [Keys](keys.md) compares shortcuts by focus and platform. [Commands](commands.md) lists the events for each command.
- [Motion](motion.md) links to the recordings. [Guide](guide.md) links documentation sections back to events.

## Maps

[Open the interactive maps in your browser](https://archhaze24.github.io/honeyamp/journeys/).
To explore them in Obsidian, open this folder as a vault and start with
[00-honeyamp.canvas](00-honeyamp.canvas). [Routes](routes.canvas) shows the main path and an alternate path
for each task. [All events](all.canvas) combines the topic maps. The maps use JSON Canvas.
Embedded GIFs load from GitHub when the viewer allows remote images.

| Events | Map | Scope |
|---|---|---|
| [First launch](start.md) | [Canvas](start.canvas) | Installation, setup, permissions and the first track. |
| [Files and history](files.md) | [Canvas](files.canvas) | Library scans, tags, archives, caches and listening history. |
| [Library](library.md) | [Canvas](library.canvas) | Grid navigation, albums, groups, filters and links between views. |
| [Search and commands](search.md) | [Canvas](search.canvas) | Search results, the command palette and the desktop popup. |
| [Selections and playlists](playlists.md) | [Canvas](playlists.canvas) | Marking tracks, moving a selection, saving a list and undoing edits. |
| [Queue](queue.md) | [Canvas](queue.canvas) | Playing next, reordering, removing tracks and undoing changes. |
| [Playback and audio](playback.md) | [Canvas](playback.canvas) | Transport controls, output devices, frame rates and session recovery. |
| [Lyrics and Now Playing](lyrics.md) | [Canvas](lyrics.canvas) | Lyrics sources, timed words, cover art and full-screen controls. |
| [Window and focus](window.md) | [Canvas](window.canvas) | Panels, focus, shortcuts, window size and background playback. |
| [Settings](settings.md) | [Canvas](settings.canvas) | Navigation, edits, validation, resets and their effect on the player. |
| [Plugins](plugins.md) | [Canvas](plugins.canvas) | Catalogs, permissions, installation, updates, rollback and plugin actions. |
| [Music services](service.md) | [Canvas](service.canvas) | Source switching, browsing, searching, streaming and recovering from failures. |
| [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md) | [Canvas](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.canvas) | Sign-in, Home, library sync, likes, My Wave and saving tracks. |
| [Spotify](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/spotify/journeys/spotify.md) | [Canvas](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/spotify/journeys/spotify.canvas) | Sign-in, library, device controls and recovery. |
| [CLI and API](automation.md) | [Canvas](automation.canvas) | Starting the app, sending commands and editing playlists from another program. |

The Spotify and Yandex Music maps live in honeyamp-plugins. With both repositories side by side, run
`python3 journeys/build.py --plugin ../honeyamp-plugins/plugins/yandex-music/journeys` or
`python3 journeys/build.py --plugin ../honeyamp-plugins/plugins/spotify/journeys`.

## Finding a behavior

From the repository root with Python 3.10 or later, search by ID, key or command.

```sh
python3 journeys/find.py B23 --details
python3 journeys/find.py --key Enter --topic playlists
python3 journeys/find.py --command activate --details
python3 journeys/find.py --route 07 --no-clip
```

The key search matches the case on the cards. The [binding tables](keys.md#default-bindings) show the platform
defaults. `--no-clip` finds events without recordings, including those with no visual effect.

## Delayed playback requests

To reproduce a late reply without racing a live service, install the [build dependencies](../CONTRIBUTING.md#build-and-check)
and run `cargo test -p honeyamp --lib playback_order_` from the repository root. The tests simulate
pending requests and change the playback choice before a reply or timeout. They need no service account.

- Transport replies cover [Stop during a skip](plugins.md#p43).
- Queue additions cover [clearing the queue](queue.md#q17) and [replacing it](service.md#u12).
- Page loads and station retries cover [playing a track](service.md#u11) and [starting a station](service.md#u63).

## Updating a journey

1. Edit the topic in [data](data/). Keep the ID when a card moves or changes name. For a new card, copy a
   similar node, give it a new ID and connect it with labeled edges. The four numbers in `box` are x, y,
   width and height in pixels. The full map uses the offsets in [all.json](data/all.json).
2. Describe the starting state, event, response and check in English. Include the focus, shortcut, motion
   and what happens if the user interrupts the action. If code moves, update the source line to match your patch.
   For a change across screens, update both branches and their arrows in [routes.json](data/routes.json).
3. Rebuild and check the Markdown and Canvas files. This needs the Rust compiler from the
   [player build](../CONTRIBUTING.md#build-and-check) to read default shortcuts. Include the generated changes
   in the same patch. Direct edits in a Canvas viewer will disappear on the next build.

```sh
python3 journeys/build.py
python3 journeys/build.py --check
```

To compare all commands with a local build, add `--binary target/debug/honeyamp` to the check.
The checks cover the graph and generated files. Reproduce the behavior in the player to verify it.

## Recordings

Record sample data only. Follow [honeyamp-media](https://github.com/archhaze24/honeyamp-media) to submit the GIF
there. Keep the player checkout free of recording files. While the media pull request is open, link it
in the player pull request and describe the new behavior in the event's `motion` field. Wait for the
media change to land before adding its revision and linking the new clip.

In [media.json](media.json), set the GIF's `revision` to the full commit ID that added it to the media
repository's main branch. Set `sha256` to the file checksum and `size` to its width and height in pixels.
Describe the visible change in `caption`. Add the filename to the event's `clips` list. Set `demo` to true
if a test service stands in for another service. For motion that has no clip yet, use `motion` to name the effect.

To preserve a regression example, give the new recording a different filename. Keep the old recording's
revision, start its caption with "Before the fix" and move its event IDs to `before` in the old media entry.
Use the new filename in the events' `clips` lists.

With a full checkout of the media repository beside this one, rebuild and verify the pinned files.

```sh
python3 journeys/build.py
python3 journeys/build.py --check --media ../honeyamp-media
```
