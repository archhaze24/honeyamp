# honeyamp

A desktop music player for people who listen to albums. Written in Rust, for macOS and Linux.

honeyamp is in early development: there is no player to run yet. What exists are its building blocks in `crates/`
and throwaway prototypes in `spikes/`, each with its own README.

## Planned

- The album is the unit: a grid of covers, a queue of albums, no playlists and no ratings.
- FLAC, Opus and MP3 with gapless playback and ReplayGain.
- Cover files (`cover.jpg`) and synced lyrics (`.lrc`) next to the music.
- Instant search over albums, artists, tracks and lyrics, also from a global hotkey.
- Full keyboard control with vim-style keys.
- The music library is never modified.

## A look at the main window

The gallery shows the main window with a made-up library and simulated playback:

```sh
cargo run --release -p honeyamp-ui --example gallery
```

On a Mac without full Xcode, add `--features runtime-shaders`. `-- --help` lists the options and keys;
`-- --covers <library folder>` shows your own covers.

## Thanks

honeyamp is heavily inspired by [MusicBee](https://getmusicbee.com/) and [Poweramp](https://powerampapp.com/). The
name says it too: the bee and the amp. Huge thanks to their authors.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
