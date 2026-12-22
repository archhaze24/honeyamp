# Working on honeyamp

honeyamp is a Rust desktop music player for local libraries on macOS, Linux, and Windows. Its interface uses the
GPUI framework and is built around browsing and playing whole albums, with keyboard-first controls and full
mouse support. Keep music folders read-only.

## Before editing

- Read [CONTRIBUTING.md](../CONTRIBUTING.md), find the issue, and confirm the maintainer has approved the scope.
  If you cannot find the issue or confirm approval, tell the contributor and wait before editing.
- Prefer having the contributor write issue posts, pull request descriptions, and review replies in their own words.
  Post to GitHub, open a pull request, or push commits only at the contributor's explicit request.

## Journey maps

For every patch, follow the [user-journeys skill](../.agents/skills/user-journeys/SKILL.md).
Check the [maps](../journeys/README.md) before editing and update all affected events, routes and links
in the same patch. Even a refactor can move a linked source line. Keep recordings in honeyamp-media.
Rebuild changed maps and run `python3 journeys/build.py --check` before handoff. Report the event IDs
you updated or explain why the maps still apply.

## Where to look

- Window wiring, action dispatch, desktop integration, and the command line live in [honeyamp](../crates/honeyamp/src).
  GPUI components and their rendering live in [honeyamp-ui](../crates/honeyamp-ui/src).
- Player state, the queue, user data, commands, and key bindings live in [honeyamp-core](../crates/honeyamp-core/src).
- For scanning, tags, and the index, start in [honeyamp-library](../crates/honeyamp-library/src). For decoding and
  output, see [honeyamp-audio](../crates/honeyamp-audio/src). Search matching and ranking live in
  [honeyamp-search](../crates/honeyamp-search/src).
- Look up current commands, settings, and platform behavior in the [user docs](../docs/README.md). For build
  dependencies and platform-specific checks, use the [CI workflow](workflows/ci.yml).

## Reviewing docs

- Give a fresh reader the full changed text and one sentence about who they are and what they want to do. Ask
  where they got stuck, what needs explaining, and what they could skip. Fix blockers with the smallest edit that
  helps. Keep the project's voice, and ask a fresh reader to check substantial rewrites.

## Common pitfalls

- A second launch normally talks to the running player. For a Linux GUI test, point `XDG_CONFIG_HOME`,
  `XDG_DATA_HOME`, `XDG_CACHE_HOME`, and `XDG_RUNTIME_DIR` at fresh absolute directories so the test uses its own
  settings, user data, cache, and instance socket. The SQLite user database follows `XDG_DATA_HOME`. Use `--demo`
  for a made-up library or `--null-audio` for playback without an audio device.
  [CLI options](../docs/cli.md)
- For UI changes, try the interaction in the running app with both keyboard and mouse. Clicks in Now Playing or
  Queue should preserve keyboard focus. For global search, try revealing a result with the main window closed
  and a saved filter that would hide the target.
- When changing the metadata or audio properties read from an existing file, bump `READER_VERSION` so the next
  scan refreshes the index. If only the reader version changed, keep older index entries from disconnected
  drives until their files can be reread.
  [Tag reader](../crates/honeyamp-library/src/tags.rs)
- Format changes can affect both indexing and playback. Some audio tests print `SKIPPED` and exit successfully
  when a reference encoder is missing. Check the output when validating a codec.
- If a docs test tries to read from another checkout, rebuild it in a separate Cargo target directory. These tests
  embed the checkout path at compile time. [Docs tests](../crates/honeyamp-core/tests/integration/docs.rs)
