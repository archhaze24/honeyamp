# ui-grid spike

A throwaway prototype of the honeyamp main screen on [GPUI](https://gpui.rs): a dense grid of album covers that
scrolls, an album that opens inline in the grid with an animation, vim-style keys, and a way to measure how smooth it
all is. It plays nothing. Its only purpose is to find out early what GPUI can and cannot do for this screen.

## Run

In this folder (`spikes/ui-grid`), with a current stable Rust:

```sh
cargo run --release -- <library root>
```

On macOS this compiles Metal shaders at build time, which needs full Xcode. With only the Xcode Command Line Tools
installed, put `--features runtime-shaders` after `--release` in every `cargo run` here: the shaders are then compiled
at startup and the prototype behaves the same.

Every second-level folder of the library root (`<artist>/<album>/`) is shown as one album; a leading `YYYY - ` in the
folder name is taken as the year. The cover is the `cover.jpg` in that folder; an album without one shows an empty
tile. The library is only read. Thumbnails are cached in `~/.cache/honeyamp-spike/thumbs/` (also on macOS, a few tens
of megabytes); delete that folder to start cold.

## Keys

| Key | Action |
| --- | --- |
| `h` `j` `k` `l`, arrows | move the selection |
| `g g`, `G` | first, last album |
| `ctrl-d`, `ctrl-u` | half a page down, up |
| `Enter` | open or close the selected album |
| `Esc` | close the open album |
| `f` | frame time HUD |
| `F` | GPUI's own frame time overlay |
| `cmd-q`, `ctrl-q` | quit |

A click on a cover does the same as `Enter`.

## Measuring on a Mac

Run this twice. The first run creates the thumbnails, the second one gives the numbers:

```sh
cargo run --release -- --bench-scroll <library root>
```

It scrolls the whole grid down and back in about 10 seconds, opens and closes three albums on the way, prints a report
in the terminal and exits. Keep the window visible and do not touch the trackpad while it runs. If the report says
that thumbnails were still being created, run it again.

A smooth run has almost no dropped frames and a frame time close to the refresh interval of the display. The whole
report is the result worth sharing.

What the report means:

- **frame time**: the time between two consecutive frames. A smooth run stays close to 16.7 ms on a 60 Hz display
  and 8.3 ms on a 120 Hz one.
- **dropped frames**: display refreshes that passed without a new frame.
- **main thread work**: the time the app itself needs per frame to build, lay out and paint the screen. It has to stay
  well under the refresh interval.
- **gpui draw**, **gpui frame pacing**: the same frames as GPUI's built-in profiler sees them.
- **memory**: resident memory of the process. On macOS textures on the GPU may not be included.

For a look by eye, run it with the HUD and scroll with the trackpad:

```sh
cargo run --release -- --hud <library root>
```

The HUD keeps the window redrawing every frame, so that frame times can be measured at all; without it the window
only redraws when something changes.

## Options

| Option | Meaning |
| --- | --- |
| `--bench-scroll` | the scripted run described above |
| `--bench-seconds <n>` | length of that run, default 10 |
| `--hud` | start with the HUD shown |
| `--size <W>x<H>` | window size, default `1280x800` |
| `--mem-thumbs <n>` | thumbnails kept in memory, default 160 |
| `--workers <n>` | cover decoding threads, default: cores - 1, at most 4 |

Debug options that start the window in a given state:

| Option | Meaning |
| --- | --- |
| `--select <index>` | select this album (albums are sorted by title, the first one is 0) |
| `--open <index>` | open this album at startup |
| `--scroll-to <row>` | start with this grid row at the top |
| `--keys "<keys>"` | replay keystrokes after startup, for example `"j j l enter wait:500 g g shift-g"` |
| `--anim-scale <f>` | stretch all animations, `20` is slow motion |

## If it does not build

The default build turns on GPUI's `profiler` feature for the two `gpui` lines of the report. Should that feature fail
to compile on some platform, build without it:

```sh
cargo run --release --no-default-features -- --bench-scroll <library root>
```
