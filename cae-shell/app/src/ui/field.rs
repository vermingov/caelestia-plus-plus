//! One line of text that can be typed into.
//!
//! GPUI has the parts of a text field and not the field, so this is one: the
//! launcher's search box, and the password a network asks for. Built the way
//! GPUI's own input example is, around its input handler rather than around
//! key presses, because a key press is not a character. A dead key and the
//! letter after it are two presses and one é, an input method is a dozen
//! presses and one word, and only the input handler is told how those come
//! out.

mod input;
mod line;

use std::ops::Range;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ShapedLine, SharedString,
    Styled, Window, actions, div, prelude::*, px,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme;
use crate::ui::rsx;

actions!(field, [Backspace, Delete, DeleteWord, Left, Right, SelectLeft, SelectRight, SelectAll, Home, End, Paste, Cut, Copy]);

/// What the keys do while a field has the keyboard. Once, at startup.
pub fn bind_keys(cx: &mut App) {
    const CONTEXT: Option<&str> = Some("Field");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, CONTEXT),
        KeyBinding::new("delete", Delete, CONTEXT),
        KeyBinding::new("ctrl-backspace", DeleteWord, CONTEXT),
        KeyBinding::new("ctrl-w", DeleteWord, CONTEXT),
        KeyBinding::new("left", Left, CONTEXT),
        KeyBinding::new("right", Right, CONTEXT),
        KeyBinding::new("shift-left", SelectLeft, CONTEXT),
        KeyBinding::new("shift-right", SelectRight, CONTEXT),
        KeyBinding::new("ctrl-a", SelectAll, CONTEXT),
        KeyBinding::new("home", Home, CONTEXT),
        KeyBinding::new("end", End, CONTEXT),
        KeyBinding::new("ctrl-v", Paste, CONTEXT),
        KeyBinding::new("ctrl-x", Cut, CONTEXT),
        KeyBinding::new("ctrl-c", Copy, CONTEXT),
    ]);
}

/// What a field tells whoever is holding it.
pub enum FieldEvent {
    /// The text is different from what it was.
    Changed,
}

/// How often the caret changes its mind about being visible.
const BLINK: Duration = Duration::from_millis(530);

pub struct Field {
    focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    /// Drawn as dots, and never put on the clipboard.
    secret: bool,
    /// Left and right are somebody else's while this is set: a strip of
    /// wallpapers is walked with the same keys a caret is, and the strip is
    /// what is being looked at.
    pub arrows_navigate: bool,
    selection: Range<usize>,
    /// Which end of the selection moves.
    reversed: bool,
    /// What an input method is still composing, which is in the text but is
    /// not settled.
    marked: Option<Range<usize>>,
    selecting: bool,
    /// Whether it had the keyboard when it was last drawn.
    focused: bool,
    caret_shown: bool,
    blink: Option<gpui::Task<()>>,
    /// What was drawn last, which is what a click is measured against.
    line: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
}

impl EventEmitter<FieldEvent> for Field {}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Field {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Field {
        Field {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.into(),
            secret: false,
            arrows_navigate: false,
            selection: 0..0,
            reversed: false,
            marked: None,
            selecting: false,
            focused: false,
            caret_shown: true,
            blink: None,
            line: None,
            bounds: None,
        }
    }

    pub fn secret(mut self) -> Field {
        self.secret = true;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Replaces the lot and puts the caret at the end, as something that put
    /// text here on the person's behalf would want: a completion, a mode a
    /// keybind asked for.
    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = text.into();
        self.selection = self.text.len()..self.text.len();
        self.marked = None;
        self.stir(cx);
        cx.emit(FieldEvent::Changed);
    }

    /// The caret is solid while something is happening to it, and only
    /// blinks once it has been left alone.
    fn stir(&mut self, cx: &mut Context<Self>) {
        self.blink = None;
        self.caret_shown = true;
        cx.notify();
    }

    /// Only a painted caret schedules its next blink. A hidden field can
    /// finish one pending tick, but cannot keep waking the shell.
    fn painted(&mut self, active: bool, cx: &mut Context<Self>) {
        if !active || !self.selection.is_empty() {
            self.blink = None;
            self.caret_shown = true;
        } else if self.blink.is_none() {
            self.blink = Some(cx.spawn(async move |field, cx| {
                cx.background_executor().timer(BLINK).await;
                let _ = field.update(cx, |field, cx| {
                    field.blink = None;
                    field.caret_shown = !field.caret_shown;
                    cx.notify();
                });
            }));
        }
    }

    fn caret(&self) -> usize {
        if self.reversed { self.selection.start } else { self.selection.end }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selection = offset..offset;
        self.reversed = false;
        self.stir(cx);
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selection.start = offset;
        } else {
            self.selection.end = offset;
        }
        if self.selection.end < self.selection.start {
            self.reversed = !self.reversed;
            self.selection = self.selection.end..self.selection.start;
        }
        self.stir(cx);
    }

    fn before(&self, offset: usize) -> usize {
        self.text.grapheme_indices(true).rev().find_map(|(at, _)| (at < offset).then_some(at)).unwrap_or(0)
    }

    fn after(&self, offset: usize) -> usize {
        self.text.grapheme_indices(true).find_map(|(at, _)| (at > offset).then_some(at)).unwrap_or(self.text.len())
    }

    /// Where the word the caret is in, or has just left, begins.
    fn word_start(&self, offset: usize) -> usize {
        self.text[..offset].unicode_word_indices().next_back().map_or(0, |(at, _)| at)
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.bounds.as_ref(), self.line.as_ref()) else { return 0 };
        if self.text.is_empty() {
            return 0;
        }
        let shown = line.closest_index_for_x(position.x - bounds.left());
        if self.secret { self.text_offset(shown) } else { shown }
    }

    /// What is drawn for the text: itself, or a dot for each character of a
    /// secret. The two are different lengths in bytes, so a place in one has
    /// to be translated to reach the same place in the other.
    fn shown(&self) -> SharedString {
        if self.text.is_empty() {
            return self.placeholder.clone();
        }
        if self.secret {
            return "•".repeat(self.text.graphemes(true).count()).into();
        }
        // Most repaints only move the caret or change the selection.
        if let Some(line) = &self.line && line.text.as_ref() == self.text.as_str() {
            return line.text.clone();
        }
        self.text.clone().into()
    }

    fn shown_offset(&self, offset: usize) -> usize {
        if !self.secret {
            return offset;
        }
        self.text[..offset].graphemes(true).count() * '•'.len_utf8()
    }

    fn text_offset(&self, shown: usize) -> usize {
        let count = shown / '•'.len_utf8();
        self.text.grapheme_indices(true).nth(count).map_or(self.text.len(), |(at, _)| at)
    }

    fn replace(&mut self, range: Range<usize>, with: &str, cx: &mut Context<Self>) {
        self.text.replace_range(range.clone(), with);
        let caret = range.start + with.len();
        self.selection = caret..caret;
        self.reversed = false;
        self.marked = None;
        self.stir(cx);
        cx.emit(FieldEvent::Changed);
    }

    // What the keys are bound to.

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.select_to(self.before(self.caret()), cx);
        }
        self.replace(self.selection.clone(), "", cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.select_to(self.after(self.caret()), cx);
        }
        self.replace(self.selection.clone(), "", cx);
    }

    fn delete_word(&mut self, _: &DeleteWord, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.select_to(self.word_start(self.caret()), cx);
        }
        self.replace(self.selection.clone(), "", cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.arrows_navigate {
            return cx.propagate();
        }
        let to = if self.selection.is_empty() { self.before(self.caret()) } else { self.selection.start };
        self.move_to(to, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.arrows_navigate {
            return cx.propagate();
        }
        let to = if self.selection.is_empty() { self.after(self.caret()) } else { self.selection.end };
        self.move_to(to, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.before(self.caret()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.after(self.caret()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.text.len(), cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            // One line is all there is room for.
            self.replace(self.selection.clone(), &text.replace(['\n', '\r'], " "), cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.secret && !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selection.clone()].to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.secret && !self.selection.is_empty() {
            self.copy(&Copy, window, cx);
            self.replace(self.selection.clone(), "", cx);
        }
    }

    fn pressed(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selecting = true;
        let at = self.index_at(event.position);
        if event.modifiers.shift { self.select_to(at, cx) } else { self.move_to(at, cx) }
    }

    fn dragged(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.select_to(self.index_at(event.position), cx);
        }
    }

    fn released(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }
}

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        rsx! {
            <div
                class="flex flex-1 items-center min-w-[0px] h-full overflow-hidden"
                key_context="Field"
                track_focus={&self.focus}
                cursor={CursorStyle::IBeam}
                on_action={cx.listener(Self::backspace)}
                on_action={cx.listener(Self::delete)}
                on_action={cx.listener(Self::delete_word)}
                on_action={cx.listener(Self::left)}
                on_action={cx.listener(Self::right)}
                on_action={cx.listener(Self::select_left)}
                on_action={cx.listener(Self::select_right)}
                on_action={cx.listener(Self::select_all)}
                on_action={cx.listener(Self::home)}
                on_action={cx.listener(Self::end)}
                on_action={cx.listener(Self::paste)}
                on_action={cx.listener(Self::cut)}
                on_action={cx.listener(Self::copy)}
                onMouseDown={(MouseButton::Left, cx.listener(Self::pressed))}
                onMouseUp={(MouseButton::Left, cx.listener(Self::released))}
                onMouseUpOut={(MouseButton::Left, cx.listener(Self::released))}
                onMouseMove={cx.listener(Self::dragged)}
            >
                {line::Line { field: cx.entity() }}
            </div>
        }
    }
}
