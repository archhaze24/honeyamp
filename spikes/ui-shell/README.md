# ui-shell spike

A throwaway prototype of the honeyamp application shell on GPUI
(`gpui-unofficial` 1.30). It proves the pieces GPUI does not give for free:

- a Spotlight-style search popup: small, borderless, centered, on top, with a
  text field and a filtered list of about 200 made-up albums (Latin and
  Cyrillic);
- a single-line text field with IME composition, selection, word movement and
  clipboard;
- a global hotkey that toggles the popup;
- a tray (menu bar) icon with a menu;
- the application staying alive with no window open;
- a single instance controlled from the command line over a Unix socket.

## Build and run

In this folder (`spikes/ui-shell`), with a current stable Rust:

```sh
cargo build --release
./target/release/ui-shell-spike
```

On macOS this compiles Metal shaders at build time, which needs full Xcode.
With only the Xcode Command Line Tools installed, compile the shaders at
startup instead; the prototype behaves the same:

```sh
cargo build --release --features runtime-shaders
```

Below, `ui-shell-spike` stands for `./target/release/ui-shell-spike`.

Diagnostics go to stderr. The only thing written to stdout is the album chosen
with Enter (and the output of `--selftest`).

## Options

| Option | Meaning |
|---|---|
| `--hotkey COMBO` | Global hotkey, default `alt+space` (Option+Space on macOS). Examples: `ctrl+alt+space`, `cmd+shift+k`. |
| `--no-hotkey`, `--no-tray` | Skip that piece. |
| `--popup-kind KIND` | `auto` (default), `layer-shell`, `plain` or `popup`: force a window kind for the popup. |
| `--no-autohide` | Keep the popup open when it loses keyboard focus. |
| `--open-popup` | Show the popup right after start. |
| `--query TEXT` | Preload text into the first popup. |
| `--selftest` | Start, exercise every piece once, print a report, exit. |

## Controlling the running instance

A second start never opens a second application: it asks the first one to show
its window and exits. With a command it passes the command on:

```sh
ui-shell-spike toggle-popup    # show or hide the search popup
ui-shell-spike show            # show the main window, reopening it if closed
ui-shell-spike close-window    # close the main window, keep running
ui-shell-spike status          # report of the running instance, with event counters
ui-shell-spike quit
```

`toggle-popup` is the fallback for Wayland compositors without the
GlobalShortcuts portal: bind it to a key in the compositor settings.

## Keys

Popup: Up/Down or Ctrl-N/Ctrl-P move the selection, Enter prints the selected
album to stdout and hides the popup, Esc hides it. The popup also hides when it
loses keyboard focus.

Text field, macOS: arrows, Shift-arrows, Option-arrows (by word),
Cmd-arrows (line ends), Backspace, Delete, Option-Backspace, Cmd-Backspace,
Cmd-A/C/X/V, Ctrl-A/Ctrl-E, Ctrl-Cmd-Space (character palette).
Linux: the same with Ctrl in place of Cmd and Option, plus Home/End and
Shift-Insert.

Main window: Cmd-K (Ctrl-K on Linux) toggles the popup, Cmd-W closes the
window, Cmd-Q quits.

## Checklist for macOS

First get the automatic report. It opens the windows for a few seconds, needs
no input and ends with one line per piece (`OK` or `FAILED` with the reason):

```sh
ui-shell-spike --selftest
```

Then start `ui-shell-spike` from a terminal and try:

1. The main window opens and a small record icon appears in the menu bar.
2. Close the main window. The application keeps running: the menu bar icon and
   the Dock icon stay.
3. Make another application frontmost and press Option+Space. Expected: the
   popup appears centered above everything with the caret in the field,
   typing works at once, the other application stays active (its menu bar
   stays) and the main window does not come forward. Repeat with the main
   window open but behind other windows, over a fullscreen application and on
   another Space.
4. Type Latin text, switch to the Russian layout and type Cyrillic. With the
   Russian layout active check Ctrl-N/Ctrl-P, Cmd-A and Cmd-V.
5. Composition: Option-E then E (dead key), press and hold a letter for the
   accent menu, the emoji picker (Ctrl-Cmd-Space).
6. Editing: the keys listed above, selection by mouse drag, copy and paste. Type
   a query wider than the field: the text scrolls with the caret.
7. Up/Down and Ctrl-N/Ctrl-P move the selection and the list scrolls. Enter
   prints the album in the terminal and hides the popup. Esc hides it. A click
   outside hides it. Option+Space hides it. Each time the application that was
   active before gets the keyboard back.
8. Menu bar icon: Toggle search, Show window (reopens the closed window), Quit.
9. With no window open, click the Dock icon: the main window reopens.
10. In a second terminal: `ui-shell-spike` (the first instance comes forward),
    then `toggle-popup`, `show`, `status`, `quit`.

If Option+Space is taken (Raycast, Alfred), pass another combination with
`--hotkey`. `ui-shell-spike status`, run before quitting, counts the hotkey and
tray events that reached the application.

## Notes for Linux

- Wayland: the popup is a layer-shell surface (wlroots compositors, KDE). Where
  the compositor has no layer-shell (GNOME) it falls back to a normal
  undecorated window, which the compositor places and may not keep on top.
- The global hotkey on Wayland needs xdg-desktop-portal with the
  GlobalShortcuts interface; the report says whether it bound. X11 uses a key
  grab.
- The tray icon is a StatusNotifierItem on the session D-Bus. GNOME shows it
  only with an AppIndicator extension.

## Licence note

`src/text_input.rs` is adapted from the `input` example of GPUI, which is
licensed under Apache-2.0; the file header names the source and the changes.
