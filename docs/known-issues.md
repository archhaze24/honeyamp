# Known issues

Problems known in honeyamp 0.1.2. If you run into something that is not here, please
[open an issue](https://github.com/archhaze24/honeyamp/issues).

## On every system

- Artist pictures and lyrics from [LRCLIB](playback.md#lyrics-from-lrclib) (an online lyrics database) take a while
  to appear the first time: each service is asked at most about once a second, so a screen of artists fills in
  gradually.
- The search popup shows coloured tiles for artists, not their pictures.
- The first scan of a large library can take minutes, longer on a hard drive. Later starts open from the cache at
  once.

## macOS

honeyamp is developed and tested mostly on macOS; nothing is known there beyond the list above.

## Linux

Linux support is experimental and has not been tried in depth, so expect more than what is listed here.

- On GNOME the tray icon needs an extension (such as AppIndicator support), and the search popup and the tray panel
  may open in the wrong place, since Wayland does not let an application place its own windows.
- Text looks less smooth than on macOS.
- On Hyprland the global hotkeys may not reach honeyamp through the desktop portal when it is started from a terminal
  or a launcher: the portal may not recognise honeyamp then, and `hyprctl globalshortcuts` does not list its
  shortcuts. Bind `honeyamp toggle-popup` to a key in the Hyprland config instead
  ([Global hotkeys](linux.md#global-hotkeys)).

## Windows

Windows support is experimental; these are the problems seen so far:

- Frames can stutter now and then, and text looks less smooth than on macOS.
- The first scan of a library on a hard drive is slow: Microsoft Defender checks every file that honeyamp opens,
  and the drive spends its time moving between files.
