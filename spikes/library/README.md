# Library spike

A throwaway prototype for honeyamp: how fast can a real music library be scanned, cached
and searched, and what do its tags really look like.

It only reads the library; cache files go to `$XDG_CACHE_HOME/honeyamp-spike` (default
`~/.cache/honeyamp-spike`).

## What it does

| Command | What it measures or prints |
|---|---|
| `scan <root>` | Walks the tree, reads tags in parallel (lofty), builds the in-memory model, reads every `.lrc`. Prints file counts, time per phase, tracks per second and the model's memory. |
| `tags <root>` | Every tag key with counts per format, multi-valued tags, coverage of MusicBrainz IDs, sort names, loudness tags and dates, and everything that deviates from the expected folder layout. |
| `lrc <root>` | Parses every `.lrc` file and counts the format variants and the files that fail. |
| `cache <root>` | Writes the model to SQLite and to a postcard snapshot, then times loading it back. Repeats on a synthetic library of 100 000 tracks. |
| `load` | Loads the cache files once in a fresh process, for cold-start timing. |
| `query <root> <text>` | Searches names (fuzzy) and lyrics (substring), prints the best results per section with timings. |
| `bench <root>` | Simulates typing a set of queries character by character and prints the latency per keystroke, for the real library and for a synthetic one of 100 000 tracks. |

It reads `.opus`, `.flac` and `.mp3` files; every folder with tracks counts as one album.
The layout it was written for is
`<album artist>/<YYYY> - <album>/<disc>-<NN>. [<artist> - ]<title>.<ext>` with `cover.jpg`
and one `.lrc` (synced lyrics) per track next to the audio. A library laid out differently is
still scanned and searched; `tags` lists what deviates, and without `.lrc` files the lyric
search has nothing to find. Hidden files and folders are ignored.

`query` and `bench` scan the library themselves on every start and need no cache. Only
`load` needs a `cache` run before it. The shortest way to "how fast is it": `scan`, then
`bench`.

## Commands

In this folder (`spikes/library`), with a current stable Rust. Set `ROOT` to your library.
The cold measurements drop the Linux page cache and need `sudo`; skip those lines elsewhere.

```sh
cargo build --release
cargo test --release

ROOT=~/Music/library
BIN=target/release/library-spike

# Scan: warm (three runs in one process), then cold after dropping the page cache.
# The last line skips track durations and lyrics, the two most expensive parts.
$BIN scan "$ROOT" --repeat 3
sync; sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'; $BIN scan "$ROOT"
sync; sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'; $BIN scan "$ROOT" --no-properties --no-lyrics

# Reports.
$BIN tags "$ROOT" --examples 8
$BIN tags "$ROOT" --pictures        # also decodes embedded pictures, to count them
$BIN lrc "$ROOT"

# Cache: write and warm load, then one cold load per process.
$BIN cache "$ROOT"
sync; sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'; $BIN load
sync; sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'; $BIN load --synthetic

# Search. Use names from your own library: initials of an album title (fuzzy match),
# a name without its diacritics, a name typed on the wrong keyboard layout.
$BIN query "$ROOT" "fcbjag"
$BIN query "$ROOT" "sigur ros"
$BIN query "$ROOT" "ыщтшс нщгер"
$BIN query "$ROOT" "sonic youth" --tracks 100000   # on the synthetic library
$BIN bench "$ROOT"
```

Options: `--tracks N` sets the size of the synthetic library (default 100 000), `--runs N`
the repetitions of each cache load (default 9), `--rounds N` the repetitions of the typing
simulation (default 5; each keystroke counts with the median of its runs), `--limit N` the
results shown per section, `--min-quality PERCENT` the cut-off for loose fuzzy matches
(default 70), `--examples N` the examples shown per finding.

The synthetic cache files take about 330 MB; delete `~/.cache/honeyamp-spike` when done.

## Layout

| File | Contents |
|---|---|
| `src/scan.rs` | Directory walk, tag reading with lofty, model building, lyrics loading |
| `src/model.rs` | Artists, albums, tracks, lyrics |
| `src/tags.rs` | Tag and layout report |
| `src/lrc.rs` | LRC parser |
| `src/cache.rs` | SQLite and postcard caches |
| `src/fold.rs` | Text folding (case, diacritics, punctuation) and keyboard-layout conversion |
| `src/search.rs` | Fuzzy name index (nucleo-matcher) and lyric substring index (memchr) |
| `src/synth.rs` | Synthetic library: the real one replicated with varied words |
| `src/bench.rs` | Typing simulation |
