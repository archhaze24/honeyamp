# honeyamp

A desktop music player for people who listen to albums. Written in Rust, for macOS and Linux.

honeyamp is in early development: it plays and searches a library, but expect rough edges.

- The album is the unit: a grid of covers, a queue of albums, no playlists and no ratings.
- FLAC, Opus and MP3 with gapless playback and ReplayGain.
- Cover files (`cover.jpg`) and synced lyrics (`.lrc`) next to the music.
- Instant search over albums, artists, tracks and lyrics, also from a global hotkey.
- Full keyboard control with vim-style keys.
- The music library is never modified.

## Build and run

You need [Rust](https://rustup.rs) and CMake. On a Mac: `brew install cmake`. On Debian or Ubuntu:

```sh
sudo apt install cmake clang pkg-config libasound2-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev
```

Then:

```sh
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
cargo run --release -p honeyamp
```

On a Mac with only the Command Line Tools instead of full Xcode, run `cargo run --release -p honeyamp --features
runtime-shaders` instead. To get a real `honeyamp.app` with its icon, run `sh packaging/macos/bundle.sh` (it adds
that feature itself); see [packaging](packaging/README.md).

The first start shows an empty window. In the window, type `:` to open its command line, then `library-add ~/Music` (with the path
to your music folder) and Enter. Your albums appear in a grid: move with the arrow keys or `h` `j` `k` `l`, press
Enter to open an album, Shift+Enter to play it, Enter on a track to play from it, or click. Space pauses, `]` and
`[` skip. `/` filters the current view as you type: only the albums (or artists, years, genres) whose title,
artist, tracks or lyrics match stay. Option+Space (Alt+Space on Linux) opens the search from any application. `?`
lists all keys.

The built program is `target/release/honeyamp`: `honeyamp --help` lists the commands for the terminal, and
`honeyamp default-config` prints a config file with every setting explained.

## Thanks

honeyamp is heavily inspired by [MusicBee](https://getmusicbee.com/) and [Poweramp](https://powerampapp.com/). The
name says it too: the bee and the amp. Huge thanks to their authors.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
