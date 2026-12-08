//! 对话框里的自绘文本输入：键鼠 / IME / 光标闪烁 / 重绘都走这一个循环。
//!
//! 对话框窗口是分层的辅助窗口，没有 `WM_PAINT`，内容由 `AuxiliaryWindowTemplate` 整块贴图；
//! 所以每次编辑后重建 `Document` 再 `show_centered`。键盘 / IME / 鼠标消息在 `BlockingPanel`
//! 的嵌套消息循环里先交给这里，消费掉的不再派发。

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{
    GCS_COMPSTR, GCS_RESULTSTR, HIMC, ImmAssociateContext, ImmGetCompositionStringW, ImmGetContext,
    ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetFocus, GetKeyState, ReleaseCapture, SetCapture, VK_APPS, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_END, VK_ESCAPE, VK_F10, VK_HOME, VK_LBUTTON, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDC_IBEAM, KillTimer, LoadCursorW, MSG, SetCursor, SetTimer, WM_CAPTURECHANGED, WM_CHAR,
    WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETCURSOR,
    WM_TIMER,
};

use cloud_ui_core::Rect;
use cloud_ui_render::{Document, Element, ScrollTarget};
use cloud_ui_text::{Cursor, Editor};

use crate::auxiliary_window_template::AuxiliaryWindowTemplate;
use crate::clipboard;
use crate::dialog::blocking::FilterAction;
use crate::view::TextShaper;
use crate::view::text_edit::{self, TextEditStyle, TextGeometry};

/// 光标闪烁计时器。
const CARET_TIMER: usize = 0x51A2;

/// 用当前编辑状态重建整个对话框文档。
type BuildDocument = Box<dyn FnMut(&Rc<RefCell<Editor>>, bool, bool) -> Document>;

/// 正在编辑的一块对话框输入。
pub(super) struct TextEditor {
    template: Rc<AuxiliaryWindowTemplate>,
    owner: HWND,
    /// 输入框在对话框文档里的矩形（点）。
    rect: (f32, f32, f32, f32),
    multiline: bool,
    editor: Rc<RefCell<Editor>>,
    geometry: Rc<TextGeometry>,
    /// 用当前编辑状态重建整个对话框文档。
    build: BuildDocument,
    caret_visible: bool,
    caret_epoch: Instant,
    drag: Option<usize>,
    /// 双击后拖动按词扩展。
    drag_word: bool,
    last_click: Option<(Instant, (f32, f32))>,
    click_count: u8,
    /// 数字 / 整数范围 / 只读：不接输入法。
    ime_off: bool,
    /// 数字输入：粘贴先 trim，非法整段丢弃。
    numeric_mode: bool,
    /// IMM32 组合串在正文里的字节范围。
    preedit: Option<Range<usize>>,
    /// 上 / 下移动时保留的列位置。
    vertical_goal: Option<f32>,
    /// IME 提交后短暂屏蔽 WM_CHAR。
    commit_until: Option<Instant>,
    /// 上一条按键是否被 TSF 吃掉：随后的 WM_CHAR 要屏蔽。
    ime_key_eaten: bool,
    tsf: Option<TsfSession>,
    /// 正在拖动的滚动条。
    scroll_drag: Option<ScrollDrag>,
    scale: f32,
    margin: i32,
}

struct ScrollDrag {
    target: ScrollTarget,
    grab: f32,
}

struct TsfSession {
    context: crate::text_tsf::tsf::TsfContext,
    _store: windows::core::ComObject<crate::text_tsf::text_store::TextStore>,
}

impl TextEditor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        template: Rc<AuxiliaryWindowTemplate>,
        owner: HWND,
        rect: (f32, f32, f32, f32),
        style: TextEditStyle,
        multiline: bool,
        text: &str,
        geometry: Rc<TextGeometry>,
        build: BuildDocument,
    ) -> Rc<RefCell<Self>> {
        let hwnd = template.hwnd();
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let scale = dpi as f32 / 96.0;
        let margin = template.margin();
        let editor = Rc::new(RefCell::new(
            Editor::new(text)
                .text_type(if style.numeric_mode {
                    cloud_ui_text::TextType::NumericText
                } else {
                    // 普通输入接受任意 Unicode；旧实现也是任意文本。
                    cloud_ui_text::TextType::RichText
                })
                .read_only(style.read_only),
        ));
        editor.borrow_mut().select_all();
        geometry.follow_caret.set(true);
        let ime_off = style.read_only || style.numeric_mode;
        if ime_off {
            // 数值 / 密码 / 整数范围 / 只读输入不要输入法：关掉这个窗口的输入上下文。
            unsafe {
                let _ = ImmAssociateContext(hwnd, HIMC::default());
            }
        }
        let tsf = if ime_off || ime_uses_imm32() {
            crate::text_tsf::tsf::watch_profile_changes();
            None
        } else {
            crate::text_tsf::tsf::watch_profile_changes();
            tsf_session(hwnd)
        };
        // 对话框输入期间共用同一个文本存储：主窗口的 TSF 同步 / 事件全部让位。
        crate::text_tsf::set_blocked(true);
        let mut this = Self {
            template,
            owner,
            rect,
            multiline,
            editor,
            geometry,
            build,
            caret_visible: true,
            caret_epoch: Instant::now(),
            drag: None,
            drag_word: false,
            last_click: None,
            click_count: 0,
            ime_off,
            numeric_mode: style.numeric_mode,
            preedit: None,
            vertical_goal: None,
            commit_until: None,
            ime_key_eaten: false,
            tsf,
            scroll_drag: None,
            scale,
            margin,
        };
        this.sync_tsf();
        this.rebuild();
        unsafe {
            let _ = SetTimer(Some(hwnd), CARET_TIMER, 500, None);
        }
        Rc::new(RefCell::new(this))
    }

    /// 当前文本（确定时返回）。
    pub(super) fn text(&self) -> String {
        self.editor.borrow().text().to_owned()
    }

    /// 处理一条对话框消息：读取键鼠 / IME / 光标闪烁。
    pub(super) fn handle(&mut self, message: &MSG) -> FilterAction {
        if crate::text_tsf::tsf::take_profile_changed() {
            self.sync_ime_backend();
        }
        if self.apply_tsf_events() {
            self.rebuild();
        }
        match message.message {
            WM_KEYDOWN if message.wParam.0 as u32 == VK_ESCAPE.0 as u32 => {
                if self.tsf_key(message) {
                    FilterAction::Consumed
                } else {
                    FilterAction::Finish(1)
                }
            }
            WM_KEYDOWN
                if message.wParam.0 as u32 == VK_RETURN.0 as u32
                    && (!self.multiline || key_down(VK_CONTROL)) =>
            {
                if self.tsf_key(message) {
                    FilterAction::Consumed
                } else {
                    FilterAction::Finish(0)
                }
            }
            WM_KEYDOWN => {
                if self.on_key(message, true) {
                    FilterAction::Consumed
                } else {
                    FilterAction::Pass
                }
            }
            WM_KEYUP => {
                if self.on_key(message, false) {
                    FilterAction::Consumed
                } else {
                    FilterAction::Pass
                }
            }
            WM_CHAR | WM_IME_CHAR => {
                if std::mem::take(&mut self.ime_key_eaten)
                    || self
                        .commit_until
                        .is_some_and(|until| Instant::now() < until)
                {
                    return FilterAction::Consumed;
                }
                if let Some(text) = char::from_u32(message.wParam.0 as u32)
                    && !text.is_control()
                {
                    let changed = self.editor.borrow_mut().insert(&text.to_string());
                    if changed {
                        self.after_edit();
                    }
                }
                FilterAction::Consumed
            }
            WM_IME_COMPOSITION => {
                // TSF 输入法走文本存储，不再处理 IMM32 组合串（和主窗口一致）。
                if self.tsf.is_none() && !self.ime_off {
                    self.on_composition(message.lParam.0 as u32);
                }
                FilterAction::Consumed
            }
            WM_IME_ENDCOMPOSITION => {
                self.cancel_preedit();
                FilterAction::Consumed
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let Some(point) = self.logical_point(message.lParam.0) else {
                    return FilterAction::Pass;
                };
                if let Some(target) = self.scroll_target_at(point) {
                    let grab = target.grab(point.0, point.1);
                    target.handle.set(target.offset_for(point.0, point.1, grab));
                    self.geometry.follow_caret.set(false);
                    self.scroll_drag = Some(ScrollDrag { target, grab });
                    unsafe {
                        let _ = SetCapture(self.template.hwnd());
                    }
                    self.rebuild();
                    return FilterAction::Consumed;
                }
                if !self.inside(point) {
                    return FilterAction::Pass;
                }
                self.press(
                    point,
                    message.message == WM_LBUTTONDBLCLK,
                    key_down(VK_SHIFT),
                );
                unsafe {
                    let _ = SetCapture(self.template.hwnd());
                }
                FilterAction::Consumed
            }
            WM_MOUSEMOVE => {
                let point = self.logical_point(message.lParam.0);
                if !key_down(VK_LBUTTON) {
                    self.drag = None;
                    self.scroll_drag = None;
                    return FilterAction::Pass;
                }
                if let Some(drag) = &self.scroll_drag {
                    if let Some(point) = point {
                        let offset = drag.target.offset_for(point.0, point.1, drag.grab);
                        drag.target.handle.set(offset);
                        self.rebuild();
                    }
                    return FilterAction::Consumed;
                }
                if let (Some(drag), Some(point)) = (self.drag, point) {
                    self.extend_selection(drag, point);
                    return FilterAction::Consumed;
                }
                if point.is_some_and(|point| self.inside(point)) {
                    FilterAction::Consumed
                } else {
                    FilterAction::Pass
                }
            }
            WM_LBUTTONUP => {
                let was_active = self.scroll_drag.take().is_some() | self.drag.take().is_some();
                unsafe {
                    let _ = ReleaseCapture();
                }
                if was_active
                    || self
                        .logical_point(message.lParam.0)
                        .is_some_and(|point| self.inside(point))
                {
                    FilterAction::Consumed
                } else {
                    FilterAction::Pass
                }
            }
            WM_CAPTURECHANGED => {
                self.drag = None;
                self.scroll_drag = None;
                FilterAction::Consumed
            }
            WM_RBUTTONUP => {
                let Some(point) = self.logical_point(message.lParam.0) else {
                    return FilterAction::Pass;
                };
                if self.scroll_target_at(point).is_some() {
                    return FilterAction::Consumed;
                }
                if !self.inside(point) {
                    return FilterAction::Pass;
                }
                self.show_context_menu(point);
                FilterAction::Consumed
            }
            WM_MOUSEWHEEL => {
                if self.scroll_wheel(message) {
                    FilterAction::Consumed
                } else {
                    FilterAction::Pass
                }
            }
            WM_SETCURSOR => {
                let Some(client) = cursor_client_point() else {
                    return FilterAction::Pass;
                };
                let point = (
                    (client.0 - self.margin) as f32 / self.scale,
                    (client.1 - self.margin) as f32 / self.scale,
                );
                if !self.inside(point) {
                    return FilterAction::Pass;
                }
                if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_IBEAM) } {
                    unsafe {
                        let _ = SetCursor(Some(cursor));
                    }
                }
                FilterAction::Consumed
            }
            WM_TIMER if message.wParam.0 == CARET_TIMER => {
                self.caret_visible = !self.caret_visible;
                self.rebuild();
                FilterAction::Consumed
            }
            _ => FilterAction::Pass,
        }
    }

    fn scroll_wheel(&mut self, message: &MSG) -> bool {
        if !self.multiline {
            return false;
        }
        let max = self.geometry.scroll_max.get();
        if max <= 0.0 && self.geometry.scroll_max_x.get() <= 0.0 {
            return false;
        }
        let screen = POINT {
            x: (message.lParam.0 & 0xFFFF) as i16 as i32,
            y: ((message.lParam.0 >> 16) & 0xFFFF) as i16 as i32,
        };
        let mut local = screen;
        unsafe {
            let _ = ScreenToClient(self.template.hwnd(), &mut local);
        }
        let point = (
            (local.x - self.margin) as f32 / self.scale,
            (local.y - self.margin) as f32 / self.scale,
        );
        if !self.inside(point) {
            return false;
        }
        let delta = ((message.wParam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
        if delta == 0 {
            return true;
        }
        if key_down(VK_SHIFT) {
            let max_x = self.geometry.scroll_max_x.get();
            if max_x > 0.0 {
                let step = (self.geometry.content.get().width / 4.0).max(12.0);
                let next =
                    (self.geometry.scroll_x.get() - delta as f32 / 120.0 * step).clamp(0.0, max_x);
                if next != self.geometry.scroll_x.get() {
                    self.geometry.scroll_x.set(next);
                    self.geometry.follow_caret.set(false);
                    self.rebuild();
                }
                return true;
            }
        }
        let step = (self.geometry.content.get().height / 4.0).max(12.0);
        let next = (self.geometry.scroll.get() - delta as f32 / 120.0 * step).clamp(0.0, max);
        if next != self.geometry.scroll.get() {
            self.geometry.scroll.set(next);
            self.geometry.follow_caret.set(false);
            self.rebuild();
        }
        true
    }

    fn on_key(&mut self, message: &MSG, pressed: bool) -> bool {
        let vk = message.wParam.0 as u32;
        if self.tsf_key(message) {
            return true;
        }
        if !pressed {
            return false;
        }
        let ctrl = key_down(VK_CONTROL);
        let shift = key_down(VK_SHIFT);
        let vertical = matches!(vk, 0x21 | 0x22 | 0x26 | 0x28);
        if !vertical {
            self.vertical_goal = None;
        }
        let mut changed = false;
        let mut handled = false;
        let mut open_menu = false;
        {
            let mut editor = self.editor.borrow_mut();
            match vk {
                v if v == VK_BACK.0 as u32 => {
                    handled = true;
                    changed = if ctrl {
                        editor.delete_word_left()
                    } else {
                        editor.backspace()
                    };
                }
                v if v == VK_DELETE.0 as u32 => {
                    handled = true;
                    if shift {
                        if let Some(text) = editor.cut() {
                            clipboard::set(self.template.hwnd(), &text);
                            changed = true;
                        }
                    } else if ctrl {
                        changed = editor.delete_word_right();
                    } else {
                        changed = editor.delete();
                    }
                }
                v if v == VK_LEFT.0 as u32 || v == VK_RIGHT.0 as u32 => {
                    handled = true;
                    let right = v == VK_RIGHT.0 as u32;
                    let rtl = self
                        .geometry
                        .layout
                        .borrow()
                        .as_ref()
                        .is_some_and(|layout| layout.line_is_rtl(layout.caret_line()));
                    editor.move_horizontal(if rtl { !right } else { right }, ctrl, shift);
                }
                v if v == VK_HOME.0 as u32 => {
                    handled = true;
                    if ctrl {
                        editor.move_to(0, shift);
                    } else if let Some(layout) = self.geometry.layout.borrow().as_ref() {
                        let cursor = layout.line_home_cursor(&editor, shift);
                        editor.set_cursor(cursor);
                    } else {
                        editor.move_to(0, shift);
                    }
                }
                v if v == VK_END.0 as u32 => {
                    handled = true;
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
                }
                v if matches!(v, 0x21 | 0x22 | 0x26 | 0x28) => {
                    handled = true;
                    if let Some(layout) = self.geometry.layout.borrow().as_ref() {
                        let goal = self.vertical_goal.unwrap_or(layout.caret.x);
                        let line = layout.caret_line();
                        let page = (self.geometry.content.get().height / layout.line_step())
                            .floor()
                            .max(1.0) as usize;
                        let target = match v {
                            0x26 => line.saturating_sub(1),
                            0x28 => (line + 1).min(layout.lines.len().saturating_sub(1)),
                            0x21 => line.saturating_sub(page),
                            _ => (line + page).min(layout.lines.len().saturating_sub(1)),
                        };
                        let cursor = layout.vertical_cursor(&editor, target, goal, shift);
                        editor.set_cursor(cursor);
                        self.vertical_goal = Some(goal);
                    }
                }
                v if v == VK_RETURN.0 as u32 && self.multiline => {
                    handled = true;
                    changed = editor.insert("\n");
                }
                0x2D if ctrl => {
                    handled = true;
                    if let Some(text) = editor.copy() {
                        clipboard::set(self.template.hwnd(), text);
                    }
                }
                0x2D if shift => {
                    handled = true;
                    if let Some(text) = clipboard::text(self.template.hwnd())
                        && let Some(text) = self.prepare_paste(&text)
                    {
                        changed = editor.paste(&text);
                    }
                }
                0x41 if ctrl => {
                    handled = true;
                    editor.select_all();
                }
                0x43 if ctrl => {
                    handled = true;
                    if let Some(text) = editor.copy() {
                        clipboard::set(self.template.hwnd(), text);
                    }
                }
                0x58 if ctrl => {
                    handled = true;
                    if let Some(text) = editor.cut() {
                        clipboard::set(self.template.hwnd(), &text);
                        changed = true;
                    }
                }
                0x56 if ctrl => {
                    handled = true;
                    if let Some(text) = clipboard::text(self.template.hwnd())
                        && let Some(text) = self.prepare_paste(&text)
                    {
                        changed = editor.paste(&text);
                    }
                }
                0x5A if ctrl && shift => {
                    handled = true;
                    changed = editor.redo();
                }
                0x5A if ctrl => {
                    handled = true;
                    changed = editor.undo();
                }
                0x59 if ctrl => {
                    handled = true;
                    changed = editor.redo();
                }
                v if v == VK_APPS.0 as u32 || (v == VK_F10.0 as u32 && shift) => {
                    handled = true;
                    open_menu = true;
                }
                _ => {}
            }
        }
        if open_menu {
            self.show_context_menu_at_caret();
        }
        // 普通字符不消费键消息，让 `TranslateMessage` 继续生成 `WM_CHAR`。
        if !handled {
            return false;
        }
        // 方向键 / Home / End / PageUp/Down 移动光标后要把视口带上。
        self.geometry.follow_caret.set(true);
        if changed {
            self.after_edit();
        } else {
            self.rebuild();
        }
        true
    }

    /// 输入法 profile 变了：在 TSF 与 IMM32 之间切换后端。
    fn sync_ime_backend(&mut self) {
        if self.ime_off {
            return;
        }
        let want_tsf = !ime_uses_imm32();
        if want_tsf && self.tsf.is_none() {
            self.tsf = tsf_session(self.template.hwnd());
            if let Some(tsf) = &self.tsf {
                tsf.context.focus();
            }
            self.sync_tsf();
        } else if !want_tsf && self.tsf.is_some() {
            let session = self.tsf.take();
            if let Some(session) = session
                && session.context.has_focus()
            {
                session.context.blur();
            }
            crate::text_tsf::clear_focus_for("text_input.value");
        }
    }

    /// 把按键先交给 TSF；返回 `true` 表示输入法吃掉了（组合中、候选选择等）。
    fn tsf_key(&mut self, message: &MSG) -> bool {
        let Some(tsf) = &self.tsf else {
            return false;
        };
        if !tsf
            .context
            .key(message.message, message.wParam, message.lParam)
        {
            return false;
        }
        if message.message == WM_KEYDOWN {
            self.ime_key_eaten = true;
        }
        self.apply_tsf_events();
        self.rebuild();
        true
    }

    /// 键盘菜单键 / Shift+F10：在光标处弹出编辑菜单。
    fn show_context_menu_at_caret(&mut self) {
        let Some(caret) = self
            .geometry
            .layout
            .borrow()
            .as_ref()
            .map(|layout| layout.caret)
        else {
            return;
        };
        let content = self.geometry.content.get();
        let point = (
            content.x + caret.x - self.geometry.scroll_x.get(),
            content.y + caret.y - self.geometry.scroll.get(),
        );
        self.show_context_menu(point);
    }

    /// 右键：点在选区内保留选区，否则把光标挪到点击处，再弹编辑菜单。
    fn show_context_menu(&mut self, point: (f32, f32)) {
        let Some(cursor) = self.hit_cursor(point) else {
            return;
        };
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
        let hwnd = self.template.hwnd();
        let (can_undo, can_redo, can_cut, can_paste) = {
            let editor = self.editor.borrow();
            let password = editor.is_password();
            (
                editor.can_undo(),
                editor.can_redo(),
                !password && editor.cursor().has_selection(),
                !password && clipboard::text(hwnd).is_some(),
            )
        };
        let Some(action) = crate::text_menu::show(
            hwnd,
            crate::text_menu::TextMenuState {
                can_undo,
                can_redo,
                can_cut,
                can_paste,
            },
        ) else {
            self.rebuild();
            return;
        };
        let changed = {
            let mut editor = self.editor.borrow_mut();
            match action {
                crate::text_menu::TextMenuAction::Undo => editor.undo(),
                crate::text_menu::TextMenuAction::Redo => editor.redo(),
                crate::text_menu::TextMenuAction::Cut => match editor.cut() {
                    Some(text) => {
                        clipboard::set(hwnd, &text);
                        true
                    }
                    None => false,
                },
                crate::text_menu::TextMenuAction::Copy => {
                    if let Some(text) = editor.copy() {
                        clipboard::set(hwnd, text);
                    }
                    false
                }
                crate::text_menu::TextMenuAction::Paste => clipboard::text(hwnd)
                    .and_then(|text| self.prepare_paste(&text))
                    .is_some_and(|text| editor.paste(&text)),
                crate::text_menu::TextMenuAction::SelectAll => {
                    editor.select_all();
                    false
                }
            }
        };
        if changed {
            self.after_edit();
        } else {
            self.rebuild();
        }
    }

    fn press(&mut self, point: (f32, f32), double: bool, shift: bool) {
        let Some(cursor) = self.hit_cursor(point) else {
            return;
        };
        let now = Instant::now();
        let near = self.last_click.as_ref().is_some_and(|(at, at_point)| {
            let double_click = unsafe { GetDoubleClickTime() };
            now.duration_since(*at) <= Duration::from_millis(u64::from(double_click))
                && (at_point.0 - point.0).hypot(at_point.1 - point.1) < 4.0
        });
        let count = if double || near {
            self.click_count.saturating_add(1).min(3)
        } else {
            1
        };
        self.click_count = if shift { 0 } else { count };
        let mut word_anchor = None;
        {
            let mut editor = self.editor.borrow_mut();
            if shift {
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
        self.drag_word = !shift && count == 2 && word_anchor.is_some();
        self.drag = if shift {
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
        self.caret_visible = true;
        self.after_edit();
    }

    fn extend_selection(&mut self, anchor: usize, point: (f32, f32)) {
        self.auto_scroll(point);
        let Some(cursor) = self.hit_cursor(point) else {
            return;
        };
        {
            let mut editor = self.editor.borrow_mut();
            let end = if self.drag_word {
                let word = editor.word_at(cursor.caret);
                if cursor.caret >= anchor {
                    word.end.max(cursor.caret)
                } else {
                    word.start.min(cursor.caret)
                }
            } else {
                cursor.caret
            };
            editor.set_cursor(Cursor::span(anchor, end));
        }
        self.caret_epoch = Instant::now();
        self.after_edit();
    }

    /// 拖选到可见区外时按行 / 字符步长滚动。
    fn auto_scroll(&mut self, point: (f32, f32)) {
        let content = self.geometry.content.get();
        let mut scroll = self.geometry.scroll.get();
        let mut scroll_x = self.geometry.scroll_x.get();
        let step = self
            .geometry
            .layout
            .borrow()
            .as_ref()
            .map_or(16.0, |layout| layout.line_step());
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

    fn hit_cursor(&self, point: (f32, f32)) -> Option<Cursor> {
        let (x, y) = self.geometry.clamped_content_position(point)?;
        let editor = self.editor.borrow();
        self.geometry
            .layout
            .borrow()
            .as_ref()
            .map(|layout| layout.hit_test(&editor, x, y))
    }

    fn on_composition(&mut self, flags: u32) {
        let himc = unsafe { ImmGetContext(self.template.hwnd()) };
        if himc.is_invalid() {
            return;
        }
        let result = (flags & GCS_RESULTSTR.0 != 0)
            .then(|| composition_string(himc, GCS_RESULTSTR))
            .flatten()
            .filter(|text| !text.is_empty());
        if let Some(text) = result {
            self.commit_until = Some(Instant::now() + Duration::from_millis(100));
            self.commit_preedit(&text);
        } else if flags & GCS_COMPSTR.0 != 0 {
            let text = composition_string(himc, GCS_COMPSTR).unwrap_or_default();
            self.set_preedit(&text);
        }
        unsafe {
            let _ = ImmReleaseContext(self.template.hwnd(), himc);
        }
        self.apply_ime_caret();
    }

    fn set_preedit(&mut self, text: &str) {
        let mut editor = self.editor.borrow_mut();
        if let Some(range) = self.preedit.take() {
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
        }
        if text.is_empty() {
            drop(editor);
            self.after_edit();
            return;
        }
        let at = editor.cursor().caret;
        if editor.insert(text) {
            let end = editor.cursor().caret;
            drop(editor);
            self.preedit = Some(at..end);
            self.after_edit();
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
        self.after_edit();
    }

    fn cancel_preedit(&mut self) {
        let mut editor = self.editor.borrow_mut();
        if let Some(range) = self.preedit.take() {
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
        }
        drop(editor);
        self.after_edit();
    }

    fn after_edit(&mut self) {
        self.caret_epoch = Instant::now();
        self.caret_visible = true;
        self.vertical_goal = None;
        self.geometry.follow_caret.set(true);
        self.sync_tsf();
        self.rebuild();
    }

    /// 粘贴前的整理：统一换行；数字模式先 trim 再整段校验。
    fn prepare_paste(&self, text: &str) -> Option<String> {
        if self.numeric_mode {
            crate::text_edit::numeric::normalize(text)
        } else {
            Some(crate::text_edit::normalize_newlines(text, self.multiline))
        }
    }

    fn rebuild(&mut self) {
        let document = (self.build)(&self.editor, true, self.caret_visible);
        self.template.set_document(document);
        let mut owner = RECT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.owner, &mut owner);
        }
        self.template
            .show_centered(owner, cloud_ui_types::LayoutMode::Vertical);
        self.apply_ime_caret();
    }

    /// 把焦点编辑框同步给 TSF 文本存储（只有 TSF 后端时）。
    fn sync_tsf(&self) {
        if self.tsf.is_none() {
            return;
        }
        let editor = self.editor.borrow();
        let cursor = editor.cursor();
        crate::text_tsf::sync(
            "text_input.value",
            editor.text(),
            cursor.anchor,
            cursor.caret,
        );
        drop(editor);
        let hwnd = self.template.hwnd();
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            let _ = ClientToScreen(hwnd, &mut origin);
        }
        crate::text_tsf::set_transform(self.scale, self.margin, (origin.x, origin.y));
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

    fn apply_ime_caret(&self) {
        let Some(caret) = self.geometry.layout.borrow().as_ref().map(|l| l.caret) else {
            return;
        };
        let content = self.geometry.content.get();
        let scroll = self.geometry.scroll.get();
        let scroll_x = self.geometry.scroll_x.get();
        let point = POINT {
            x: self.margin + ((content.x + caret.x - scroll_x) * self.scale).round() as i32,
            y: self.margin
                + ((content.y + caret.y + caret.height - scroll) * self.scale).round() as i32,
        };
        let mut screen = point;
        unsafe {
            let _ = ClientToScreen(self.template.hwnd(), &mut screen);
        }
        if self.tsf.is_some() {
            // 对话框可能被拖动：候选窗定位用的屏幕原点每次都要刷新。
            let mut origin = POINT { x: 0, y: 0 };
            unsafe {
                let _ = ClientToScreen(self.template.hwnd(), &mut origin);
            }
            crate::text_tsf::set_transform(self.scale, self.margin, (origin.x, origin.y));
            crate::text_tsf::set_caret_rect(RECT {
                left: screen.x,
                top: screen.y,
                right: screen.x + 1,
                bottom: screen.y + (caret.height * self.scale).round().max(1.0) as i32,
            });
            return;
        }
        // IMM32：组合窗用客户区坐标，候选窗也用客户区坐标（和主窗口一致）。
        let himc = unsafe { ImmGetContext(self.template.hwnd()) };
        if himc.is_invalid() {
            return;
        }
        let composition = windows::Win32::UI::Input::Ime::COMPOSITIONFORM {
            dwStyle: windows::Win32::UI::Input::Ime::CFS_POINT,
            ptCurrentPos: point,
            rcArea: RECT::default(),
        };
        let candidate = windows::Win32::UI::Input::Ime::CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: windows::Win32::UI::Input::Ime::CFS_CANDIDATEPOS,
            ptCurrentPos: point,
            rcArea: RECT::default(),
        };
        unsafe {
            let _ = ImmSetCompositionWindow(himc, &composition);
            let _ = ImmSetCandidateWindow(himc, &candidate);
            let _ = ImmReleaseContext(self.template.hwnd(), himc);
        }
    }

    /// 收 TSF 文本存储事件；返回是否有改动。
    fn apply_tsf_events(&mut self) -> bool {
        if self.tsf.is_none() {
            return false;
        }
        let events = crate::text_tsf::take_events_for("text_input.value");
        let mut changed = false;
        let mut moved = false;
        for event in events {
            match event {
                crate::text_tsf::StoreEvent::Edited {
                    name: Some(_),
                    text,
                    anchor,
                    caret,
                } => {
                    let applied = {
                        let mut editor = self.editor.borrow_mut();
                        crate::text_edit::apply_store_text(
                            &mut editor,
                            &text,
                            anchor,
                            caret,
                            self.multiline,
                        )
                    };
                    if applied {
                        changed = true;
                    } else {
                        let editor = self.editor.borrow();
                        let cursor = editor.cursor();
                        crate::text_tsf::sync_force(
                            "text_input.value",
                            editor.text(),
                            cursor.anchor,
                            cursor.caret,
                        );
                    }
                }
                crate::text_tsf::StoreEvent::Selection {
                    name: Some(_),
                    anchor,
                    caret,
                } => {
                    let text = self.editor.borrow().text().to_owned();
                    let max = text.len();
                    self.editor
                        .borrow_mut()
                        .set_cursor(Cursor::span(anchor.min(max), caret.min(max)));
                    moved = true;
                }
                _ => {}
            }
        }
        changed || moved
    }

    /// 点落在竖向 / 横向滚动条的轨道上时返回对应目标。
    fn scroll_target_at(&self, point: (f32, f32)) -> Option<ScrollTarget> {
        if !self.multiline {
            return None;
        }
        let (x, y, width, height) = self.rect;
        let mut targets = Vec::new();
        text_edit::push_scroll_target(
            &mut targets,
            "",
            Rect::new(x, y, width, height),
            &self.geometry,
            true,
        );
        targets
            .into_iter()
            .find(|target| target.hits_track(point.0, point.1))
    }

    fn inside(&self, point: (f32, f32)) -> bool {
        let (x, y, width, height) = self.rect;
        point.0 >= x && point.0 < x + width && point.1 >= y && point.1 < y + height
    }

    /// 鼠标消息的 lparam → 文档逻辑坐标；不在窗口内为 `None`。
    fn logical_point(&self, lparam: isize) -> Option<(f32, f32)> {
        let x = (lparam & 0xFFFF) as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        Some((
            (x - self.margin) as f32 / self.scale,
            (y - self.margin) as f32 / self.scale,
        ))
    }
}

impl Drop for TextEditor {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.template.hwnd()), CARET_TIMER);
        }
        if self.tsf.is_some() {
            crate::text_tsf::clear_focus_for("text_input.value");
        }
        crate::text_tsf::set_blocked(false);
    }
}

fn tsf_session(hwnd: HWND) -> Option<TsfSession> {
    let store = windows::core::ComObject::new(crate::text_tsf::text_store::TextStore::new(hwnd));
    let store_unknown: windows::core::IUnknown = store.to_interface();
    let context = crate::text_tsf::tsf::TsfContext::create_document(hwnd, &store_unknown).ok()?;
    let session = TsfSession {
        context,
        _store: store,
    };
    session.context.focus();
    Some(session)
}

fn ime_uses_imm32() -> bool {
    crate::text_tsf::tsf::active_profile_clsid()
        == Some(windows::core::GUID::from_u128(
            0x81D4E9C9_1D3B_41BC_9E6C_4B40BF79E35E,
        ))
}

fn key_down(key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

fn cursor_client_point() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point);
    }
    let hwnd = unsafe { GetFocus() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut local = point;
    unsafe {
        let _ = ScreenToClient(hwnd, &mut local);
    }
    Some((local.x, local.y))
}

fn composition_string(
    himc: HIMC,
    flag: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING,
) -> Option<String> {
    let bytes = unsafe { ImmGetCompositionStringW(himc, flag, None, 0) };
    if bytes <= 1 {
        return Some(String::new());
    }
    let units = bytes as usize / 2;
    let mut buffer = vec![0u16; units];
    let copied = unsafe {
        ImmGetCompositionStringW(
            himc,
            flag,
            Some(buffer.as_mut_ptr().cast()),
            (units * 2) as u32,
        )
    };
    if copied < 0 {
        return None;
    }
    let units = copied as usize / 2;
    Some(String::from_utf16_lossy(&buffer[..units]))
}

/// 供 `text_input` 构建文档时调用：把自绘编辑框写进元素列表。
#[allow(clippy::too_many_arguments)]
pub(super) fn push_elements(
    elements: &mut Vec<Element>,
    rect: cloud_ui_core::Rect,
    editor: &Rc<RefCell<Editor>>,
    geometry: &Rc<TextGeometry>,
    style: &TextEditStyle,
    multiline: bool,
    caret_visible: bool,
    scale: f32,
    shaper: &mut dyn TextShaper,
) {
    text_edit::add_self_drawn(
        elements,
        rect,
        editor,
        geometry,
        style,
        multiline,
        true,
        caret_visible,
        scale,
        shaper,
    );
}
