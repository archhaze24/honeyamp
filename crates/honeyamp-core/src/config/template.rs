//! The default config file, with comments, for the user to start from.

use std::fmt::Write as _;

use super::{AppearanceConfig, HOTKEY_EXAMPLES, PlaybackConfig, default_popup_hotkey, default_views};
use crate::keymap::{Context, DEFAULT_LEADER, default_bindings};

/// A TOML string literal.
fn quoted(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

/// The text of a config file that sets every value to its default, with comments that
/// explain each setting. The example links and the default key bindings are included as
/// comments. Reading the text back gives exactly the default config.
pub fn default_config_text() -> String {
    let playback = PlaybackConfig::default();
    let appearance = AppearanceConfig::default();
    let mut text = String::new();
    let _ = write!(
        text,
        r#"# honeyamp configuration
#
# Every setting below is set to its default; a setting that is left out keeps its default.
# Unknown keys are reported and ignored.

[library]
# Folders with music. They are only ever read. A leading ~ is the home folder.
roots = []
# Turn off access to playlists without deleting them.
playlists = true
# Note albums whose tags lack MusicBrainz IDs (no release ID, artists without an ID or matched
# by name). Set it to
# false for a library that was never tagged with MusicBrainz; the other tag notes stay. The
# musicbrainz-warnings command switches it, and the choice is kept.
musicbrainz_warnings = true

[network]
# Look up lyrics for the current track and the next local track on LRCLIB, even with a synced .lrc.
# Disable LRCLIB in Settings → Plugins or use :lyrics-source local to skip automatic lookups for one track.
# Fetch artist pictures from MusicBrainz, Wikidata and Wikimedia Commons.
# Each provider also needs permission on this device. The :network command updates this setting.
# Use :network off to disable all online lookups.
enabled = true

[playback]
# Loudness normalisation from ReplayGain and Opus R128 tags: "auto" uses the album gain while
# whole albums play in order and the track gain otherwise; "album", "track" or "off" force it.
gain = {gain}
# Added to every tagged track, in dB.
preamp_db = {preamp:?}
# Added to Opus R128 gain tags, in dB. 5.0 brings tags that follow RFC 7845 (-23 LUFS) to the
# ReplayGain level (-18 LUFS); use 0.0 for libraries tagged relative to -18 LUFS.
r128_offset_db = {r128:?}
# Lower the gain where a track's peak would clip: the peak in its tags, or the one measured when
# its waveform was computed (Opus R128 tags state no peak).
prevent_clipping = {clipping}
# Only with prevent_clipping: the largest positive gain, in dB, while a track's peak is not known
# yet (it is measured the first time the track plays). A limiter turns down what goes over full
# scale meanwhile; once the peak is known, it bounds the gain instead.
max_gain_without_peak_db = {cap:?}
# How much later lyrics, the waveform's playhead and the spectrum are shown, to match what is
# heard: "auto" follows the latency the system reports for the output device; a number of
# milliseconds (0 to 2000) is used as it is; with "auto", :output-delay +20 corrects it per device.
output_delay = {delay}
# Pause when the volume is turned down to 0 while a track plays. Raising the volume again does
# not resume playing; muting never pauses.
pause_at_zero_volume = {pause_at_zero}
# Hide lyrics without timestamps during playback and in search. Keep instrumental labels.
synced_lyrics_only = {synced_lyrics_only}
# When the queue ends: "stop", "next-album" (the next album of the current view) or
# "random-album".
queue_end = {queue_end}
# "Previous" restarts the track once more than this many seconds were played, and goes to
# the previous track before that.
previous_restarts_after_seconds = {previous:?}
# A play counts once this share of the track, or this many seconds, was heard.
play_count_fraction = {fraction:?}
play_count_after_seconds = {after:?}

[appearance]
font_family = {font}
# Tint the window with the colours of the playing album's cover.
cover_tint = {tint}
# Replace animations with instant changes.
reduce_motion = {motion}
# On macOS, "auto" uses borderless full screen on a display with a notch and native full
# screen elsewhere. "borderless" fills the display without switching desktops. "native"
# opens the player on its own full-screen desktop. Enter with the green window button,
# ⋯, ⌃⌘F or :fullscreen. The macOS View menu uses native full screen.
fullscreen = {fullscreen}
# Two-finger swipes on macOS, Windows precision touchpads and Wayland (opt in).
# Swipe from a window edge to open a side panel, or toward it to close.
trackpad_sidebar_swipes = {trackpad_sidebar_swipes}
# Swipe over the library grid to switch views.
trackpad_view_swipes = {trackpad_view_swipes}
# Swipe over playing details or full-screen lyrics to switch tracks.
trackpad_track_swipes = {trackpad_track_swipes}
# The waveform in the seek bar and the spectrum visualiser.
waveform = {waveform}
spectrum = {spectrum}
# Interface size in percent (75 to 150). Grid zoom is separate.
ui_scale = {ui_scale}
# Use the system language or a code listed by :language.
language = "{language}"
# What the / filter keeps, in what order: "relevance" (the best matches first) or "view" (the
# order of the view). The filter-order command switches it, and the choice is kept.
filter_order = {filter_order}
# How often what moves with the music draws (the spectrum, the playing markers, the visuals
# behind the full-screen lyrics, at the rates the fps command sets): "auto" draws at those rates
# on mains power, holds the small markers to 30 frames a second on battery and keeps all of it
# still in Low Power Mode; "full" and "saver" draw at those rates or keep it still whatever the
# power. The power command switches it, and the choice is kept.
power = {power}
# Show artist pictures on the artists' tiles and in the search popup, and look them up on the
# network. With false, covers show instead and no picture is looked up. The artist-pictures
# command switches it, and the choice is kept.
artist_pictures = {artist_pictures}
# The most frames a second a window draws while it is in the background: "auto" (as many as in
# front on mains power, 30 on battery, in Low Power Mode and with power = "saver") or a number.
inactive_fps = {inactive_fps}

# Links for the playing track, shown as buttons. In the URL, {{artist}}, {{album_artist}},
# {{album}}, {{title}}, {{year}} and {{genre}} are replaced by the tag, URL-encoded; a link whose
# tags are missing is not shown. Write {{{{ and }}}} for literal braces. For example:
#
# [[links]]
# label = "Artist on RateYourMusic"
# url = "https://rateyourmusic.com/search?searchtype=a&searchterm={{artist}}"
#
# [[links]]
# label = "Lyrics on Genius"
# url = "https://genius.com/search?q={{artist}}%20{{title}}"

# Browse views, shown as tabs; the first is the main view. Each groups albums by
# "none", "artist", "year", "decade" or "genre", and sorts them within a group by
# "title", "artist", "year", "date-added" or "last-played". A view that groups shows one
# tile per artist, year, decade or genre, which opens to its albums; "none" shows the
# albums. "order" and "group_order" are "ascending" or "descending". Defining any view
# replaces all of these.
"#,
        gain = quoted(playback.gain.name()),
        preamp = playback.preamp_db,
        r128 = playback.r128_offset_db,
        clipping = playback.prevent_clipping,
        cap = playback.max_gain_without_peak_db,
        delay = playback.output_delay.to_toml(),
        pause_at_zero = playback.pause_at_zero_volume,
        synced_lyrics_only = playback.synced_lyrics_only,
        queue_end = quoted(playback.queue_end.name()),
        previous = playback.previous_restarts_after.as_secs_f64(),
        fraction = playback.play_count_fraction,
        after = playback.play_count_after.as_secs_f64(),
        font = quoted(&appearance.font_family),
        tint = appearance.cover_tint,
        motion = appearance.reduce_motion,
        fullscreen = quoted(appearance.fullscreen.name()),
        trackpad_sidebar_swipes = appearance.trackpad_sidebar_swipes,
        trackpad_view_swipes = appearance.trackpad_view_swipes,
        trackpad_track_swipes = appearance.trackpad_track_swipes,
        waveform = appearance.waveform,
        spectrum = appearance.spectrum,
        language = appearance.language.code(),
        ui_scale = appearance.ui_scale,
        filter_order = quoted(appearance.filter_order.name()),
        power = quoted(appearance.power.name()),
        artist_pictures = appearance.artist_pictures,
        inactive_fps = appearance.inactive_fps.to_toml(),
    );
    for view in default_views() {
        let _ = write!(
            text,
            "\n[[views]]\nname = {}\ngroup = {}\nsort = {}\norder = {}\ngroup_order = {}\n",
            quoted(&view.name),
            quoted(view.group.name()),
            quoted(view.sort.name()),
            quoted(view.order.name()),
            quoted(view.group_order.name()),
        );
    }
    let _ = write!(
        text,
        r#"
# Key bindings, vim style. Keys are written like j, gg, G, <C-f> (Control), <S-Enter> (Shift),
# <A-x> (Alt/Option), <D-q> (the app modifier), <Space>, <Esc>, <Tab>, <lt> (the < key) and
# <leader>. Each context has a table: [keymap.global] applies everywhere except in the search
# popup, the command line and the filter field; the others are grid, album, queue, lyrics,
# search, command-line, filter and lyrics-fullscreen. A binding replaces the default for the
# same keys; "" removes it. The value is a command as typed on the : command line (see
# :help). Counts such as 5j repeat a command. <C-…> is always Control. <D-…> is Command
# on macOS and Alt by default on Windows and Linux. Set command-modifier to "ctrl" or
# "super" to change it on Windows and Linux.
[keymap]
leader = {leader}

# The default bindings:
"#,
        leader = quoted(DEFAULT_LEADER),
    );
    for context in Context::ALL {
        let _ = writeln!(text, "#\n# [keymap.{}]", context.name());
        for (_, keys, command) in default_bindings().filter(|(c, _, _)| *c == context) {
            let _ = writeln!(text, "# {} = {}", quoted(keys), quoted(command));
        }
    }
    let _ = write!(
        text,
        r#"
# Hotkeys work in every application, also while honeyamp is in the background. Each is a
# single key with modifiers, in the notation above, bound to a command; "" removes a default.
# On Wayland desktops without the global shortcuts portal this table has no effect; bind
# honeyamp's command line interface to keys in the compositor instead.
[hotkeys]
"#
    );
    let (keys, command) = default_popup_hotkey();
    let _ = writeln!(text, "# honeyamp chooses the default search popup key for your desktop.");
    let _ = writeln!(text, "# {} = {}", quoted(keys), quoted(command));
    let _ = writeln!(text, "# Playback has no hotkeys by default. For example:");
    for &(keys, command) in HOTKEY_EXAMPLES {
        let _ = writeln!(text, "# {} = {}", quoted(keys), quoted(command));
    }
    text
}
