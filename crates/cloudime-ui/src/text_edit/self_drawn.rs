//! 自绘文本宿主窗口：脚本窗口 / 独立窗口里的 `text_edit` / `text_box`。
//!
//! 自己是一块弹出的分层窗口：键鼠 / 剪贴板 / IME 由这里处理，文本变化 / 焦点 / 滚动 / 按键通过
//! `WM_TEXT_*` 消息回给所有者（脚本窗口再派给 Lua）。

// 脚本窗口才用到的几个入口（三击 / 取选区背景 / 从所有者转发点击）在无 `script` 特性时允许未调用。
#![cfg_attr(not(feature = "script"), allow(dead_code))]
//!
//! 区别只在编辑核心：文字由 [`cloud_ui_text::Editor`] 管理，排版与绘制走
//! `view::text_edit::add_self_drawn_content`；控件背景 / 边框 / 内部滚动条仍由脚本窗口的
//! 文档元素画，宿主窗口只画文字 / 选区 / 光标这一层（透明背景）。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ValidateRect};
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR, HIMC,
    IME_COMPOSITION_STRING, ImmAssociateContext, ImmGetCompositionStringW, ImmGetContext,
    ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_APPS,
    VK_BACK, VK_CONTROL, VK_DELETE, VK_END, VK_F10, VK_HOME, VK_LBUTTON, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, HTCLIENT, HTTRANSPARENT, IDC_IBEAM,
    KillTimer, LoadCursorW, PostMessageW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    WM_CAPTURECHANGED, WM_CHAR, WM_GETTEXT, WM_GETTEXTLENGTH, WM_IME_CHAR, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_INPUTLANGCHANGE, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST,
    WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, Result, w};

use cloud_ui_core::Rect;
use cloud_ui_render::{Color, Document, FontSlot};
use cloud_ui_text::{Cursor, Editor, TextLayout};

use crate::painter::SharedPainter;
use crate::view::PainterShaper;
use crate::view::text_edit::{self, TextEditStyle, TextGeometry};
use crate::window::{module_handle, set_mouse_transparent};
use crate::window_class::WindowClass;

use super::{
    ScrollInfo, WM_TEXT_CHANGED, WM_TEXT_FOCUS, WM_TEXT_KEY, WM_TEXT_SCROLL, WM_TEXT_TRIPLE_CLICK,
    WM_TEXT_WHEEL,
};

const CLASS_NAME: PCWSTR = w!("CloudIMESelfDrawnText");

/// 插入符闪烁计时器（与脚本窗口的其它计时器区分开）。
const CARET_TIMER: usize = 0x5344_5443;

static CLASS: WindowClass = WindowClass::new();

thread_local! {
    /// HWND → 宿主；窗口过程靠它找回 Rust 状态。`Weak`：不替宿主续命。
    static HOSTS: RefCell<HashMap<isize, Weak<SelfDrawnTextHost>>> = RefCell::new(HashMap::new());
}

/// 建一块自绘文本宿主前的参数（单行 / 多行共用）。
#[derive(Debug, Clone)]
pub(crate) struct SelfDrawnTextOptions {
    /// 控件名（区域名）：TSF 文本存储按它区分焦点。
    pub name: String,
    /// 初始文本。
    pub text: String,
    /// 字体槽位。
    pub slot: FontSlot,
    /// 字族覆盖；`None` = 跟随槽位 / 主题。
    pub family: Option<String>,
    /// 字号（点）。
    pub size: f32,
    /// 字体样式位：1 加粗 / 2 斜体 / 4 下划线 / 8 删除线（Lua `font_flag`）。
    pub font_flag: u8,
    /// 正文颜色。
    pub text_color: Color,
    /// 选区背景。
    pub selection_background: Color,
    /// 选区文字颜色。
    pub selection_color: Color,
    /// 光标颜色。
    pub caret_color: Color,
    /// 只读。
    pub read_only: bool,
    /// 失焦时取消选区。
    pub deselect_on_blur: bool,
    /// 密码框（只影响显示）。
    pub passkey: bool,
    /// 数字输入：不接输入法。
    pub numeric_mode: bool,
    /// 多行。
    pub multiline: bool,
    /// 自动换行（多行有效）。
    pub auto_wrap: bool,
    /// 行间额外间距（物理像素）。
    pub line_spacing: u16,
    /// 宿主是否 topmost（跟随脚本窗口）。
    pub top_most: bool,
    /// DPI。
    pub dpi: u32,
}

/// 上一次点击：时间、控件内坐标、连续次数。
type LastClick = (Instant, (f32, f32), u8);

/// 自绘文本宿主：一块弹出的分层窗口，里面只有文字 / 选区 / 光标。
pub(crate) struct SelfDrawnTextHost {
    hwnd: HWND,
    owner: HWND,
    name: String,
    multiline: bool,
    numeric_mode: bool,
    deselect_on_blur: bool,
    top_most: bool,
    dpi: Cell<u32>,
    painter: SharedPainter,
    editor: Rc<RefCell<Editor>>,
    style: RefCell<TextEditStyle>,
    geometry: Rc<TextGeometry>,
    /// TSF 会话；数字模式 / IMM32 输入法下为 `None`。
    tsf: RefCell<Option<TsfSession>>,
    /// 数字模式：输入法一律挡掉。
    ime_off: bool,
    /// 上一条按键被 TSF 吃掉：随后的 `WM_CHAR` 也吞掉。
    ime_key_eaten: Cell<bool>,
    /// IME 提交后短暂屏蔽 `WM_CHAR`。
    commit_until: Cell<Option<Instant>>,
    /// IMM32 组合串在正文里的字节范围。
    preedit: RefCell<Option<Range<usize>>>,
    /// 拖选锚点。
    drag: Cell<Option<usize>>,
    /// 双击后拖动按词扩展。
    drag_word: Cell<bool>,
    /// 上一次点击：时间、控件内坐标、连续次数。
    last_click: Cell<Option<LastClick>>,
    /// 上 / 下移动时保留的列位置。
    vertical_goal: Cell<Option<f32>>,
    caret_visible: Cell<bool>,
    caret_timer: Cell<usize>,
    bounds: Cell<Option<(i32, i32, i32, i32)>>,
    shown: Cell<bool>,
    blocked: Cell<bool>,
    /// 上一次绘制时渲染器正被借用：下一条消息到了补画。
    needs_paint: Cell<bool>,
}

/// 一块 TSF 会话：文档 / 上下文 + 文本存储（要一直持有）。
struct TsfSession {
    context: crate::text_tsf::tsf::TsfContext,
    _store: windows::core::ComObject<crate::text_tsf::text_store::TextStore>,
}

impl SelfDrawnTextHost {
    /// 建一块自绘文本宿主窗；失败返回错误，调用方降级为不显示这一块输入。
    pub(crate) fn create(
        owner: HWND,
        options: SelfDrawnTextOptions,
        painter: SharedPainter,
    ) -> Result<Rc<Self>> {
        CLASS.ensure(|| WNDCLASSEXW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: module_handle(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        })?;
        let mut ex_style = WS_EX_LAYERED | WS_EX_TOOLWINDOW;
        if options.top_most {
            ex_style |= WS_EX_TOPMOST;
        }
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                CLASS_NAME,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(owner),
                None,
                Some(module_handle()),
                None,
            )?
        };
        let dpi = options.dpi.max(96);
        let style = TextEditStyle {
            height: options.size * 1.35,
            radius: 0.0,
            fill: None,
            border: None,
            border_width: 0.0,
            text_color: Some(options.text_color),
            selection_background: Some(options.selection_background),
            selection_color: Some(options.selection_color),
            caret_color: Some(options.caret_color),
            size: options.size,
            font: options.slot,
            family: options.family,
            ligature: false,
            font_flag: options.font_flag,
            placeholder: String::new(),
            line_spacing: options.line_spacing,
            opacity: 255,
            read_only: options.read_only,
            numeric_mode: options.numeric_mode,
            auto_line_wrap: options.auto_wrap,
        };
        let text_type = if options.passkey {
            cloud_ui_text::TextType::PasswordText
        } else if options.numeric_mode {
            cloud_ui_text::TextType::NumericText
        } else {
            // 普通文本接受任意 Unicode（含 emoji / 符号）；旧实现也是任意文本。
            cloud_ui_text::TextType::RichText
        };
        let editor = Rc::new(RefCell::new(
            Editor::new(options.text.as_str())
                .text_type(text_type)
                .read_only(options.read_only),
        ));
        let ime_off = options.numeric_mode || options.passkey;
        if ime_off {
            unsafe {
                let _ = ImmAssociateContext(hwnd, HIMC::default());
            }
        }
        crate::text_tsf::tsf::watch_profile_changes();
        // 初始光标在末尾：第一次排版就要把它滚进可视区（长文本 / 多行）。
        let geometry = Rc::new(TextGeometry::default());
        geometry.follow_caret.set(true);
        let host = Rc::new(Self {
            hwnd,
            owner,
            name: options.name,
            multiline: options.multiline,
            numeric_mode: options.numeric_mode,
            deselect_on_blur: options.deselect_on_blur,
            top_most: options.top_most,
            dpi: Cell::new(dpi),
            painter,
            editor,
            style: RefCell::new(style),
            geometry,
            tsf: RefCell::new(None),
            ime_off,
            ime_key_eaten: Cell::new(false),
            commit_until: Cell::new(None),
            preedit: RefCell::new(None),
            drag: Cell::new(None),
            drag_word: Cell::new(false),
            last_click: Cell::new(None),
            vertical_goal: Cell::new(None),
            caret_visible: Cell::new(false),
            caret_timer: Cell::new(0),
            bounds: Cell::new(None),
            shown: Cell::new(false),
            blocked: Cell::new(false),
            needs_paint: Cell::new(false),
        });
        HOSTS.with(|map| {
            map.borrow_mut()
                .insert(hwnd.0 as isize, Rc::downgrade(&host))
        });
        Ok(host)
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub(crate) fn is_focused(&self) -> bool {
        unsafe { GetFocus() == self.hwnd }
    }

    /// 模态期间暂时屏蔽输入：鼠标穿透、放掉焦点，内容保留。
    pub(crate) fn set_input_blocked(&self, blocked: bool) {
        if self.blocked.replace(blocked) == blocked {
            return;
        }
        set_mouse_transparent(self.hwnd, blocked);
        if blocked && self.is_focused() {
            unsafe {
                let _ = SetFocus(None);
            }
        }
    }

    /// 窗口整体平移：宿主跟着挪同样的位移。
    pub(crate) fn move_by(&self, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        let Some((x, y, width, height)) = self.bounds.get() else {
            return;
        };
        let (x, y) = (x + dx, y + dy);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.bounds.set(Some((x, y, width, height)));
        self.sync_tsf_if_focused();
    }

    pub(crate) fn contains_screen_point(&self, point: POINT) -> bool {
        if !self.shown.get() {
            return false;
        }
        let Some((left, top, width, height)) = self.bounds.get() else {
            return false;
        };
        point.x >= left && point.x < left + width && point.y >= top && point.y < top + height
    }

    /// 摆到物理像素矩形；返回是否真的变了。
    pub(crate) fn set_bounds(&self, x: i32, y: i32, width: i32, height: i32, raise: bool) -> bool {
        let bounds = (x, y, width.max(1), height.max(1));
        if self.bounds.get() == Some(bounds) {
            return false;
        }
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                raise.then(|| self.insert_after()),
                x,
                y,
                bounds.2,
                bounds.3,
                if raise {
                    SWP_NOACTIVATE
                } else {
                    SWP_NOZORDER | SWP_NOACTIVATE
                },
            );
        }
        self.bounds.set(Some(bounds));
        self.paint();
        // 窗口挪过：刷新 TSF 的屏幕原点，候选窗才会跟着新位置走。
        self.sync_tsf_if_focused();
        self.apply_ime_caret();
        if self.multiline {
            // 宽度 / 高度变了会重排：把新的滚动范围回给脚本窗口刷新内部滚动条。
            self.notify_scroll();
        }
        true
    }

    pub(crate) fn show(&self, show: bool) -> bool {
        if self.shown.replace(show) == show {
            return false;
        }
        let _ = unsafe { ShowWindow(self.hwnd, if show { SW_SHOWNA } else { SW_HIDE }) };
        if show {
            self.paint();
        }
        true
    }

    /// 位置 / 显隐刚变过时同步画一帧。
    pub(crate) fn refresh(&self) {
        if self.shown.get() {
            self.paint();
        }
    }

    /// 每次同步都把可见宿主重新提上来，避免被脚本窗口盖住。
    pub(crate) fn raise(&self) {
        if !self.shown.get() {
            return;
        }
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(self.insert_after()),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn insert_after(&self) -> HWND {
        if self.top_most {
            windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST
        } else {
            windows::Win32::UI::WindowsAndMessaging::HWND_TOP
        }
    }

    pub(crate) fn focus(&self) {
        if self.blocked.get() {
            return;
        }
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
        if self.numeric_mode {
            unsafe {
                let _ = ImmAssociateContext(self.hwnd, HIMC::default());
            }
        }
        if let Some(tsf) = self.tsf.borrow().as_ref() {
            tsf.context.focus();
            self.sync_tsf();
        }
    }

    /// 主窗口收到落在色键透明区的点击时，把同一坐标转给宿主。
    pub(crate) fn click_from_owner(&self, owner: HWND, client_x: i32, client_y: i32) {
        let Some((left, top, _, _)) = self.bounds.get() else {
            return;
        };
        let mut point = POINT {
            x: client_x,
            y: client_y,
        };
        unsafe {
            let _ = ClientToScreen(owner, &mut point);
        }
        let x = (point.x - left).clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16;
        let y = (point.y - top).clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16;
        let lparam = LPARAM(((y as isize) << 16) | x as isize);
        self.focus();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                self.hwnd,
                WM_LBUTTONDOWN,
                Some(WPARAM(1)),
                Some(lparam),
            );
            let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                self.hwnd,
                WM_LBUTTONUP,
                Some(WPARAM(0)),
                Some(lparam),
            );
        }
        self.refresh();
    }

    /// 改选区背景色（脚本跟随候选高亮色用）。
    pub(crate) fn set_selection_background(&self, color: Color) {
        self.style.borrow_mut().selection_background = Some(color);
        self.paint();
    }

    /// 多行编辑框当前的横向 / 纵向滚动范围（`max` 是内容总高度 / 宽度，`page` 是视口）。
    pub(crate) fn scroll_info(&self) -> (ScrollInfo, ScrollInfo) {
        if !self.multiline {
            return (ScrollInfo::default(), ScrollInfo::default());
        }
        let layout = self.geometry.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return (ScrollInfo::default(), ScrollInfo::default());
        };
        scroll_info_from_layout(
            layout,
            self.geometry.content.get(),
            self.geometry.scroll.get(),
            self.geometry.scroll_x.get(),
        )
    }

    /// 滚到指定像素位置（脚本窗口拖内部滚动条时调）。
    pub(crate) fn set_scroll(&self, x: i32, y: i32) {
        if !self.multiline {
            return;
        }
        let target_x = (x as f32).clamp(0.0, self.geometry.scroll_max_x.get());
        let target_y = (y as f32).clamp(0.0, self.geometry.scroll_max.get());
        if target_x == self.geometry.scroll_x.get() && target_y == self.geometry.scroll.get() {
            return;
        }
        self.geometry.scroll_x.set(target_x);
        self.geometry.scroll.set(target_y);
        self.geometry.follow_caret.set(false);
        self.paint();
        self.notify_scroll();
    }

    /// 先排一次版，让 `scroll_info` 拿到真实范围（位置 / 大小刚设好的时候用）。
    pub(crate) fn ensure_layout(&self) {
        self.paint();
    }

    pub(crate) fn text_string(&self) -> String {
        self.editor.borrow().text().to_owned()
    }

    /// 脚本 `set_text`：整份替换，光标放到末尾。
    pub(crate) fn set_text(&self, text: &str) {
        let text = crate::text_edit::normalize_newlines(text, self.multiline);
        if !self.editor.borrow_mut().set_text(&text) && self.editor.borrow().text() != text {
            // 数字 / 密码等类型校验拒绝了新文本：保持原样。
            return;
        }
        let length = self.editor.borrow().text().len();
        self.editor.borrow_mut().set_cursor(Cursor::at(length));
        self.preedit.borrow_mut().take();
        self.geometry.scroll.set(0.0);
        self.geometry.scroll_x.set(0.0);
        self.geometry.follow_caret.set(true);
        self.caret_visible.set(true);
        self.paint();
        self.sync_tsf_if_focused();
        if self.multiline {
            self.notify_scroll();
        }
    }

    /// 全选；`false` 时把选区收在末尾。
    pub(crate) fn select_all(&self, select: bool) {
        {
            let mut editor = self.editor.borrow_mut();
            if select {
                editor.select_all();
            } else {
                let end = editor.cursor().selection().end;
                editor.set_cursor(Cursor::at(end));
            }
        }
        self.caret_visible.set(true);
        self.paint();
        self.sync_tsf_if_focused();
    }

    /// 把文本里的 `find` 全部替换成 `text`。
    pub(crate) fn replace_text(&self, find: &str, text: &str) {
        if find.is_empty() {
            return;
        }
        let current = self.text_string();
        self.set_text(&current.replace(find, text));
    }

    // ----- 绘制 -----

    fn paint(&self) {
        let Some((x, y, width, height)) = self.bounds.get() else {
            return;
        };
        let dpi = self.dpi.get().max(96);
        let scale = dpi as f32 / 96.0;
        let Ok(mut guard) = self.painter.try_borrow_mut() else {
            self.needs_paint.set(true);
            return;
        };
        let Some(painter) = guard.as_mut() else {
            return;
        };
        let document = {
            let mut elements = Vec::new();
            let mut shaper = PainterShaper { painter };
            text_edit::add_self_drawn_content(
                &mut elements,
                Rect::new(0.0, 0.0, width as f32 / scale, height as f32 / scale),
                &self.editor,
                &self.geometry,
                &self.style.borrow(),
                self.multiline,
                self.is_focused(),
                self.caret_visible.get() && self.is_focused(),
                scale,
                &mut shaper,
            );
            Document {
                width: width as f32 / scale,
                height: height as f32 / scale,
                regions: Vec::new(),
                control_names: Vec::new(),
                instances: Default::default(),
                scroll_targets: Vec::new(),
                animating: false,
                elements,
            }
        };
        let Some(rendered) = painter.render_text_field(&document, dpi) else {
            return;
        };
        if let Err(error) = crate::layered::present(self.hwnd, &rendered.pixmap, (x, y), 255) {
            tracing::debug!(%error, "自绘文本宿主：贴图失败");
        } else {
            self.needs_paint.set(false);
        }
        self.apply_ime_caret();
    }

    // ----- 焦点 / 光标闪烁 -----

    fn on_focus(&self, focused: bool) {
        if focused {
            self.caret_visible.set(true);
            self.start_caret_timer();
            self.sync_ime_backend();
            if let Some(tsf) = self.tsf.borrow().as_ref() {
                tsf.context.focus();
            }
            self.sync_tsf();
            self.notify_focus(true);
        } else {
            self.stop_caret_timer();
            self.caret_visible.set(false);
            self.cancel_composition();
            if self.deselect_on_blur {
                let mut editor = self.editor.borrow_mut();
                if editor.cursor().has_selection() {
                    let caret = editor.cursor().caret;
                    editor.set_cursor(Cursor::at(caret));
                }
            }
            if let Some(tsf) = self.tsf.borrow().as_ref()
                && tsf.context.has_focus()
            {
                tsf.context.blur();
            }
            crate::text_tsf::clear_focus_for(&self.name);
            self.notify_focus(false);
        }
        self.paint();
    }

    fn start_caret_timer(&self) {
        if self.caret_timer.get() != 0 {
            return;
        }
        let timer = unsafe { SetTimer(Some(self.hwnd), CARET_TIMER, 500, None) };
        self.caret_timer.set(timer);
    }

    fn stop_caret_timer(&self) {
        let timer = self.caret_timer.replace(0);
        if timer != 0 {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), timer);
            }
        }
    }

    // ----- 键盘 / 输入法 -----

    /// 处理一条消息；`Some` = 已消费，`None` = 交给默认窗口过程。
    fn handle(&self, message: &windows::Win32::UI::WindowsAndMessaging::MSG) -> Option<LRESULT> {
        if self.blocked.get() {
            match message.message {
                WM_NCHITTEST => return Some(LRESULT(HTTRANSPARENT as isize)),
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_MOUSEWHEEL
                | WM_SETCURSOR | WM_KEYDOWN | WM_KEYUP | WM_CHAR | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                    return Some(LRESULT(0));
                }
                _ => {}
            }
        }
        // 输入法可能在上一次按键之后才异步写文本存储；每条消息都先收一遍。
        self.apply_tsf_events();
        if self.needs_paint.get() {
            self.paint();
        }
        match message.message {
            WM_SETFOCUS => {
                self.on_focus(true);
                Some(LRESULT(0))
            }
            WM_KILLFOCUS => {
                self.on_focus(false);
                Some(LRESULT(0))
            }
            WM_NCHITTEST => Some(LRESULT(HTCLIENT as isize)),
            WM_PAINT => {
                // 文本存储异步改动只发 `InvalidateRect`，这里补一次同步与重画。
                unsafe {
                    let _ = ValidateRect(Some(self.hwnd), None);
                }
                self.apply_tsf_events();
                self.paint();
                Some(LRESULT(0))
            }
            WM_INPUTLANGCHANGE => {
                self.sync_ime_backend();
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (message.lParam.0 & 0xFFFF) as u32 == HTCLIENT {
                    self.set_ibeam();
                    Some(LRESULT(1))
                } else {
                    None
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                if matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
                    self.notify_key_pressed(message.wParam.0 as u32, modifier_bits());
                }
                if self.tsf_key(message) {
                    return Some(LRESULT(0));
                }
                if matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
                    if self.on_key(message.wParam.0 as u32, true) {
                        return Some(LRESULT(0));
                    }
                } else if self.on_key(message.wParam.0 as u32, false) {
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CHAR | WM_IME_CHAR => {
                if self.ime_key_eaten.replace(false)
                    || self
                        .commit_until
                        .get()
                        .is_some_and(|until| Instant::now() < until)
                {
                    return Some(LRESULT(0));
                }
                if let Some(ch) = char::from_u32(message.wParam.0 as u32)
                    && !ch.is_control()
                    && self.editor.borrow_mut().insert(&ch.to_string())
                {
                    self.after_edit();
                }
                Some(LRESULT(0))
            }
            WM_IME_COMPOSITION => {
                if self.tsf.borrow().is_none() && !self.ime_off {
                    self.on_composition(message.lParam.0 as u32);
                }
                Some(LRESULT(0))
            }
            WM_IME_ENDCOMPOSITION => {
                self.cancel_composition();
                Some(LRESULT(0))
            }
            WM_TIMER
                if self.caret_timer.get() != 0 && message.wParam.0 == self.caret_timer.get() =>
            {
                if crate::text_tsf::tsf::take_profile_changed() {
                    self.sync_ime_backend();
                }
                self.apply_tsf_events();
                self.caret_visible.set(!self.caret_visible.get());
                self.paint();
                Some(LRESULT(0))
            }
            WM_GETTEXTLENGTH => Some(LRESULT(
                self.editor.borrow().text().encode_utf16().count() as isize
            )),
            WM_GETTEXT => Some(LRESULT(self.copy_text_to(message.wParam, message.lParam))),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let point = self.logical_point(message.lParam.0);
                if self.press(point, message.message == WM_LBUTTONDBLCLK) {
                    unsafe {
                        let _ = SetCapture(self.hwnd);
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if let Some(anchor) = self.drag.get() {
                    if !left_button_down() {
                        self.drag.set(None);
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    } else {
                        let point = self.logical_point(message.lParam.0);
                        self.extend_selection(anchor, point);
                    }
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                self.drag.set(None);
                unsafe {
                    let _ = ReleaseCapture();
                }
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                self.drag.set(None);
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                let point = self.logical_point(message.lParam.0);
                self.show_context_menu(point);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                if !self.multiline {
                    return None;
                }
                // 与脚本窗口的内部滚动条一致：滚轮只通知所有者，由它带动动画后
                // 再调 `set_scroll`；这里自己滚会造成一次滚轮走两步。
                let delta = ((message.wParam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                self.notify_wheel(delta);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    /// 控件内坐标（点）；鼠标消息的 lparam 是窗口客户区物理像素。
    fn logical_point(&self, lparam: isize) -> (f32, f32) {
        let x = (lparam & 0xFFFF) as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        let scale = self.dpi.get().max(96) as f32 / 96.0;
        (x as f32 / scale, y as f32 / scale)
    }

    fn on_key(&self, vk: u32, pressed: bool) -> bool {
        if !pressed {
            return false;
        }
        let ctrl = key_down(VK_CONTROL);
        let shift = key_down(VK_SHIFT);
        let vertical = matches!(vk, 0x21 | 0x22 | 0x26 | 0x28);
        if !vertical {
            self.vertical_goal.set(None);
        }
        let mut handled = true;
        let mut changed = false;
        {
            let mut editor = self.editor.borrow_mut();
            match vk {
                v if v == VK_BACK.0 as u32 => {
                    changed = if ctrl {
                        editor.delete_word_left()
                    } else {
                        editor.backspace()
                    };
                }
                v if v == VK_DELETE.0 as u32 => {
                    if shift {
                        if let Some(text) = editor.cut() {
                            crate::clipboard::set(self.hwnd, &text);
                            changed = true;
                        }
                    } else if ctrl {
                        changed = editor.delete_word_right();
                    } else {
                        changed = editor.delete();
                    }
                }
                v if v == VK_LEFT.0 as u32 || v == VK_RIGHT.0 as u32 => {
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
                    if ctrl {
                        let length = editor.text().len();
                        editor.move_to(length, shift);
                    } else if let Some(layout) = self.geometry.layout.borrow().as_ref() {
                        let cursor = layout.line_end_cursor(&editor, shift);
                        editor.set_cursor(cursor);
                    } else {
                        let length = editor.text().len();
                        editor.move_to(length, shift);
                    }
                }
                v if matches!(v, 0x21 | 0x22 | 0x26 | 0x28) => {
                    if let Some(layout) = self.geometry.layout.borrow().as_ref() {
                        let goal = self.vertical_goal.get().unwrap_or(layout.caret.x);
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
                        self.vertical_goal.set(Some(goal));
                    }
                }
                v if v == VK_RETURN.0 as u32 && self.multiline => {
                    changed = editor.insert("\n");
                }
                0x2D if ctrl => {
                    if let Some(text) = editor.copy() {
                        crate::clipboard::set(self.hwnd, text);
                    }
                }
                0x2D if shift => {
                    if let Some(text) = crate::clipboard::text(self.hwnd)
                        && let Some(text) = prepare_paste(&text, self.multiline, self.numeric_mode)
                    {
                        changed = editor.paste(&text);
                    }
                }
                0x41 if ctrl => editor.select_all(),
                0x43 if ctrl => {
                    if let Some(text) = editor.copy() {
                        crate::clipboard::set(self.hwnd, text);
                    }
                }
                0x58 if ctrl => {
                    if let Some(text) = editor.cut() {
                        crate::clipboard::set(self.hwnd, &text);
                        changed = true;
                    }
                }
                0x56 if ctrl => {
                    if let Some(text) = crate::clipboard::text(self.hwnd)
                        && let Some(text) = prepare_paste(&text, self.multiline, self.numeric_mode)
                    {
                        changed = editor.paste(&text);
                    }
                }
                0x5A if ctrl && shift => changed = editor.redo(),
                0x5A if ctrl => changed = editor.undo(),
                0x59 if ctrl => changed = editor.redo(),
                v if v == VK_APPS.0 as u32 || (v == VK_F10.0 as u32 && shift) => {
                    drop(editor);
                    self.show_context_menu_at_caret();
                    return true;
                }
                _ => handled = false,
            }
        }
        if changed {
            self.after_edit();
        } else if handled {
            self.geometry.follow_caret.set(true);
            self.caret_visible.set(true);
            self.paint();
            if self.multiline {
                self.notify_scroll();
            }
        }
        handled
    }

    fn press(&self, point: (f32, f32), double: bool) -> bool {
        let Some(cursor) = self.hit_cursor(point) else {
            return false;
        };
        let now = Instant::now();
        let near = self.last_click.get().is_some_and(|(at, at_point, _)| {
            let double_click = unsafe { GetDoubleClickTime() };
            now.duration_since(at) <= Duration::from_millis(u64::from(double_click))
                && (at_point.0 - point.0).hypot(at_point.1 - point.1) < 4.0
        });
        let shift = key_down(VK_SHIFT);
        let count = if double || near {
            self.last_click
                .get()
                .map_or(1, |(_, _, count)| count.saturating_add(1))
                .min(3)
        } else {
            1
        };
        self.last_click
            .set(Some((now, point, if shift { 0 } else { count })));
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
        if count >= 3 && !shift {
            self.notify_triple_click();
        }
        self.drag_word
            .set(!shift && count == 2 && word_anchor.is_some());
        self.drag.set(if shift {
            Some(self.editor.borrow().cursor().anchor)
        } else if count >= 3 {
            None
        } else if count == 2 {
            Some(word_anchor.unwrap_or(cursor.caret))
        } else {
            Some(self.editor.borrow().cursor().caret)
        });
        self.caret_visible.set(true);
        self.vertical_goal.set(None);
        self.geometry.follow_caret.set(true);
        self.paint();
        true
    }

    fn extend_selection(&self, anchor: usize, point: (f32, f32)) {
        self.auto_scroll(point);
        let Some(cursor) = self.hit_cursor(point) else {
            self.paint();
            return;
        };
        {
            let mut editor = self.editor.borrow_mut();
            let end = if self.drag_word.get() {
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
        self.caret_visible.set(true);
        self.paint();
    }

    /// 拖选到可见区外时按行 / 字符步长滚动。
    fn auto_scroll(&self, point: (f32, f32)) {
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
            self.notify_scroll();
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

    fn after_edit(&self) {
        self.caret_visible.set(true);
        self.vertical_goal.set(None);
        self.geometry.follow_caret.set(true);
        self.sync_tsf();
        self.paint();
        self.notify_text_changed();
        if self.multiline {
            self.notify_scroll();
        }
    }

    // ----- IME -----

    /// 按当前输入法 profile 选择 TSF / IMM32；聚焦时调用，切换输入法后重建后端。
    fn sync_ime_backend(&self) {
        if self.ime_off {
            return;
        }
        let want_tsf = !ime_uses_imm32();
        let has = self.tsf.borrow().is_some();
        if want_tsf && !has {
            if let Some(session) = tsf_session(self.hwnd) {
                *self.tsf.borrow_mut() = Some(session);
                if self.is_focused() {
                    if let Some(session) = self.tsf.borrow().as_ref() {
                        session.context.focus();
                    }
                    self.sync_tsf();
                }
            }
        } else if !want_tsf && has {
            // 切到微软拼音（IMM32）：丢掉 TSF 文档，WM_IME_COMPOSITION 才走路径 2。
            let session = self.tsf.borrow_mut().take();
            if let Some(session) = session
                && session.context.has_focus()
            {
                session.context.blur();
            }
            crate::text_tsf::clear_focus_for(&self.name);
        }
    }

    fn tsf_key(&self, message: &windows::Win32::UI::WindowsAndMessaging::MSG) -> bool {
        let consumed = {
            let tsf = self.tsf.borrow();
            let Some(tsf) = tsf.as_ref() else {
                return false;
            };
            tsf.context
                .key(message.message, message.wParam, message.lParam)
        };
        if !consumed {
            return false;
        }
        if message.message == WM_KEYDOWN {
            self.ime_key_eaten.set(true);
        }
        self.apply_tsf_events();
        self.paint();
        true
    }

    fn sync_tsf(&self) {
        if self.tsf.borrow().is_none() || crate::text_tsf::is_blocked() {
            return;
        }
        let editor = self.editor.borrow();
        let cursor = editor.cursor();
        crate::text_tsf::sync(&self.name, editor.text(), cursor.anchor, cursor.caret);
        drop(editor);
        let scale = self.dpi.get().max(96) as f32 / 96.0;
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut origin);
        }
        crate::text_tsf::set_transform(scale, 0, (origin.x, origin.y));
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

    fn sync_tsf_if_focused(&self) {
        if self.is_focused() {
            self.sync_tsf();
        }
    }

    fn apply_ime_caret(&self) {
        // 只有焦点宿主能改全局 IME 光标位置：未聚焦的宿主重画时不能把候选窗拉到自己身上。
        // 对话框占用文本存储（`blocked`）时也不碰。
        if !self.is_focused() || crate::text_tsf::is_blocked() {
            return;
        }
        let Some(caret) = self.geometry.layout.borrow().as_ref().map(|l| l.caret) else {
            return;
        };
        let scale = self.dpi.get().max(96) as f32 / 96.0;
        let content = self.geometry.content.get();
        let scroll = self.geometry.scroll.get();
        let scroll_x = self.geometry.scroll_x.get();
        let point = POINT {
            x: ((content.x + caret.x - scroll_x) * scale).round() as i32,
            y: ((content.y + caret.y + caret.height - scroll) * scale).round() as i32,
        };
        let mut screen = point;
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut screen);
        }
        if self.tsf.borrow().is_some() {
            let mut origin = POINT { x: 0, y: 0 };
            unsafe {
                let _ = ClientToScreen(self.hwnd, &mut origin);
            }
            crate::text_tsf::set_transform(scale, 0, (origin.x, origin.y));
            crate::text_tsf::set_caret_rect(RECT {
                left: screen.x,
                top: screen.y,
                right: screen.x + 1,
                bottom: screen.y + (caret.height * scale).round().max(1.0) as i32,
            });
            return;
        }
        if self.ime_off {
            return;
        }
        let himc = unsafe { ImmGetContext(self.hwnd) };
        if himc.is_invalid() {
            return;
        }
        let composition = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: point,
            rcArea: RECT::default(),
        };
        let candidate = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_CANDIDATEPOS,
            ptCurrentPos: point,
            rcArea: RECT::default(),
        };
        unsafe {
            let _ = ImmSetCompositionWindow(himc, &composition);
            let _ = ImmSetCandidateWindow(himc, &candidate);
            let _ = ImmReleaseContext(self.hwnd, himc);
        }
    }

    fn on_composition(&self, flags: u32) {
        let himc = unsafe { ImmGetContext(self.hwnd) };
        if himc.is_invalid() {
            return;
        }
        let result = (flags & GCS_RESULTSTR.0 != 0)
            .then(|| composition_string(himc, GCS_RESULTSTR))
            .flatten()
            .filter(|text| !text.is_empty());
        if let Some(text) = result {
            self.commit_until
                .set(Some(Instant::now() + Duration::from_millis(100)));
            self.commit_preedit(&text);
        } else if flags & GCS_COMPSTR.0 != 0 {
            let text = composition_string(himc, GCS_COMPSTR).unwrap_or_default();
            self.set_preedit(&text);
        }
        unsafe {
            let _ = ImmReleaseContext(self.hwnd, himc);
        }
        self.apply_ime_caret();
    }

    fn set_preedit(&self, text: &str) {
        let text = crate::text_edit::normalize_newlines(text, self.multiline);
        let mut editor = self.editor.borrow_mut();
        if let Some(range) = self.preedit.borrow_mut().take() {
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
        }
        if text.is_empty() {
            drop(editor);
            self.after_edit();
            return;
        }
        let at = editor.cursor().caret;
        if editor.insert(&text) {
            let end = editor.cursor().caret;
            drop(editor);
            *self.preedit.borrow_mut() = Some(at..end);
            self.after_edit();
        }
    }

    fn commit_preedit(&self, text: &str) {
        let text = crate::text_edit::normalize_newlines(text, self.multiline);
        let mut editor = self.editor.borrow_mut();
        if let Some(range) = self.preedit.borrow_mut().take() {
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
            editor.set_cursor(Cursor::at(range.start));
        }
        if !text.is_empty() {
            editor.insert(&text);
        }
        drop(editor);
        self.after_edit();
    }

    fn cancel_composition(&self) {
        if let Some(range) = self.preedit.borrow_mut().take() {
            let mut editor = self.editor.borrow_mut();
            editor.set_cursor(Cursor::span(range.start, range.end));
            editor.delete();
            drop(editor);
            self.paint();
            // 组合串此前已经按正文通知过 `text_changed`；取消后要再通知一次，
            // 否则所有者缓存里还留着“被取消的拼音”，下次重建宿主会把它写回来。
            self.notify_text_changed();
            if self.multiline {
                self.notify_scroll();
            }
        }
    }

    fn apply_tsf_events(&self) {
        if self.tsf.borrow().is_none() {
            return;
        }
        let events = crate::text_tsf::take_events_for(&self.name);
        if events.is_empty() {
            return;
        }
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
                    if self.style.borrow().read_only {
                        let editor = self.editor.borrow();
                        let cursor = editor.cursor();
                        crate::text_tsf::sync_force(
                            &self.name,
                            editor.text(),
                            cursor.anchor,
                            cursor.caret,
                        );
                        continue;
                    }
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
                        // 类型校验拒绝了输入法写入：强制把镜像拉回编辑框，
                        // 否则 `text_tsf::sync` 会因为 pending 永久拒绝更新。
                        let editor = self.editor.borrow();
                        let cursor = editor.cursor();
                        crate::text_tsf::sync_force(
                            &self.name,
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
        if changed || moved {
            self.caret_visible.set(true);
            self.geometry.follow_caret.set(true);
            self.paint();
        }
        if changed {
            self.notify_text_changed();
            if self.multiline {
                self.notify_scroll();
            }
        } else if moved {
            self.sync_tsf();
        }
    }

    // ----- 右键菜单 -----

    fn show_context_menu_at_caret(&self) {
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
        self.show_context_menu_at(point);
    }

    fn show_context_menu(&self, point: (f32, f32)) {
        if let Some(cursor) = self.hit_cursor(point) {
            let mut editor = self.editor.borrow_mut();
            let selection = editor.cursor().selection();
            if selection.is_empty()
                || cursor.caret < selection.start
                || cursor.caret > selection.end
            {
                editor.set_cursor(Cursor::at(cursor.caret));
            }
        }
        self.show_context_menu_at(point);
    }

    fn show_context_menu_at(&self, _point: (f32, f32)) {
        let (can_undo, can_redo, can_cut, can_paste) = {
            let editor = self.editor.borrow();
            let password = editor.is_password();
            (
                editor.can_undo(),
                editor.can_redo(),
                !password && editor.cursor().has_selection(),
                !password && crate::clipboard::text(self.hwnd).is_some(),
            )
        };
        let Some(action) = crate::text_menu::show(
            self.hwnd,
            crate::text_menu::TextMenuState {
                can_undo,
                can_redo,
                can_cut,
                can_paste,
            },
        ) else {
            self.paint();
            return;
        };
        let changed = {
            let mut editor = self.editor.borrow_mut();
            match action {
                crate::text_menu::TextMenuAction::Undo => editor.undo(),
                crate::text_menu::TextMenuAction::Redo => editor.redo(),
                crate::text_menu::TextMenuAction::Cut => match editor.cut() {
                    Some(text) => {
                        crate::clipboard::set(self.hwnd, &text);
                        true
                    }
                    None => false,
                },
                crate::text_menu::TextMenuAction::Copy => {
                    if let Some(text) = editor.copy() {
                        crate::clipboard::set(self.hwnd, text);
                    }
                    false
                }
                crate::text_menu::TextMenuAction::Paste => crate::clipboard::text(self.hwnd)
                    .and_then(|text| prepare_paste(&text, self.multiline, self.numeric_mode))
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
            self.paint();
        }
    }

    // ----- 通知所有者（脚本窗口）-----

    fn notify_text_changed(&self) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                WM_TEXT_CHANGED,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(0),
            );
        }
    }

    fn notify_key_pressed(&self, key: u32, modifier: u8) {
        let packed = ((modifier as isize) << 16) | key as isize;
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                WM_TEXT_KEY,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(packed),
            );
        }
    }

    fn notify_focus(&self, focused: bool) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                WM_TEXT_FOCUS,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(isize::from(focused)),
            );
        }
    }

    fn notify_scroll(&self) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                WM_TEXT_SCROLL,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(0),
            );
        }
    }

    fn notify_wheel(&self, delta: i32) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                WM_TEXT_WHEEL,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(delta as isize),
            );
        }
    }

    fn notify_triple_click(&self) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                WM_TEXT_TRIPLE_CLICK,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(0),
            );
        }
    }

    fn set_ibeam(&self) {
        if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_IBEAM) } {
            unsafe {
                let _ = SetCursor(Some(cursor));
            }
        }
    }

    /// `WM_GETTEXT`：把当前文本按 UTF-16 写进调用方缓冲区，返回写入的码元数（不含结尾 0）。
    fn copy_text_to(&self, capacity: WPARAM, buffer: LPARAM) -> isize {
        let capacity = capacity.0.min(i32::MAX as usize);
        if capacity == 0 || buffer.0 == 0 {
            return 0;
        }
        let text: Vec<u16> = self.editor.borrow().text().encode_utf16().collect();
        let count = text.len().min(capacity.saturating_sub(1));
        let target = buffer.0 as *mut u16;
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), target, count);
            *target.add(count) = 0;
        }
        count as isize
    }
}

impl Drop for SelfDrawnTextHost {
    fn drop(&mut self) {
        self.stop_caret_timer();
        HOSTS.with(|map| {
            map.borrow_mut().remove(&(self.hwnd.0 as isize));
        });
        let focused = self.is_focused();
        if let Some(tsf) = self.tsf.borrow().as_ref()
            && tsf.context.has_focus()
        {
            tsf.context.blur();
        }
        if focused {
            crate::text_tsf::clear_focus_for(&self.name);
        }
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// 由排版结果与视口算滚动范围；`max` 是内容总高 / 宽，`page` 是视口。
fn scroll_info_from_layout(
    layout: &TextLayout,
    content: Rect,
    scroll: f32,
    scroll_x: f32,
) -> (ScrollInfo, ScrollInfo) {
    let horizontal = ScrollInfo {
        min: 0,
        max: layout.content_width.ceil() as i32,
        pos: scroll_x.round() as i32,
        page: content.width.round().max(0.0) as i32,
    };
    let vertical = ScrollInfo {
        min: 0,
        max: layout.content_height.ceil() as i32,
        pos: scroll.round() as i32,
        page: content.height.round().max(0.0) as i32,
    };
    (horizontal, vertical)
}

fn tsf_session(hwnd: HWND) -> Option<TsfSession> {
    let store = windows::core::ComObject::new(crate::text_tsf::text_store::TextStore::new(hwnd));
    let store_unknown: windows::core::IUnknown = store.to_interface();
    let context = crate::text_tsf::tsf::TsfContext::create_document(hwnd, &store_unknown).ok()?;
    Some(TsfSession {
        context,
        _store: store,
    })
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

fn left_button_down() -> bool {
    key_down(VK_LBUTTON)
}

/// 粘贴前的整理：统一换行；数字模式先 trim 再整段校验（非法返回 `None`）。
fn prepare_paste(text: &str, multiline: bool, numeric: bool) -> Option<String> {
    if numeric {
        crate::text_edit::numeric::normalize(text)
    } else {
        Some(crate::text_edit::normalize_newlines(text, multiline))
    }
}

/// 当前修饰键位：1 shift / 2 ctrl / 4 alt / 8 win。
fn modifier_bits() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_MENU, VK_RWIN};
    let shift = key_down(VK_SHIFT);
    let ctrl = key_down(VK_CONTROL);
    let alt = key_down(VK_MENU);
    let win = key_down(VK_LWIN) || key_down(VK_RWIN);
    u8::from(shift) | (u8::from(ctrl) << 1) | (u8::from(alt) << 2) | (u8::from(win) << 3)
}

fn composition_string(himc: HIMC, flag: IME_COMPOSITION_STRING) -> Option<String> {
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

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(host) = HOSTS.with(|map| map.borrow().get(&(hwnd.0 as isize)).and_then(Weak::upgrade))
    else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let message = windows::Win32::UI::WindowsAndMessaging::MSG {
        hwnd,
        message: msg,
        wParam: wparam,
        lParam: lparam,
        time: 0,
        pt: POINT::default(),
    };
    match host.handle(&message) {
        Some(result) => result,
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::rc::Rc;

    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_BACK;
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_CHAR, WM_KEYDOWN};

    use crate::RenderSettings;
    use crate::painter::Painter;
    use crate::view::{MeasureShaper, TextShaper};
    use cloud_ui_text::LayoutStyle;

    fn test_host(text: &str, multiline: bool, numeric: bool) -> Option<Rc<SelfDrawnTextHost>> {
        let painter: SharedPainter = Rc::new(RefCell::new(None));
        Painter::configure(&painter, &RenderSettings::default());
        if painter.borrow().is_none() {
            return None;
        }
        let options = SelfDrawnTextOptions {
            name: "host-test".to_owned(),
            text: text.to_owned(),
            slot: FontSlot::Candidate,
            family: None,
            size: 16.0,
            font_flag: 0,
            text_color: Color::rgb(20, 20, 20),
            selection_background: Color::rgba(80, 120, 220, 140),
            selection_color: Color::rgb(255, 255, 255),
            caret_color: Color::rgb(20, 20, 20),
            read_only: false,
            deselect_on_blur: true,
            passkey: false,
            numeric_mode: numeric,
            multiline,
            auto_wrap: true,
            line_spacing: 0,
            top_most: false,
            dpi: 96,
        };
        SelfDrawnTextHost::create(HWND::default(), options, painter).ok()
    }

    fn send(hwnd: HWND, message: u32, wparam: usize, lparam: isize) {
        unsafe {
            SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam)));
        }
    }

    #[test]
    fn host_typing_backspace_and_gettext_work_without_a_message_loop() {
        let Some(host) = test_host("", false, false) else {
            return;
        };
        let hwnd = host.hwnd();
        send(hwnd, WM_CHAR, '你' as usize, 0);
        send(hwnd, WM_CHAR, 'a' as usize, 0);
        assert_eq!(host.text_string(), "你a");

        send(hwnd, WM_KEYDOWN, VK_BACK.0 as usize, 0);
        assert_eq!(host.text_string(), "你");

        send(hwnd, WM_GETTEXTLENGTH, 0, 0);
        let mut buffer = [0u16; 8];
        let copied = unsafe {
            SendMessageW(
                hwnd,
                WM_GETTEXT,
                Some(WPARAM(buffer.len())),
                Some(LPARAM(buffer.as_mut_ptr() as isize)),
            )
        };
        assert_eq!(copied.0, 1);
        assert_eq!(String::from_utf16_lossy(&buffer[..1]), "你");
    }

    #[test]
    fn numeric_host_rejects_letters() {
        let Some(host) = test_host("", false, true) else {
            return;
        };
        let hwnd = host.hwnd();
        send(hwnd, WM_CHAR, 'x' as usize, 0);
        assert!(host.text_string().is_empty(), "数字模式不接字母");
        send(hwnd, WM_CHAR, '1' as usize, 0);
        assert_eq!(host.text_string(), "1");
    }

    fn shaped(text: &str, width: f32) -> TextLayout {
        let editor = Editor::new(text);
        let mut shaper = MeasureShaper::new(|text: &str, _slot: FontSlot, size: f32| {
            (text.chars().count() as f32 * size * 0.6, size * 1.25)
        });
        cloud_ui_text::layout_shaped(
            &editor,
            LayoutStyle {
                width,
                wrap: true,
                line_height: 16.0,
                line_gap: 0.0,
            },
            |text, style| shaper.shape(text, FontSlot::Candidate, 16.0, None, false, style),
        )
    }

    #[test]
    fn scroll_ranges_use_content_extent_and_viewport() {
        let layout = shaped("0\n1\n2\n3\n4\n5", 120.0);
        let (horizontal, vertical) =
            scroll_info_from_layout(&layout, Rect::new(10.0, 10.0, 100.0, 50.0), 21.4, 0.0);
        assert_eq!(vertical.max, layout.content_height.ceil() as i32);
        assert_eq!(vertical.pos, 21);
        assert_eq!(vertical.page, 50);
        assert_eq!(horizontal.page, 100);
        assert_eq!(horizontal.max, layout.content_width.ceil() as i32);
        assert_eq!(vertical.min, 0);
        assert_eq!(horizontal.min, 0);
    }
}
