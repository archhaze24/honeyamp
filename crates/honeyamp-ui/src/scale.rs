//! Keep native window placement in desktop points. GPUI lays out the viewport
//! in smaller or larger logical units and rasterizes at the combined density.
use std::cell::Cell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use futures_channel::oneshot;
use gpui::*;
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle as RawHandle};
use smallvec::SmallVec;

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
}

/// Desktop points per logical pixel at the current interface scale.
pub fn factor() -> f32 {
    SCALE.get()
}

pub(crate) fn application() -> Application {
    Application::with_platform(Rc::new(Desktop(gpui_platform::current_platform(false))))
}

/// Update the viewport and input coordinates of all windows together.
pub fn set_ui_scale(percent: u16, cx: &mut App) {
    let factor = f32::from(percent.clamp(75, 150)) / 100.0;
    if SCALE.get() != factor {
        cx.defer(move |cx| {
            if SCALE.replace(factor) != factor {
                for handle in cx.windows() {
                    let _ = handle.update(cx, |_, window, cx| window.bounds_changed(cx));
                }
            }
        });
    }
}

struct Desktop(Rc<dyn Platform>);
struct ScaledWindow(Box<dyn PlatformWindow>);

impl HasWindowHandle for ScaledWindow {
    fn window_handle(&self) -> std::result::Result<RawHandle<'_>, HandleError> {
        self.0.window_handle()
    }
}

impl HasDisplayHandle for ScaledWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.0.display_handle()
    }
}

fn logical_input(mut input: PlatformInput, factor: f32) -> PlatformInput {
    use PlatformInput::*;
    let adjust = |p: &mut Point<Pixels>| *p = *p / factor;
    match &mut input {
        MouseDown(e) => adjust(&mut e.position),
        MouseUp(e) => adjust(&mut e.position),
        MouseMove(e) => adjust(&mut e.position),
        MouseExited(e) => adjust(&mut e.position),
        MousePressure(e) => adjust(&mut e.position),
        Pinch(e) => adjust(&mut e.position),
        Scroll(e) => {
            adjust(&mut e.position);
            if let ScrollDelta::Pixels(delta) = &mut e.delta {
                adjust(delta);
            }
        }
        Touch(e) => {
            adjust(&mut e.position);
            if let Some(prediction) = &mut e.predicted_position {
                adjust(prediction);
            }
        }
        LongPress(e) => {
            adjust(&mut e.position);
            adjust(&mut e.start_position);
        }
        TouchDrag(e) => {
            adjust(&mut e.position);
            adjust(&mut e.start_position);
        }
        BackGesture(e) => adjust(&mut e.start_position),
        FileDrop(
            FileDropEvent::Entered { position, .. }
            | FileDropEvent::Pending { position }
            | FileDropEvent::Submit { position },
        ) => adjust(position),
        FileDrop(FileDropEvent::Exited | FileDropEvent::Ended) | KeyDown(_) | KeyUp(_) | ModifiersChanged(_) => {}
    }
    input
}

// Forward the rest of the platform contract unchanged, including optional
// methods whose default implementations would disable native behavior.
macro_rules! forward {
    ($($(#[$attr:meta])* fn $name:ident(&self $(, $arg:ident: $ty:ty)*) $(-> $ret:ty)?;)*) => {
        $(
            $(#[$attr])*
            fn $name(&self $(, $arg: $ty)*) $(-> $ret)? {
                self.0.$name($($arg),*)
            }
        )*
    };
}

impl Platform for Desktop {
    fn open_window(&self, handle: AnyWindowHandle, options: WindowParams) -> Result<Box<dyn PlatformWindow>> {
        Ok(Box::new(ScaledWindow(self.0.open_window(handle, options)?)))
    }

    forward! {
        fn platform_info(&self) -> PlatformInfo;
        fn background_executor(&self) -> BackgroundExecutor;
        fn foreground_executor(&self) -> ForegroundExecutor;
        fn text_system(&self) -> Arc<dyn PlatformTextSystem>;
        fn text_scale_factor(&self) -> f32;
        fn on_text_scale_factor_change(&self, callback: Box<dyn FnMut()>);
        fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>);
        fn quit(&self);
        fn set_initial_windowing(&self, _request: WindowingRequest);
        fn request_windowing(&self, _request: WindowingRequest) -> Task<Result<()>>;
        fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>);
        fn activate(&self, ignoring_other_apps: bool);
        fn set_activation_policy(&self, _policy: ActivationPolicy);
        fn hide(&self);
        fn hide_other_apps(&self);
        fn unhide_other_apps(&self);
        fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>>;
        fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>>;
        fn on_displays_changed(&self, callback: Box<dyn FnMut()>);
        fn active_window(&self) -> Option<AnyWindowHandle>;
        fn window_stack(&self) -> Option<Vec<AnyWindowHandle>>;
        fn is_screen_capture_supported(&self) -> bool;
        fn screen_capture_sources(&self) -> oneshot::Receiver<Result<Vec<Rc<dyn ScreenCaptureSource>>>>;
        fn window_appearance(&self) -> WindowAppearance;
        fn set_window_appearance(&self, _appearance: Option<WindowAppearance>);
        fn button_layout(&self) -> Option<WindowButtonLayout>;
        fn open_url(&self, url: &str);
        fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>);
        fn register_url_scheme(&self, url: &str) -> Task<Result<()>>;
        fn prompt_for_paths(&self, options: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>>;
        fn prompt_for_new_path(&self, directory: &Path, suggested_name: Option<&str>) -> oneshot::Receiver<Result<Option<PathBuf>>>;
        fn can_select_mixed_files_and_dirs(&self) -> bool;
        fn reveal_path(&self, path: &Path);
        fn open_with_system(&self, path: &Path);
        fn on_quit(&self, callback: Box<dyn FnMut() -> bool>);
        fn on_reopen(&self, callback: Box<dyn FnMut()>);
        fn on_system_sleep(&self, callback: Box<dyn FnMut()>);
        fn on_system_wake(&self, callback: Box<dyn FnMut()>);
        fn on_app_lifecycle(&self, _callback: Box<dyn FnMut(AppLifecyclePhase)>);
        fn on_memory_warning(&self, _callback: Box<dyn FnMut()>);
        fn gestures(&self) -> Option<Rc<dyn PlatformGestures>>;
        fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap);
        fn get_menus(&self) -> Option<Vec<OwnedMenu>>;
        fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap);
        fn perform_dock_menu_action(&self, _action: usize);
        fn add_recent_document(&self, _path: &Path);
        fn update_jump_list(&self, _menus: Vec<MenuItem>, _entries: Vec<SmallVec<[PathBuf; 2]>>) -> Task<Vec<SmallVec<[PathBuf; 2]>>>;
        fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>);
        fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>);
        fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>);
        fn debug_state(&self) -> serde_json::Value;
        fn thermal_state(&self) -> ThermalState;
        fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>);
        fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>>;
        fn power_mode(&self) -> PowerMode;
        fn on_power_mode_change(&self, _callback: Box<dyn FnMut()>);
        fn set_app_identity(&self, identifier: &str, name: &str);
        fn show_system_notification(&self, notification: SystemNotification);
        fn dismiss_system_notification(&self, tag: &str) -> Task<()>;
        fn on_system_notification_response(&self, callback: Box<dyn FnMut(SystemNotificationResponse)>);
        fn compositor_name(&self) -> &'static str;
        fn graphical_environment(&self) -> Option<GraphicalEnvironment>;
        fn app_path(&self) -> Result<PathBuf>;
        fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf>;
        fn set_cursor_style(&self, style: CursorStyle);
        fn hide_cursor_until_mouse_moves(&self);
        fn is_cursor_visible(&self) -> bool;
        fn should_auto_hide_scrollbars(&self) -> bool;
        fn read_from_clipboard(&self) -> Option<ClipboardItem>;
        fn write_to_clipboard(&self, item: ClipboardItem);
        fn read_from_clipboard_async(&self) -> Task<Result<Option<ClipboardItem>, ClipboardReadError>>;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        fn read_from_primary(&self) -> Option<ClipboardItem>;
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        fn write_to_primary(&self, item: ClipboardItem);
        #[cfg(target_os = "macos")]
        fn read_from_find_pasteboard(&self) -> Option<ClipboardItem>;
        #[cfg(target_os = "macos")]
        fn write_to_find_pasteboard(&self, item: ClipboardItem);
        fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>>;
        #[cfg(target_os = "macos")]
        fn write_credentials_if_not_exists(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<bool>>;
        fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>>;
        fn delete_credentials(&self, url: &str) -> Task<Result<()>>;
        fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout>;
        fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper>;
        fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>);
    }
}

impl PlatformWindow for ScaledWindow {
    fn content_size(&self) -> Size<Pixels> {
        self.0.content_size() / SCALE.get()
    }

    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.visual_viewport_bounds().map(|x| x / SCALE.get())
    }

    fn scale_factor(&self) -> f32 {
        self.0.scale_factor() * SCALE.get()
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.0.mouse_position() / SCALE.get()
    }

    fn on_hit_test_native_view(&self, mut callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>) {
        self.0.on_hit_test_native_view(Box::new(move |point| callback(point / SCALE.get())));
    }

    fn on_input(&self, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.0.on_input(Box::new(move |input| {
            let input = logical_input(input, SCALE.get());
            // GPUI infers pointer modality before translating a file drag to
            // mouse events. After a key press the drop target would otherwise
            // reject the release because keyboard navigation suppresses hover.
            if let PlatformInput::FileDrop(FileDropEvent::Submit { position }) = &input {
                callback(PlatformInput::MouseMove(MouseMoveEvent {
                    position: *position,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }));
            }
            callback(input)
        }));
    }

    fn on_resize(&self, mut callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.on_resize(Box::new(move |size, density| callback(size / SCALE.get(), density * SCALE.get())));
    }

    fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
        let factor = SCALE.get();
        let physical = region.map(|areas| areas.iter().map(|area| area.map(|x| x * factor)).collect::<Vec<_>>());
        self.0.set_input_region(physical.as_deref());
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.0.update_ime_position(bounds.map(|x| x * SCALE.get()));
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        self.0.show_window_menu(position * SCALE.get());
    }

    fn set_client_inset(&self, inset: Pixels) {
        self.0.set_client_inset(inset * SCALE.get());
    }

    fn resize(&mut self, size: Size<Pixels>) {
        self.0.resize(size)
    }
    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.0.set_input_handler(input_handler)
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.0.take_input_handler()
    }
    fn set_text_input_configuration(&mut self, _configuration: TextInputConfiguration) {
        self.0.set_text_input_configuration(_configuration)
    }
    fn set_title(&mut self, title: &str) {
        self.0.set_title(title)
    }
    fn set_edited(&mut self, _edited: bool) {
        self.0.set_edited(_edited)
    }
    fn set_app_id(&mut self, _app_id: &str) {
        self.0.set_app_id(_app_id)
    }
    fn map_window(&mut self) -> Result<()> {
        self.0.map_window()
    }
    forward! {
        fn bounds(&self) -> Bounds<Pixels>;
        fn activate(&self);
        fn is_maximized(&self) -> bool;
        fn window_bounds(&self) -> WindowBounds;
        fn on_visual_viewport_changed(&self, _callback: Box<dyn FnMut()>);
        fn prepare_frame(&self) -> bool;
        fn appearance(&self) -> WindowAppearance;
        fn display(&self) -> Option<Rc<dyn PlatformDisplay>>;
        fn modifiers(&self) -> Modifiers;
        fn capslock(&self) -> Capslock;
        fn prompt(&self, level: PromptLevel, msg: &str, detail: Option<&str>, answers: &[PromptButton]) -> Option<oneshot::Receiver<usize>>;
        fn request_attention(&self);
        fn is_active(&self) -> bool;
        fn visibility(&self) -> WindowVisibility;
        fn is_hovered(&self) -> bool;
        fn background_appearance(&self) -> WindowBackgroundAppearance;
        fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance);
        fn minimize(&self);
        fn zoom(&self);
        fn toggle_fullscreen(&self);
        fn is_fullscreen(&self) -> bool;
        fn frame_waker(&self) -> Option<Rc<dyn Fn()>>;
        fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>);
        fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>);
        fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>);
        fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>);
        fn on_moved(&self, callback: Box<dyn FnMut()>);
        fn on_display_changed(&self, callback: Box<dyn FnMut()>);
        fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>);
        fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>);
        fn on_close(&self, callback: Box<dyn FnOnce()>);
        fn on_appearance_changed(&self, callback: Box<dyn FnMut()>);
        fn set_focused_native_view(&self, id: Option<NativeViewId>);
        fn on_native_view_focused(&self, callback: Box<dyn FnMut(NativeViewId)>);
        fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(KeyDownEvent) -> bool>);
        fn on_button_layout_changed(&self, _callback: Box<dyn FnMut()>);
        fn draw(&self, scene: &Scene);
        fn schedule_frame(&self);
        fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas>;
        fn is_subpixel_rendering_supported(&self) -> bool;
        fn get_title(&self) -> String;
        fn tabbed_windows(&self) -> Option<Vec<SystemWindowTab>>;
        fn tab_bar_visible(&self) -> bool;
        fn set_document_path(&self, _path: Option<&std::path::Path>);
        fn can_preview_files(&self) -> bool;
        fn preview_file(&self, path: &Path, dismiss_keystrokes: Vec<KeybindingKeystroke>);
        fn toggle_simple_fullscreen(&self);
        fn is_simple_fullscreen(&self) -> bool;
        #[cfg(target_os = "macos")]
        fn set_traffic_light_position(&self, _position: Point<Pixels>);
        #[cfg(target_os = "macos")]
        fn set_native_titlebar_visibility(&self, _visible: bool);
        fn show_character_palette(&self);
        fn titlebar_double_click(&self, _is_resizable: bool, _is_minimizable: bool);
        fn on_move_tab_to_new_window(&self, _callback: Box<dyn FnMut()>);
        fn on_merge_all_windows(&self, _callback: Box<dyn FnMut()>);
        fn on_select_previous_tab(&self, _callback: Box<dyn FnMut()>);
        fn on_select_next_tab(&self, _callback: Box<dyn FnMut()>);
        fn on_toggle_tab_bar(&self, _callback: Box<dyn FnMut()>);
        fn merge_all_windows(&self);
        fn move_tab_to_new_window(&self);
        fn toggle_window_tab_overview(&self);
        fn set_tabbing_identifier(&self, _identifier: Option<String>);
        fn native_window_state(&self) -> Option<Vec<u8>>;
        fn restore_native_window_state(&self, _state: &[u8]);
        #[cfg(target_os = "windows")]
        fn get_raw_handle(&self) -> windows::Win32::Foundation::HWND;
        fn inner_window_bounds(&self) -> WindowBounds;
        fn request_decorations(&self, _decorations: WindowDecorations);
        fn start_window_move(&self);
        fn can_start_external_drag(&self) -> bool;
        fn start_external_drag(&self, _payload: &ExternalDragPayload) -> bool;
        fn start_window_resize(&self, _edge: ResizeEdge);
        fn set_exclusive_zone(&self, _zone: Pixels);
        #[cfg(target_os = "linux")]
        fn set_exclusive_edge(&self, _edge: layer_shell::Anchor);
        fn window_decorations(&self) -> Decorations;
        fn window_controls(&self) -> WindowControls;
        fn set_client_corner_radii(&self, _radii: Corners<Pixels>);
        fn gpu_specs(&self) -> Option<GpuSpecs>;
        fn insets(&self) -> WindowInsets;
        fn on_insets_changed(&self, _callback: Box<dyn FnMut(WindowInsets)>);
        fn set_back_handler(&self, _callback: Box<dyn FnMut()>);
        fn set_back_enabled(&self, _enabled: bool);
        fn show_soft_keyboard(&self);
        fn hide_soft_keyboard(&self);
        fn text_input_state_changed(&self, _change: TextInputStateChange);
        fn play_system_bell(&self);
        fn a11y_init(&self, _callbacks: A11yCallbacks);
        fn a11y_tree_update(&self, _tree_update: accesskit::TreeUpdate);
        fn a11y_update_window_bounds(&self);
    }
}

#[cfg(test)]
mod tests {
    use super::logical_input;
    use gpui::{MouseMoveEvent, PlatformInput, ScrollDelta, ScrollEvent, point, px};

    #[test]
    fn pointer_and_pixel_deltas_follow_the_viewport_but_lines_are_independent() {
        let position = point(px(150.0), px(75.0));
        for factor in [0.75, 1.0, 1.25, 1.5] {
            let input = PlatformInput::MouseMove(MouseMoveEvent { position, ..Default::default() });
            let PlatformInput::MouseMove(moved) = logical_input(input, factor) else { unreachable!() };
            assert_eq!(moved.position * factor, position);

            let scroll = |delta| {
                let input = PlatformInput::Scroll(ScrollEvent { position, delta, ..Default::default() });
                let PlatformInput::Scroll(event) = logical_input(input, factor) else { unreachable!() };
                assert_eq!(event.position, moved.position);
                event.delta
            };
            let lines = point(0.0, 3.0);
            assert!(matches!(scroll(ScrollDelta::Lines(lines)), ScrollDelta::Lines(d) if d == lines));
            assert!(matches!(scroll(ScrollDelta::Pixels(position)), ScrollDelta::Pixels(d) if d == moved.position));
        }
    }
}
