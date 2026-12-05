# honeyamp

A desktop music player for people who listen to albums. Written in Rust, for macOS and Linux.

honeyamp is at the very beginning: there is no player to run yet. The `spikes/` folder holds throwaway prototypes
that test the audio stack, library scanning, search and the user interface. Each one has its own README.

## Planned

- The album is the unit: a grid of covers, a queue of albums, no playlists and no ratings.
- FLAC, Opus and MP3 with gapless playback and ReplayGain.
- Cover files (`cover.jpg`) and synced lyrics (`.lrc`) next to the music.
- Instant search over albums, artists, tracks and lyrics, also from a global hotkey.
- Full keyboard control with vim-style keys.
- The music library is never modified.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
