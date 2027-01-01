# Known issues

If you run into a problem with honeyamp that is not listed here, please
[open an issue](https://github.com/archhaze24/honeyamp/issues).

## On every system

- Artist pictures and lyrics from [LRCLIB](playback.md#lyrics-from-lrclib) (an online lyrics database) take a while
  to appear the first time: each service is asked at most about once a second, so a screen of artists fills in
  gradually.
- The first scan of a large library can take minutes, longer on a hard drive. Later starts open from the cache at
  once.

## Linux

- On GNOME the tray icon needs an extension (such as AppIndicator support), and the search popup and the tray panel
  may open in the wrong place, since Wayland does not let an application place its own windows.
- On Hyprland, `hyprctl globalshortcuts` may omit honeyamp when you start it from a terminal or launcher.
  [Bind a key directly](linux.md#global-hotkeys) to `honeyamp search-popup` in your Hyprland config.
  For other shortcuts, replace `search-popup` with a [command](cli.md) such as `play-pause` or `next`.

## Windows

Windows support is experimental.

- Frames can stutter now and then, most of all on displays faster than 120 Hz.
- The first scan of a library on a hard drive is slow: Microsoft Defender checks every file that honeyamp opens,
  and the drive spends its time moving between files.
