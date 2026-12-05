# Audio spike

A throwaway prototype of honeyamp's audio stack. It answers one question before the real engine
is written: do Symphonia 0.6, the libopus adapter, rubato, rtrb and cpal play FLAC and Opus
correctly and without gaps, and where are the traps?

It is a small engine: a decoder thread decodes the queue track after track into one stream,
applies the loudness gain, resamples to the output rate if needed, and pushes the samples into a
lock-free ring buffer. A sink reads the other end: either a WAV file (used by every test) or the
default output device through cpal.

## Requirements

- Rust 1.89 or newer.
- CMake and a C compiler. libopus 1.6.1 is compiled from the sources bundled in the
  `opusic-sys` crate and linked statically; no system libopus is used.
  - macOS: the Xcode Command Line Tools and `brew install cmake`.
  - Debian or Ubuntu: `apt install cmake clang pkg-config libasound2-dev` (ALSA is for cpal).
- Only for `verify` and for the tests: `flac`, `metaflac`, `opusenc`, `opusdec` and `lame` on
  `PATH` (`brew install flac opus-tools lame`). A test whose tool is missing prints `SKIPPED`
  and passes. `play` needs none of them.

## Build and test

Run everything from this folder.

```sh
cargo build --release
cargo test --release
```

`cargo test --release -- --nocapture` also prints the measured error figures.

The tests generate a 24-second stereo sweep, cut it into three tracks at arbitrary sample
positions, encode each track on its own and play the queue through the engine:

- FLAC at the native rate must be bit-identical to the uncut signal (16 and 24 bit).
- FLAC resampled from 44.1 to 48 kHz must equal a one-pass resample of the uncut signal.
- Opus must have exactly the source's length and match `opusdec` at the boundaries too.
- MP3 must have exactly the source's length (encoder delay and padding from the LAME header).

## Commands

In the examples `audio-spike` stands for `cargo run --release --`, so the first one is typed as
`cargo run --release -- verify ~/Music/library`. A directory argument is searched recursively
for `.flac`, `.opus` and `.mp3` files, which are played in name order. To hear whether an album
plays without gaps, `play` is the only command needed.

### verify

```sh
audio-spike verify ~/Music/library
audio-spike verify ~/Music/library --opus-per-album 1 --quiet
```

Every FLAC file is decoded and the MD5 of the PCM is compared with the MD5 in the file's
STREAMINFO and with the output of `flac -d`. Every Opus file is compared with
`opusdec --rate 48000 --float`: the frame count must be equal and no sample may differ by more
than 1e-4.

Options: `--opus-per-album N` checks only the first N Opus files of each folder, `--quiet` prints
only failures and the summary, `--jobs N` sets the number of threads, `--no-flac-tool` skips
`flac -d`, `--min-age SECONDS` skips files modified more recently than that (default 60, so
that files still being copied are left alone).

### render

```sh
audio-spike render "$HOME/Music/library/Artist/1999 - Album" --out album.wav
audio-spike render track1.flac track2.flac --out out.wav --rate 48000 --bits 16 --gain off
```

Plays the queue into a WAV file and prints where each track starts and whether the total length
equals the sum of the track lengths. `--rate` defaults to the rate of the first track, `--bits`
is `16`, `24` or `32f` (default), `--gain` is `album` (default), `track` or `off`.

With `--gain off --bits 16` and no `--rate`, the audio data of a FLAC album's render is
byte-identical to the concatenated output of `flac -d`.

### play

```sh
audio-spike play "$HOME/Music/library/Artist/1999 - Album"
```

Plays the queue on the default output device at the device's current sample rate. It prints the
device name, sample rate, channel count and sample format at the start and, at the end, the
number of underruns. Enter stops playback. `--buffer-ms N` sets the size of the ring buffer
(default 2000).

Use an album whose tracks run into each other (a live recording, a continuous mix), in FLAC or
Opus. What to listen for: no click, no pause and no repeated fragment at the track changes, and
`underruns: 0` at the end.

A 44.1 kHz album on a device set to 48 kHz is resampled; that is the usual case on a Mac and is
meant to be tested. The default `--gain album` only turns the whole album up or down by the
amount in its loudness tags, so that albums play equally loud; it has no effect on the gaps.

### gain

```sh
audio-spike gain "$HOME/Music/library/Artist/1999 - Album"
```

Prints the loudness tags of each track and the gain that album mode and track mode would apply,
including the limit set by a peak tag.

`render`, `play` and `gain` take `--r128-offset DB`: the number of dB added to Opus
`R128_TRACK_GAIN` and `R128_ALBUM_GAIN` values. The default is 0, which is right for files
tagged by `rsgain` in Opus mode `r`: that mode stores gains relative to -18 LUFS, the same as
ReplayGain. Tags that follow RFC 7845 (relative to -23 LUFS, for example from `rsgain -o s`)
need `--r128-offset 5`.

### bench

```sh
audio-spike bench "$HOME/Music/library/Artist/1999 - Album" --repeat 3
```

Measures, per file and on one thread, the time to open the file, the time to decode it, the
decode speed as a multiple of real time, and the time to compute 2000 waveform peak buckets
(`--buckets N`).
