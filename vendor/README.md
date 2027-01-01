# Why honeyamp vendors GPUI

The spectrum bars in the playback controls move even when the album grid
stands still. GPUI 0.3.0 can reuse the grid's drawing commands, but the GPU still
draws the covers and their shadows on every frame. We patch GPUI because
only the framework controls both when a window runs layout and which pixels
its renderer can reuse.

The workspace [Cargo.toml](../Cargo.toml) uses `[patch.crates-io]` to select
local copies of five GPUI 0.3.0 crates.

## What changes during playback

* Our [gpui](gpui/src/window/animation_paint.rs) patch lets the
  [spectrum](../crates/honeyamp-ui/src/spectrum.rs) call `Window::paint_animation`
  to repaint its own canvas without running layout for the whole window.
* The three patched renderers use honeyamp's own
  [honeyamp-damage](../crates/honeyamp-damage/src/lib.rs) crate to compare
  scenes. When a label moves, it marks both the old and new positions for
  redraw. The renderer restores the background under the old text and
  redraws overlapping content, including shadows.
* [gpui_platform_apple](gpui_platform_apple/src/retained.rs) on macOS and
  [gpui_renderer_wgpu](gpui_renderer_wgpu/src/retained.rs) on Linux update those
  regions in a saved texture. Displaying the frame may still require a copy
  of the whole texture. On Windows,
  [gpui_renderer_d3d11](gpui_renderer_d3d11/src/retained.rs) uses
  `Present1` to ask Windows to update only the changed rectangles.
  If the previous frame is unavailable, the renderer draws the whole window.

## Mouse input

If you press a key while dragging a track, GPUI hides the hover highlight.
The [mouse release handlers](gpui/src/elements/div.rs) still need to check
where you released the button. We keep that check independent of the highlight
so a playlist drop can finish even if you pressed Space to pause playback.

## Wayland input

[gpui_platform_linux](gpui_platform_linux/src/linux/wayland/client.rs)
includes a separate backport of [GPUI #494](https://github.com/zed-industries/gpui/pull/494).
It prevents a crash when the compositor sends a key event before a usable
keyboard layout arrives, for example when Shift is held at startup.

## Updating GPUI

To identify our changes, compare each directory with its 0.3.0 crate on
crates.io. Drop the Wayland backport once the new version includes the fix.

The [window code](../crates/honeyamp-ui/src/shell.rs) enables canvas
updates with `set_animation_paint_hook` and partial redraws with `WindowPolicy`.
Both depend on our [Scene changes](gpui/src/scene.rs). In particular,
`honeyamp-damage` reads `paint_revision` and `canvas_edits_since`. Keep those
methods until you've migrated the renderers.

To compare an upgrade with this build, keep the `animation paint` marker
and the `main_redraw` counters in both builds. Play the same track at the
same window size and display scale. With the album grid still and
the spectrum visible, record [`:debug trace 10`](../docs/commands.md#read-a-trace).

* `animation paint` marks frames that skipped layout. Keep the canvas patch
  if the replacement consistently skips layout on fewer frames.
* Compare `redrawn_pixels / window_pixels` in `main_redraw`. Keep the renderer
  patch if the replacement consistently repaints more of the window.

On a Mac with Metal, run `cargo test --locked -p gpui_platform_apple --lib partial_tests`
at the workspace root. The [pixel comparison](gpui_platform_apple/src/metal_renderer/partial_tests.rs)
draws the same scene twice, once in full and once with partial updates.
