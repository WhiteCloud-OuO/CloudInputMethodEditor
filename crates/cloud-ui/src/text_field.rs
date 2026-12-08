//! 独立窗口里的自绘单行 / 多行文本输入。
//!
//! [`TextEditField`] 把编辑核心、排版、焦点、键鼠、IME 和光标闪烁收在一个可复用状态里，
//! 给不经过 `AppLayout` 的自定义窗口（例如 quickcolorbox / quickfontbox 的弹出窗）使用。
//! 用法：
//!
//! ```ignore
//! field.handle(ctx, event);      // update 里逐条事件转交
//! field.sync_ime(ctx);           // 每帧同步输入法光标 / 开关
//! field.view(&mut view);         // 画进 View
//! if let Some(text) = field.take_changed() { /* 应用写回 */ }
//! ```
//!
//! 字段获得焦点后由字段自己处理键盘与组合串；`Enter` / `Esc` 不消费，留给应用做提交 / 关闭。

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use cloud_ui_text::{Cursor, Editor};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};

use crate::app::{AppEvent, Context, CursorKind, MouseButton};
use crate::clipboard;
use crate::view::View;
use crate::view::text_edit::{TextEditStyle, TextGeometry};

/// 一块自绘文本输入的状态。
pub struct TextEditField {
    name: String,
    style: TextEditStyle,
    multiline: bool,
    editor: Rc<RefCell<Editor>>,
    geometry: Rc<TextGeometry>,
    focused: bool,
    caret_epoch: Instant,
    drag: Option<usize>,
    /// 双击后拖动按词扩展。
    drag_word: bool,
    last_click: Option<(Instant, (f32, f32))>,
    click_count: u8,
    /// IMM32 组合串在正文里的字节范围（组合串当正文插入，避免压住后面的字）。
    preedit: Option<Range<usize>>,
    /// IME 提交后短暂屏蔽 `AppEvent::Text`。
    commit_until: Option<Instant>,
    /// 上 / 下移动时保留的列位置。
    vertical_goal: Option<f32>,
    /// 上一次对外报告过的文本，用于 `take_changed` 去重。
    last_text: String,
    changed: Option<String>,
    /// 最近一次鼠标位置（窗口坐标）；独立窗口滚轮判断指针是否在框内。
    pointer: Option<(f32, f32)>,
}

impl TextEditField {
    /// 建一块单行输入；`style.text_type` 决定字符集校验与是否关闭输入法。
    pub fn new(name: impl Into<String>, text: impl Into<String>, style: TextEditStyle) -> Self {
        Self::with_multiline(name, text, style, false)
    }

    /// 建一块多行输入（自动换行 / 滚动条由样式与布局决定）。
    pub fn new_multiline(
        name: impl Into<String>,
        text: impl Into<String>,
        style: TextEditStyle,
    ) -> Self {
        Self::with_multiline(name, text, style, true)
    }

    fn with_multiline(
        name: impl Into<String>,
        text: impl Into<String>,
        style: TextEditStyle,
        multiline: bool,
    ) -> Self {
        let text = text.into();
        let editor = Editor::new(text.as_str())
            .text_type(style.text_type)
            .integer_range(style.integer_range)
            .max_length(style.max_length)
            .read_only(style.accessibility.is_read_only());
        Self {
            name: name.into(),
            style,
            multiline,
            editor: Rc::new(RefCell::new(editor)),
            geometry: Rc::new(TextGeometry::default()),
            focused: false,
            caret_epoch: Instant::now(),
            drag: None,
            drag_word: false,
            last_click: None,
            click_count: 0,
            preedit: None,
            commit_until: None,
            last_text: text,
            changed: None,
            pointer: None,
            vertical_goal: None,
        }
    }

    /// 控件名；`View` 里的命中区域与 TSF 文本存储都用它。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 当前文本。
    pub fn text(&self) -> String {
        self.editor.borrow().text().to_owned()
    }

    /// 是否持有焦点。
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// 外部同步文本（不产生 `take_changed`）。
    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if self.editor.borrow().text() == text {
            self.last_text = text;
            return;
        }
        if let Some(range) = self.preedit.take() {
            let mut editor = self.editor.borrow_mut();
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
        }
        self.editor.borrow_mut().set_text(text.as_str());
        self.last_text = text;
        self.changed = None;
        if self.focused {
            self.geometry.follow_caret.set(true);
        }
    }

    /// 取走用户上一次改出来的文本（只返回一次）。
    pub fn take_changed(&mut self) -> Option<String> {
        self.changed.take()
    }

    /// 主动聚焦；`select_all = true` 时全选当前文本。
    pub fn focus(&mut self, select_all: bool) {
        if self.focused {
            return;
        }
        self.focused = true;
        self.caret_epoch = Instant::now();
        self.vertical_goal = None;
        self.geometry.follow_caret.set(true);
        if select_all {
            self.editor.borrow_mut().select_all();
        }
        self.sync_changed();
    }

    /// 失去焦点；不改变文本，只收起选中。
    pub fn blur(&mut self) {
        if !self.focused {
            return;
        }
        self.focused = false;
        self.drag = None;
        self.drag_word = false;
        self.preedit = None;
        let mut editor = self.editor.borrow_mut();
        if editor.cursor().has_selection() {
            let caret = editor.cursor().caret;
            editor.set_cursor(Cursor::at(caret));
        }
    }

    /// 光标是否应该画出来（500ms 闪烁）。
    pub fn caret_visible(&self) -> bool {
        self.focused && (self.caret_epoch.elapsed().as_millis() / 500).is_multiple_of(2)
    }

    /// 把输入画进 `view`。
    pub fn view(&self, view: &mut View) -> cloud_ui_core::NodeId {
        view.self_drawn_text_edit(
            self.name.clone(),
            Rc::clone(&self.editor),
            Rc::clone(&self.geometry),
            self.style.clone(),
            self.focused,
            self.caret_visible(),
            self.multiline,
        )
    }

    /// 数值 / 密码 / 整数范围 / 只读都不接输入法。
    fn ime_disabled(&self) -> bool {
        self.style.accessibility.is_read_only()
            || self
                .style
                .text_type
                .needs_ime_off(self.style.integer_range.is_some())
    }

    /// 每帧同步输入法光标位置与数字模式的输入法开关。
    pub fn sync_ime(&self, ctx: &Context) {
        if !self.focused {
            return;
        }
        if self.ime_disabled() {
            ctx.set_ime_caret(None);
            ctx.set_ime_disabled(true);
            ctx.request_redraw();
            return;
        }
        ctx.set_ime_disabled(false);
        let Some(caret) = self.geometry.layout.borrow().as_ref().map(|l| l.caret) else {
            return;
        };
        let content = self.geometry.content.get();
        ctx.set_ime_caret(Some((
            content.x + caret.x - self.geometry.scroll_x.get(),
            content.y + caret.y - self.geometry.scroll.get(),
            2.0,
            caret.height,
        )));
        let editor = self.editor.borrow();
        let cursor = editor.cursor();
        crate::text_tsf::sync(&self.name, editor.text(), cursor.anchor, cursor.caret);
        drop(editor);
        let geometry = Rc::clone(&self.geometry);
        crate::text_tsf::set_rect_provider(Some(Box::new(move |byte| {
            let layout = geometry.layout.borrow();
            let layout = layout.as_ref()?;
            let rect = layout.caret_rect_at(byte)?;
            let content = geometry.content.get();
            Some((
                content.x + rect.x - geometry.scroll_x.get(),
                content.y + rect.y - geometry.scroll.get(),
                rect.height,
            ))
        })));
    }

    /// 请求光标闪烁的下一帧（只在聚焦时有意义）。
    pub fn request_caret_redraw(&self, ctx: &Context) {
        if self.focused {
            ctx.request_redraw_after(Duration::from_millis(500));
        }
    }

    /// 处理一条窗口事件；返回 `true` 表示已被输入框消费。
    pub fn handle(&mut self, ctx: &Context, event: &AppEvent) -> bool {
        if let AppEvent::Focused(false) = event {
            if self.drag.take().is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            self.blur();
            return false;
        }
        match event {
            AppEvent::MouseButton {
                button: MouseButton::Left,
                pressed,
                x,
                y,
            } => {
                if !*pressed {
                    if self.drag.take().is_some() {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    return false;
                }
                if self.geometry.on_scrollbar((*x, *y)) {
                    return false;
                }
                if !self.contains(*x, *y) {
                    if self.focused {
                        self.blur();
                    }
                    return false;
                }
                self.press(ctx, (*x, *y));
                unsafe {
                    let _ = SetCapture(ctx.hwnd());
                }
                true
            }
            AppEvent::MouseButton {
                button: MouseButton::Right,
                pressed: false,
                x,
                y,
            } => {
                if self.geometry.on_scrollbar((*x, *y)) || !self.contains(*x, *y) {
                    return false;
                }
                self.focus(false);
                if let Some((cx, cy)) = self.geometry.clamped_content_position((*x, *y))
                    && let Some(cursor) = self
                        .geometry
                        .layout
                        .borrow()
                        .as_ref()
                        .map(|layout| layout.hit_test(&self.editor.borrow(), cx, cy))
                {
                    let mut editor = self.editor.borrow_mut();
                    let selection = editor.cursor().selection();
                    if selection.is_empty()
                        || cursor.caret < selection.start
                        || cursor.caret > selection.end
                    {
                        editor.set_cursor(Cursor::at(cursor.caret));
                    }
                }
                self.show_context_menu(ctx);
                true
            }
            AppEvent::MouseMoved { x, y } => {
                self.pointer = Some((*x, *y));
                if self.geometry.on_scrollbar((*x, *y)) {
                    ctx.set_cursor(None);
                    return false;
                }
                if let Some(anchor) = self.drag {
                    self.auto_scroll((*x, *y));
                    self.extend(anchor, (*x, *y));
                    return true;
                }
                if self.contains(*x, *y) {
                    ctx.set_cursor(Some(CursorKind::IBeam));
                } else {
                    ctx.set_cursor(None);
                }
                false
            }
            AppEvent::RegionClicked(name) if name == &self.name => {
                // 鼠标按下已经处理过定位；这里只保证键盘焦点落下来。
                if !self.focused {
                    self.focus(false);
                }
                false
            }
            AppEvent::MouseLeft => {
                self.pointer = None;
                ctx.set_cursor(None);
                false
            }
            AppEvent::MouseWheel { delta } => {
                if !self.multiline || !self.pointer.is_some_and(|(x, y)| self.contains(x, y)) {
                    return false;
                }
                self.scroll_wheel(*delta);
                true
            }
            AppEvent::Focused(true) => {
                ctx.set_ime_disabled(self.ime_disabled());
                false
            }
            _ if !self.focused => false,
            AppEvent::Text(text) => {
                if self
                    .commit_until
                    .is_some_and(|until| Instant::now() < until)
                {
                    return true;
                }
                let changed = self.editor.borrow_mut().insert(text);
                if changed {
                    self.after_edit();
                }
                true
            }
            AppEvent::Key { vk, pressed: true } => self.on_key(ctx, *vk),
            AppEvent::ImePreedit(text) if !self.ime_disabled() => {
                self.set_preedit(text);
                true
            }
            AppEvent::ImeCommit(text) if !self.ime_disabled() => {
                self.commit_preedit(text);
                true
            }
            AppEvent::ImeCancel => {
                self.cancel_preedit();
                true
            }
            AppEvent::ImeStore {
                name,
                text,
                anchor,
                caret,
            } if name == &self.name && !self.ime_disabled() => {
                let mut editor = self.editor.borrow_mut();
                editor.set_text(text);
                editor.set_cursor(Cursor::span(*anchor, *caret));
                self.preedit = None;
                drop(editor);
                self.sync_changed();
                true
            }
            AppEvent::ImeSelection {
                name,
                anchor,
                caret,
            } if name == &self.name => {
                let text = self.editor.borrow().text().to_owned();
                let max = text.len();
                self.editor
                    .borrow_mut()
                    .set_cursor(Cursor::span((*anchor).min(max), (*caret).min(max)));
                true
            }
            _ => false,
        }
    }

    fn on_key(&mut self, ctx: &Context, vk: u32) -> bool {
        let shift = ctx.shift_down();
        let ctrl = ctx.ctrl_down();
        let vertical = matches!(vk, 0x21 | 0x22 | 0x26 | 0x28);
        if !vertical {
            self.vertical_goal = None;
        }
        let mut changed = false;
        let handled = match vk {
            0x08 => {
                let mut editor = self.editor.borrow_mut();
                changed = if ctrl {
                    editor.delete_word_left()
                } else {
                    editor.backspace()
                };
                true
            }
            0x2E => {
                let mut editor = self.editor.borrow_mut();
                if shift {
                    if let Some(text) = editor.cut() {
                        clipboard::set(ctx.hwnd(), &text);
                        changed = true;
                    }
                } else if ctrl {
                    changed = editor.delete_word_right();
                } else {
                    changed = editor.delete();
                }
                true
            }
            0x25 | 0x27 => {
                let right = vk == 0x27;
                let rtl = self
                    .geometry
                    .layout
                    .borrow()
                    .as_ref()
                    .is_some_and(|layout| layout.line_is_rtl(layout.caret_line()));
                self.editor.borrow_mut().move_horizontal(
                    if rtl { !right } else { right },
                    ctrl,
                    shift,
                );
                true
            }
            0x24 => {
                let mut editor = self.editor.borrow_mut();
                if ctrl {
                    editor.move_to(0, shift);
                } else if let Some(layout) = self.geometry.layout.borrow().as_ref() {
                    let cursor = layout.line_home_cursor(&editor, shift);
                    editor.set_cursor(cursor);
                } else {
                    editor.move_to(0, shift);
                }
                true
            }
            0x23 => {
                let mut editor = self.editor.borrow_mut();
                if ctrl {
                    let len = editor.text().len();
                    editor.move_to(len, shift);
                } else if let Some(layout) = self.geometry.layout.borrow().as_ref() {
                    let cursor = layout.line_end_cursor(&editor, shift);
                    editor.set_cursor(cursor);
                } else {
                    let len = editor.text().len();
                    editor.move_to(len, shift);
                }
                true
            }
            0x26 | 0x28 | 0x21 | 0x22 => {
                let mut editor = self.editor.borrow_mut();
                if let Some(layout) = self.geometry.layout.borrow().as_ref() {
                    let goal = self.vertical_goal.unwrap_or(layout.caret.x);
                    let line = layout.caret_line();
                    let page = (self.geometry.content.get().height / layout.line_step())
                        .floor()
                        .max(1.0) as usize;
                    let target = match vk {
                        0x26 => line.saturating_sub(1),
                        0x28 => (line + 1).min(layout.lines.len().saturating_sub(1)),
                        0x21 => line.saturating_sub(page),
                        _ => (line + page).min(layout.lines.len().saturating_sub(1)),
                    };
                    let cursor = layout.vertical_cursor(&editor, target, goal, shift);
                    editor.set_cursor(cursor);
                    self.vertical_goal = Some(goal);
                }
                true
            }
            0x0D if self.multiline => {
                changed = self.editor.borrow_mut().insert("\n");
                true
            }
            0x2D if ctrl => {
                if let Some(text) = self.editor.borrow_mut().copy() {
                    clipboard::set(ctx.hwnd(), text);
                }
                true
            }
            0x2D if shift => {
                if let Some(text) = clipboard::text(ctx.hwnd()) {
                    changed = self.editor.borrow_mut().paste(&text);
                }
                true
            }
            0x41 if ctrl => {
                self.editor.borrow_mut().select_all();
                true
            }
            0x43 if ctrl => {
                if let Some(text) = self.editor.borrow_mut().copy() {
                    clipboard::set(ctx.hwnd(), text);
                }
                true
            }
            0x58 if ctrl => {
                if let Some(text) = self.editor.borrow_mut().cut() {
                    clipboard::set(ctx.hwnd(), &text);
                    changed = true;
                }
                true
            }
            0x56 if ctrl => {
                if let Some(text) = clipboard::text(ctx.hwnd()) {
                    changed = self.editor.borrow_mut().paste(&text);
                }
                true
            }
            0x5A if ctrl && shift => {
                changed = self.editor.borrow_mut().redo();
                true
            }
            0x5A if ctrl => {
                changed = self.editor.borrow_mut().undo();
                true
            }
            0x59 if ctrl => {
                changed = self.editor.borrow_mut().redo();
                true
            }
            0x79 if shift => {
                self.show_context_menu(ctx);
                true
            }
            0x5D => {
                self.show_context_menu(ctx);
                true
            }
            _ => false,
        };
        if changed {
            self.after_edit();
        } else if handled {
            self.caret_epoch = Instant::now();
        }
        handled
    }

    fn press(&mut self, ctx: &Context, point: (f32, f32)) {
        let Some((x, y)) = self.geometry.clamped_content_position(point) else {
            return;
        };
        let cursor = self
            .geometry
            .layout
            .borrow()
            .as_ref()
            .map(|layout| layout.hit_test(&self.editor.borrow(), x, y));
        let Some(cursor) = cursor else {
            return;
        };
        let now = Instant::now();
        let near = self.last_click.is_some_and(|(at, at_point)| {
            now.duration_since(at) <= Duration::from_millis(400)
                && (at_point.0 - point.0).hypot(at_point.1 - point.1) < 4.0
        });
        let count = if near {
            self.click_count.saturating_add(1).min(3)
        } else {
            1
        };
        let shift_extend = ctx.shift_down() && self.focused;
        self.click_count = if shift_extend { 0 } else { count };
        self.focused = true;
        let mut word_anchor = None;
        {
            let mut editor = self.editor.borrow_mut();
            if shift_extend {
                let anchor = editor.cursor().anchor;
                editor.set_cursor(Cursor::span(anchor, cursor.caret));
            } else if count >= 3 {
                editor.select_all();
            } else {
                editor.set_cursor(cursor);
                if count == 2 {
                    let word = editor.word_at(cursor.caret);
                    if word.start < word.end {
                        word_anchor = Some(word.start);
                    }
                    editor.set_cursor(Cursor::span(word.start, word.end));
                }
            }
        }
        self.drag_word = !shift_extend && count == 2 && word_anchor.is_some();
        self.drag = if shift_extend {
            Some(self.editor.borrow().cursor().anchor)
        } else if count >= 3 {
            None
        } else if count == 2 {
            Some(word_anchor.unwrap_or(cursor.caret))
        } else {
            Some(self.editor.borrow().cursor().caret)
        };
        self.last_click = Some((now, point));
        self.caret_epoch = now;
        ctx.set_ime_disabled(self.ime_disabled());
        if self.ime_disabled() {
            ctx.request_redraw();
        }
        self.vertical_goal = None;
        self.geometry.follow_caret.set(true);
        self.sync_changed();
    }

    /// 滚轮每格滚动可见高度的四分之一；`delta` 正数向上。
    fn scroll_wheel(&mut self, delta: f32) {
        let max = self.geometry.scroll_max.get();
        if max <= 0.0 {
            return;
        }
        let step = (self.geometry.content.get().height / 4.0).max(12.0);
        let next = (self.geometry.scroll.get() - delta * step).clamp(0.0, max);
        if next != self.geometry.scroll.get() {
            self.geometry.scroll.set(next);
            self.geometry.follow_caret.set(false);
        }
    }

    fn auto_scroll(&mut self, point: (f32, f32)) {
        let content = self.geometry.content.get();
        let step = self
            .geometry
            .layout
            .borrow()
            .as_ref()
            .map_or(16.0, |layout| layout.line_step());
        let mut scroll = self.geometry.scroll.get();
        let mut scroll_x = self.geometry.scroll_x.get();
        if point.1 < content.y {
            scroll -= step;
        } else if point.1 > content.y + content.height {
            scroll += step;
        }
        if point.0 < content.x {
            scroll_x -= 16.0;
        } else if point.0 > content.x + content.width {
            scroll_x += 16.0;
        }
        scroll = scroll.clamp(0.0, self.geometry.scroll_max.get());
        scroll_x = scroll_x.clamp(0.0, self.geometry.scroll_max_x.get());
        if scroll != self.geometry.scroll.get() || scroll_x != self.geometry.scroll_x.get() {
            self.geometry.scroll.set(scroll);
            self.geometry.scroll_x.set(scroll_x);
            self.geometry.follow_caret.set(false);
        }
    }

    fn extend(&mut self, anchor: usize, point: (f32, f32)) {
        let Some((x, y)) = self.geometry.clamped_content_position(point) else {
            return;
        };
        let Some(caret) = self
            .geometry
            .layout
            .borrow()
            .as_ref()
            .map(|layout| layout.hit_test(&self.editor.borrow(), x, y))
        else {
            return;
        };
        {
            let mut editor = self.editor.borrow_mut();
            let end = if self.drag_word {
                let word = editor.word_at(caret.caret);
                if caret.caret >= anchor {
                    word.end.max(caret.caret)
                } else {
                    word.start.min(caret.caret)
                }
            } else {
                caret.caret
            };
            editor.set_cursor(Cursor::span(anchor, end));
        }
        self.caret_epoch = Instant::now();
        self.vertical_goal = None;
        self.geometry.follow_caret.set(true);
        self.sync_changed();
    }

    fn set_preedit(&mut self, text: &str) {
        let mut editor = self.editor.borrow_mut();
        if let Some(range) = self.preedit.take() {
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
        }
        if text.is_empty() {
            drop(editor);
            self.sync_changed();
            return;
        }
        let at = editor.cursor().caret;
        if editor.insert(text) {
            let end = editor.cursor().caret;
            drop(editor);
            self.preedit = Some(at..end);
            self.sync_changed();
        }
    }

    fn commit_preedit(&mut self, text: &str) {
        let mut editor = self.editor.borrow_mut();
        if let Some(range) = self.preedit.take() {
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
            editor.set_cursor(Cursor::at(range.start));
        }
        if !text.is_empty() {
            editor.insert(text);
        }
        drop(editor);
        self.commit_until = Some(Instant::now() + Duration::from_millis(100));
        self.after_edit();
    }

    fn cancel_preedit(&mut self) {
        let mut editor = self.editor.borrow_mut();
        if let Some(range) = self.preedit.take() {
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
        }
        drop(editor);
        self.sync_changed();
    }

    fn show_context_menu(&mut self, ctx: &Context) {
        let (can_undo, can_redo, can_cut, can_paste) = {
            let editor = self.editor.borrow();
            let password = editor.is_password();
            (
                editor.can_undo(),
                editor.can_redo(),
                !password && editor.cursor().has_selection(),
                !password && clipboard::text(ctx.hwnd()).is_some(),
            )
        };
        let Some(action) = crate::text_menu::show(
            ctx.hwnd(),
            crate::text_menu::TextMenuState {
                can_undo,
                can_redo,
                can_cut,
                can_paste,
            },
        ) else {
            return;
        };
        let changed = {
            let mut editor = self.editor.borrow_mut();
            match action {
                crate::text_menu::TextMenuAction::Undo => editor.undo(),
                crate::text_menu::TextMenuAction::Redo => editor.redo(),
                crate::text_menu::TextMenuAction::Cut => match editor.cut() {
                    Some(text) => {
                        clipboard::set(ctx.hwnd(), &text);
                        true
                    }
                    None => false,
                },
                crate::text_menu::TextMenuAction::Copy => {
                    if let Some(text) = editor.copy() {
                        clipboard::set(ctx.hwnd(), text);
                    }
                    false
                }
                crate::text_menu::TextMenuAction::Paste => {
                    clipboard::text(ctx.hwnd()).is_some_and(|text| editor.paste(&text))
                }
                crate::text_menu::TextMenuAction::SelectAll => {
                    editor.select_all();
                    false
                }
            }
        };
        if changed {
            self.after_edit();
        }
    }

    fn after_edit(&mut self) {
        self.caret_epoch = Instant::now();
        self.vertical_goal = None;
        self.geometry.follow_caret.set(true);
        self.sync_changed();
    }

    fn sync_changed(&mut self) {
        let text = self.editor.borrow().text().to_owned();
        if text == self.last_text {
            return;
        }
        self.last_text = text.clone();
        self.changed = Some(text);
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        let rect = self.geometry.rect.get();
        x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_field_starts_without_selection() {
        let field = TextEditField::new("value", "51", TextEditStyle::default());
        assert_eq!(field.text(), "51");
        assert!(!field.editor.borrow().cursor().has_selection());
    }
}
