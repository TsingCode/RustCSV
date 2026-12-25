//! 通用文本输入组件：支持中文 IME、选区、复制粘贴，以及 Enter 提交 / Esc 取消。
//!
//! 默认单行；`multiline()` 后变为多行文本区：自动换行、纵向滚动、上下方向键、
//! Enter 换行、Ctrl+Enter 提交。

use gpui::{
    actions, div, fill, hsla, point, px, relative, rgba, size, App, ClipboardItem, ContentMask, Context,
    CursorStyle, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Render, IntoElement, InteractiveElement as _, ParentElement as _, ScrollEvent, Styled as _, SharedString, ShapedLine, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, WrappedLine,
    Window,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation as _;

actions!(
    text_input,
    [
        Backspace, Delete, Left, Right, Up, Down, Home, End, SelectLeft, SelectRight, SelectUp,
        SelectDown, SelectHome, SelectEnd, SelectAll, Paste, Copy, Cut, Newline, Submit, Cancel
    ]
);

/// 多行模式下右侧滚动条预留宽度。
const GUTTER: f32 = 10.0;

/// 多行模式的一段硬换行文本（内部可能再软换行成多行）。
pub struct VisualLine {
    start: usize,
    y: f32,
    h: f32,
    line: WrappedLine,
}

/// 字节索引 → 内容坐标（未减滚动量）。
fn point_in(lines: &[VisualLine], ix: usize, lh: f32) -> Option<(f32, f32)> {
    let vl = lines.iter().rev().find(|v| v.start <= ix)?;
    let local = (ix - vl.start).min(vl.line.len());
    let p = vl.line.position_for_index(local, px(lh))?;
    Some((p.x.as_f32(), vl.y + p.y.as_f32()))
}

/// 内容坐标 → 最近的字节索引。
fn index_in(lines: &[VisualLine], x: f32, y: f32, lh: f32) -> usize {
    let Some(last) = lines.last() else {
        return 0;
    };
    let vl = lines.iter().find(|v| y < v.y + v.h).unwrap_or(last);
    let ly = (y - vl.y).clamp(0.0, (vl.h - 1.0).max(0.0));
    match vl.line.closest_index_for_position(point(px(x.max(0.0)), px(ly)), px(lh)) {
        Ok(i) | Err(i) => vl.start + i,
    }
}

/// 文本输入事件。
#[derive(Clone, Debug)]
pub enum TextInputEvent {
    Changed,
    Submit,
    Cancel,
}

pub struct TextInput {
    pub focus_handle: FocusHandle,
    pub content: SharedString,
    pub placeholder: SharedString,
    pub selected_range: Range<usize>,
    pub selection_reversed: bool,
    pub marked_range: Option<Range<usize>>,
    pub last_layout: Option<ShapedLine>,
    pub last_bounds: Option<gpui::Bounds<Pixels>>,
    pub is_selecting: bool,
    pub font_size: f32,
    pub line_height: f32,
    pub multiline: bool,
    scroll_y: f32,
    reveal_cursor: bool,
    last_lines: Vec<VisualLine>,
    content_h: f32,
    preferred_x: Option<f32>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: &str, initial: &str, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: initial.to_string().into(),
            placeholder: placeholder.to_string().into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            font_size: 13.0,
            line_height: 20.0,
            multiline: false,
            scroll_y: 0.0,
            reveal_cursor: false,
            last_lines: Vec::new(),
            content_h: 0.0,
            preferred_x: None,
        }
    }

    pub fn set_placeholder(&mut self, text: &str, cx: &mut Context<Self>) {
        self.placeholder = text.to_string().into();
        cx.notify();
    }

    /// 切换为多行文本区。
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    /// 光标移到末尾并滚动到可见。
    pub fn move_cursor_to_end(&mut self, cx: &mut Context<Self>) {
        let len = self.content.len();
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.reveal_cursor = true;
        cx.notify();
    }

    pub fn with_font_size(mut self, size: f32, line_height: f32) -> Self {
        self.font_size = size;
        self.line_height = line_height;
        self
    }

    /// 程序化设置文本（不触发 Changed 事件）。
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string().into();
        self.selected_range = 0..0;
        self.marked_range = None;
        self.selection_reversed = false;
        self.scroll_y = 0.0;
        self.preferred_x = None;
        cx.notify();
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    fn move_to(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.reveal_cursor = true;
        self.preferred_x = None;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: gpui::Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        if self.multiline {
            let Some(bounds) = self.last_bounds.as_ref() else {
                return 0;
            };
            let x = (position.x - bounds.left()).as_f32();
            let y = (position.y - bounds.top()).as_f32() + self.scroll_y;
            return index_in(&self.last_lines, x, y, self.line_height).min(self.content.len());
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        line.closest_index_for_x(position.x - bounds.left())
    }

    fn select_to(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_cursor = true;
        self.preferred_x = None;
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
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

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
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
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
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
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content = (self.content[0..range.start].to_owned()
            + new_text
            + &self.content[range.end..])
            .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.reveal_cursor = true;
        self.preferred_x = None;
        window.notify_text_input_changed(&self.focus_handle);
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
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content = (self.content[0..range.start].to_owned()
            + new_text
            + &self.content[range.end..])
            .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_len_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|sel| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + sel.start.min(inserted_len_utf16)
                        ..insertion_start_utf16 + sel.end.min(inserted_len_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        self.reveal_cursor = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: gpui::Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<gpui::Bounds<Pixels>> {
        if self.multiline {
            let b = self.last_bounds?;
            let range = self.range_from_utf16(&range_utf16);
            let (x, y) = point_in(&self.last_lines, range.start, self.line_height)?;
            return Some(gpui::Bounds::new(
                point(b.left() + px(x), b.top() + px(y - self.scroll_y)),
                size(px(2.), px(self.line_height)),
            ));
        }
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        Some(gpui::Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.multiline {
            let idx = self.index_for_mouse_position(point);
            return Some(self.offset_to_utf16(idx));
        }
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        Some(last_layout.closest_index_for_x(line_point.x))
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx);
        }
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = if self.multiline {
                text.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                text.replace(['\n', '\r'], " ")
            };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    /// 当前硬行的 [行首, 行尾]。
    fn hard_line_bounds(&self, at: usize) -> (usize, usize) {
        if !self.multiline {
            return (0, self.content.len());
        }
        let start = self.content[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let end = self.content[at..].find('\n').map(|i| at + i).unwrap_or(self.content.len());
        (start, end)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let (s, _) = self.hard_line_bounds(self.cursor_offset());
        self.move_to(s, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let (_, e) = self.hard_line_bounds(self.cursor_offset());
        self.move_to(e, window, cx);
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        let (s, _) = self.hard_line_bounds(self.cursor_offset());
        self.select_to(s, window, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        let (_, e) = self.hard_line_bounds(self.cursor_offset());
        self.select_to(e, window, cx);
    }

    /// 上下移动一个视觉行（保持期望的横坐标）。
    fn vertical(&mut self, dir: f32, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.content.len();
        let lh = self.line_height;
        let cur = self.cursor_offset();
        let target = match point_in(&self.last_lines, cur, lh) {
            Some((x0, y0)) if self.multiline => {
                let x = self.preferred_x.unwrap_or(x0);
                let ty = y0 + dir * lh + lh * 0.5;
                let t = if ty < 0.0 {
                    0
                } else if ty >= self.content_h {
                    len
                } else {
                    index_in(&self.last_lines, x, ty, lh).min(len)
                };
                (t, Some(x))
            }
            _ => (if dir < 0.0 { 0 } else { len }, None),
        };
        if select {
            self.select_to(target.0, window, cx);
        } else {
            self.move_to(target.0, window, cx);
        }
        self.preferred_x = target.1;
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.multiline {
            self.move_to(self.selected_range.start, window, cx);
            return;
        }
        self.vertical(-1.0, false, window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1.0, false, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1.0, true, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1.0, true, window, cx);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        } else {
            cx.emit(TextInputEvent::Submit);
        }
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            return;
        }
        let d = ev.delta.pixel_delta(px(self.line_height));
        let view_h = self.last_bounds.map(|b| b.size.height.as_f32()).unwrap_or(0.0);
        let max = (self.content_h - view_h).max(0.0);
        let ny = (self.scroll_y - d.y.as_f32()).clamp(0.0, max);
        if ny != self.scroll_y {
            self.scroll_y = ny;
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn submit(&mut self, _: &Submit, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submit);
    }

    fn cancel(&mut self, _: &Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Cancel);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();
        window.focus(&self.focus_handle, cx);

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }
}

/// 输入框内绘制的文本元素。
struct TextElement {
    input: Entity<TextInput>,
}

#[derive(Default)]
struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<gpui::PaintQuad>,
    selection: Option<gpui::PaintQuad>,
    // ---- 多行模式 ----
    lines: Vec<VisualLine>,
    selections: Vec<gpui::PaintQuad>,
    thumb: Option<gpui::PaintQuad>,
    scroll_y: f32,
}

fn palette_or<F: Fn(&crate::theme::Palette) -> gpui::Hsla>(cx: &App, f: F, fallback: gpui::Hsla) -> gpui::Hsla {
    cx.try_global::<crate::theme::Theme>().map(|t| f(&t.palette)).unwrap_or(fallback)
}

impl TextElement {
    fn runs_for(input: &TextInput, display_text: &SharedString, style: &gpui::TextStyle, color: gpui::Hsla) -> Vec<TextRun> {
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        match input.marked_range.as_ref() {
            Some(marked_range) if !input.content.is_empty() => vec![
                TextRun { len: marked_range.start, ..run.clone() },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle { color: Some(run.color), thickness: px(1.0), wavy: false }),
                    ..run.clone()
                },
                TextRun { len: display_text.len() - marked_range.end, ..run },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            _ => vec![run],
        }
    }

    fn prepaint_multiline(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut App) -> PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let reveal = input.reveal_cursor;
        let mut sy = input.scroll_y;
        let style = window.text_style();
        let muted = palette_or(cx, |p| p.muted, hsla(0., 0., 1., 0.25));
        let (display_text, color) = if content.is_empty() {
            (input.placeholder.clone(), muted)
        } else {
            (content, style.color)
        };
        let runs = Self::runs_for(input, &display_text, &style, color);
        let font_size = style.font_size.to_pixels(window.rem_size());
        let lh = window.line_height().as_f32();
        let wrap_w = (bounds.size.width - px(GUTTER)).max(px(24.));
        let shaped = window
            .text_system()
            .shape_text(display_text, font_size, &runs, Some(wrap_w), None)
            .unwrap_or_default();
        let mut lines = Vec::with_capacity(shaped.len());
        let (mut y, mut start) = (0.0f32, 0usize);
        for line in shaped {
            let h = line.size(px(lh)).height.as_f32();
            let len = line.len();
            lines.push(VisualLine { start, y, h, line });
            y += h;
            start += len + 1;
        }
        let content_h = y.max(lh);
        let view_h = bounds.size.height.as_f32();
        let max = (content_h - view_h).max(0.0);
        if reveal {
            if let Some((_, cy)) = point_in(&lines, cursor, lh) {
                if cy < sy {
                    sy = cy;
                } else if cy + lh > sy + view_h {
                    sy = cy + lh - view_h;
                }
            }
        }
        sy = sy.clamp(0.0, max);

        let accent = palette_or(cx, |p| p.accent, gpui::blue());
        let left = bounds.left();
        let top = bounds.top() - px(sy);
        let full_w = wrap_w.as_f32();
        let rect = |x0: f32, x1: f32, y0: f32, y1: f32| {
            fill(
                gpui::Bounds::from_corners(point(left + px(x0), top + px(y0)), point(left + px(x1.max(x0 + 4.0)), top + px(y1))),
                rgba(0x3363f040_u32),
            )
        };
        let mut selections = Vec::new();
        let mut cursor_quad = None;
        if selected_range.is_empty() {
            if let Some((x, cy)) = point_in(&lines, cursor, lh) {
                cursor_quad = Some(fill(
                    gpui::Bounds::new(point(left + px(x), top + px(cy)), size(px(2.), px(lh))),
                    accent,
                ));
            }
        } else if let (Some(a), Some(b)) = (
            point_in(&lines, selected_range.start, lh),
            point_in(&lines, selected_range.end, lh),
        ) {
            if (a.1 - b.1).abs() < 0.5 {
                selections.push(rect(a.0, b.0, a.1, a.1 + lh));
            } else {
                selections.push(rect(a.0, full_w, a.1, a.1 + lh));
                if b.1 - a.1 > lh + 0.5 {
                    selections.push(rect(0.0, full_w, a.1 + lh, b.1));
                }
                selections.push(rect(0.0, b.0, b.1, b.1 + lh));
            }
        }
        let thumb = (content_h > view_h + 0.5).then(|| {
            let th = (view_h * view_h / content_h).max(24.0).min(view_h);
            let ty = if max > 0.0 { sy / max * (view_h - th) } else { 0.0 };
            fill(
                gpui::Bounds::new(
                    point(bounds.right() - px(5.), bounds.top() + px(ty)),
                    size(px(4.), px(th)),
                ),
                muted.opacity(0.55),
            )
            .corner_radii(px(2.))
        });

        self.input.update(cx, |i, _| {
            i.scroll_y = sy;
            i.reveal_cursor = false;
            i.content_h = content_h;
        });
        PrepaintState {
            cursor: cursor_quad,
            lines,
            selections,
            thumb,
            scroll_y: sy,
            ..Default::default()
        }
    }
}

impl gpui::Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if self.input.read(cx).multiline {
            style.size.height = relative(1.).into();
        } else {
            style.size.height = window.line_height().into();
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> PrepaintState {
        if self.input.read(cx).multiline {
            return self.prepaint_multiline(bounds, window, cx);
        }
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();

        let muted = palette_or(cx, |p| p.muted, hsla(0., 0., 1., 0.25));
        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), muted)
        } else {
            (content, style.color)
        };
        let runs = Self::runs_for(input, &display_text, &style, text_color);

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let cursor_pos = line.x_for_index(cursor);
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    gpui::Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    palette_or(cx, |p| p.accent, gpui::blue()),
                )),
            )
        } else {
            (
                Some(fill(
                    gpui::Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    rgba(0x3363f030_u32),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
            ..Default::default()
        }
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        _request_layout: &mut (),
        prepaint: &mut PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        if self.input.read(cx).multiline {
            let lh = window.line_height();
            let sy = prepaint.scroll_y;
            let view_h = bounds.size.height.as_f32();
            let lines = std::mem::take(&mut prepaint.lines);
            let focused = focus_handle.is_focused(window);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for q in prepaint.selections.drain(..) {
                    window.paint_quad(q);
                }
                for vl in &lines {
                    let top = vl.y - sy;
                    if top + vl.h < 0.0 || top > view_h {
                        continue;
                    }
                    let _ = vl.line.paint(
                        point(bounds.left(), bounds.top() + px(top)),
                        lh,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                if focused {
                    if let Some(cursor) = prepaint.cursor.take() {
                        window.paint_quad(cursor);
                    }
                }
                if let Some(thumb) = prepaint.thumb.take() {
                    window.paint_quad(thumb);
                }
            });
            self.input.update(cx, |input, _cx| {
                input.last_lines = lines;
                input.last_layout = None;
                input.last_bounds = Some(bounds);
            });
            return;
        }

        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().unwrap();
        line.paint(
            bounds.origin,
            window.line_height(),
            TextAlign::Left,
            None,
            window,
            cx,
        )
        .unwrap();

        if focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .flex_1()
            .min_w_0()
            .key_context(if self.multiline { "TextArea" } else { "TextInput" })
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_wheel))
            .text_color(palette_or(cx, |p| p.bright, gpui::white()))
            .text_size(px(self.font_size))
            .line_height(px(self.line_height));
        let root = if self.multiline { root.size_full() } else { root };
        root.child(TextElement {
            input: cx.entity(),
        })
    }
}

pub fn key_bindings() -> Vec<KeyBinding> {
    let mac = cfg!(target_os = "macos");
    let m = if mac { "cmd" } else { "ctrl" };
    let leak = |k: String| -> &'static str { Box::leak(k.into_boxed_str()) };
    let mut v = Vec::new();
    for ctx in ["TextInput", "TextArea"] {
        v.extend([
            KeyBinding::new("backspace", Backspace, Some(ctx)),
            KeyBinding::new("delete", Delete, Some(ctx)),
            KeyBinding::new("left", Left, Some(ctx)),
            KeyBinding::new("right", Right, Some(ctx)),
            KeyBinding::new("shift-left", SelectLeft, Some(ctx)),
            KeyBinding::new("shift-right", SelectRight, Some(ctx)),
            KeyBinding::new("home", Home, Some(ctx)),
            KeyBinding::new("end", End, Some(ctx)),
            KeyBinding::new("shift-home", SelectHome, Some(ctx)),
            KeyBinding::new("shift-end", SelectEnd, Some(ctx)),
            KeyBinding::new(leak(format!("{m}-a")), SelectAll, Some(ctx)),
            KeyBinding::new(leak(format!("{m}-v")), Paste, Some(ctx)),
            KeyBinding::new(leak(format!("{m}-c")), Copy, Some(ctx)),
            KeyBinding::new(leak(format!("{m}-x")), Cut, Some(ctx)),
            KeyBinding::new("escape", Cancel, Some(ctx)),
        ]);
        if mac {
            // macOS 习惯：⌘← / ⌘→ 到行首行尾
            v.extend([
                KeyBinding::new("cmd-left", Home, Some(ctx)),
                KeyBinding::new("cmd-right", End, Some(ctx)),
                KeyBinding::new("cmd-shift-left", SelectHome, Some(ctx)),
                KeyBinding::new("cmd-shift-right", SelectEnd, Some(ctx)),
            ]);
        }
    }
    v.extend([
        KeyBinding::new("enter", Submit, Some("TextInput")),
        KeyBinding::new("up", Up, Some("TextArea")),
        KeyBinding::new("down", Down, Some("TextArea")),
        KeyBinding::new("shift-up", SelectUp, Some("TextArea")),
        KeyBinding::new("shift-down", SelectDown, Some("TextArea")),
        KeyBinding::new("enter", Newline, Some("TextArea")),
        KeyBinding::new("shift-enter", Newline, Some("TextArea")),
        KeyBinding::new(leak(format!("{m}-enter")), Submit, Some("TextArea")),
    ]);
    v
}
