# End-to-end routes

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

[Open the graph](routes.canvas) · Each branch starts at a decision or an alternate entry point.

## Route 01

**First album**. Add music folders, choose whether to go online and play the first album.

[A01 · First launch](start.md#a01) → [A02 · Choose a language](start.md#a02) → [A03 · Music folders](start.md#a03) → [A04 · Network permissions](start.md#a04) → [A05 · Enter the library](start.md#a05) → [B08 · Open an album](library.md#b08) → [B11 · Play an album](library.md#b11) → [R01 · Play or pause](playback.md#r01)

**Skip setup** · [A02 · Choose a language](start.md#a02) → [A06 · Skip setup](start.md#a06) → [A07 · Empty library](start.md#a07) → [D01 · Add a library folder](files.md#d01) → [D03 · Rescan the library](files.md#d03) → [B08 · Open an album](library.md#b08)

## Route 02

**From filtering to the queue**. The user finds an album and changes the playback order.

[B21 · Filter a tab](library.md#b21) → [B22 · Select a match](library.md#b22) → [B23 · Apply the filter](library.md#b23) → [B08 · Open an album](library.md#b08) → [B10 · Start at a track](library.md#b10) → [Q04 · Focus the queue](queue.md#q04) → [Q07 · Jump to a track](queue.md#q07) → [R03 · Change tracks](playback.md#r03)

**Search over the player** · [B23 · Apply the filter](library.md#b23) → [B26 · Clear the filter](library.md#b26) → [F02 · Search over the player](search.md#f02) → [F05 · Search by text](search.md#f05) → [F11 · Play a song or line](search.md#f11) → [Q04 · Focus the queue](queue.md#q04)

## Route 03

**Search results**. The user can queue a result or play it immediately.

[F01 · Open search](search.md#f01) → [F05 · Search by text](search.md#f05) → [F06 · Combine search fields](search.md#f06) → [F07 · Select a result](search.md#f07) → [F12 · Queue a result](search.md#f12) → [Q04 · Focus the queue](queue.md#q04) → [Q15 · Remove queue items](queue.md#q15) → [Q18 · Undo a queue change](queue.md#q18)

**Play now** · [F07 · Select a result](search.md#f07) → [F11 · Play a song or line](search.md#f11) → [R01 · Play or pause](playback.md#r01) → [R08 · Seek by steps](playback.md#r08) → [Q04 · Focus the queue](queue.md#q04) → [Q15 · Remove queue items](queue.md#q15)

## Route 04

**Recover the queue**. The user removes a range or clears the queue, then undoes the change before quitting.

[R01 · Play or pause](playback.md#r01) → [Q04 · Focus the queue](queue.md#q04) → [Q09 · Mark a queue item](queue.md#q09) → [Q10 · Mark a queue range](queue.md#q10) → [Q15 · Remove queue items](queue.md#q15) → [Q18 · Undo a queue change](queue.md#q18) → [W22 · Quit and restore playback](window.md#w22) → [Q19 · Restore the queue](queue.md#q19)

**Clear everything** · [Q04 · Focus the queue](queue.md#q04) → [Q17 · Clear the queue](queue.md#q17) → [Q05 · Leave an empty queue](queue.md#q05) → [B03 · Move the grid cursor](library.md#b03) → [Q04 · Focus the queue](queue.md#q04) → [Q18 · Undo a queue change](queue.md#q18)

## Route 05

**From selection to playlist**. The user saves marked tracks, edits the playlist and plays the saved copy.

[B03 · Move the grid cursor](library.md#b03) → [L01 · Mark an album](playlists.md#l01) → [L19 · Choose a playlist](playlists.md#l19) → [L21 · Save a new playlist](playlists.md#l21) → [L26 · Browse playlists](playlists.md#l26) → [L27 · Expand a playlist](playlists.md#l27) → [L35 · Play a playlist](playlists.md#l35) → [Q04 · Focus the queue](queue.md#q04)

**Edit the list** · [L26 · Browse playlists](playlists.md#l26) → [L44 · Rename a playlist](playlists.md#l44) → [L27 · Expand a playlist](playlists.md#l27) → [L40 · Remove playlist tracks](playlists.md#l40) → [L41 · Undo a playlist edit](playlists.md#l41) → [Q04 · Focus the queue](queue.md#q04)

## Route 06

**Lyrics and navigation**. The user goes from the queue to a timed word and returns to the library.

[Q07 · Jump to a track](queue.md#q07) → [T03 · Change tracks](lyrics.md#t03) → [T05 · Focus the lyrics pane](lyrics.md#t05) → [T06 · Show the lyrics cursor](lyrics.md#t06) → [T12 · Seek with Enter](lyrics.md#t12) → [T21 · Open full-screen lyrics](lyrics.md#t21) → [T32 · Return to the grid](lyrics.md#t32) → [B19 · Find the playing source](library.md#b19)

**Switch sources** · [T03 · Change tracks](lyrics.md#t03) → [T44 · Read local lyrics](lyrics.md#t44) → [T47 · Choose lyrics automatically](lyrics.md#t47) → [T51 · Select a lyrics version](lyrics.md#t51) → [T27 · Seek by line](lyrics.md#t27) → [T21 · Open full-screen lyrics](lyrics.md#t21)

## Route 07

**Lyrics sources**. Compare local and online lyrics, hide untimed text and restore it from the cache.

[S47 · Network access](settings.md#s47) → [P06 · Review LRCLIB access](plugins.md#p06) → [P07 · Change LRCLIB access](plugins.md#p07) → [T45 · Look up lyrics in LRCLIB](lyrics.md#t45) → [T51 · Select a lyrics version](lyrics.md#t51) → [T52 · Highlight a word or syllable](lyrics.md#t52) → [T21 · Open full-screen lyrics](lyrics.md#t21) → [T32 · Return to the grid](lyrics.md#t32)

**Untimed lyrics** · [S47 · Network access](settings.md#s47) → [S73 · Show synced lyrics only](settings.md#s73) → [T57 · Hide untimed lyrics](lyrics.md#t57) → [T55 · Handle untimed lyrics](lyrics.md#t55) → [T44 · Read local lyrics](lyrics.md#t44) → [T46 · Use local lyrics](lyrics.md#t46) → [T47 · Choose lyrics automatically](lyrics.md#t47) → [T56 · Mark a track as instrumental](lyrics.md#t56) → [T21 · Open full-screen lyrics](lyrics.md#t21)

## Route 08

**Test a setting**. Queue two tracks. In Settings, search for `previous_restarts`, press Enter twice, type `7` and save with Tab. Press Esc to leave search and Esc again to close Settings. Press `[` five seconds into the second track. The first track plays.

[W07 · Window menu](window.md#w07) → [S01 · Open settings](settings.md#s01) → [S07 · Search settings](settings.md#s07) → [S08 · Focus results](settings.md#s08) → [S11 · Edit a value](settings.md#s11) → [S12 · Save a value](settings.md#s12) → [S09 · Leave search](settings.md#s09) → [S13 · Close settings](settings.md#s13) → [R03 · Change tracks](playback.md#r03) → [S36 · Previous track threshold](settings.md#s36)

**Reset to 3 seconds under Modified and try again. The second track restarts** · [S36 · Previous track threshold](settings.md#s36) → [S01 · Open settings](settings.md#s01) → [S02 · Switch sections](settings.md#s02) → [S66 · Modified settings](settings.md#s66) → [S67 · Reset one setting](settings.md#s67) → [S13 · Close settings](settings.md#s13) → [R03 · Change tracks](playback.md#r03) → [S36 · Previous track threshold](settings.md#s36)

## Route 09

**Narrow window**. The user narrows the window during playback and presses Esc.

[B08 · Open an album](library.md#b08) → [B10 · Start at a track](library.md#b10) → [W03 · Toggle a side panel](window.md#w03) → [W05 · Switch layouts](window.md#w05) → [T22 · Narrow the window](lyrics.md#t22) → [T27 · Seek by line](lyrics.md#t27) → [T32 · Return to the grid](lyrics.md#t32) → [B01 · Switch tabs](library.md#b01)

**Return to the queue** · [W05 · Switch layouts](window.md#w05) → [W04 · Panels in narrow windows](window.md#w04) → [Q09 · Mark a queue item](queue.md#q09) → [W04 · Panels in narrow windows](window.md#w04) → [W25 · Choose from all tabs](window.md#w25) → [B01 · Switch tabs](library.md#b01)

## Route 10

**Install a service**. Install Yandex Music to browse as a guest. Review its permissions and choose Open service on its page. Playback stays unchanged.

[S01 · Open settings](settings.md#s01) → [S47 · Network access](settings.md#s47) → [P01 · Open Plugins](plugins.md#p01) → [P02 · Find plugins](plugins.md#p02) → [P11 · Connect the official catalog](plugins.md#p11) → [P18 · Download a package](plugins.md#p18) → [P24 · Read package permissions](plugins.md#p24) → [P27 · Install a package](plugins.md#p27) → [P66 · Open a music service](plugins.md#p66) → [U01 · Choose a source](service.md#u01)

**Cancel, install from a file with access off, then enable it** · [P18 · Download a package](plugins.md#p18) → [P28 · Cancel installation](plugins.md#p28) → [P20 · Install from a file](plugins.md#p20) → [P21 · Open a local package](plugins.md#p21) → [P26 · Install without access](plugins.md#p26) → [P27 · Install a package](plugins.md#p27) → [P31 · Review permissions before enabling](plugins.md#p31) → [P32 · Enable a plugin](plugins.md#p32) → [P66 · Open a music service](plugins.md#p66) → [U01 · Choose a source](service.md#u01)

## Route 11

**Sign in to Yandex**. Use a Yandex app with Music access. Choose Sign in and enter its Client ID. After browser approval, press Enter on Open service.

[P29 · Open a plugin page](plugins.md#p29) → [P54 · Sign in to a plugin](plugins.md#p54) → [Y10 · Enter the Yandex Client ID](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y10) → [Y11 · Copy the code](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y11) → [Y12 · Open the browser](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y12) → [Y13 · Authorize the app](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y13) → [P66 · Open a music service](plugins.md#p66) → [U01 · Choose a source](service.md#u01) → [Y17 · Open Home](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y17)

**With a saved Client ID, cancel the code dialog and request a new code** · [P54 · Sign in to a plugin](plugins.md#p54) → [Y14 · Cancel sign-in](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y14) → [P54 · Sign in to a plugin](plugins.md#p54) → [Y11 · Copy the code](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y11) → [Y12 · Open the browser](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y12) → [Y13 · Authorize the app](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y13) → [P66 · Open a music service](plugins.md#p66) → [U01 · Choose a source](service.md#u01) → [Y17 · Open Home](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y17)

## Route 12

**Filter a service list**. The player fetches more matches while the user changes focus or retries the request.

[P43 · Choose a provider](plugins.md#p43) → [U01 · Choose a source](service.md#u01) → [U02 · Switch tabs](service.md#u02) → [U26 · Filter a list](service.md#u26) → [U27 · Find initial matches](service.md#u27) → [U28 · Show more matches](service.md#u28) → [U29 · Move focus to results](service.md#u29) → [U30 · Play a filtered track](service.md#u30)

**Next page fails** · [U27 · Find initial matches](service.md#u27) → [U54 · Retry the next page](service.md#u54) → [U28 · Show more matches](service.md#u28) → [U29 · Move focus to results](service.md#u29)

## Route 13

**My Wave**. Start My Wave on Home or choose one track for recommendations. The queue refills with two tracks left.

[Y17 · Open Home](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y17) → [Y43 · Start My Wave](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y43) → [Y45 · Advance to another track](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y45) → [Y46 · Extend the queue](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y46) → [Y47 · Retry recommendations](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y47) → [Y46 · Extend the queue](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y46) → [Y45 · Advance to another track](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y45) → [R01 · Play or pause](playback.md#r01)

**Start from a track, pause and resume** · [U80 · Start track radio](service.md#u80) → [Y60 · Start My Wave from a track](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y60) → [Y46 · Extend the queue](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y46) → [Y44 · Pause My Wave](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y44) → [R01 · Play or pause](playback.md#r01) → [Y46 · Extend the queue](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y46)

## Route 14

**Switch sources**. Local and service queues stay separate. Closing the window on Home preserves the tab.

[Y40 · Play an album track](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y40) → [P42 · Open the provider menu](plugins.md#p42) → [P44 · Reset a provider](plugins.md#p44) → [U07 · Resume a library queue](service.md#u07) → [B01 · Switch tabs](library.md#b01) → [B11 · Play an album](library.md#b11) → [W22 · Quit and restore playback](window.md#w22) → [Q19 · Restore the queue](queue.md#q19)

**Return from the background** · [Y40 · Play an album track](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y40) → [Y53 · Restore Home](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#y53) → [W23 · Return from the background](window.md#w23) → [U05 · Find the playing album](service.md#u05) → [U06 · Find the playing track](service.md#u06) → [P42 · Open the provider menu](plugins.md#p42) → [P44 · Reset a provider](plugins.md#p44) → [B11 · Play an album](library.md#b11)

## Route 15

**Playlist client**. A client reads the playlist version, resolves a conflict and starts playback.

[X01 · Show the window](automation.md#x01) → [X07 · Check the API and listening time](automation.md#x07) → [X08 · Read library entries](automation.md#x08) → [X11 · Playlist snapshot](automation.md#x11) → [X12 · Write a playlist](automation.md#x12) → [X13 · Play a playlist](automation.md#x13) → [X10 · Read events](automation.md#x10) → [R01 · Play or pause](playback.md#r01)

**Version conflict** · [X12 · Write a playlist](automation.md#x12) → [X16 · API errors](automation.md#x16) → [X11 · Playlist snapshot](automation.md#x11) → [X12 · Write a playlist](automation.md#x12) → [X13 · Play a playlist](automation.md#x13) → [X10 · Read events](automation.md#x10)

## Route 16

**Reconnect a drive**. The player restores the position after a restart. The folder becomes unavailable and returns while paused.

[R08 · Seek by steps](playback.md#r08) → [R01 · Play or pause](playback.md#r01) → [X06 · Quit from the terminal](automation.md#x06) → [X01 · Show the window](automation.md#x01) → [Q19 · Restore the queue](queue.md#q19) → [D03 · Rescan the library](files.md#d03) → [R01 · Play or pause](playback.md#r01) → [X10 · Read events](automation.md#x10)

**No cache** · [X01 · Show the window](automation.md#x01) → [A07 · Empty library](start.md#a07) → [D01 · Add a library folder](files.md#d01) → [D03 · Rescan the library](files.md#d03) → [Q19 · Restore the queue](queue.md#q19) → [R01 · Play or pause](playback.md#r01)

## Route 17

**Start with a music service**. Connect a catalog without adding a music folder. Find plugins opens. Review and install a package to reach its plugin page.

[A01 · First launch](start.md#a01) → [A14 · Music services](start.md#a14) → [A04 · Network permissions](start.md#a04) → [P11 · Connect the official catalog](plugins.md#p11) → [P02 · Find plugins](plugins.md#p02) → [P18 · Download a package](plugins.md#p18) → [P24 · Read package permissions](plugins.md#p24) → [P27 · Install a package](plugins.md#p27)

**Use your own catalog** · [A04 · Network permissions](start.md#a04) → [P12 · Add a catalog](plugins.md#p12) → [P13 · Enter a catalog URL](plugins.md#p13) → [P14 · Enter a catalog key](plugins.md#p14) → [P02 · Find plugins](plugins.md#p02)

## Route 18

**Seek in a buffered track**. Pause while a service song loads, then press e. If a hint says you can only seek within the part that has loaded, wait and try again. Change your system's default output. The position should stay put. Resume and check that the song continues there.

[U01 · Choose a source](service.md#u01) → [U11 · Play from a track](service.md#u11) → [R01 · Play or pause](playback.md#r01) → [R07 · Seek with the pointer](playback.md#r07) → [R28 · Seek while a song loads](playback.md#r28) → [R08 · Seek by steps](playback.md#r08) → [R01 · Play or pause](playback.md#r01) → [U11 · Play from a track](service.md#u11)

**To test a fresh download, use a track without an offline copy. Run :network off. Settings → Network → Clear cached music keeps songs you saved with Keep offline. Run :network on. Replay the track to load it again** · [R01 · Play or pause](playback.md#r01) → [R26 · Handle revoked access](playback.md#r26) → [S52 · Clear cached music](settings.md#s52) → [U11 · Play from a track](service.md#u11)

## Route 19

**Play a match while typing**. Type a few words, select a match and press Shift+Enter in the filter field. Check which track plays next.

[B21 · Filter a tab](library.md#b21) → [B22 · Select a match](library.md#b22) → [B27 · Play while filtering](library.md#b27) → [Q04 · Focus the queue](queue.md#q04)

**Filter a music service list** · [U26 · Filter a list](service.md#u26) → [U27 · Find initial matches](service.md#u27) → [U30 · Play a filtered track](service.md#u30) → [Q04 · Focus the queue](queue.md#q04)

## Route 20

**Keep a playlist offline**. Use a service that allows saved copies. Press d on a playlist with a repeated song. Open an album with that song and press Shift+D. Disconnect while one track is still missing, play the others and find a saved song in search.

[U72 · Keep music offline](service.md#u72) → [S47 · Network access](settings.md#s47) → [U73 · Open Offline](service.md#u73) → [U74 · Play available tracks](service.md#u74) → [U75 · Search offline](service.md#u75)

**Refresh with Data Saver, retry after a denial and sign out** · [U72 · Keep music offline](service.md#u72) → [U46 · Save data](service.md#u46) → [U76 · Update a saved playlist](service.md#u76) → [U82 · Retry offline access](service.md#u82) → [U83 · Check a missing download](service.md#u83) → [U77 · Remove an offline copy](service.md#u77) → [U78 · Choose what to keep](service.md#u78)
