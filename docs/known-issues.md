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

Windows support is experimental. In a first test playback, the tray, the hotkey and the media keys worked; these
are the problems seen so far:

- The search popup and the tray panel have an extra frame around them.
- The tray panel does not open next to the tray icon.
- The minimise, maximise and close buttons are not level with the rest of the title bar.
- Centred text that wraps onto a second line can shift sideways in a window that is not maximised.
- Frames can stutter now and then, and text looks less smooth than on macOS.
- There is no entry in the media overlay of Windows (the one that shows with the volume); the media keys work.
- A drive that is connected or ejected is noticed within a few seconds rather than at once.
