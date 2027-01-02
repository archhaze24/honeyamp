# Playback

## Playing and the queue

With nothing marked, Shift+Enter on an album or Enter on one of its tracks replaces the queue with that album.
With [items marked in the library](browsing.md#selecting-several-albums-or-tracks), Shift+Enter or `p` replaces the queue
with just those items in the order shown by Shift+Space. Enter opens or closes the album. To keep the queue,
use `i` to play the selection next or `a` to add it to the end; a track queued this way is queued alone. `r` adds a
random album to the end.

| Key | What it does |
|---|---|
| Space | Play or pause |
| `]`, `[` | Next track; previous track |
| `}`, `{` | First track of the next album in the queue; the start of this album, or the previous album near its start |
| `w` or Shift+Left | Go back 10 seconds |
| `e` or Shift+Right | Go forward 10 seconds |
| `+` or `=`, `-` | Volume up or down by 5 |
| `m` | Mute or unmute |
| `s` | Shuffle: off, tracks, albums, in turn |
| `R` | Cycle through repeat modes |
| `,x` | Stop |

You can also use the side buttons on your mouse in any honeyamp window, including Sound and
full-screen lyrics. **Forward** raises the volume by five percentage points. **Back** lowers it by five.
Keep holding after the first step to change the volume one point at a time. Release the button,
move the pointer out of the window or switch windows to stop.

On macOS, [swipe left with two fingers](configuration.md#appearance) over the library grid for
the next tab or over the cover in the playback bar for the next track. Swipes never change the
volume. If a side button has no effect, check your mouse app. If the button is set to **Swipe**,
choose **Back** or **Forward** in the profile for honeyamp if available. Keep your trackpad settings.

For a music service playing elsewhere, see [Playback on another device](#playback-on-another-device).

By default, `[` restarts a track after the first three seconds. A restart counts as one step.
For example, `3[` goes back three tracks at the start of a song and two tracks six seconds in.
To change the threshold, press `:` in the main window to open the [command palette](commands.md), type `open-config`,
and press Enter. In the [config file](configuration.md#playback), look for `previous_restarts_after_seconds` under
`[playback]`.

Shuffle by **tracks** plays the tracks of the queue in random order. Shuffle by **albums** plays the albums in random
order, each album's tracks in order. Tracks already played keep their places.

The queue groups tracks by album or by the playlist you queued. Its heading shows the shuffle mode and time left in the queue.
Dimmed tracks are behind you in playback order. **Up next** on the full-screen lyrics screen
shows the order you will hear.

In the main player bar, click the speaker to mute or unmute. The dimmed slider shows
the saved volume. The speaker works the same way in [full-screen lyrics](#lyrics)
unless the window is too narrow for the slider. Then click the speaker to open the slider
and a separate mute button.

Press `m` to mute or unmute in either view. If you mute while dragging the slider,
release the mouse button without moving to stay muted, even after a resize. Clicking
the slider, dragging it to a new level or pressing `+`, `-` or either side mouse button unmutes playback.
In the grid or queue, press [`zz`](browsing.md#moving-between-areas) to see your selection again.
Changing areas with Tab clears marks.

While the queue has keyboard focus, a track change keeps your selection in place, even when
the next album starts. Esc clears all marks first. With nothing marked, Esc returns to the grid and follows playback again.

Press `R` or click Repeat next to the volume control to cycle through off, the whole queue, the queued part of the current album or playlist, and one track. To check the mode, type `:repeat` and read the value in the command palette, then press Esc. You can also hover over Repeat. Playlist repeat includes tracks from every album in that queued copy. When a queue, album or playlist loops, Previous near the start of the first track wraps to the last track in playback order. With one track on repeat, Next still skips to the next track.

With repeat off, honeyamp stops at the end of the queue unless `queue_end` in the config says to go on with the
next album of the current view or with a random album. The album to go on with is queued as the last track starts,
so the change is gapless too; a queue that goes on like this keeps only its 500 most recently played tracks.

### Resume after quitting

When you quit, honeyamp saves your queue, position, volume and mute setting. It reopens paused.
If you used Stop or the stream cannot seek, the track starts at the beginning.

Press Space once to resume. If you [moved the current file](library.md#correct-a-title-or-move-a-track),
honeyamp scans the library first and plays the track as soon as it finds it. Press Space again to stay paused.

Tracks still listed on an unplugged drive count as present. Reconnect it to play them.
If more than half the tracks are missing from the library, the queue stays empty. honeyamp keeps the
saved queue across restarts. To restore it, add the [removed folder](library.md#scanning) back or
reconnect the drive and run `:rescan-library`.
To discard the saved local queue, press `,c` while it's active or start a new local queue.

Playing a music service leaves the saved local queue in place. To return to it, choose **Local library**
with `:source`. If files were missing, reconnect your drives, run `:rescan-library` and wait for the scan
to finish before you [resume with `:resume-library`](browsing.md#playlists).

If half or fewer are missing after the scan, honeyamp removes just those tracks. When they return,
select them and press `a` to add them back. If the current track was missing, playback stays stopped.
Press Space to play the next available track or start over if the queue has ended.

### Playback controls

Keys that change something the window does not plainly show (shuffle, volume, mute, zoom, the lyric offset, a
random album) say what they did in a short message at the bottom of the window.

With `pause_at_zero_volume = true` in the `[playback]` part of the [config](configuration.md#playback), turning the
volume down to 0 while a track plays pauses it, and the message says `Volume 0% · paused`. Turning the volume up
again does not resume: press Space when you want the music back. Muting never pauses.

If a music service asks you to wait when a track starts, honeyamp shows the wait time and tries once more.
Pause to hold the retry until you resume. Skipping the track or stopping playback cancels it.
If the service asks you to wait again, playback pauses on that track. Press Space after the wait to resume.
For other HTTP errors, select the track in the queue and press Enter to retry. If several tracks fail, open
the [plugin page](plugins.md#open-a-plugin), check that the source is enabled and sign in if prompted.

### Playback on another device

A music service can let you control playback on another device. For example, Spotify Connect
controls a song you start in Spotify. Your local song and its position stay in honeyamp.

1. [Open the Spotify plugin](plugins.md#open-a-plugin), sign in and choose **Spotify Connect** under **Playback device**.
2. In the Spotify app, use the same account. Select the device and play a song. Spotify remembers which device is active.
3. In the main honeyamp window, type `:plugin` followed by a space. Choose **Spotify Connect · Use player controls** and press Enter.

If the song doesn't appear, check that the plugin is enabled and the song is playing on the selected device.
To retry, disconnect with × if it's visible on the playback bar, then repeat steps 2 and 3.

When the device's song appears in the playback bar, Space pauses or resumes it and `[` and `]` switch tracks.
The queue you were listening to in honeyamp stays paused, even if you're browsing a different library.

- Use `w` and `e` to skip back or ahead 10 seconds if the device reports the track length.
- Press `?` and type a key. If the device can't use it, the guide explains why above the selected row.
  When available, `s` shuffles tracks and `R` cycles through repeat all, repeat one and off.
  The side mouse buttons control the remote device when it supports volume changes. Otherwise, adjust the volume on the device. Local volume stays unchanged.
- Press `a` on a track in the same service or Shift+Enter on a [search result](search.md#music-service-results)
  to add it to the end of the device's queue. You cannot queue whole albums, insert a track next or edit your paused honeyamp queue.

Click × in the playback bar or press `,x` to disconnect. When your previous track reappears,
press Space to resume it at the saved position.

Disconnecting or quitting honeyamp asks the device to pause. If the connection drops,
check the device. It may keep playing. Use `:stop` if × is still visible.
If your track doesn't come back, [select the library you were listening to and resume its saved queue](browsing.md#playlists).

## Gapless playback

honeyamp opens the next file before the current one ends. It removes the silence added by encoders
when the file reports that delay or padding. You can edit the queue while an album plays without
adding a pause between tracks.

honeyamp converts tracks to the sample rate of the system's default output when needed.
When the track rate changes, it uses the audio on each side of the join to avoid adding a click.
Open [Sound](#sound) and press `i` for **Signal path**. **Track** shows each file's rate. The output keeps its own rate.

Mono files play on both channels. Files with more channels are mixed down to stereo. FLAC files
with more than 24 bits and Opus files with more than two channels are not supported.

## Sound

Press `ge` in the player, `g` followed by `e`. You can also choose **⋯ → Sound** at the top right
or type `:eq` and press Enter. Hold Shift for a single capital letter such as `A`. For shortcuts with Ctrl, use Shift only when listed.
Use `[` and `]` to switch tabs. Shortcuts beside a control work on that tab. Those in the header work on every tab.
Move left and right with `h` and `l`, down and up with `j` and `k`.
The arrow keys work too. Moving between controls leaves the sound alone.
Drag a window edge to give the graph more room. Sound remembers the size until you quit honeyamp.

Press Enter on a number to see its limits at the bottom of Sound.
Use `h` or `j` to lower it and `k` or `l` to raise it. Hold a key to move faster.
To enter a value directly, start typing on the number without pressing Enter first.
If it falls outside the limits, use Backspace to correct it.
Press Enter to keep the change or Esc to cancel.
Dragging a point or slider saves the change as you go. If you started editing it with the keyboard,
you can continue with the mouse and still press Enter to save or Esc to cancel the whole edit.
Press Esc again to close Sound. Closing the window discards an unfinished edit and keeps the track playing. honeyamp remembers your equalizer (EQ) settings when you quit, even without a named preset.

To switch presets without opening Sound, use **Settings → Audio → Preset**.
On **Equalizer**, press `s` to [save a preset](#presets-and-headphones) before trying another.

Sound affects only audio that honeyamp plays. If you [control Spotify](#playback-on-another-device),
use Spotify's own sound settings, even when both apps use the same headphones.

Before choosing **Use player controls**, press Enter to confirm a number or choose **Apply**
in a preview. Switching to Spotify cancels unfinished keyboard edits.

To disconnect, run `:stop` in the main window or click × in its playback bar. The controls in Sound return automatically.
Press Space in the main window to resume your local queue.

### Equalizer

The EQ is off on first use. Each band controls a range of frequencies. Gain makes that range louder or quieter.
Changing a band's filter type, gain, frequency or Q turns the EQ on.
**Parametric** starts with five bands at 0 dB, so the sound is unchanged. Each point controls one band.
Click **Graphic** for sliders at fixed frequencies. Press `m` to switch between the two modes.

**Graphic** gives you 3 to 32 sliders. Raise the sliders on the left for more bass or on the right
for more treble. From the slider row, press `k` to reach **Bands**, type a number and press Enter.
On the slider row, choose a band with `h` or `l`. Press Enter, use `j` or `k` to make that range
quieter or louder and press Enter again. For an exact gain, press `k` then `l` from the slider row.
Type the number of decibels and press Enter.

**Parametric** lets you place up to 32 filters on the graph. Click **+** or press `a` to add one in the widest gap on the graph. The bin removes the selected point.
For a point at 300 Hz, run `:eq add 300` in the main window.
Click a point and choose its type under **Filter**. Drag sideways to change frequency.
For **Bell**, **Low shelf** and **High shelf**, drag vertically to change gain.
If you started the edit with the mouse, release the button to keep the change.
For more bass, try a **Low shelf** at 100 Hz with +2 dB.
To soften a narrow range, try a **Bell** and lower its gain. Scroll over the point
to change **Q**. A higher Q narrows the affected range. Click a number to enter an exact value. Click **Apply** to keep it or click outside the dialog to cancel.
To tame harsh treble, try a **High shelf** at 5 kHz with −2 dB. A shelf changes one end of the range
by a fixed amount. A cut rolls off more and more of that end. Try **Low cut** for rumble, **High cut**
for hiss or **Notch** to remove a single ringing frequency. The cut filters and **Notch** have no gain control.
Only the selected mode affects the sound. Switching modes preserves both sets of edits. [Assigning headphones](#presets-and-headphones)
keeps both sets for that output. Loading an EQ preset selects its mode and leaves the other mode untouched.

Keyboard focus starts on the band row below the graph. Use `j` or `k` to return to it.
Select a point with `h` or `l`. Press `f` for the filter menu. Choose a type with `j` or `k` and press Enter.
Press Enter on the point to move it on the graph. Use `h` and `l` for frequency, `j` and `k` for gain
and `J` and `K` to widen or narrow the affected range. You can keep moving the same point with the mouse
or scroll over it to adjust Q. After you release the mouse, the keyboard edit stays open.
Press Enter to keep the whole move as one edit or Esc to put the point back.
Each horizontal step covers more Hz at higher frequencies.
For an exact value, press `j` on the band row. Use `h` and `l` to select **Frequency**, **Gain** or **Q**.
In a narrow window, press `j` again for the second row. Type a number and press Enter.
For example, enter `5000` in **Frequency** for 5 kHz.

On the **Equalizer** tab, press `R` to reset the current EQ. Parametric returns to its five original filters.
Graphic keeps your slider count and sets each gain to zero. Both resets turn off **Auto** and set the preamp to 0 dB.
Undo the reset with Ctrl+Z or Command+Z before making another edit.

Changing bands, applying a preset or switching outputs discards an unfinished entry.
Switching outputs also cancels a preset preview.
If you switch presets during a drag, the point stops moving. Press Ctrl+Z or Command+Z to return
to the previous EQ with the point where you left it.

The preamp sets the level going into the EQ. It starts at 0 dB and stays put as you edit bands.
Built-in presets can set a lower level to leave room for boosts.
Click the **Auto** switch or press `A`. With the switch on, the knob sits on the right.
Auto lowers the preamp by up to 18 dB to offset the highest peak in the curve for all bands together.
For a +4 dB peak, the preamp drops to −4 dB. Press `A` again to keep that level as you edit.
[ReplayGain](#loudness) adjusts track or album volume independently.

After accepting or cancelling an edit, press `b` to toggle EQ, including its preamp. The button next to the reset arrow shows **EQ On** or **EQ Off**.
The volume can change when you do this.
Click **Compare** or press `B` to hear the song without EQ or compression, even while adjusting a band.
**EQ and compressor off** appears at the top of Sound during comparison.
Press `B` again to hear your settings, including the value you are trying out. Mono, speed and pitch stay as you set them.
Press Enter to keep the edit. Closing Sound ends comparison and discards any unfinished edit.

To compare with your previous EQ settings and keep compression on, accept the edit first.
Undo one edit at a time with Ctrl+Z or Command+Z. During an unfinished edit this cancels only that edit.
Redo a saved change with Ctrl+Y or Command+Shift+Z.

### Dynamics

Compression makes loud passages quieter. On **Dynamics**, press `c` to turn it on or off.
Move across the controls with `h` and `l`.
Type a number directly or press Enter to adjust it with the arrow keys. The **Threshold** sets the level where compression starts. Lower it until the loud passages sound comfortable.
A higher **Ratio** reduces them more. At 3 to 1, every 3 dB above the threshold becomes 1 dB.
A longer attack delays the reduction. A longer release brings the level back more slowly. Use **Makeup**
to raise the level after compression.

Press `o` on **Dynamics** or run `:mono` in the main window to switch between mono and stereo.
In mono, you can hear both channels through one earbud.

The output limiter works even with the compressor off. If a peak would exceed the digital maximum
of 0 dBFS, the limiter turns both channels down together to preserve the stereo balance.
It releases gradually to keep a sustained bass note from changing volume between peaks.

### Presets and headphones

On **Equalizer**, click the disk icon next to the preset name or press `s`.
Click **Equalizer only** or **All effects**, or choose with `j` or `k` and press Enter.
Type a name of 1 to 128 characters on one line, without tabs. Click **Save preset** or press Enter.
Both choices save the current EQ mode, preamp level and **Auto** setting.
To save both EQ modes, switch with `m` and save the other under a different name.
**All effects** also restores the compressor, Mono, speed, pitch and whether speed and pitch are linked.
It remembers whether the EQ and compressor were on.
**Equalizer only** turns on the EQ and leaves the other effects alone.
Editing a loaded preset leaves the saved copy intact. Save under the same name with different settings
and honeyamp adds a number, as in **Warm bass (2)**. Saving an identical copy twice adds no duplicate.
To reuse the exact name, delete the old preset first. Deleting it leaves the current sound in place.

On **Equalizer**, click the preset name above the graph or press `p`. Click a built-in or saved preset to apply it.
Use `Ctrl+j` and `Ctrl+k` to move down and up the results while typing. Press Enter to apply a preset or Esc to close the list.
If you scroll the selected preset out of view, the first Enter brings it back. Press Enter again to apply it.

To delete a preset from **My presets**, press `Ctrl+d` while searching or click its bin.
If `Ctrl+d` brings the row back into view, press it again to open the confirmation.
Press `k` to select **Delete preset**, then Enter to confirm. Esc cancels and keeps the selection.
Your search stays open. After deletion, honeyamp selects the next match or the previous one at the end of the list.
If there are no matches left, edit the search to see other presets.

[AutoEq](https://github.com/jaakkopasanen/AutoEq)
uses headphone measurements to suggest a correction for each model. In the main window, run `:settings`
and allow network access under **Network**. Back in **Equalizer**, press `p` and click
**Find headphones** to load the list.
Matching happens on your computer. Previously downloaded profiles work offline.

If honeyamp recognizes your headphones, it can offer a match for 30 seconds. In the player,
click the suggestion or press `gE` to preview the curve. The shortcut still works after the suggestion disappears.
If there is no match, `gE` opens the headphone list. Type your model, select it with `Ctrl+j` or `Ctrl+k`
and press Enter to preview it. Peaks boost frequencies and dips lower them.
Press Enter on **Apply** to save the preset and hear it.
Press Esc to dismiss the suggestion or cancel the preview. If **Settings → Network → Data Saver** is on, use **Find headphones**
to download the list manually.

Outputs without an assignment share one EQ. In your system sound settings, check whether you can
select headphones and speakers separately. If both use the same output or the assignment button
is missing in Sound, switch presets manually with `p`.

For separate outputs, select your headphones in system settings and check their name at the top
of Sound. If you see **Use for this output**, the headphones still use the shared EQ.
Click that button or press `d` to assign the EQ. If you see **Remove assignment**, leave
the assignment in place. On **Equalizer**, press `p`, select a preset and press Enter. Later edits stay
with the headphones across restarts. Switch to your speakers to edit the shared EQ, or repeat
these steps to give them their own EQ. Press `i` to open **Signal path** and check the **Equalizer** row.
It shows the preset and number of bands, or **Bypassed** when the EQ is off. Press Esc to return.

When you switch outputs, honeyamp checks the EQ again, even with Sound closed. If you can
[seek in the song](#the-seek-bar-and-the-spectrum), it keeps your place. Otherwise the song may restart.
A paused song stays paused.
If the output keeps changing while playback starts, honeyamp pauses the song. Choose the output
in system settings. Click the main window and press Space to resume.

If you changed the shared EQ for your headphones, assign it to them before switching outputs
or quitting. The other unassigned outputs get the EQ you had when you switched to the headphones.
**Remove assignment** or `d` switches back to the shared EQ and discards edits for this output.
Save a preset first to keep your edits.
All outputs share the compressor, Mono, speed and pitch.

After applying a preset, undo the sound change with Ctrl+Z or Command+Z.

Click **Import** or **Export** in Presets, or run `:eq import` or `:eq export` in the main window.
**Import** shows a preview. **Apply** adds it to **My presets** and changes the sound.
Undo restores the previous sound and keeps the saved preset.

**Export** saves the active EQ mode, including its settings when switched off. Highlighting a different
preset in the list does not change the export. To name the preset before sharing it, return to **Equalizer**, press `s` and save it.
JSON files keep that name. For text files, honeyamp takes the name from the filename without `.txt`.
Keep the same 128-character limit for that name. Save to a new file in your Documents folder.

- For the EQ alone, choose **Export → Equalizer only** and save a `.json` file. Applying it turns on the EQ.
- To include the compressor, Mono, speed and pitch, choose **Export → All effects** and save a `.json` file.
  Applying it restores the on or off state of both the EQ and compressor. The [output limiter](#dynamics) always stays on.
- To share the EQ with someone using the Windows equalizer Equalizer APO, choose **Export → Equalizer only** and end
  the filename with `.txt`. Honeyamp can also import stereo text files with `Preamp` and `Filter` lines.

If an import fails, look below the controls in Sound for the line or setting to fix.
Press Esc to dismiss the message. Open the file in a text editor.
For JSON, compare the field names, quotes and commas with a fresh honeyamp export of the same kind.
For example, `eq.bands[0].gain_db` means the gain of the first band. In Graphic mode, only change
the bands' gains and on or off states. If `chain.linked` is true, the pitch must follow the speed.
Copy the pitch shown in the error message, or set `chain.linked` to `false` to choose the pitch independently.
Choose UTF-8 as the text encoding when you save, keep the file within 65,536 bytes and choose **Import** again.

This Equalizer APO example lowers the input by 3 dB and boosts a band around 250 Hz by 2 dB.

```text
Preamp: -3 dB
Filter 1: ON PK Fc 250 Hz Gain 2 dB Q 1
```

Use `ON` or `OFF` for each filter. Set `Fc` to 20 through 20000 Hz and `Q` to 0.1 through 12.
Equalizer APO text accepts a decimal point or comma. Write frequencies without thousands separators.
For cuts and notches, omit `Gain`, as in `Filter 2: ON NO Fc 800 Hz Q 6`.
For a shelf, a steeper slope makes the transition sharper. Use a slope above 0 and up to 12 dB.
Put it before `Fc` and omit `Q`, as in
`Filter 2: ON LSC 6 dB Fc 100 Hz Gain 2 dB`.
The sum of all `Preamp` lines must be between −18 and +6 dB. Use `Gain` only for bells and shelves, from −12 to +12 dB.

| Filter in Sound | Equalizer APO codes |
| --- | --- |
| Bell | `PK`, `PEQ`, `MODAL` |
| Low shelf | `LSC`, `LS` |
| High shelf | `HSC`, `HS` |
| Low cut | `HPQ`, `HP` |
| High cut | `LPQ`, `LP` |
| Notch | `NO` |

### Speed and pitch

On **Speed & pitch**, press `x` to link speed and pitch. Faster playback raises the pitch and slower playback lowers it.
Press `x` again to adjust them separately.

Press `n` for **Nightcore** or `D` for **Daycore**. Nightcore plays at 1.25× speed and
raises the pitch by about four semitones. Daycore plays at 0.8× and lowers it by the same amount.
Switch directly between them. Press the active effect again to restore the speed, pitch and link
setting you had before the first effect.

In the main window, use `:speed nightcore` or `:speed daycore` to toggle the same effects.
To change one setting at a time, use `:tempo 1.20`
for 120% of the original speed or `:pitch +3` for three semitones above the original pitch.
Either command unlinks speed and pitch and leaves the other setting unchanged. For example, `:tempo 1.20` after Nightcore
keeps the higher pitch. Use `:speed reset` to return both to normal.
On streams that cannot seek back, the new speed starts after the buffered audio plays.

Speed and pitch carry over between tracks. A change at the very end of a song can take effect
in the next one. Both reset when you quit unless you turn on
**Remember speed and pitch** in **Speed & pitch**. The waveform and lyrics follow the position
in the original track.

### Sound shortcuts

| Where | Key | What it does |
|---|---|---|
| Any tab | `[`, `]` | Previous or next tab |
| Any tab | `h`, `j`, `k`, `l` or arrows | Move left, down, up or right |
| Any tab | Tab, Shift+Tab | Next or previous control |
| Any tab | Enter | Select a control or accept an edit |
| Any tab | Esc | Cancel an edit, dismiss a panel or close Sound |
| Any tab | `B` | Compare with EQ and compression off. Press again to restore them |
| Any tab | `d` | Assign or unassign [EQ for this output](#presets-and-headphones) |
| Any tab | `i` | Check the audio output and active effects in Signal path. Scroll with `j` and `k` |
| Any tab | Ctrl+Z or Command+Z | Undo. Redo with Ctrl+Y or Command+Shift+Z |
| Any tab | `R` | Reset the current tab's EQ, compressor or speed and pitch |
| Equalizer | `b` | Turn EQ on or off |
| Equalizer | `p`, `s` | Find a preset or save one |
| Presets | `Ctrl+j`, `Ctrl+k` | Select the next or previous result while typing |
| Presets | `Ctrl+d` | Ask to delete the selected preset from **My presets** |
| Equalizer | `m`, `A` | Switch EQ mode or toggle automatic preamp |
| Equalizer | `a`, Delete | Add or remove a parametric band |
| Equalizer | `f` | Choose a filter with `j` or `k`, then press Enter |
| Equalizer | `t` | Turn the selected band on or off |
| Dynamics | `c`, `o` | Toggle compression or Mono |
| Speed & pitch | `n`, `D` | Toggle Nightcore at 1.25× or Daycore at 0.8× |
| Speed & pitch | `x`, `M` | Link or unlink speed and pitch, or remember the settings after quitting |

Sound follows your [close and quit shortcuts](configuration.md#close-and-quit-shortcuts).
To use a custom close shortcut while typing a preset name, bind it to a function key
or a combination with Ctrl, Alt or Command.

Scroll between controls to move up or down. Scrolling over a graphic slider leaves its gain
unchanged. To see more bands, hold Shift and turn the wheel over the sliders or band numbers.
On a trackpad, swipe sideways.

If you scroll the selected control out of view, the first press of Tab, Shift+Tab, Enter,
an arrow key or `h`, `j`, `k` or `l` brings it back. Press again to move or edit.

## Loudness

honeyamp evens out loudness with the ReplayGain and Opus R128 tags of your files. It never changes the files and
does not measure loudness itself: tag them with a tool such as rsgain or foobar2000.

With the default `gain = "auto"` it uses the **album gain** while whole albums play in order, so the quiet and loud
tracks of an album stay as they were mastered, and the **track gain** when tracks are shuffled or when an album is not
complete in the queue (a track queued on its own, say). `"album"` and `"track"` force one of them; each falls back to
the other when a file has only that one. `"off"` plays the files as they are.

A file without any gain tag plays at its own level and shows a small mark beside its title in the player bar.

**Opus R128 tags.** RFC 7845 defines `R128_TRACK_GAIN` and `R128_ALBUM_GAIN` relative to -23 LUFS, while ReplayGain
aims at -18 LUFS. honeyamp adds `r128_offset_db = 5.0` to R128 tags by default, so that Opus and FLAC files of the
same album play equally loud. Some taggers write R128 values relative to -18 LUFS instead (rsgain in its Opus mode
`r`, for example); the tags do not say which, so for such a library set `r128_offset_db = 0.0`. When a file has both
kinds of tags, the R128 tags win. The output gain in the Opus header is always applied: it is part of the stream.

**Clipping.** Raising a quiet track can push its loudest moments past the loudest sound a device can play, which
would clip them. With `prevent_clipping` on (the default), a gain is lowered to what the track's peak allows. The
peak comes from the ReplayGain peak tags. Opus R128 tags carry none, so honeyamp takes the peak from the track's
waveform instead: the waveform is computed the first time a track plays, and from then on its peak is known (it is
kept in the cache with the waveform). The album gain needs the peak of every track of the album, so it is exact once
each track has played once; until then the peaks known so far set a limit. `:build-caches` measures every track of the
library ahead of time ([Building the caches](commands.md#building-the-caches)).

While a track's peak is not known, a positive gain is applied up to `max_gain_without_peak_db`, 6 dB by default.
Whatever then goes past the device's limit is turned down for a moment by a limiter instead of being clipped. A
track's gain never changes while it plays, and the tracks of an album keep one level while it plays through: a peak
measured on the way counts from the track's next start, or when a stopped queue plays again. Set
`max_gain_without_peak_db = 0.0` to never raise a track whose peak is unknown. With `prevent_clipping` off, the tags are followed as they are and the
limiter alone keeps the sound from clipping. `preamp_db` is added to every tagged track.

## Play counts

By default, honeyamp records a play after half the track or four minutes, whichever comes first.
To change either threshold, set `play_count_fraction` or `play_count_after_seconds` in
[`[playback]`](configuration.md#playback). Pauses and time skipped by seeking do not count.
When you repeat a song, each play has to reach the threshold on its own.
Muted playback and playback without an audio device using [`--null-audio`](cli.md#command-line) count as usual.
To test a file without recording a play, run `:stop` before you reach either threshold.
There is no command to undo a play.

Press `g`, then `h`, in your local library to see **Recently played**. A counted play moves the album to the top.
This list shows each album once. It doesn't show individual plays or totals.
If you already [sync listening history](#sync-listening-history), look in the shared folder under
`.honeyamp/history` for one new file per counted play.
Tracks you play often rank higher in
[search](search.md#order).

## Sync listening history

If you already share a music folder between computers, honeyamp can use it to keep play counts
and Recently played up to date. Sync is off by default. You can share history with a computer
still running 0.4.0. Keep each computer's [data folder](getting-started.md#where-honeyamp-keeps-its-files) local.

1. Make sure your folder sync tool (for example Syncthing) includes the hidden `.honeyamp/history`
   folder. Honeyamp creates it when you enable sync.
2. If you're browsing a service, type `:source` and choose **Local library**.
   [Add the shared music folder](getting-started.md#change-setup-choices) if it isn't in your library.
   Type `:history-sync` and press Enter. Use ← and → to choose a folder if you have several.
   Check the path and select **Enable sync**.
3. Repeat on each computer using the same shared folder.

Anyone with access to that folder can identify the music you play and add plays. Each play has its own file with a random ID,
track and album identifiers (MusicBrainz IDs or hashes of names), start time and listening duration. Honeyamp
shares new plays from across your library while sync is on. When you enable sync on another computer,
it imports all plays already shared in the folder. Plays made before you enabled sync on each device stay local. You can
[merge older history](getting-started.md#where-honeyamp-keeps-its-files) separately.

Honeyamp checks the folder every minute. Open `:history-sync` to check the status and press Esc to close it.
**On** means this computer can use the folder.
Check your folder sync tool for delivery to other computers. If the folder goes offline, honeyamp saves
plays locally and retries automatically. For **Needs attention**, check the error shown with the path.

In **Local library**, choose **Pause sync** in `:history-sync` or run `:history-sync off` to stop on this computer.
Removing the shared folder from your library also pauses sync. Your history and shared files
stay in place. Plays while paused stay local.

Adding the folder back leaves sync paused. To send plays that were waiting when you paused,
run `:history-sync` and select **Enable sync** for the same folder.

## The seek bar and the spectrum

The seek bar shows the track's waveform: its loudness from start to end as a row of bars, the played part lit, so you
can see the quiet intro and the loud chorus. The waveform is computed in the background
when a track starts. `,w` switches it off and on. Dots show progress while the waveform loads or when you turn it off. When another player such as Spotify plays the audio, honeyamp shows a solid bar. Hover over the bar to preview the time, then click or drag to seek.

If resizing the window shifts or stretches the seek bar or volume slider under your pointer,
honeyamp cancels the drag. The volume stays at the last level you set and the track keeps
its position. Release the mouse button and start a new drag.

Press `w` to go back ten seconds or `e` to skip ahead ten seconds.
Some music services send a song in one download. If honeyamp says you can only seek in the part
that has loaded, it is buffering that song. The bar doesn't show how far it has loaded.
If you seek too far, playback stays put. Wait a little and try again. Some services
disable seeking for individual songs.

To switch headphones, change the default output in your system sound settings.
If honeyamp says you can only seek in the loaded part, you can switch now, even on pause.
The current position is already in that part. honeyamp keeps the next song's buffered audio too.
If a song grows past the 64 MiB limit, honeyamp tells you it's too large when you try to seek.
Playback continues, but you can't seek for the rest of that play. Changing outputs when
seeking is unavailable can restart the song.

**Analyse full streamed tracks** in [Settings → Network](configuration.md#network)
lets honeyamp load ahead to draw the waveform, even on pause. To limit downloads on pause,
turn off analysis and turn on **Data Saver**. You can still seek within the loaded audio.
If a saved position hasn't loaded when you reopen the player and resume, the track starts at zero.

When you [save a song for offline listening](browsing.md#listen-offline), honeyamp prepares its full
waveform, even with stream analysis off. You also see it when you play the saved copy from the
online album. If you reopen the player on pause, it shows the cached waveform when available.

Press `,v` to toggle the spectrum on the right. Each bar responds to changes in its frequency band
over the last few seconds, so it moves even in quiet passages. The playing track marker, search popup
and menu bar or tray panel use the same spectrum. They stop moving when you pause playback.

### Track details in the player bar

Click the cover to open full-screen lyrics. Press Esc to return, twice if a link has focus. Click the title to find the playing
track in its album. If a service has no album link, honeyamp opens the track page instead.

Press `,m` to read the full title, artist and album above the player bar. Press Esc to close the card.
Opening or leaving full-screen lyrics also closes it.

Press `I` to show the audio format in the player bar. The first line shows the codec and bit depth
when available. The second shows the sample rate and bitrate. If the format or spectrum is hidden,
widen the window. Press the same shortcut again to hide it.

## Frame rates and battery

On a display that refreshes 120 or 180 times a second, drawing every refresh costs more power. Use `:fps` to set
each animation's frame rate by name. Press `:` in the main window, type the command after the colon and press Enter.
Frame rates and divisors in `vsync/N` accept whole numbers from 1 to 240.

| Name | What it is | Default |
|---|---|---|
| `spectrum` | The spectrum in the player bar | 60 |
| `visual` | Pulse or Strings when there are no lyrics and the background behind full-screen lyrics | 60, or 30 for the Aurora background on battery in Auto mode |
| `marquee` | A long title scrolling while hovered or under the keyboard cursor | 60 fps, or every other refresh on a display at 144 Hz or higher |
| `markers` | The playing track's bars, the glow around Play, the search popup's equalizer and the menu bar or tray panel's spectrum | 30 |
| `gap` | The dots of an instrumental gap in the lyrics | 15 |

`:fps spectrum vsync` draws the spectrum on every refresh of the display, `:fps marquee 30` scrolls titles at 30
frames a second, `:fps marquee default` goes back to honeyamp's rate. `:fps` alone shows the rates of all. Your
choices are kept. Transitions (a panel opening, a cover fading in, the lyrics gliding to the next line) are not on the list:
they always draw on every refresh while the window is in front.

The playing track's bars and the Play glow update at most 30 times a second, even in full mode with `:fps markers vsync`.
Lower settings such as `:fps markers 15` slow both down.

The default `power = "auto"` under [`[appearance]`](configuration.md#appearance) follows the system's power settings.
On battery, Auto caps the other markers at 30 frames a second. Aurora runs at 30 on battery unless
you set a rate with `:fps visual`, for example `:fps visual 60`. Use `:fps visual default` to restore automatic switching.
Other animations keep their usual rates.
Auto switches to saver mode when macOS Low Power Mode or the Linux
power-saver profile is active.

Use `:fps marquee vsync/2` or `:fps marquee vsync / 2` to draw every other refresh. Moving the window from a 120 Hz
display to a 165 Hz display changes the rate from 60 to 82.5 frames a second.

A long title starts scrolling after you hover for a second or highlight its album or queue entry with the keyboard
for three seconds. It glides back to the start when you move away. With
[`reduce_motion`](configuration.md#appearance) enabled or in saver mode, it stays still.

On a Mac, the % CPU in Activity Monitor hardly changes with these rates, but the power does. % CPU counts time, not
energy: at the lower rates the window runs on the efficiency cores, where each frame takes longer and costs far
less. On a MacBook Air (M4) with a 180 Hz external display, the processor and graphics drew about 1.3 W with the
defaults while music played, and about 4.5 W with every animation on every refresh, at the same % CPU.
The "Energy Impact" column of Activity Monitor shows the difference.

Use `:power-mode saver` to turn on saver mode yourself. Everything that would draw for as long as the music plays then
stands still or goes away: the spectrum in the player bar and in the menu bar (or tray) panel goes away, and
the seek bar widens into its place; it comes back when the saver mode ends. The playing markers settle into their
resting shapes, the visual behind the full-screen lyrics fades out (your choice of visual is kept and comes back when
the saver mode ends), the About card's ambience stops, and titles too long for their place end in an ellipsis instead
of scrolling.
What moves once, on an event, still moves: the lyrics gliding to the next line, a panel opening, a cover fading in.

`:power-mode auto` follows the system. Use `:power-mode full` to keep mains power rates on battery
or `:power-mode saver` to save power even when plugged in. The player remembers your choice.
In macOS Low Power Mode the player also limits the whole window to 30 frames per second.
`full` lifts that limit for windows opened after the switch.
Type `:debug` to check the current mode, power source and frame rates.

### Background windows

For a lower limit than the default of 30 frames per second on battery, select **Settings → Advanced → Inactive frame rate**.
Press Enter, type a limit such as `9` and press Tab. The range is 1 to 240 frames per second.
The spectrum, word highlighting and other animations use the limit as soon as you switch away.
You can keep listening. Other updates, such as a new track title, use the limit after you
[close and reopen the window](configuration.md#appearance).

To restore `auto`, select **Inactive frame rate** and press `r`. In `auto`, background windows draw
at most 30 frames per second on battery or in saver mode. With `:power-mode full`, or on mains power
outside saver mode, they keep their usual rates. A number sets the limit in every power mode.

## Output delay

Sound reaches your ears a little after honeyamp sends it: a few milliseconds through speakers, often a few hundred
through Bluetooth headphones. Lyrics, the waveform's playhead, the playing track and the spectrum are shown that
much later, so that they match what you hear. With the default `output_delay = "auto"`, honeyamp uses the delay the
system reports for the output device. Systems often report too little for Bluetooth headphones.

If lyrics and the spectrum change before you hear the music, correct the delay of the device you are listening on:
`:output-delay +20` shows them 20 ms later, `:output-delay -20` earlier, `:output-delay 120` sets the correction to
120 ms, and `:output-delay reset` goes back to what the system reports. A toast shows the result, such as
`Output delay 182 + 40 ms (AirPods Pro)`: the reported delay, the correction and the device. honeyamp keeps a
correction for each output device, so headphones and speakers each keep their own. The command palette shows the
current delay beside `output-delay`.

You can also set the whole delay yourself in milliseconds, which replaces the reported one: for example
`output_delay = 250` in the `[playback]` part of the [config](configuration.md#playback) (open it with
`:open-config`; it applies after `:reload-config`). With a fixed delay the corrections of the devices are kept but
have no effect. Raise the number while the lyrics are early, lower it when they come late; start from the reported
value plus 50–100 ms.

To see the reported value, start honeyamp from a terminal (on macOS
`/Applications/honeyamp.app/Contents/MacOS/honeyamp`): when sound starts on a device it prints a line such as
`honeyamp: output "AirPods Pro": the system reports a latency of 182 ms`.

## Lyrics

The left panel shows [local lyrics](library.md#lyrics) from a neighbouring file or the track’s tags.
Synced lyrics follow playback automatically. Press `g` then `l` to focus the lyrics.
In the left panel, ↑ and ↓ move the cursor without seeking.
Press Enter or click a synced line to play from it.

To hide lyrics without timestamps, turn on **Settings → Playback → Synced lyrics only**.
The lyrics panel hides untimed text for local files, streams and tracks playing on another device.
When no lines have timestamps, the panel says **No synced lyrics**. Tracks marked **Instrumental** keep that label.
In the local library, [search](search.md#what-matches) and the [filter for the current tab](browsing.md#the-live-filter)
skip untimed lines. You can still find the track by title or artist.

The setting is off by default. Your choice survives a restart. Turn it off to read untimed lyrics
again, even while paused. The player keeps downloaded lyrics. If you enabled [LRCLIB](#lyrics-from-lrclib),
automatic lookups continue.

[Copy a line](keyboard.md#copying-titles-and-lyrics) with ⌘C or Ctrl+C in the panel. Press `M` or Shift+F10
for the selected line’s menu. In either view, you can right-click a line and click the words at the top
of its menu to copy them.

Press `f` to fill the player window with lyrics. With plain text, `j` scrolls down and `k` scrolls up. With synced lyrics,
`j` seeks to the next line and `k` restarts the current line or goes back near its start.
If synced lyrics arrive while you’re reading, these keys keep scrolling until the view follows the music again.

To read without seeking, use Page Down and Page Up, Ctrl+D and Ctrl+U for half pages, or the mouse wheel.
Synced lyrics return to the music after 2.5 seconds of inactivity. You keep your place in plain text when you
resize the window or switch between the panel and full-screen lyrics.

Honeyamp highlights whole lines by default across your library and streams.
In line mode, honeyamp prefers synced local lyrics, then a separate line version from LRCLIB. If only word timings are
available, it highlights each line as a whole. Use `:lyrics-sync words` for individual words
or `:lyrics-sync lines` to return to whole lines. Type `:lyrics-sync` to switch between the two. Honeyamp remembers the choice after a restart.
A track set to local lyrics only stays local in either mode.

If you have local words and the online ones are wrong, right-click the lyrics and choose **Use local lyrics**, or run
`:lyrics-source local`. Honeyamp remembers the choice for this track, even after a restart.
Choose **Use automatic lyrics** to let honeyamp pick a version again. If there are no lines to click,
press `:`, type `lyrics-source auto` and press Enter. Neither mode lets you force an online version.
Local mode hides cached online lyrics and skips lookups during playback. An album fetch or cache build can
still update the cache. In automatic mode, local files and songs in **Offline** can use cached lyrics.

Lyrics early or late? In the grid, an open album or the lyrics, press `>` to show synced lyrics 0.1 seconds later
or `<` to show them 0.1 seconds earlier. For a larger change, `:lyrics-offset +0.5` adds half a second to the current delay.
Honeyamp saves the adjustment per track. Backspace in the lyrics clears it. The file’s `[offset:]` tag still applies.

Press `,i` or run `:force-instrumental` to mark the playing track as **Instrumental**. Honeyamp remembers the
mark after a restart. It hides all lyrics and skips LRCLIB even during album lookups and cache builds.
Press `,i` again to restore the previous lyrics source. Your files stay unchanged.

When a plugin controls another device, `:lyrics-fetch`, the lyrics source, timing and instrumental mark
apply to the song on that device. If a title appears without lyrics, run `:lyrics-fetch`.
If honeyamp says the device hasn't identified the track, check that a song is playing on the device.
Once its title appears, try again. If the message persists, lyrics are unavailable for this track
because the plugin hasn't sent its ID. Your paused queue stays unchanged.
If you turned online lookups off for this song, run `:lyrics-source auto` to allow them again.

Both views show three moving strings by default with **No lyrics** or **Instrumental**.
LRCLIB can also mark a track as instrumental. **No lyrics** means honeyamp found no text.
The strings widen as they speed up with the music.
Use `:instrumental pulse` for bars, `:instrumental none` for the label alone or `:instrumental strings` to restore the default.
`:instrumental` switches between bars and strings. From `none`, it turns the bars back on.
Your choice applies to both labels. Both animations stop on pause. With reduced motion or Power saver, they remain visible and still.

During an instrumental gap three dots stand in for a line and light up one by one until the next line. A gap is a
timed line with no words, or one that only marks the music, such as `♪` or `(instrumental)`.

`)` goes to the next line and `(` back to the start of this one, or to the line before in its first second and a
half. The dots of a gap count as a line, and so does the start of the track before the first line, so holding `(`
walks back to the very beginning and stops there.

You can also open **Full-screen lyrics** from the title-bar ellipsis or by right-clicking the lyrics. This shows the cover
and the track on the left, the song in large lines, what plays next on the right when there is room, and
playback controls at the bottom. Click the waveform there to seek. For track links, narrow the window or increase the
[interface scale](configuration.md#appearance) until the cover moves to the top.
In your local library, they open the artist's music, the current album or other albums from that year.
Press `f` to return to the lyrics. You can [add buttons for websites](configuration.md#links) below the links.
If the window cannot fit the left panel beside the album grid, opening that panel also shows this view. On a track
without lyrics, the title and links appear below the cover, or beside it in a short window.
If the link buttons take up more rows than fit, scroll over them or use
[the keyboard](keyboard.md#the-lyrics) to reach the rest.

Click **Back** in the top-right corner or press Esc to close full-screen lyrics.
If a link has focus, press Esc twice.

The volume control sits to the right of the waveform. In a narrow window, click the speaker to open
the slider and mute button. Esc closes the slider first and keeps you in full-screen lyrics. Press `m` to mute or unmute and `+` or `-` to adjust the volume.

New profiles start with Aurora. Existing profiles keep their current visual.
Press `v` in full-screen lyrics to cycle through these visuals. The name appears briefly on screen.

- `glow`: a soft light in the middle that swells with the loudness.
- `aurora`: three soft clouds drifting slowly across the window, swelling with the bass, the middle and the treble.
- `halo`: the cover casts its colours around itself, and a ring of short bars stands out from its edges, the bass
  at the top and the treble down the sides; around the smaller cover of a narrow window it is smaller too.
- `drift`: specks of light rising slowly, faster and brighter as the music gets busier.
- `off` hides the background animation. Use `:instrumental none` to hide the strings or bars too.

The visuals settle when playback pauses. The `reduce_motion` setting keeps them still.
Power saver hides the background and the spectrum bars under the cover. The Instrumental label and its still animation remain visible.
Use `:lyrics-visual aurora` to pick a background directly. The choice is kept.

Press `b` to toggle spectrum bars below the album details, even with the background off. In a narrow window the bars
sit beside the cover or just below it to leave room for the current line. Use `:lyrics-bars 32` to show 32 bars.
You can choose any whole number from 12 to 48.
Honeyamp remembers the count and whether the bars are visible after a restart. The default is 36.

Press `K` or ↑ for the bottom row of [track links](keyboard.md#the-lyrics). Press `h`, `l`, ← or → for the first link.
With a link selected, Space pauses or resumes playback, `]` skips ahead one track and `[` restarts
this track or goes back one. You can still use `:` and `?`. Press `f` to close full-screen lyrics.
Going to the library with `gp`, `/`, a library tab or **Open in window** also closes them.

### Lyrics from LRCLIB

Automatic mode is the default. To use [LRCLIB](https://lrclib.net), a free and open database of synced
lyrics, turn on [Network access](configuration.md#network) in **Settings → Network**. In
**Plugins → Installed**, select **LRCLIB** under **Built in**. If disabled, press `p` and choose **Allow and enable**.
For local files, honeyamp checks the current and next track even if you have a synced `.lrc` file.
While streaming, it looks up the current track. [Keep offline](browsing.md#listen-offline) also looks
up songs you save. Each request includes the artist, title, album and duration. To stop requests, select
LRCLIB under **Built in**, press `p` and choose **Revoke and disable**. Local files and songs in **Offline**
can still show cached lyrics.
For a stream or a file with its own lyrics, `:lyrics-source local` hides LRCLIB lyrics and
stops automatic lookups for the playing track. It cannot recall a request already sent. Use `:lyrics-source auto`
to resume automatic lookups. Honeyamp remembers this choice per track. There is no library-wide local-only setting.

Synced lyrics appear like those of a `.lrc` file, offset and the output delay included, with a faint "Lyrics from
LRCLIB" in the corner of the left panel's lyrics. A track whose answer is still on its way waits a few seconds
before it says it has no lyrics.

- LRCLIB supplies two synced formats. In [word mode](#lyrics) (`:lyrics-sync words`), a Lyricsfile with line or word timings takes priority over synced local lyrics.
  An LRC file with line timings from LRCLIB only wins if the local lyrics have no timings or are missing.
  Untimed lyrics and instrumental labels never replace synced lyrics on disk or in the cache.
- A Lyricsfile can time individual words or syllables. In word mode, the side panel and full-screen view highlight them as they are sung, even when
  voices overlap. The active word rises slightly and settles back. If the last word falls far into the outro,
  honeyamp estimates its timing from repeats or the preceding words. If the timing is unclear, the final line lights up as a whole. Lines without word timings use the same transitions as a local `.lrc` file.
- If no synced lyrics are available and [Synced lyrics only](#lyrics) is off, honeyamp prefers a Lyricsfile, then local plain text, then plain text from LRCLIB.
- Title and artist comparisons ignore case, punctuation and different Unicode spellings of the same letter.
  When the length is known, it must match within two seconds. A guest listed in the title as "feat. B" can
  appear in the artist credit instead if both names and the track length match. A different main artist
  still rules out a match. If only one artist credit includes a guest, honeyamp can use the main artist alone
  when the titles agree.
- Search prefers full credits. For a guest listed differently, the closest length wins and the album breaks ties.
  If that still leaves several possible recordings, honeyamp skips the match. For the same credits, word timings
  take precedence over line timings and synced LRC.
- Answers stay in [the cache](library.md#the-cache), outside your music folders. Playback checks an older
  LRC once for a Lyricsfile. It keeps synced lyrics and checks again after a week for plain lyrics or no match,
  or after 90 days for an instrumental track. A cache build can also check for better timings after a week
  if only LRC was available.
- If the service doesn't respond, playback waits 15 minutes before asking again in the same session.
  [Automatic cache builds](commands.md#building-the-caches) and automatic updates to saved music skip failed requests for 24 hours across restarts.
- Playback and `:lyrics-fetch` send at most one LRCLIB request a second. Cache builds and offline downloads
  send at most one every two seconds.
- To retry the playing track now, type `:lyrics-fetch` in the main window and press Enter. In automatic mode this skips the wait
  after a failed request or an empty result. If you [marked the track as instrumental](#lyrics),
  press `,i` again first.
- Select an album in the library or a track inside it and run `:lyrics-fetch album`.
  It retries missing and plain text results immediately. It skips tracks with synced lyrics
  in your music files and reports how many of the tracks it checked have synced lyrics.
  Running it again during the search keeps the original count.
- The [search popup](search.md) and tab filter include cached lyrics for local tracks when playback uses that version.
