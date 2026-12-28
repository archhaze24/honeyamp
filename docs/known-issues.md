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

- On Sway, honeyamp can [exit as its first window opens](https://github.com/zed-industries/gpui/pull/494)
  if it hasn't received the keyboard layout yet. Press and release Shift, then launch honeyamp again.
  If it still exits, open a terminal and run `echo "$DISPLAY"`. If you see a name such as `:0`,
  try `env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET honeyamp`. This uses X11 for that launch only.
  If you unpacked an archive, replace `honeyamp` with the path to the executable.
  If the display name is blank, the command is missing or the crash persists, please
  [report the crash](https://github.com/archhaze24/honeyamp/issues) with the
  [local crash report](commands.md#crash-reports) if available.
- On GNOME the tray icon needs an extension (such as AppIndicator support), and the search popup and the tray panel
  may open in the wrong place, since Wayland does not let an application place its own windows.
- On Hyprland the global hotkeys may not reach honeyamp through the desktop portal when it is started from a terminal
  or a launcher: the portal may not recognise honeyamp then, and `hyprctl globalshortcuts` does not list its
  shortcuts. Bind `honeyamp search-popup` to a key in the Hyprland config instead
  ([Global hotkeys](linux.md#global-hotkeys)).

## Windows

Windows support is experimental.

- Frames can stutter now and then, most of all on displays faster than 120 Hz.
- The first scan of a library on a hard drive is slow: Microsoft Defender checks every file that honeyamp opens,
  and the drive spends its time moving between files.
