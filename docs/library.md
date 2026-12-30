# The library

Open the app menu (⋯) and choose **Add music folder…**, or run `:library-add <PATH>` in the
[command palette](commands.md). Both save the folder in [your config file](configuration.md#library)
and scan it without changing your music files.

## Files

- **Audio:** FLAC up to 24 bits (`.flac`), Opus (`.opus`), MP3 (`.mp3`), AAC and Apple Lossless as iTunes and
  Music write them (`.m4a`, `.mp4`), WAV (`.wav`), AIFF (`.aif`, `.aiff`, `.aifc`), Ogg Vorbis or Opus (`.ogg`,
  `.oga`: honeyamp looks inside the file to tell which), WavPack (`.wv`), Monkey's Audio up to 24 bits
  (`.ape`) and Musepack (`.mpc`, stream version 7 in stereo or version 8 in mono or stereo). Seeking far ahead in a Musepack
  file can take longer the first time.
  Core Audio Format (`.caf`) can contain mono or stereo AAC-LC, Apple Lossless, or linear PCM. CAF PCM supports
  16-, 24- and 32-bit integers, and 32- and 64-bit floats.
  A hybrid WavPack file plays from its `.wv` alone, as the lossy version; the `.wvc` correction file is not used.
  WavPack DSD and 32-bit Monkey's Audio files are listed but skipped when played.
  Other files, such as protected `.m4p` or `.wma`, are ignored.
- **Covers:** `cover.jpg` in the album folder. `cover.jpeg`, `cover.png`, `folder.*` and `front.*` (jpg, jpeg or
  png, any letter case) are accepted too, in that order. Without a cover file, the picture embedded in one of the
  album's tracks is used. After replacing the image, press `,R` to [rescan](#scanning).
- **Lyrics:** audio tags or a matching `.lrc` file next to the track, such as `1-04. Title.lrc` for `1-04. Title.flac`.
  See [Lyrics](#lyrics).

Files and folders that synchronisation tools and operating systems leave behind are skipped silently: Syncthing's
`.stfolder`, `.stversions`, temporary files and `*.sync-conflict-*` copies, `.DS_Store`, `._*`, `Thumbs.db`,
`desktop.ini` and the like. A folder that contains a marker file named `.korg-incomplete` (left there by a tagging tool while it works) is skipped with everything below
it, so an album still being prepared does not show up half done. Any other name is read, including names that start
with a dot.

## Folders

honeyamp is made for this layout, as [MusicBrainz Picard](https://picard.musicbrainz.org/) (a free tagger that
fills in tags from the MusicBrainz music database) can write it:

```text
<album artist>/<YYYY> - <album>/<disc>-<NN>. [<artist> - ]<title>.<ext>
```

for example `Slowdive/1993 - Souvlaki/1-04. Machine Gun.flac`. Names can supply:

- a missing album title from the folder name (`1993 - Souvlaki` gives `Souvlaki`). The original release date
  takes precedence over the folder year, which in turn takes precedence over the release date;
- the disc and track number from the file name: `1-04. Title`, `04. Title`, `04 - Title` and `04 Title` are
  understood.

The artist folder's name is never used: one folder can hold albums credited under different spellings.

**An album is a folder.** A folder that holds tracks of several releases is split by `MUSICBRAINZ_ALBUMID`; tracks
without the ID join the folder's release unless their `ALBUM` tag names another album. A multi-disc album is one
folder. Tracks lying directly in a library folder or in an artist folder are grouped into albums by their release ID
or `ALBUM` tag; those that name no album become the "non-album tracks" of their artist.

### The same album in two library folders

In a tag editor, check the MusicBrainz release ID in each copy's [tags](#tags). FLAC and Opus use `MUSICBRAINZ_ALBUMID`.

- Matching release IDs share one tile.
- Different IDs, or an ID on just one copy, give you two tiles.
- If neither copy has an ID, honeyamp matches the album artist and title. It ignores case and extra spaces,
  but punctuation counts.

For a shared tile, the grid shows the copy in the first available folder. To prefer your FLAC files over the Opus copies,
type `:open-config` in the player and press Enter. Put the FLAC folder first in the [`roots`](configuration.md#library) list,
save the file and run `:reload-config`.

If only the Opus copy has a bonus track, put its folder first and reload the settings.
Select the track and [press Shift+P to add it to a playlist](browsing.md#playlists).
You can then put the FLAC folder first again and reload. The bonus track disappears from the album tile
but still plays from the playlist while the Opus folder is available.
If you rename the file, keep its tags and [rescan the library](#scanning).

Reordering folders leaves queued tracks on their current files while those files remain available.
To try the new priority, select the album tile and press `o` to check its folder before you queue it.
Press Shift+I during playback to see the format in the player bar.
If you unplug the FLAC drive, playback continues at the same position in an Opus file with
[matching track tags](#correct-a-title-or-move-a-track). honeyamp cannot compare the audio across
formats. For different performances, use distinct MusicBrainz release track IDs (`MUSICBRAINZ_RELEASETRACKID`). If you have no
MusicBrainz IDs, give the tracks different titles.
Albums found only on the disconnected drive stay visible. They play again when you reconnect it.

## Tags

Vorbis comments (FLAC and Opus) and ID3v2 (MP3) are read, and APEv2 tags (WavPack, Monkey's Audio and Musepack) by the same
names as Vorbis comments. Names in ID3v2 follow what Picard writes.

For CAF, honeyamp reads text tags such as title, artist, album and track number. Put the cover next to the files
as `cover.jpg`.

| What | Vorbis comment | ID3v2 |
|---|---|---|
| Title | `TITLE` | `TIT2` |
| Artist (as displayed) | `ARTIST` | `TPE1` |
| The individual artists | `ARTISTS` (repeated) | `TXXX:ARTISTS` |
| Album | `ALBUM` | `TALB` |
| Album artist | `ALBUMARTIST`, `ALBUM_ARTIST` | `TPE2` |
| Sort names | `ARTISTSORT`, `ALBUMARTISTSORT` | `TSOP`, `TSO2`, `TXXX:ALBUMARTISTSORT` |
| Track number | `TRACKNUMBER`, `TRACK` (`4` or `4/12`) | `TRCK` |
| Disc number and total | `DISCNUMBER`, `DISC`, `DISCTOTAL`, `TOTALDISCS` | `TPOS` |
| Release date | `DATE`, `YEAR` | `TDRC`, `TYER` |
| Original release date | `ORIGINALDATE`, `ORIGINALYEAR` | `TDOR`, `TORY`, `TXXX:originalyear` |
| Genre | `GENRE` (repeated for several) | `TCON` |
| MusicBrainz IDs | `MUSICBRAINZ_ARTISTID`, `MUSICBRAINZ_ALBUMARTISTID`, `MUSICBRAINZ_ALBUMID`, `MUSICBRAINZ_RELEASEGROUPID`, `MUSICBRAINZ_TRACKID`, `MUSICBRAINZ_RELEASETRACKID` | the `TXXX:MusicBrainz …` frames and `UFID` |
| Loudness | `REPLAYGAIN_TRACK_GAIN`, `REPLAYGAIN_TRACK_PEAK`, `REPLAYGAIN_ALBUM_GAIN`, `REPLAYGAIN_ALBUM_PEAK`, `R128_TRACK_GAIN`, `R128_ALBUM_GAIN` | the `TXXX:REPLAYGAIN_…` frames |

Tag names are compared without regard to letter case. A tag with several values is read as several values (repeated
Vorbis comments, NUL-separated ID3v2.4 values); names are never split at commas, slashes or `feat.`.

How the tags become an album:

- **Year:** the original release date, else the year in the folder name, else the release date. Shown and sorted
  as the album's year.
- **Album artist:** the album artist tag. Without one, the track artist when every track names the same artists,
  otherwise "Various Artists".
- **Disc and track:** the tags, else the file name; disc 1 when nothing says otherwise. Tracks play in disc and
  track order.

Loudness tags are explained in [Playback](playback.md#loudness).

## Artists

An artist is a MusicBrainz artist ID, with every spelling it is credited under: "Dusk" and "DUSK" with the same ID
are one artist, and each album keeps the spelling it was tagged with. `ARTISTS` and the artist ID tags let a track or
album credited to several artists appear under each of them.

A credit without an ID (an album that is not on MusicBrainz, say) is joined to the artist with an ID that carries
the same name: first among the artists of the same folder, then in the whole library. Names are compared ignoring
letter case and diacritics. When several artists with IDs carry the name, or none does, the credit stays an artist
of its own, keyed by its name. Either way honeyamp notes it among the album's [tag warnings](#tag-warnings).

## Lyrics

honeyamp reads lyrics from a matching `.lrc` file and from audio tags. Timed lyrics take precedence
over plain text. If both have timestamps or both are plain, the `.lrc` file wins. Empty files are skipped.
To hide plain text without changing your files, turn on [Synced lyrics only](playback.md#lyrics).

Supported tags include `LYRICS`, `SYNCEDLYRICS` and `UNSYNCEDLYRICS` in Vorbis comments and APEv2,
ID3v2 lyrics (plain `USLT` or millisecond-timed `SYLT`), and the iTunes lyrics field (`©lyr`).
Text fields can contain plain words or LRC timestamps.

For timed lyrics, honeyamp understands

- timestamps such as `[01:23.45]`, `[01:23.456]`, `[01:23]`, also with `:` or `,` before the fraction;
- several timestamps in front of one line;
- lines in any order;
- UTF-8 or UTF-16 text, LF or CRLF line ends, a byte order mark;
- an `[offset:…]` tag, which is applied;
- word timing marks inside a line (`<01:23.45>`), which are dropped;
- timed lines without text, which mark an instrumental gap: three dots that light up one by one until the next line.

How the lyrics are shown, and how to shift them when they are early or late, is in
[Playback](playback.md#lyrics).

## Scanning

At startup, honeyamp shows your saved library while it checks for new and changed files.
If you removed a folder in [the config file](configuration.md#library) while the player was closed,
it scans the remaining folders before showing any albums or restoring the queue.
Your files stay on disk. Queued tracks switch to matching copies in the remaining folders.

- If you remove a folder while listening, honeyamp drops tracks without a copy. If the current track
  disappears, playback moves to the next available track or stops at the end of the queue.
- If you remove it while the player is closed, tracks without a copy count as
  [missing when the queue reopens](playback.md#resume-after-quitting).

After an update that changes how honeyamp reads tags, the scan also checks older files.

While it runs, honeyamp watches the folders and rescans what changed once the changes have stopped for about two
seconds. A folder that appears later or is mounted again (an external drive) is noticed within a few seconds. To
scan everything again, press `,` then Shift+R, or choose **Command palette** from the title-bar menu and enter
`rescan-library`. A scan that takes more than a moment shows its progress in the player bar.
[Work in the background](commands.md#work-in-the-background)

If a drive is unplugged, honeyamp keeps its albums in the library and still scans the other folders.
To check for unreadable files, quit the player and [start it in a terminal](cli.md).
After each scan the terminal lists the first 20 files honeyamp skipped, the reasons and how many more it skipped.

### Correct a title or move a track

If you rename a file or move an album, keep its tags. A scan follows `MUSICBRAINZ_RELEASETRACKID`
or the combination of `MUSICBRAINZ_ALBUMID`, `MUSICBRAINZ_TRACKID` and disc and track numbers.
Without those tags it matches the album artist, album title, disc and track numbers, and track title.
If your tag editor adds MusicBrainz IDs, keep those names and numbers intact for the first scan.

To correct a FLAC title without a MusicBrainz ID, let the first scan finish before editing the file.

1. If you adjusted the lyrics, play the track and type `:lyrics-offset` to see the current timing. Press Esc.
2. Change just the title in your tag editor. If you rename the file, give any `.lrc` lyrics file the same base name.
   Save, then press `,` and Shift+R in honeyamp.
3. Check the new title in the queue and any saved playlists. Your [listening history](playback.md#play-counts)
   and lyrics offset follow the song.

honeyamp compares the audio checksums stored in both versions of the FLAC file. If you have the FLAC tools,
`metaflac --show-md5sum "song.flac"` prints that checksum. All zeros mean the file has none.
If the checksum is missing or a second copy of the same recording still has the old title, the playlist,
play count and lyrics offset stay with that title. The playlist can still play that copy, even an Opus file.
If no copy remains, the entry is unavailable. Restore the original tags and rescan to get it back.

Two FLAC recordings can have the same names and numbers. Without the MusicBrainz IDs listed above,
honeyamp uses different audio checksums to tell them apart. It remembers which one you queued. Even if the
other recording appears on the album tile, it won't take over the first recording's plays.
To queue a different copy, [put its library folder first](#the-same-album-in-two-library-folders).
If you remove the original, its playlist entry stays unavailable until you reconnect its drive or
put the file back and rescan.

If you also need to clear the [cache](#the-cache), **quit honeyamp first**. It saves checksums for FLACs in your
queue, playlists and history when you quit. Keep the [data folder](getting-started.md#where-honeyamp-keeps-its-files).
With honeyamp closed, remove just `library/` from the cache and edit the title. Keep the album, disc and track number tags.
[Reopen honeyamp and press Space once](playback.md#resume-after-quitting). You can do this while
the automatic scan runs. The new title carries over only if a single FLAC matches the saved checksum
and album position. Two matching files, even identical copies, leave the playlist under the old title.
If that title is gone, restore it on one copy and rescan.

## Yandex Music

Open **Settings → Plugins → Installed** and choose **Yandex Music** under **Music source**.
If it is missing, [install the plugin and sign in](plugins.md#music-sources).

Turn on **Settings → Network → Network access**.
Your account must be able to play the full track as an MP3. The player checks when you request the copy.
Only save music you have permission to copy.

Select a track in the catalog, search results, queue or a [local playlist](browsing.md#playlists).
Press ⌘⇧C on Mac or Ctrl+Shift+C on Windows and Linux to copy an MP3. You can also right-click the track and choose **Copy to clipboard**.
Use the same shortcut on an album or playlist cover, or right-click and choose **Copy album as ZIP**
or **Copy playlist as ZIP**. If **Copy file** or **Copy ZIP** appears, click it or repeat the shortcut
on the same item. On Linux, wait for that button before pressing again. Paste the file into a folder.
If the clipboard fails, click **Show file** or **Show ZIP** to open the folder that holds the copy.
To take a playlist to another computer, extract the ZIP on your drive. It contains both the playable tracks
and `Playlist.m3u8`. Open that file in a player that supports M3U8.

**Save to local library** puts the MP3s on the drive. If playlists are off, no download starts for a playlist.
Turn on **Settings → Queue → Playlists** and save it again.
Find it in [Local library → Playlists](browsing.md#playlists) on this computer, in order and with repeats.
Saving again reuses a list with the same name, tracks and order. If you have edited it, you get a separate copy.

To add a destination, type `:source`, select **Local library** and press Enter.
Choose **⋯ → Add music folder…** for each folder. Use `:source` to return to Yandex Music.
Select a track, album or playlist and press ⌘⇧D on Mac or Ctrl+Shift+D on Windows and Linux.
In the [search window](search.md#the-popup), highlight a result with the arrow keys and use the same shortcut.

With one music folder, the download starts right away. With several, the shortcut opens a list of folders.
The first folder is selected. Use ↑ or ↓ to change it, then press Enter to save or Esc to cancel.
You can also right-click a track, album or playlist and choose **Save to local library**.
With several folders, choose the entry that names the one you want.
If folders share a name, both menus show enough of each path to tell them apart,
such as `East/Library/Music` and `West/Library/Music`.

If the selected folder is missing or looks empty after holding music, honeyamp stops and names the folder.
Reconnect the drive and try again, or choose another folder. A new empty folder works too.

Honeyamp groups tracks by album artist and release, for example
`Yandex Music/Sky/2024 - Night/1-05. Rain.mp3`. The two numbers identify the disc and track.
When available, the MP3 includes the track and album artists, title, album, year, genre, disc, track number and cover.
honeyamp rescans after saving. It never overwrites an existing track.
For a single track, **File already exists** means the name is taken. The player hasn't compared the recordings.
When saving an album or playlist, honeyamp compares each existing file with the new copy.
If the contents differ, honeyamp stops and shows the file name. The original and completed tracks stay intact.
Look for that name in the release folder under `Yandex Music`. To keep both MP3s, save to another music folder.
For a playlist, put that destination first in your music folders as described below.

If you see **Files saved. Another copy differs**, the MP3s are on disk but the playlist is missing.
Keep the drive connected. The message names the folder and file honeyamp would play from an
[earlier folder](#the-same-album-in-two-library-folders) instead of the downloaded track.
Run `:open-config`. Move the download folder to the start of the [`roots` list](configuration.md#library).
Save the file, run `:reload-config` and save the playlist again.

Wait for **Saved to local library** before ejecting the drive.
**Skipped** counts unavailable tracks in both downloads and ZIPs.
Compare the album folder, saved playlist or extracted `Playlist.m3u8` with the service's track list, including repeats.

Press Esc to cancel. Signing out or changing accounts
through honeyamp also stops the transfer. Completed MP3s stay in your library. Cancelling
a copy discards the temporary ZIP. Copying never adds tracks to your library.

## The cache

What honeyamp learns from the music folders is kept in its cache folder (`~/Library/Caches/honeyamp` on macOS,
`~/.cache/honeyamp` on Linux; see [Getting started](getting-started.md#where-honeyamp-keeps-its-files)):

- `library/`: the library index that honeyamp reads at startup;
- `covers/`: three images of each cover (the grid thumbnail, the large cover, a tiny blurred one that tints the
  window), made when the cover first shows; the colour of each cover goes into the index;
- `waveforms/`: the waveform of each track for the seek bar, about 12 KB per track, made when the track first plays.
  It also tells the track's peak, which the [loudness](playback.md#loudness) of Opus files needs;
- `lyrics-lrclib/`: what [LRCLIB](playback.md#lyrics-from-lrclib) returned, one
  small file per track, also when it had nothing;
- `artist-pictures/`: the [artist pictures](browsing.md#artist-pictures), about 50 KB each, and a note for the
  artists without one.

**Settings → Library → Build caches automatically** prepares missing items on startup and after
changes to the music folders. When you upgrade from 0.5.0, press `a` or select this option in
[Background tasks](configuration.md#upgrading-honeyamp), then press Enter.
To build only waveforms and covers, turn off **Network access** in **Settings → Network**.
With network access on, enabled plugins can send [track details and artist names](configuration.md#what-the-services-receive)
to look up lyrics and photos.

For a one-time build, run [`:build-caches`](commands.md#building-the-caches). It shows a time and space
estimate and waits for you to press Enter. Press Esc to cancel. With network access, enabled plugins
also look up missing lyrics and artist photos.
For 10,000 tracks the waveforms take about 120 MB.

## Tag warnings

While building the library, honeyamp notes what looks wrong in an album's tags, for you to fix in a tagger. An album
with warnings has a small amber triangle in the top-left corner of its cover in the grid. Click it or press `!`
on the selected album. Page Up and Page Down scroll long lists. Esc or `!` closes the list.
If the warning card hides the selected track, press Enter to reveal it. A second press plays it or, if you
[marked tracks](keyboard.md#an-open-albums-tracks), closes the album.

After you fix the tags, the next [scan](#scanning) clears the warning. Wait a few seconds or press `,R` to scan now.
When a warning gives a count, check the [tags](#tags) of each file in your tag editor.
The cursor stays on a track honeyamp recognises on the same album. Adding or changing a MusicBrainz release ID,
renaming a song or changing its number can break that match. Press `,f` and [search by title](search.md) to find it again.

| Warning | Means |
|---|---|
| Artist "X" has no MusicBrainz ID and was matched to the artist of that name | A credit without an ID was joined to an artist with an ID (see [Artists](#artists)). |
| Artist "X" has no MusicBrainz ID, and several artists have that name, so it was not matched | The credit stays an artist of its own. |
| Artist "X" has no MusicBrainz ID / Artists "X", "Y" have no MusicBrainz ID | No artist with an ID has these names. |
| No MusicBrainz release ID | The release tag (`MUSICBRAINZ_ALBUMID`) is missing. |
| No date tags; the year 1993 comes from the folder name | |
| No year in the tags or the folder name | |
| No cover: no cover file and no embedded picture | |
| 2 of 12 tracks have no loudness tags | These tracks play without loudness normalisation. Not shown with `gain = "off"`. |
| Tracks disagree on the album artist: "X", "Y" | Also: "3 of 12 tracks have no album artist tag". |
| Track 1-04 appears more than once; track 1-07 is missing; disc 2 is missing; 1 of 12 tracks has no track number tag | Numbering that does not add up. |

A playing track without loudness tags also shows a small mark beside its title in the player bar.

MusicBrainz is a music database. Its IDs distinguish artists with the same name and different releases
of an album. To see missing IDs and check matches based on names alone, turn on **Settings → Library →
Tag warnings** or [run](commands.md) `:musicbrainz-warnings on`. These warnings are off by default.
Run `:musicbrainz-warnings off` to hide them together. Other warnings, such as missing covers, stay visible.
