// SPDX-License-Identifier: Apache-2.0
//
// Single-line text field. Adapted from the `input` example of GPUI
// (`examples/input.rs` in the `gpui` crate), Copyright Zed Industries, Inc.,
// licensed under the Apache License, Version 2.0
// (https://www.apache.org/licenses/LICENSE-2.0).
//
// Changes made to the original: the demo window and its keystroke log were
// removed; word movement and deletion, selection to the line ends, selection
// of words and of everything by double and triple click, undo and redo,
// horizontal scrolling, a blinking caret, a completion hint shown after the
// text, events for changes, submission and cancellation, colours from the
// theme and a small public API were added; key bindings are scoped to the
// `TextInput` key context and differ per platform.

//! A single-line text field.

use std::{ops::Range, time::Duration};

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Rgba, ShapedLine, SharedString, Style,
    TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    motion::{Clock, Time},
    theme::{Frame, Theme},
};

/// Key context of the field; the bindings of [`bind_keys`] are limited to it.
pub const KEY_CONTEXT: &str = "TextInput";

/// Half the period of the blinking caret.
const BLINK: Duration = Duration::from_millis(530);
/// Edits that can be undone.
const HISTORY: usize = 200;

actions!(
    text_input,
    [
        /// Delete the character before the caret.
        Backspace,
        /// Delete the character after the caret.
        Delete,
        /// Delete to the start of the word.
        DeleteWordLeft,
        /// Delete to the end of the word.
        DeleteWordRight,
        /// Delete to the start of the field.
        DeleteToStart,
        /// Move the caret one character left.
        Left,
        /// Move the caret one character right.
        Right,
        /// Move the caret one word left.
        WordLeft,
        /// Move the caret one word right.
        WordRight,
        /// Extend the selection one character left.
        SelectLeft,
        /// Extend the selection one character right.
        SelectRight,
        /// Extend the selection one word left.
        SelectWordLeft,
        /// Extend the selection one word right.
        SelectWordRight,
        /// Extend the selection to the start of the field.
        SelectToStart,
        /// Extend the selection to the end of the field.
        SelectToEnd,
        /// Select everything.
        SelectAll,
        /// Move the caret to the start of the field.
        Home,
        /// Move the caret to the end of the field.
        End,
        /// Open the system's character palette.
        ShowCharacterPalette,
        /// Paste from the clipboard.
        Paste,
        /// Cut the selection to the clipboard.
        Cut,
        /// Copy the selection to the clipboard.
        Copy,
        /// Undo the last edit.
        Undo,
        /// Redo the last undone edit.
        Redo,
        /// Submit the text.
        Submit,
        /// Leave the field without submitting.
        Cancel,
        /// Take the completion shown after the text.
        AcceptCompletion,
    ]
);

/// Registers the editing keys. [`crate::init`] calls it.
pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", SelectToStart, context),
        KeyBinding::new("shift-end", SelectToEnd, context),
    ]);

    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-a", SelectAll, context),
            KeyBinding::new("cmd-v", Paste, context),
            KeyBinding::new("cmd-c", Copy, context),
            KeyBinding::new("cmd-x", Cut, context),
            KeyBinding::new("cmd-z", Undo, context),
            KeyBinding::new("cmd-shift-z", Redo, context),
            KeyBinding::new("alt-left", WordLeft, context),
            KeyBinding::new("alt-right", WordRight, context),
            KeyBinding::new("alt-shift-left", SelectWordLeft, context),
            KeyBinding::new("alt-shift-right", SelectWordRight, context),
            KeyBinding::new("alt-backspace", DeleteWordLeft, context),
            KeyBinding::new("alt-delete", DeleteWordRight, context),
            KeyBinding::new("cmd-left", Home, context),
            KeyBinding::new("cmd-right", End, context),
            KeyBinding::new("cmd-shift-left", SelectToStart, context),
            KeyBinding::new("cmd-shift-right", SelectToEnd, context),
            KeyBinding::new("cmd-backspace", DeleteToStart, context),
            KeyBinding::new("ctrl-a", Home, context),
            KeyBinding::new("ctrl-e", End, context),
            KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, context),
        ]);
    } else {
        cx.bind_keys([
            KeyBinding::new("ctrl-a", SelectAll, context),
            KeyBinding::new("ctrl-v", Paste, context),
            KeyBinding::new("shift-insert", Paste, context),
            KeyBinding::new("ctrl-c", Copy, context),
            KeyBinding::new("ctrl-x", Cut, context),
            KeyBinding::new("ctrl-z", Undo, context),
            KeyBinding::new("ctrl-shift-z", Redo, context),
            KeyBinding::new("ctrl-y", Redo, context),
            KeyBinding::new("ctrl-left", WordLeft, context),
            KeyBinding::new("ctrl-right", WordRight, context),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
            KeyBinding::new("ctrl-delete", DeleteWordRight, context),
            KeyBinding::new("ctrl-u", DeleteToStart, context),
        ]);
    }
}

/// What happened in a text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    /// The text changed.
    Changed,
    /// Return was pressed.
    Submitted,
    /// Escape was pressed.
    Cancelled,
    /// Tab was pressed while a completion hint was shown; the hint is now part of
    /// the text.
    CompletionAccepted,
}

/// The text and selection before an edit.
#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    content: SharedString,
    selection: Range<usize>,
    reversed: bool,
}

// A field can be reused for a different setting without losing keyboard focus.
// Neither the focus ID nor a replacement receipt reveals its contents.
#[derive(Default)]
struct EditSession {
    focus_id: u64,
    last: Option<(u64, Range<usize>)>,
}

impl EditSession {
    fn reset(&mut self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.focus_id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.last = None;
    }

    fn record(&mut self, range: Range<usize>) -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.last = Some((id, range));
        id
    }

    fn target(&self, focus_id: u64, replace_id: Option<u64>, selection: &Range<usize>) -> Option<Range<usize>> {
        if focus_id == 0 || focus_id != self.focus_id {
            return None;
        }
        let Some(id) = replace_id else { return Some(selection.clone()) };
        let (last, range) = self.last.as_ref()?;
        (*last == id && selection.is_empty() && range.end == selection.start).then(|| range.clone())
    }
}

/// A single-line editable text field.
///
/// Typed characters, input-method composition and dead keys arrive through
/// [`EntityInputHandler`]; everything else is an action bound in [`bind_keys`]. The
/// field takes its font and size from the element it is placed in.
pub struct TextInput {
    focus_handle: FocusHandle,
    session: EditSession,
    secret: Option<Masked>,
    content: SharedString,
    placeholder: SharedString,
    /// The rest of a completion, shown dimmed after the text.
    completion: SharedString,
    /// Selection in UTF-8 byte offsets; empty means a caret.
    selected_range: Range<usize>,
    selection_reversed: bool,
    /// Text being composed by an input method, not committed yet.
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// How far the text is shifted left so that the caret stays visible.
    scroll_x: Pixels,
    is_selecting: bool,
    /// Content-space pointer while dragging beyond an edge. Keep sub-glyph
    /// movement between frames, even if the nearest caret hasn't changed.
    drag_edge: Option<(Time, Pixels, bool)>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Whether the last edit typed a character, so that the next one joins it.
    typing: bool,
    caret_visible: bool,
    /// Edits invalidate the field. A blink changes only the caret.
    blink_tick: Option<Entity<()>>,
    /// Dropping the previous task stops the blink cycle on input or blur.
    blink: Option<gpui::Task<()>>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    /// A masked ASCII credential field with no copy, cut or undo history.
    pub fn new_secret(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new("", window, cx);
        field.secret = Some(Masked::default());
        field
    }

    /// A complete Cookie header may contain spaces between name/value pairs.
    pub fn new_web_secret(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new("", window, cx);
        field.secret = Some(Masked { web: true, ..Default::default() });
        field
    }

    /// Read the credential only when committing the dialog.
    pub fn secret(&self) -> Option<&str> {
        self.secret.as_ref().filter(|s| !s.rejected).map(|s| s.value.as_str())
    }

    /// An empty field showing `placeholder` while it is empty.
    pub fn new(placeholder: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        cx.on_focus(&focus_handle, window, |this, window, cx| {
            this.session.reset();
            this.restart_blink(window, cx);
        })
        .detach();
        cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.session.reset();
            this.is_selecting = false;
            this.blink = None;
            cx.notify();
        })
        .detach();
        // The caret rests while the window is in the background.
        cx.observe_window_activation(window, |this, window, cx| {
            this.session.reset();
            if !window.is_window_active() {
                this.is_selecting = false;
            }
            this.restart_blink(window, cx);
        })
        .detach();
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            focus_handle,
            session: EditSession::default(),
            secret: None,
            content: SharedString::default(),
            placeholder: placeholder.into(),
            completion: SharedString::default(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.),
            is_selecting: false,
            drag_edge: None,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            caret_visible: true,
            blink_tick: None,
            blink: None,
        }
    }

    pub(crate) fn selecting_with_mouse(&self) -> bool {
        self.is_selecting
    }

    /// The current text, including text still being composed.
    pub fn text(&self) -> &str {
        &self.content
    }

    /// Replaces the whole text and puts the caret at the end. The history is cleared.
    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.session.reset();
        if let Some(secret) = &mut self.secret {
            secret.value.clear();
            secret.rejected = false;
            self.content = SharedString::default();
        } else {
            self.content = single_line(text).into_owned().into();
        }
        self.is_selecting = false;
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.completion = SharedString::default();
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(window, cx);
        cx.notify();
    }

    /// Opens a value for replacement before the field's first paint.
    pub fn set_selected_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text(text, window, cx);
        self.selected_range.start = 0;
        window.notify_text_selection_changed(&self.focus_handle);
        self.restart_blink(window, cx);
    }

    /// Replaces what the field shows while it is empty.
    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        let placeholder = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder;
            cx.notify();
        }
    }

    /// Inserts text at the caret (replacing the selection), as typing would.
    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, text, window, cx);
    }

    /// Returns an ID for this editing session while the field accepts external input.
    pub fn editing_id(&self, window: &Window) -> Option<u64> {
        (self.secret.is_none()
            && self.session.focus_id != 0
            && self.focus_handle.is_focused(window)
            && window.is_window_active()
            && !self.is_selecting
            && self.marked_range.is_none())
        .then_some(self.session.focus_id)
    }

    /// Commits one character in the same field, optionally replacing the last such commit.
    pub fn commit_character(
        &mut self,
        focus_id: u64,
        replace_id: Option<u64>,
        character: char,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if character.is_control() || self.editing_id(window)? != focus_id {
            return None;
        }
        let range = self.session.target(focus_id, replace_id, &self.selected_range)?;
        let start = range.start;
        self.replace_text_in_range(Some(self.range_to_utf16(&range)), &character.to_string(), window, cx);
        Some(self.session.record(start..self.selected_range.start))
    }

    /// Shows the rest of a completion after the text, dimmed. Tab takes it. It is
    /// shown only while the caret is at the end; pass an empty string to remove it.
    pub fn set_completion(&mut self, rest: impl Into<SharedString>, cx: &mut Context<Self>) {
        let rest = rest.into();
        if self.completion != rest {
            self.completion = rest;
            cx.notify();
        }
    }

    /// Start with a visible caret. A selection hides the caret, so it needs no timer.
    fn restart_blink(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.blink = None;
        self.caret_visible = true;
        if !self.should_blink(window, cx) {
            return;
        }
        self.blink = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let running = this.update_in(cx, |this, window, cx| {
                    let _work = crate::debug::ui_work(cx, "timer: caret blink");
                    if !this.should_blink(window, cx) {
                        this.caret_visible = true;
                        cx.notify();
                        return false;
                    }
                    this.caret_visible = !this.caret_visible;
                    if let Some(tick) = &this.blink_tick {
                        App::notify(cx, tick.entity_id());
                    } else {
                        cx.notify();
                    }
                    true
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn should_blink(&self, window: &Window, cx: &App) -> bool {
        !self.is_selecting
            && self.selected_range.is_empty()
            && !Clock::global(cx).reduce_motion()
            && window.is_window_active()
            && self.focus_handle.is_focused(window)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            content: self.content.clone(),
            selection: self.selected_range.clone(),
            reversed: self.selection_reversed,
        }
    }

    fn restore(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        self.session.last = None;
        self.content = snapshot.content;
        self.selected_range = snapshot.selection;
        self.selection_reversed = snapshot.reversed;
        self.marked_range = None;
        self.typing = false;
        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(window, cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.undo.pop() {
            self.redo.push(self.snapshot());
            self.restore(snapshot, window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.redo.pop() {
            self.undo.push(self.snapshot());
            self.restore(snapshot, window, cx);
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submitted);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancelled);
    }

    fn accept_completion(&mut self, _: &AcceptCompletion, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion.is_empty() {
            // Without a completion Tab means what it means around the field.
            cx.propagate();
            return;
        }
        let completion = std::mem::take(&mut self.completion);
        self.move_to(self.content.len(), window, cx);
        self.replace_text_in_range(None, &completion, window, cx);
        cx.emit(TextInputEvent::CompletionAccepted);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.previous_word_start(self.cursor_offset()), window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_word_end(self.cursor_offset()), window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_word_start(self.cursor_offset()), window, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_word_end(self.cursor_offset()), window, cx);
    }

    fn select_to_start(&mut self, _: &SelectToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, window, cx);
    }

    fn select_to_end(&mut self, _: &SelectToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_word_start(self.cursor_offset()), window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_word_end(self.cursor_offset()), window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(0, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let _work = crate::debug::ui_work(cx, "input: text selection click");
        window.focus(&self.focus_handle, cx);
        self.drag_edge = None;
        self.is_selecting = false;
        let index = self.index_for_mouse_position(event.position);
        match event.click_count {
            // A double click selects the word under the pointer, a triple click everything.
            2 => {
                let (start, end) = self.word_around(index);
                self.move_to(start, window, cx);
                self.select_to(end, window, cx);
            }
            count if count >= 3 => {
                self.move_to(0, window, cx);
                self.select_to(self.content.len(), window, cx);
            }
            _ => {
                self.is_selecting = true;
                if event.modifiers.shift {
                    self.select_to(index, window, cx);
                } else {
                    self.move_to(index, window, cx)
                }
            }
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.is_selecting = false;
            self.restart_blink(window, cx);
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            self.restart_blink(window, cx);
            cx.notify();
            return;
        }
        let Some(bounds) = self.last_bounds else { return };
        let x = event.position.x;
        if x < bounds.left() || x > bounds.right() {
            if self.drag_edge.is_none_or(|(_, _, left)| left != (x < bounds.left())) {
                self.drag_edge = None;
                cx.notify();
            }
            return;
        }
        self.drag_edge = None;
        let index = self.index_for_mouse_position(event.position);
        if index != self.cursor_offset() {
            self.select_to(index, window, cx);
        }
    }

    fn scroll_selection(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (Some(bounds), Some(line)) = (self.last_bounds, &self.last_layout) else { return };
        let pointer = window.mouse_position().x;
        let outside = pointer - pointer.clamp(bounds.left(), bounds.right());
        if outside == px(0.) || self.content.is_empty() || line.text != self.content {
            self.drag_edge = None;
            return;
        }
        let now = Clock::global(cx).now();
        let edge = if outside < px(0.) { self.scroll_x } else { self.scroll_x + bounds.size.width };
        let left = outside < px(0.);
        let (last, previous, _) = self.drag_edge.unwrap_or((now, edge, left));
        let speed = selection_speed(outside.into());
        let x = (previous + px(speed * now.since(last).min(0.05))).clamp(px(0.), line.width);
        self.drag_edge = Some((now, x, left));
        let index = index_in_content(&self.content, &line.text, line.closest_index_for_x(x));
        if (speed < 0.0 && x > px(0.)) || (speed > 0.0 && x < line.width) {
            crate::debug::animate(window, cx, "input: drag selection");
        }
        if index != self.cursor_offset() {
            self.select_to(index, window, cx);
        }
    }

    fn show_character_palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    /// Copies selected text. Returns whether text editing owns the copy, including
    /// while an input method is composing text at the caret.
    pub fn copy_selection(&self, cx: &mut App) -> bool {
        if self.secret.is_some() {
            return false;
        }
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
            return true;
        }
        self.marked_range.is_some()
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.secret.is_some() {
            return;
        }
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.session.last = None;
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.typing = false;
        window.notify_text_selection_changed(&self.focus_handle);
        self.restart_blink(window, cx);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed { self.selected_range.start } else { self.selected_range.end }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }

        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else {
            return 0;
        };
        // A single line has no row above or below it. A small vertical
        // deviation during a drag must not jump to the beginning or end.
        let index = line.closest_index_for_x(position.x - bounds.left() + self.scroll_x);
        index_in_content(&self.content, &line.text, index)
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.session.last = None;
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.typing = false;
        window.notify_text_selection_changed(&self.focus_handle);
        self.restart_blink(window, cx);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    /// A range from an input method in UTF-8 offsets, put in order: a reversed range
    /// would otherwise duplicate text when replaced.
    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        valid_range(&self.content, self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end))
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).rev().find_map(|(idx, _)| (idx < offset).then_some(idx)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    /// Start of the word at or before `offset`, skipping whitespace and
    /// punctuation between words.
    fn previous_word_start(&self, offset: usize) -> usize {
        self.content.unicode_word_indices().rev().find_map(|(idx, _)| (idx < offset).then_some(idx)).unwrap_or(0)
    }

    /// End of the word at or after `offset`.
    fn next_word_end(&self, offset: usize) -> usize {
        self.content
            .unicode_word_indices()
            .find_map(|(idx, word)| (idx + word.len() > offset).then_some(idx + word.len()))
            .unwrap_or(self.content.len())
    }

    /// The word that contains `offset`, or the gap between words it falls into.
    fn word_around(&self, offset: usize) -> (usize, usize) {
        word_around(&self.content, offset)
    }

    /// Remembers the state before an edit. Characters typed one after the other
    /// are undone together.
    fn record_edit(&mut self, typed: bool) {
        if self.secret.is_some() {
            return;
        }
        if !(typed && self.typing) {
            self.undo.push(self.snapshot());
            if self.undo.len() > HISTORY {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.typing = typed;
    }
}

/// The word of `text` that contains byte `offset`, or the stretch between two
/// words if the offset is not in a word.
fn word_around(text: &str, offset: usize) -> (usize, usize) {
    let mut gap_start = 0;
    for (start, word) in text.unicode_word_indices() {
        let end = start + word.len();
        if offset < start {
            return (gap_start, start);
        }
        if offset <= end {
            return (start, end);
        }
        gap_start = end;
    }
    (gap_start, text.len())
}

/// Turns an index found in a laid-out line into a caret position in `content`. The
/// layout may be older than the text (the text changed since the last frame, or the
/// placeholder was shown): then the end of the text is the only safe answer.
/// Otherwise the index is kept inside the text and moved back to the start of the
/// character cluster it falls into, so the caret never splits a letter from its
/// accent.
fn index_in_content(content: &str, laid_out: &str, index: usize) -> usize {
    if laid_out != content {
        return content.len();
    }
    let index = index.min(content.len());
    content
        .grapheme_indices(true)
        .map(|(start, _)| start)
        .chain(std::iter::once(content.len()))
        .take_while(|start| *start <= index)
        .last()
        .unwrap_or(0)
}

// One mask byte per byte keeps cursor and composition offsets valid without
// exposing the original to the renderer or undo history.
#[derive(Default)]
struct Masked {
    value: String,
    web: bool,
    rejected: bool,
}

impl Masked {
    fn edit(&mut self, range: Range<usize>, text: &str) -> Option<String> {
        let limit = if self.web { 2048 } else { 1024 };
        if !text.bytes().all(|b| b.is_ascii_graphic() || self.web && b == b' ')
            || self.value.len() - range.len() + text.len() > limit
        {
            // A rejected replacement must not silently submit the previous value.
            self.rejected = self.web;
            return None;
        }
        self.rejected = false;
        self.value.replace_range(range, text);
        Some("*".repeat(text.len()))
    }
}

#[test]
fn secret_edits_keep_byte_offsets_and_reject_invalid_pastes() {
    let mut secret = Masked::default();
    assert_eq!(secret.edit(0..0, "abc").unwrap(), "***");
    assert_eq!(secret.edit(1..2, "+&").unwrap(), "**");
    assert!(secret.edit(0..4, "🔒").is_none());
    assert!(secret.edit(0..4, "one two").is_none());
    assert_eq!(secret.value, "a+&c");
    assert_eq!(secret.edit(0..4, "").unwrap(), "");
    assert!(secret.value.is_empty());
}

#[test]
fn web_secrets_accept_cookie_separators_and_reject_invalid_replacements() {
    let mut secret = Masked { web: true, ..Default::default() };
    let pair = "sid=one; device=two";
    assert_eq!(secret.edit(0..0, pair).unwrap(), "*".repeat(pair.len()));
    for text in ["one\r\ntwo", "one\ttwo", "🔒", &"x".repeat(2049)] {
        assert!(secret.edit(0..pair.len(), text).is_none());
        assert!(secret.rejected);
        assert_eq!(secret.value, pair);
    }
    assert_eq!(secret.edit(0..pair.len(), &"x".repeat(2048)).unwrap().len(), 2048);
    assert!(!secret.rejected);
}

/// A range from an input method as a valid range of `content`: in order, inside the
/// text and on character boundaries.
fn valid_range(content: &str, range: Range<usize>) -> Range<usize> {
    let boundary = |mut offset: usize| {
        offset = offset.min(content.len());
        while !content.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    let (start, end) = (boundary(range.start), boundary(range.end));
    start.min(end)..start.max(end)
}

/// Clipboard, direct keyboard input and composition all feed the same single-line field.
fn single_line(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains("\r\n") {
        return composition_line(&text.replace("\r\n", " ")).into_owned().into();
    }
    composition_line(text)
}

/// Marked text must keep the IME's UTF-16 offsets until the final commit,
/// including both positions of a CRLF pair.
fn composition_line(text: &str) -> std::borrow::Cow<'_, str> {
    let breaks = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];
    if text.contains(breaks) { text.replace(breaks, " ").into() } else { text.into() }
}

/// Pixels per second, with a slow start just outside the text field.
fn selection_speed(outside: f32) -> f32 {
    if outside == 0.0 {
        return 0.0;
    }
    outside.signum() * (90.0 + 14.0 * outside.abs()).min(1200.0)
}

/// Keep the caret visible without leaving unused space after a deletion or resize.
fn field_scroll(previous: Pixels, caret: Pixels, width: Pixels, visible: Pixels) -> Pixels {
    let visible = visible.max(px(0.0));
    previous.min(caret).max(caret - visible).min(width - visible).max(px(0.0))
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected_range), reversed: self.selection_reversed })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.session.last = None;
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        self.typing = false;
        self.restart_blink(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _work = crate::debug::ui_work(cx, "input: text commit");
        self.session.last = None;
        let mut new_text =
            if self.secret.is_some() { std::borrow::Cow::Borrowed(new_text) } else { single_line(new_text) };
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        if let Some(secret) = &mut self.secret {
            let Some(mask) = secret.edit(range.clone(), &new_text) else {
                if secret.rejected {
                    cx.emit(TextInputEvent::Changed);
                }
                return;
            };
            new_text = std::borrow::Cow::Owned(mask);
        }
        if range.is_empty() && new_text.is_empty() {
            return;
        }

        // Text committed by an input method replaces its own composition, which
        // was never part of the history.
        if self.marked_range.is_none() {
            let typed = range.is_empty() && new_text.chars().count() == 1 && !new_text.contains(char::is_whitespace);
            self.record_edit(typed);
        }
        self.content = (self.content[0..range.start].to_owned() + &new_text + &self.content[range.end..]).into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(window, cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _work = crate::debug::ui_work(cx, "input: text composition");
        self.session.last = None;
        let mut new_text =
            if self.secret.is_some() { std::borrow::Cow::Borrowed(new_text) } else { composition_line(new_text) };
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        if let Some(secret) = &mut self.secret {
            let Some(mask) = secret.edit(range.clone(), &new_text) else {
                if secret.rejected {
                    cx.emit(TextInputEvent::Changed);
                }
                return;
            };
            new_text = std::borrow::Cow::Owned(mask);
        }

        if self.marked_range.is_none() {
            self.record_edit(false);
        }
        self.content = (self.content[0..range.start].to_owned() + &new_text + &self.content[range.end..]).into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        self.restart_blink(window, cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(bounds.left() + last_layout.x_for_index(range.start) - self.scroll_x, bounds.top()),
            point(bounds.left() + last_layout.x_for_index(range.end) - self.scroll_x, bounds.bottom()),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx).into_iter().collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;

        if last_layout.text != self.content {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x + self.scroll_x);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
    caret: Rgba,
    dim: Rgba,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    /// The completion hint, with the distance from the start of the text.
    completion: Option<(ShapedLine, Pixels)>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
    scroll_x: Pixels,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), self.dim.into())
        } else {
            (content.clone(), style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = input.marked_range.as_ref().filter(|_| !content.is_empty()) {
            vec![
                TextRun { len: marked_range.start, ..run.clone() },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle { color: Some(run.color), thickness: px(1.0), wavy: false }),
                    ..run.clone()
                },
                TextRun { len: display_text.len() - marked_range.end, ..run.clone() },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run.clone()]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let mut line = window.text_system().shape_line(display_text, font_size, &runs, None);
        // A placeholder cannot scroll. Keep the last visible letter whole in narrow fields.
        if content.is_empty() && line.width > bounds.size.width {
            let mut wrapper = cx.text_system().line_wrapper(run.font.clone(), font_size);
            let (label, runs) = wrapper.truncate_line(
                input.placeholder.clone(),
                bounds.size.width,
                "…",
                &runs,
                gpui::TruncateFrom::End,
            );
            line = window.text_system().shape_line(label, font_size, &runs, None);
        }
        let text_width = if content.is_empty() { px(0.) } else { line.width };

        // The completion hint follows the text while the caret is at its end.
        let caret_width = px(2.);
        let completion =
            (!input.completion.is_empty() && selected_range.is_empty() && cursor == content.len()).then(|| {
                let hint = input.completion.clone();
                let run = TextRun { len: hint.len(), color: self.dim.into(), ..run.clone() };
                let shaped = window.text_system().shape_line(hint, font_size, &[run], None);
                (shaped, text_width + caret_width + px(1.))
            });

        // Keep the caret inside the field when the text is wider than it.
        let cursor_pos = if content.is_empty() { px(0.) } else { line.x_for_index(cursor) };
        let scroll_x = field_scroll(input.scroll_x, cursor_pos, text_width, bounds.size.width - caret_width);

        // The caret is a little shorter than the line, as in a native field.
        let caret_height = font_size * 1.25;
        let caret_top = bounds.top() + (bounds.size.height - caret_height) / 2.0;
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos - scroll_x, caret_top),
                        size(caret_width, caret_height),
                    ),
                    self.caret,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(bounds.left() + line.x_for_index(selected_range.start) - scroll_x, caret_top),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end) - scroll_x,
                            caret_top + caret_height,
                        ),
                    ),
                    Rgba { a: 0.32, ..self.caret },
                )),
                None,
            )
        };
        PrepaintState { line: Some(line), completion, cursor, selection, scroll_x }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.read(cx);
        let focus_handle = input.focus_handle.clone();
        let caret_visible = input.caret_visible;
        let blink_tick = if window.animation_paint_enabled() && input.should_blink(window, cx) {
            Some(input.blink_tick.clone().unwrap_or_else(|| cx.new(|_| ())))
        } else {
            None
        };
        // Catch drags over neighbouring controls too, including a fast
        // first motion before the next paint after mouse-down.
        let input = self.input.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Capture && input.read(cx).is_selecting {
                let _work = crate::debug::ui_work(cx, "input: text selection drag");
                input.update(cx, |input, cx| input.on_mouse_move(event, window, cx));
            }
        });
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let scroll_x = prepaint.scroll_x;
        let Some(line) = prepaint.line.take() else { return };
        let selection = prepaint.selection.take();
        let cursor = prepaint.cursor.take();
        let completion = prepaint.completion.take();
        let focused = focus_handle.is_focused(window);

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = selection {
                window.paint_quad(selection)
            }
            let origin = point(bounds.origin.x - scroll_x, bounds.origin.y);
            line.paint(origin, window.line_height(), gpui::TextAlign::Left, None, window, cx).ok();
            if let Some((hint, offset)) = completion {
                let origin = point(origin.x + offset, origin.y);
                hint.paint(origin, window.line_height(), gpui::TextAlign::Left, None, window, cx).ok();
            }
            if focused && let Some(cursor) = cursor {
                if let Some(tick) = &blink_tick {
                    let field = self.input.clone();
                    let paint = move |window: &mut Window, cx: &mut App| {
                        if field.read(cx).caret_visible {
                            window.paint_quad(cursor.clone());
                        }
                    };
                    window.paint_animation_for(Some(tick), cx, paint.clone(), paint);
                } else if caret_visible {
                    window.paint_quad(cursor);
                }
            }
        });

        self.input.update(cx, |input, _cx| {
            input.blink_tick = blink_tick;
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
            input.scroll_x = scroll_x;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Frame::begin(window, cx).palette;
        if self.is_selecting {
            self.scroll_selection(window, cx);
        }
        div()
            .flex()
            .w_full()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_to_start))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::accept_completion))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(TextElement { input: cx.entity(), caret: palette.accent, dim: palette.text_4 })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_tracks_the_inserted_character_across_unicode_edits() {
        let mut session = EditSession::default();
        session.reset();
        let id = session.focus_id;
        assert_eq!(session.target(id, None, &(1..4)), Some(1..4));
        let mut value = String::from("a🎵z");
        let first = session.record(1..5);
        assert_eq!(session.target(id, Some(first), &(1..5)), None);
        assert_eq!(session.target(id, Some(first), &(1..1)), None);
        let range = session.target(id, Some(first), &(5..5)).unwrap();
        value.replace_range(range, "я");
        assert_eq!(value, "aяz");
        let second = session.record(1..3);
        assert_eq!(session.target(id, Some(first), &(3..3)), None);
        assert_eq!(session.target(id, Some(second), &(3..3)), Some(1..3));
    }

    #[test]
    fn leaving_a_field_invalidates_both_insertion_and_replacement() {
        let mut session = EditSession::default();
        session.reset();
        let old = session.focus_id;
        let edit = session.record(0..1);
        let mut other = EditSession::default();
        other.reset();
        assert_eq!(other.target(old, None, &(1..1)), None);
        assert_eq!(other.target(old, Some(edit), &(1..1)), None);
        session.reset();
        assert_eq!(session.target(old, None, &(1..1)), None);
        assert_eq!(session.target(session.focus_id, Some(edit), &(1..1)), None);
    }

    #[test]
    fn pasted_line_breaks_become_spaces() {
        assert_eq!(single_line("one\r\ntwo\nthree\rfour"), "one two three four");
        assert_eq!(composition_line("🎵\r\n猫"), "🎵  猫");
        assert_eq!(single_line("東京\u{2028}abc\u{85}猫\u{2029}🎵"), "東京 abc 猫 🎵");
    }

    #[test]
    fn dragging_farther_scrolls_faster_in_either_direction() {
        assert_eq!(selection_speed(0.0), 0.0);
        assert!(selection_speed(1.0) > 0.0);
        assert!(selection_speed(1.0) < selection_speed(20.0));
        assert_eq!(selection_speed(-20.0), -selection_speed(20.0));
        assert_eq!(selection_speed(-1000.0), -1200.0);
    }

    #[test]
    fn horizontal_scroll_uses_the_space_freed_by_deleting_or_resizing() {
        let scroll = |old, caret, width, visible| field_scroll(px(old), px(caret), px(width), px(visible));
        assert_eq!(scroll(300., 410., 410., 250.), px(160.));
        assert_eq!(scroll(160., 390., 410., 350.), px(60.));
        assert_eq!(scroll(60., 390., 410., 500.), px(0.));
        assert_eq!(scroll(60., 20., 410., 200.), px(20.));
        assert_eq!(scroll(20., 70., 410., 200.), px(20.));
        assert_eq!(scroll(0., 0., 0., -1.), px(0.));
    }

    #[test]
    fn pointer_index_stays_inside_the_text() {
        // The last frame showed the placeholder: an index from it means nothing here.
        assert_eq!(index_in_content("é", "Search", 6), "é".len());
        // A layout of older, longer text.
        assert_eq!(index_in_content("ab", "abcdef", 5), 2);
        // A current layout: kept, clamped to the end.
        assert_eq!(index_in_content("abc", "abc", 1), 1);
        assert_eq!(index_in_content("abc", "abc", 3), 3);
        assert_eq!(index_in_content("abc", "abc", 99), 3);
        // Inside a letter with a combining accent the caret goes before the letter.
        let text = "e\u{301}x";
        assert_eq!(index_in_content(text, text, 1), 0);
        assert_eq!(index_in_content(text, text, 3), 3);
        // Inside an emoji sequence or a Cyrillic letter, likewise.
        let family = "a👩‍👩‍👧b";
        assert_eq!(index_in_content(family, family, 5), 1);
        assert_eq!(index_in_content("дом", "дом", 3), 2);
        for index in 0..=family.len() + 2 {
            assert!(family.is_char_boundary(index_in_content(family, family, index)));
        }
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn input_method_ranges_are_ordered_and_valid() {
        assert_eq!(valid_range("abcdef", 4..2), 2..4);
        assert_eq!(valid_range("abc", 1..99), 1..3);
        // Byte 1 is inside "д": moved back to its start.
        assert_eq!(valid_range("дом", 1..3), 0..2);
    }

    #[test]
    fn double_click_finds_the_word_under_the_pointer() {
        let text = "queue random-album";
        assert_eq!(word_around(text, 0), (0, 5));
        assert_eq!(word_around(text, 3), (0, 5));
        assert_eq!(word_around(text, 5), (0, 5), "the end of a word still belongs to it");
        assert_eq!(word_around(text, 8), (6, 12));
        assert_eq!(word_around(text, 18), (13, 18));
        assert_eq!(word_around("", 0), (0, 0));
        // Between words the gap is selected.
        assert_eq!(word_around("a  ,  b", 3), (1, 6));
        // Cyrillic words are words.
        let text = "дома молчат";
        let (start, end) = word_around(text, 10);
        assert_eq!(&text[start..end], "молчат");
    }
}
